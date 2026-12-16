// Restarting Steam for weener's shared shortcut ids (CLAUDE.md §10; user, 2026-12-09).
//
// Steam picks a new shortcut's id at random and reads shortcuts.vdf only when it starts, so an Epic
// game added during a Steam session gets its shared id when Steam next closes. Anything that keeps
// the id in the meantime (a desktop shortcut, a controller layout) would point at the old one, so it
// asks first, in Steam's own confirm dialog: "You need to restart Steam in order to do this." with
// Steam's own Restart Now / Restart Later. Restart Later does nothing.
//
// weener's restart (the button left of Steam's announcements, or Restart Now): epicd marks the
// restart, Steam shuts down, the exit step applies the ids while Steam is closed, then starts Steam
// again (epicd `preset-ids-on-exit`). Steam's own StartRestart would start the new Steam before
// the ids are applied.

import { isLocalApp } from './localApp';
import type { JsxPatch } from './jsxhook';
import { call, on } from '../ipc';
import { findSteamParts } from '../pages/Onboarding';
import { allEpicGames, epicGame, isEpicApp } from '../epic/state';
import { h, useEffect, useState } from '../h';
import { steamModules } from './modules';
import { t, tn } from '../i18n';

declare const SteamClient: any;

function loc(token: string, fallback: string): string {
  const L = (window as any).LocalizationManager;
  return (L && L.m_mapTokens instanceof Map && L.m_mapTokens.get(token)) || fallback;
}

/** Games running now (Steam's own list; Epic games are in it through their shortcuts). */
function runningApps(): any[] {
  try {
    return [...((window as any).SteamUIStore.RunningApps || [])];
  } catch {
    return [];
  }
}

/** Closes Steam; weener applies the shared ids and starts it again. */
async function restartNow() {
  try {
    await call('steam.restartRequested');
  } catch {}
  try {
    SteamClient.User.StartShutdown(false);
  } catch (e) {
    console.warn('[weener] restart', e);
  }
  // Steam didn't close after all (the shutdown was cancelled): no restart at its next exit.
  setTimeout(() => void call('steam.restartCancelled').catch(() => {}), 30000);
}

/**
 * Restart Steam. With a game running, Steam's own dialog waits for it (user, 2026-12-09: "waiting
 * for you to close <game>... cancel, and close game"): Close Game closes it the way Steam's exit
 * does (an Epic game through weener's stop, so its saves still upload); once no game runs, Steam
 * restarts. Cancel stops waiting.
 */
export async function restartSteam() {
  const apps = runningApps();
  if (!apps.length) return restartNow();
  const parts = findSteamParts();
  if (!parts) return console.warn('[weener] restart: a game is running');
  const names = apps.map((a) => String(a.display_name || t('restart.the_game')));
  let cancelled = false;
  let handle: any = null;
  const dialog = h(parts.Dialog, {
    strTitle: names.length > 1 ? tn('restart.waiting_more', names.length - 1, { name: names[0] }) : t('restart.waiting', { name: names[0] }),
    strDescription: t('restart.waiting_description'),
    strOKButtonText: t('restart.close_game'),
    strCancelButtonText: loc('Button_Cancel', 'Cancel'),
    onOK: () => {
      for (const a of runningApps()) {
        try {
          SteamClient.Apps.TerminateApp(String(a.gameid || (a.GetGameID && a.GetGameID()) || ''), false);
        } catch {}
      }
    },
    onCancel: () => (cancelled = true),
  });
  try {
    handle = await Promise.resolve(parts.show(dialog, activeWindow(), {}));
  } catch {}
  const started = Date.now();
  const timer = setInterval(() => {
    if (cancelled || Date.now() - started > 10 * 60000) return clearInterval(timer);
    if (runningApps().length) return;
    clearInterval(timer);
    try {
      if (handle && typeof handle.Close === 'function') handle.Close();
    } catch {}
    void restartNow();
  }, 1000);
}

