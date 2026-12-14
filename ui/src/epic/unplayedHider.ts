// Hides free Epic games never played (user, 2026-12-13: "can you make an option for egs to hide games with
// no playtime" → "no only free ones"): Steam Settings → Free games → "Hide free games you've never
// played", on by default (user, 2026-12-13: "enable it by default"). Free = epicd's rule for the hider (quality::free_unplayed: $0 or claimed,
// bought by no signed-in account, every owner's order history read); of those, games with no Epic play
// time, no Steam play time or last-played date, and not installed go into Steam's own Hidden collection
// (collectionStore.SetAppsAsHidden, as Steam's "Hide this game"). Bought games and Steam games never.
//
// - A game weener hid that gets played or installed comes back by itself.
// - A game the person unhides stays shown from then on (`weener.unplayedKeep`).
// - A game that leaves epicd's list (an account's history unread, another account bought it) is shown.
// - Turning the option off shows again everything it hid (`weener.unplayedHidden`: appName → appId).
// - Games the free-games hider hid are left to it (freeHider.ts); pre-orders are never hidden.
// - A game added to an Epic account in the last 7 days stays shown (recentlyAdded).

import { call, on } from '../ipc';
import { epicGameByName } from './state';

const HIDDEN_KEY = 'weener.unplayedHidden';
const KEEP_KEY = 'weener.unplayedKeep';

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

export function hiddenUnplayed(): Record<string, number> {
  return read<Record<string, number>>(HIDDEN_KEY, {});
}

function store(): any {
  return (window as any).collectionStore;
}

/** Steam's Hidden collection is loaded (before that BIsHidden says "not hidden" for everything). */
function hiddenLoaded(): boolean {
  try {
    const s = store();
    return !!(s && typeof s.SetAppsAsHidden === 'function' && typeof s.GetCollection === 'function' && s.GetCollection('hidden'));
  } catch {
    return false;
  }
}

function isHidden(appId: number): boolean {
  try {
    return !!store().BIsHidden(appId);
  } catch {
    return true; // unknown: leave it alone
  }
}

/** Played anywhere weener can see: Steam's own record for the shortcut, or Epic's hours (any account). */
function played(g: { appId: number; lib: any }): boolean {
  const l = g.lib || {};
  if (Number(l.epicPlaytime || 0) > 0) return true;
  if (l.epicPlaytimeBy && typeof l.epicPlaytimeBy === 'object' && Object.values(l.epicPlaytimeBy).some((m: any) => Number(m) > 0)) return true;
  try {
    const o = (window as any).appStore.GetAppOverviewByAppID(g.appId);
    if (!o) return true; // not in Steam's library yet: leave it
    return Number(o.minutes_playtime_forever || 0) > 0 || Number(o.rt_last_time_played || 0) > 0 || Number(o.rt_last_time_locally_played || 0) > 0;
  } catch {
    return true;
  }
}

/**
 * Added to an Epic account in the last week (the earliest any signed-in account got it): stays shown
 * even unplayed, hidden after that if still never played (user, 2026-12-13: "if a game was added like
 * in the past 7 days to egs, and it has no playtime it stays shown, hidden after those days and no
 * playtime"). The hourly pass hides it once the week is over.
 */
const NEW_FOR_SECS = 7 * 86400;
function recentlyAdded(g: { lib: any }): boolean {
  const at = Number((g.lib && g.lib.acquired) || 0);
  return at > 0 && Date.now() / 1000 - at < NEW_FOR_SECS;
}

function setHidden(ids: number[], hide: boolean): boolean {
  if (!ids.length) return true;
  try {
    store().SetAppsAsHidden(ids, hide);
    return true;
  } catch (e) {
    console.warn('[weener] unplayed games: hiding failed', e);
    return false;
  }
}

let applying = false;
let again = false;
/** Brings Steam's Hidden collection in line with the setting (also __weener.unplayedHider.apply). */
export async function applyUnplayedHider() {
  if (applying) {
    again = true;
    return;
  }
  applying = true;
  try {
    if (!hiddenLoaded()) return;
    const s: any = await call('settings.get').catch(() => null);
    if (!s) return;
    const hidden = hiddenUnplayed();
    const keep = read<string[]>(KEEP_KEY, []);
    // off: everything this hid comes back
    if (s.freeGamesHideUnplayed === false) {
      const back = Object.entries(hidden).map(([app, id]) => (epicGameByName(app) || { appId: id }).appId || id);
      if (back.length && setHidden(back, false)) {
        write(HIDDEN_KEY, {});
        console.log(`[weener] unplayed games: showed ${back.length} game(s) again`);
      }
      return;
    }
    const list: any = await call('free.unplayedList').catch(() => null);
    if (!Array.isArray(list)) return;
    const listed = new Set<string>(list.map((x: any) => x && x.appName).filter(Boolean));
    const games = [...listed].map((a) => epicGameByName(a)).filter(Boolean) as NonNullable<ReturnType<typeof epicGameByName>>[];
    const show: number[] = [];
    for (const [app, stored] of Object.entries(hidden)) {
      const g = epicGameByName(app);
      const id = (g && g.appId) || stored;
      if (!isHidden(id)) {
        // the person unhid it: kept from now on
        delete hidden[app];
        if (!keep.includes(app)) keep.push(app);
      } else if (!g || !listed.has(app) || g.installed || played(g) || recentlyAdded(g)) {
        // left the library or the free list, installed or played since, or added this week: shown again
        delete hidden[app];
        if (g) show.push(id);
      } else hidden[app] = id;
    }
    setHidden(show, false);
    const freeHidden = read<Record<string, number>>('weener.freeHidden', {});
    const hide: number[] = [];
    for (const g of games) {
      // pre-orders can't be played yet
      if (!g.appId || g.installed || g.launcherOnly || (g.lib && g.lib.preorder) || hidden[g.appName] || keep.includes(g.appName) || freeHidden[g.appName]) continue;
      if (played(g) || recentlyAdded(g) || isHidden(g.appId)) continue;
      hide.push(g.appId);
      hidden[g.appName] = g.appId;
    }
    if (!setHidden(hide, true)) for (const g of games) if (hide.includes(g.appId)) delete hidden[g.appName];
    write(HIDDEN_KEY, hidden);
    write(KEEP_KEY, keep);
    if (hide.length || show.length) console.log(`[weener] unplayed games: hid ${hide.length}, showed ${show.length} again`);
  } finally {
    applying = false;
    if (again) {
      again = false;
      void applyUnplayedHider();
    }
  }
}

/** Show one game this hid again, and keep it shown. */
export function unhideUnplayed(appName: string) {
  const hidden = hiddenUnplayed();
  const g = epicGameByName(appName);
  const id = (g && g.appId) || hidden[appName];
  if (id) setHidden([id], false);
  delete hidden[appName];
  write(HIDDEN_KEY, hidden);
  const keep = read<string[]>(KEEP_KEY, []);
  if (!keep.includes(appName)) write(KEEP_KEY, [...keep, appName]);
}

let started = false;
/** At boot (once the library has its Epic games), when the library or the setting changes, and hourly. */
export function startUnplayedHider() {
  if (started) return;
  started = true;
  let t: any = 0;
  const soon = (ms: number) => {
    clearTimeout(t);
    t = setTimeout(() => void applyUnplayedHider(), ms);
  };
  soon(90_000);
  on('library.changed', () => soon(10_000));
  on('settings.changed', (e: any) => e && e.key === 'freeGamesHideUnplayed' && soon(500));
  setInterval(() => void applyUnplayedHider(), 3600_000);
}
