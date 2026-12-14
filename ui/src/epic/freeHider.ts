// Hides low-quality free Epic games in Steam's library (alpha0.11.00; CLAUDE.md 2.12; user, 2026-12-13:
// "a way to auto hide slop free games", "only free egs games get auto hidden"). epicd decides which
// (epicd/src/quality.rs: free = $0 orders or weener's claims and bought by no account; a score from
// Steam reviews, OpenCritic, Epic's rating, Steam presence and price); this hides them with Steam's own
// "Hide this game" (collectionStore.SetAppsAsHidden, reversible from Steam's Hidden collection).
//
// Never hidden: an installed game, one with any play time or a last-played date, and one the person
// unhid after weener hid it (kept in `weener.freeKeep` from then on). What weener hid is kept in
// `weener.freeHidden` (appName → appId) for the Free games page's list and its Unhide.

import { call, on } from '../ipc';
import { epicGameByName } from './state';

const HIDDEN_KEY = 'weener.freeHidden';
const KEEP_KEY = 'weener.freeKeep';

function read<T>(key: string, fallback: T): T {
  try {
    const v = JSON.parse(localStorage.getItem(key) || 'null');
    return v == null ? fallback : v;
  } catch {
    return fallback;
  }
}
function write(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {}
}

export function hiddenByWeener(): Record<string, number> {
  return read<Record<string, number>>(HIDDEN_KEY, {});
}

function store(): any {
  return (window as any).collectionStore;
}

/** Steam's Hidden collection is loaded (before that BIsHidden says "not hidden" for everything). */
function hiddenLoaded(): boolean {
  try {
    const s = store();
    return !!(s && typeof s.GetCollection === 'function' && s.GetCollection('hidden'));
  } catch {
    return false;
  }
}

function isHidden(appId: number): boolean {
  try {
    return !!store().BIsHidden(appId);
  } catch {
    return false;
  }
}

/** A game's Steam app id now (a shortcut's id can change when Steam restarts: shared ids). */
function currentId(app: string, stored: number): number {
  const g = epicGameByName(app);
  return (g && g.appId) || stored;
}

function played(appId: number): boolean {
  try {
    const o = (window as any).appStore.GetAppOverviewByAppID(appId);
    return !!o && (Number(o.minutes_playtime_forever || 0) > 0 || Number(o.rt_last_time_played || 0) > 0 || Number(o.rt_last_time_locally_played || 0) > 0);
  } catch {
    return true; // unknown: never hide
  }
}

/** The person unhid a game weener had hidden: it's kept from now on. */
function noteUnhidden() {
  if (!hiddenLoaded()) return;
  const hidden = hiddenByWeener();
  const keep = read<string[]>(KEEP_KEY, []);
  let changed = false;
  for (const [app, stored] of Object.entries(hidden)) {
    const id = currentId(app, stored);
    if (id !== stored) {
      hidden[app] = id;
      changed = true;
    }
    if (!isHidden(id)) {
      delete hidden[app];
      if (!keep.includes(app)) keep.push(app);
      changed = true;
    }
  }
  if (changed) {
    write(HIDDEN_KEY, hidden);
    write(KEEP_KEY, keep);
  }
}