/** The window the user is in: Big Picture's when it is in front, else Steam's main window. */
export function activeWindow(): any {
  const W = (window as any).SteamUIStore && (window as any).SteamUIStore.WindowStore;
  const bp = W && W.GamepadUIMainWindowInstance && W.GamepadUIMainWindowInstance.BrowserWindow;
  const main = W && W.MainWindowInstance && W.MainWindowInstance.BrowserWindow;
  try {
    if (bp && !bp.closed && (bp.document.hasFocus() || !main || !main.document.hasFocus())) return bp;
  } catch {}
  return main || window;
}

/** Steam's confirm dialog asking to restart (true: Restart Now, which restarts). */
export function promptRestart(): Promise<boolean> {
  return new Promise((resolve) => {
    const parts = findSteamParts();
    const title = t('restart.need_restart');
    if (!parts) {
      // Steam's dialog not found: nothing is done rather than a lookalike.
      console.warn('[weener] restart prompt: Steam dialog not found');
      return resolve(false);
    }
    let done = false;
    const finish = (v: boolean) => {
      if (done) return;
      done = true;
      resolve(v);
      if (v) void restartSteam();
    };
    const dialog = h(parts.Dialog, {
      strTitle: title,
      strOKButtonText: loc('Modal_ConfirmSteamRestart_RestartNow', 'Restart Now'),
      strCancelButtonText: loc('Modal_ConfirmSteamRestart_RestartLater', 'Restart Later'),
      onOK: () => finish(true),
      onCancel: () => finish(false),
    });
    void Promise.resolve(parts.show(dialog, activeWindow(), {})).catch(() => finish(false));
  });
}

// ---- Which Epic games still wait for their shared id -------------------------------------------

let pending = new Set<number>();
// On unless turned off (user, 2026-12-09: "on by default").
let hideWhenNotNeeded = true;
const loadButtonSetting = () =>
  call('settings.get')
    .then((s: any) => {
      hideWhenNotNeeded = !(s && s.hideRestartWhenNotNeeded === false);
      pendingListeners.forEach((cb) => cb());
    })
    .catch(() => setTimeout(loadButtonSetting, 3000));
setTimeout(loadButtonSetting, 0);
on('settings.changed', (c: any) => c && c.key === 'hideRestartWhenNotNeeded' && ((hideWhenNotNeeded = c.value !== false), pendingListeners.forEach((cb) => cb())));
const pendingListeners = new Set<() => void>();
/** Called when the games waiting for their shared id change (the restart button's colour). */
function onPendingChanged(cb: () => void): () => void {
  pendingListeners.add(cb);
  return () => pendingListeners.delete(cb);
}
function steamAccountId(): number {
  try {
    const sid = BigInt(String((window as any).App.m_CurrentUser.strSteamID));
    return Number(sid - 76561197960265728n);
  } catch {
    return 0;
  }
}
export async function loadPendingIds() {
  const accountId = steamAccountId();
  if (!accountId) return;
  try {
    // Steam's shortcuts as Steam has them now (its file can lag behind on a first start)
    const all: number[] = [];
    const weener: Record<string, number> = {};
    try {
      const apps: any[] = (window as any).appStore && (window as any).appStore.allApps ? (window as any).appStore.allApps : [];
      // this PC's only: another PC's shortcut with a game's shared id isn't in the way here (its own
      // shortcut moves onto that id at the next start; second PC, 2026-12-15)
      for (const o of apps) if (o && o.appid > 0x7fffffff && isLocalApp(o)) all.push(o.appid);
      for (const g of allEpicGames()) if (g.appId && all.includes(g.appId)) weener[g.appName] = g.appId;
    } catch {}
    const r: any = await call('presetIds.pending', { accountId, shortcuts: { all, weener } });
    const next = new Set<number>((r && r.pending) || []);
    const changed = next.size !== pending.size || [...next].some((x) => !pending.has(x));
    pending = next;
    if (changed) pendingListeners.forEach((cb) => cb());
  } catch {}
}
// ---- weener's own update waiting for the next Steam start ----------------------------------------
// (user, 2026-12-10: "not restart steam automatically but show the restart button to update it",
// "make it so it updates with steam"): epicd downloads and checks a new version in the background and
// puts it in place only when Steam starts; meanwhile the Restart Steam button turns orange. weener
// also checks whenever Steam checks for its own updates (SteamClient.Updates.CheckForUpdates).
let weenerUpdate: string | null = null;
export async function loadWeenerUpdate() {
  try {
    const r: any = await call('update.status');
    const next = (r && r.staged && r.staged.label) || null;
    if (next !== weenerUpdate) {
      weenerUpdate = next;
      pendingListeners.forEach((cb) => cb());
    }
  } catch {}
}
setTimeout(loadWeenerUpdate, 5000);
setInterval(loadWeenerUpdate, 10 * 60 * 1000);
try {
  const U = (window as any).SteamClient && (window as any).SteamClient.Updates;
  if (U && typeof U.CheckForUpdates === 'function' && !U.__weenerChecks) {
    const steamCheck = U.CheckForUpdates.bind(U);
    U.CheckForUpdates = (...a: any[]) => {
      try {
        void call('update.check').then(() => setTimeout(loadWeenerUpdate, 60_000)).catch(() => {});
      } catch {}
      return steamCheck(...a);
    };
    U.__weenerChecks = true;
  }
} catch {}

