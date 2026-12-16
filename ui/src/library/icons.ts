// weener's games' list icons without a Steam restart (user, 2026-12-16: "steam still needs a restart
// for some stuff like icons"). Steam reads a shortcut's icon file once per start: when weener points a
// shortcut at a new icon (SetShortcutIcon), Steam drops the icon it had and shows none until it
// restarts (seen on the main PC: RequestIconDataForApp gives nothing after the change). weener gives
// Steam the icon itself, from the same file the shortcut points at, wherever Steam's is missing.

import { call } from '../ipc';
import { allEpicGames } from '../epic/state';
import { beforeAppOverviewChanges } from '../steam/clienthooks';
import { isLocalApp } from '../steam/localApp';

declare const appStore: any;
declare const collectionStore: any;

const icons = new Map<number, { data: string; format: string }>();
/** When weener asked Steam for a game's icon (Steam loads them lazily; only a missing answer counts). */
const asked = new Map<number, number>();
/** Games epicd had no icon for this session. */
const none = new Set<number>();

function overview(id: number): any {
  try {
    return appStore.GetAppOverviewByAppID(id);
  } catch {
    return null;
  }
}

function put(o: any, ic: { data: string; format: string }): boolean {
  if (!o || o.icon_hash || o.icon_data) return false;
  o.icon_data = ic.data;
  o.icon_data_format = ic.format;
  return true;
}

function refresh(list: any[]) {
  if (!list.length) return;
  try {
    collectionStore.OnAppOverviewChange(list, []);
  } catch {}
}

/** An icon weener just pointed a shortcut at: shown at once (Steam's would come only after a restart). */
export function iconSetNow(appId: number, b64: string, format: 'png' | 'ico') {
  const ic = { data: b64, format };
  icons.set(appId, ic);
  none.delete(appId);
  const o = overview(appId);
  if (o) {
    // Steam's copy of the old icon is gone or about to be: weener's new one replaces it
    o.icon_data = '';
    if (put(o, ic)) refresh([o]);
  }
}

function steamAccount(): string {
  try {
    return String(BigInt((window as any).App.m_CurrentUser.strSteamID) - 76561197960265728n);
  } catch {
    return '';
  }
}

let checking = false;
async function check() {
  if (checking) return;
  checking = true;
  try {
    const now = Date.now();
    const want: number[] = [];
    const shown: any[] = [];
    for (const g of allEpicGames()) {
      const o = overview(g.appId);
      if (!o || !isLocalApp(o) || o.icon_hash || o.icon_data) continue;
      const known = icons.get(g.appId);
      if (known) {
        if (put(o, known)) shown.push(o);
        continue;
      }
      if (none.has(g.appId)) continue;
      const at = asked.get(g.appId);
      if (at === undefined) {
        asked.set(g.appId, now);
        try {
          (window as any).SteamClient.Apps.RequestIconDataForApp(g.appId);
        } catch {}
      } else if (now - at > 5000) want.push(g.appId);
    }
    refresh(shown);
    const acct = steamAccount();
    if (!want.length || !acct) return;
    for (let i = 0; i < want.length; i += 20) {
      const chunk = want.slice(i, i + 20);
      const r: any = await call('art.iconData', { steamAccount: acct, appIds: chunk }).catch(() => null);
      if (!r) continue;
      const done: any[] = [];
      for (const id of chunk) {
        const ic = r[String(id)];
        if (!ic || typeof ic.data !== 'string') {
          none.add(id);
          continue;
        }
        icons.set(id, ic);
        const o = overview(id);
        if (put(o, ic)) done.push(o);
      }
      refresh(done);
    }
  } finally {
    checking = false;
  }
}

let started = false;
export function startIcons() {
  if (started) return;
  started = true;
  // Steam replaces an overview on its updates: weener's icon goes back on before its lists see it
  beforeAppOverviewChanges((apps) => {
    for (const o of apps) {
      const ic = o && icons.get(o.appid);
      if (ic) put(o, ic);
    }
  });
  setTimeout(() => void check(), 15000);
  setInterval(() => void check(), 10000);
}