let applying = false;
let again: any[] | undefined | null = null;
/** Hides what epicd's list says (also __weener.freeHider.apply for testing). */
export async function applyFreeHider(list?: any[]) {
  return apply(list);
}
async function apply(list?: any[]) {
  // a list that comes in meanwhile is applied right after
  if (applying) {
    again = list;
    return;
  }
  applying = true;
  try {
    const s: any = await call('settings.get').catch(() => ({}));
    if (!store() || typeof store().SetAppsAsHidden !== 'function' || !hiddenLoaded()) return;
    // switched off: what weener hid is shown again (user, 2026-12-13: "does disabling the option unhide
    // games"; like "Hide free games you've never played")
    if (s && s.freeGamesHideSlop === false) {
      noteUnhidden();
      const hidden = hiddenByWeener();
      const back = Object.entries(hidden).map(([app, stored]) => currentId(app, stored));
      if (back.length) {
        try {
          store().SetAppsAsHidden(back, false);
          write(HIDDEN_KEY, {});
          console.log(`[weener] free games: hider off, showed ${back.length} game(s) again`);
        } catch {}
      }
      return;
    }
    noteUnhidden();
    const items: any[] = list || ((await call('free.hideList').catch(() => [])) as any[]);
    const keep = read<string[]>(KEEP_KEY, []);
    const hidden = hiddenByWeener();
    // What weener hid that isn't on the list any more (a signed-in account's order history not read
    // yet, a game another account bought, a better score): shown again (not "kept": it may come back).
    const st: any = await call('free.status').catch(() => null);
    if (st) {
      const listed = new Set(items.filter((x) => x && x.verdict === 'hide').map((x) => x.appName));
      // (epicd's list leaves out games an account whose history isn't read yet owns)
      const back: number[] = [];
      for (const [app, stored] of Object.entries(hidden)) {
        if (!listed.has(app)) {
          back.push(currentId(app, stored));
          delete hidden[app];
        }
      }
      if (back.length) {
        try {
          store().SetAppsAsHidden(back, false);
          console.log(`[weener] free games: showed ${back.length} game(s) again`);
        } catch {}
        write(HIDDEN_KEY, hidden);
      }
    }
    const toHide: number[] = [];
    for (const it of items) {
      if (!it || it.verdict !== 'hide' || keep.includes(it.appName) || hidden[it.appName]) continue;
      const g = epicGameByName(it.appName);
      const appId = g && g.appId;
      if (!appId || g.installed || played(appId)) continue;
      if (isHidden(appId)) {
        // hidden by "Hide free games you've never played" first: it's this hider's from now on, so it
        // follows this switch (unplayedHider.ts leaves games this hider hid alone)
        const other = read<Record<string, number>>('weener.unplayedHidden', {});
        if (other[it.appName]) {
          delete other[it.appName];
          write('weener.unplayedHidden', other);
          hidden[it.appName] = appId;
          write(HIDDEN_KEY, hidden);
        }
        continue;
      }
      toHide.push(appId);
      hidden[it.appName] = appId;
    }
    if (!toHide.length) return;
    try {
      store().SetAppsAsHidden(toHide, true);
      write(HIDDEN_KEY, hidden);
      console.log(`[weener] free games: hid ${toHide.length} low-scoring free game(s)`);
    } catch (e) {
      console.warn('[weener] free games: hiding failed', e);
    }
  } finally {
    applying = false;
    if (again !== null) {
      const next = again;
      again = null;
      void apply(next);
    }
  }
}

/** Unhide one game weener hid (the Free games page), and keep it from then on. */
export function unhideFree(appName: string) {
  const hidden = hiddenByWeener();
  const id = hidden[appName] ? currentId(appName, hidden[appName]) : 0;
  if (id) {
    try {
      store().SetAppsAsHidden([id], false);
    } catch {}
  }
  delete hidden[appName];
  write(HIDDEN_KEY, hidden);
  const keep = read<string[]>(KEEP_KEY, []);
  if (!keep.includes(appName)) write(KEEP_KEY, [...keep, appName]);
}

let started = false;
/** At boot: after the library has its Epic games, then whenever epicd has new scores, and every 6 h. */
export function startFreeHider() {
  if (started) return;
  started = true;
  setTimeout(() => void apply(), 90_000);
  on('free.hideList', (list: any) => void apply(Array.isArray(list) ? list : undefined));
  let t: any = 0;
  on('settings.changed', (e: any) => {
    if (!e || e.key !== 'freeGamesHideSlop') return;
    clearTimeout(t);
    t = setTimeout(() => void apply(), 500);
  });
  setInterval(() => void apply(), 6 * 3600_000);
}