/** True when this Epic game's shortcut doesn't have its shared id yet (until Steam restarts). */
export function waitsForSharedId(appId: number): boolean {
  return pending.has(Number(appId) >>> 0);
}

/** Runs `action` now, or, for an Epic game still waiting for its id, asks to restart first. */
async function guard(appId: number, action: () => any): Promise<any> {
  if (!isEpicApp(Number(appId))) return action();
  await loadPendingIds();
  if (!waitsForSharedId(appId)) return action();
  await promptRestart();
  // Restart Now restarts Steam; Restart Later does nothing (the action needs the final id).
}

/** Steam calls that keep a game's id: a desktop shortcut, the controller layout editor. */
export function installRestartGuards() {
  const apps = (window as any).SteamClient && (window as any).SteamClient.Apps;
  if (!apps) return;
  for (const name of ['CreateDesktopShortcutForApp', 'ShowControllerConfigurator']) {
    const orig = apps[name];
    if (typeof orig !== 'function' || orig.__weener) continue;
    const w: any = (appid: number, ...rest: any[]) => guard(Number(appid), () => orig.call(apps, appid, ...rest));
    w.__weener = true;
    apps[name] = w;
  }
  void loadPendingIds();
  // every 5 minutes besides the events below (epicd re-reads shortcuts.vdf each time; performance review 2026-12-15)
  setInterval(() => void loadPendingIds(), 300000);
  on('library.changed', () => setTimeout(loadPendingIds, 3000));
  on('shortcuts.changed', () => setTimeout(loadPendingIds, 3000));
}

// ---- The button left of Steam's announcements ------------------------------------------------

/** Steam's restart arrows, drawn in the header icons' colour. */
function restartIcon(create: any, className: string) {
  return create('svg', {
    className,
    viewBox: '0 0 36 36',
    fill: 'none',
    xmlns: 'http://www.w3.org/2000/svg',
    children: [
      create('path', { d: 'M27.5 12.5A11 11 0 1 0 29 18', stroke: 'currentColor', strokeWidth: 3, strokeLinecap: 'round', fill: 'none' }, 'a'),
      create('path', { d: 'M29.5 5.5v8h-8', stroke: 'currentColor', strokeWidth: 3, strokeLinecap: 'round', strokeLinejoin: 'round', fill: 'none' }, 'b'),
    ],
  });
}

/** Steam's orange, with the announcements button's filled look (white icon on solid colour). */
const PENDING_STYLE = { background: 'rgb(232, 126, 28)', color: '#ffffff' };
/** Red while a weener update waits for the restart; orange for games and everything else (user,
 *  2026-12-12: "show this red when a weener update releases, orange for games and everything else"). */
const UPDATE_STYLE = { background: '#d94126', color: '#ffffff' };

/**
 * weener's button: grey like Steam's bell, orange while games wait for their shared id (user,
 * 2026-12-09: "show orange when a reload is needed for the better experience"), naming them.
 */
function RestartButton(p: { type: any; create: any; btnCls: string; iconCls: string }) {
  const [, bump] = useState(0);
  useEffect(() => onPendingChanged(() => bump((n: number) => n + 1)), []);
  // weener's setting "Hide the Restart Steam button when no restart is needed" (user, 2026-12-09).
  if (hideWhenNotNeeded && pending.size === 0 && !weenerUpdate) return null;
  const waiting = [...pending].map((id) => epicGame(id)).filter(Boolean).map((g: any) => g.title || g.appName);
  const label = loc('RestartSteam', 'Restart Steam');
  // While games wait (user, 2026-12-09: "just say restart to finish syncing your game libraries"),
  // or a weener update waits (user, 2026-12-10).
  const tip = weenerUpdate && waiting.length ? t('restart.tip_both', { version: weenerUpdate }) : weenerUpdate ? t('restart.tip_update', { version: weenerUpdate }) : waiting.length ? t('restart.tip_libraries') : label;
  const orange = waiting.length > 0 || !!weenerUpdate;
  return p.create(p.type, {
    __weenerRestart: true,
    toolTipContent: tip,
    direction: 'bottom',
    children: p.create('div', { className: p.btnCls, style: weenerUpdate ? UPDATE_STYLE : orange ? PENDING_STYLE : undefined, onClick: () => void restartSteam(), children: restartIcon(p.create, p.iconCls) }),
  });
}

/** Steam's tooltip component (the one around its announcements button), once Steam has drawn it. */
let steamTooltipType: any = null;
export function steamTooltip(): any {
  return steamTooltipType;
}

/**
 * Steam's announcements button (`{ toolTipContent: "View Announcements", direction: "bottom" }`
 * around its megaphone) gets weener's Restart Steam button on its left: the same tooltip and button
 * classes (its first two, without the unread state) and icon class, so it looks like Steam's.
 */
export const restartButtonPatch: JsxPatch = {
  id: 'restart-steam-button',
  apply(type, props, key, create) {
    if (!props || props.direction !== 'bottom' || props.__weenerRestart) return;
    const tip = loc('ViewAnnouncements', '\u0000');
    if (props.toolTipContent !== tip) return;
    steamTooltipType = type;
    const child = props.children;
    const cls = child && child.props && typeof child.props.className === 'string' ? child.props.className : '';
    const kids = child && child.props ? [].concat(child.props.children || []) : [];
    const icon: any = kids.find((k: any) => k && k.props && typeof k.props.className === 'string');
    const iconCls = icon ? String(icon.props.className).split(' ')[0] : '';
    const btnCls = cls.split(' ').slice(0, 2).join(' ');
    const restart = create(RestartButton, { type, create, btnCls, iconCls }, 'weener-restart');
    const original = create(type, { ...props, __weenerRestart: true }, 'announcements');
    return create(steamModules()!.jsxRuntime.Fragment, { children: [restart, original] }, key);
  },
};

// ---- Big Picture's Power menu ------------------------------------------------------------------

let steamOwnRestartAt = 0;
/**
 * Big Picture's Power menu gets Restart Steam (user, 2026-12-09) right before Exit Steam: Steam's own
 * menu item (`{ strDisplayNameLocToken, onSelected }`) with Steam's own "#RestartSteam" label,
 * running weener's restart. Steam shows its own Restart Steam only in some setups; when it does,
 * that one runs weener's restart and no second one is added.
 */
export const powerMenuRestartPatch: JsxPatch = {
  id: 'power-menu-restart',
  apply(type, props, key, create) {
    if (!props || typeof props.onSelected !== 'function' || props.__weenerRestart) return;
    if (props.strDisplayNameLocToken === '#RestartSteam') {
      steamOwnRestartAt = Date.now();
      return create(type, { ...props, __weenerRestart: true, onSelected: () => void restartSteam() }, key);
    }
    if (props.strDisplayNameLocToken !== '#ExitSteam') return;
    const exit = create(type, { ...props, __weenerRestart: true }, 'exit');
    // Steam's own was drawn in this same menu (just before, in the same render): none added.
    if (Date.now() - steamOwnRestartAt < 50) return exit;
    const restart = create(type, { strDisplayNameLocToken: '#RestartSteam', onSelected: () => void restartSteam(), __weenerRestart: true }, 'weener-restart');
    return create(steamModules()!.jsxRuntime.Fragment, { children: [restart, exit] }, key);
  },
};
