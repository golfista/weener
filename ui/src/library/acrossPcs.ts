// One Epic game across the person's PCs, the way Steam shows a Steam game (user, 2026-12-16: "if you
// can make it act as a steam game with sync on collections, favorites and such with that, then sure").
//
// Steam keeps non-Steam shortcut ids unique across every PC signed in to one Steam account, so each
// PC's shortcut for a game has its own id (agents/preset-ids.md), and Steam lists another PC's
// shortcut as a separate game ("Stream from <PC>"). weener keeps them together:
//  - each PC's id per Epic game (AppName) is kept in Steam's cloud storage (namespace 1, where Steam
//    syncs collections), so every PC knows the others' ids even while they're off;
//  - another PC's copy of a game this PC has is left out of Steam's lists (one row per game; the
//    other PC stays reachable from the Play button's device menu, lan.ts); so are the copies Steam
//    makes of another PC's shortcut as if it were this PC's own (shortcutDetails.ts foreignCopy);
//  - a game's ids are in a collection all together or not at all (user collections, Favorites,
//    Hidden): adding or removing any of them on any PC does the same for the others;
//  - last played is the newest from any PC (user, 2026-12-16: "last player should sync"): each PC
//    puts when it last played each game in its entry, and every PC shows the newest (Recent Games,
//    "Last played" sorting). Play time is Epic's, the same everywhere (sync.ts).

import { call } from '../ipc';
import { beforeAppOverviewChanges, onAppOverviewChanges } from '../steam/clienthooks';
import { steamCloud, steamCloudNow } from '../steam/cloud';
import { isLocalApp } from '../steam/localApp';
import { cachedDetails, foreignCopy } from '../steam/shortcutDetails';

declare const appStore: any;
declare const collectionStore: any;

const CLOUD_KEY = 'weener-shortcut-ids';
const SHORTCUT = 1073741824;

/** A random id for this PC's entry (Steam's localStorage is per PC). */
function pcId(): string {
  const ls = (window as any).localStorage;
  let id = '';
  try {
    id = ls.getItem('weener.pcId') || '';
    if (!/^[0-9a-f]{16}$/.test(id)) {
      const b = new Uint8Array(8);
      crypto.getRandomValues(b);
      id = [...b].map((x) => x.toString(16).padStart(2, '0')).join('');
      ls.setItem('weener.pcId', id);
    }
  } catch {}
  return id;
}

type Stored = { v: 1; pcs: Record<string, { t: number; ids: Record<string, number>; played?: Record<string, number> }> };
function stored(): Stored {
  try {
    const c = steamCloudNow();
    const raw = c && c.Get(CLOUD_KEY);
    const v = raw ? JSON.parse(raw) : null;
    if (v && v.pcs && typeof v.pcs === 'object') return v;
  } catch {}
  return { v: 1, pcs: {} };
}

/** This PC's shortcut per AppName (weener's record, which the library sync keeps to this PC's ids). */
let localIds = new Map<string, number>();
/** Every id of a game on any of the person's PCs, by AppName; and the reverse. */
let groups = new Map<string, Set<number>>();
let appOf = new Map<number, string>();
/** Other PCs' copies of games this PC has: left out of Steam's lists. Known from last time at Steam's
 *  start, so they don't show until the first pass (user, 2026-12-29: "why do i have 3 fortnites"). */
const TWINS_KEY = 'weener.twins';
let twins = readTwins();
function readTwins(): Set<number> {
  try {
    const a = JSON.parse((window as any).localStorage.getItem(TWINS_KEY) || '[]');
    return new Set(Array.isArray(a) ? a.filter((x: any) => typeof x === 'number') : []);
  } catch {
    return new Set();
  }
}
/** Copies of other PCs' weener games that Steam lists as this PC's own, and the shortcuts looked at. */
const copies = new Set<number>();
const checked = new Set<number>();
/** Shortcuts with this PC's own program but no launch options (yet), and when they were first seen. */
const suspects = new Map<number, number>();
let ownExe = '';
let checking = false;
/** When a pending removal was first seen (key collection|AppName). */
const pendingSince = new Map<string, number>();

function overview(id: number): any {
  try {
    return appStore.GetAppOverviewByAppID(id);
  } catch {
    return null;
  }
}

async function loadLocal() {
  const map: Record<string, any> = await call('shortcuts.get').catch(() => ({}));
  const next = new Map<string, number>();
  for (const [app, e] of Object.entries(map || {})) {
    if (!e || e.removed || typeof e.appId !== 'number') continue;
    if (isLocalApp(overview(e.appId))) next.set(app, e.appId);
  }
  localIds = next;
}

/** When this PC last played a game: Steam's own times for its shortcut here (before weener put another
 *  PC's newer one on it), Unix seconds. */
function ownPlayed(o: any): number {
  if (!o) return 0;
  const steam = o.__weenerPlayedSet ? Number(o.__weenerSteamPlayed) || 0 : Number(o.rt_last_time_played) || 0;
  return Math.max(steam, Number(o.rt_last_time_locally_played) || 0);
}
function localPlayed(): Record<string, number> {
  const out: Record<string, number> = {};
  for (const [app, id] of [...localIds.entries()].sort((a, b) => (a[0] < b[0] ? -1 : 1))) {
    const t = ownPlayed(overview(id));
    if (t > 0) out[app] = t;
  }
  return out;
}
/** The newest time any of the person's PCs played each game. */
let sharedPlayed = new Map<string, number>();

/** This PC's ids and last played times into the cloud list (when they changed, or once a week); keeps the 16 newest PCs. */
async function publish() {
  const c = await steamCloud();
  const me = pcId();
  if (!c || !me || !localIds.size) return;
  const all = stored();
  const mine = Object.fromEntries([...localIds.entries()].sort((a, b) => (a[0] < b[0] ? -1 : 1)));
  const played = localPlayed();
  const now = Math.floor(Date.now() / 1000);
  const had = all.pcs[me];
  if (had && JSON.stringify(had.ids) === JSON.stringify(mine) && JSON.stringify(had.played || {}) === JSON.stringify(played) && now - had.t < 7 * 86400) return;
  all.pcs[me] = { t: now, ids: mine, played };
  all.pcs = Object.fromEntries(Object.entries(all.pcs).sort((a, b) => b[1].t - a[1].t).slice(0, 16));
  try {
    await c.StoreObject(CLOUD_KEY, all);
  } catch (e) {
    console.warn("[weener] couldn't save this PC's game ids in Steam's cloud storage", e);
  }
}

/** Groups from the cloud list, this PC, and (for PCs not in the list yet) other PCs' shortcuts named like this PC's games. */
function rebuild() {
  const g = new Map<string, Set<number>>();
  const add = (app: string, id: number) => {
    if (!(id > 0)) return;
    if (!g.has(app)) g.set(app, new Set());
    g.get(app)!.add(id);
  };
  for (const [app, id] of localIds) add(app, id);
  for (const pc of Object.values(stored().pcs)) for (const [app, id] of Object.entries(pc.ids || {})) if (typeof id === 'number') add(app, id);
  // Groups (collections, art) come only from the cloud list and this PC: a name alone is no proof
  // that another PC's shortcut is weener's (review 2026-12-16: a person's own shortcut of the same
  // name would have been mirrored into collections and given this PC's art).
  groups = g;
  const sp = new Map<string, number>();
  for (const pc of Object.values(stored().pcs)) for (const [app, t] of Object.entries(pc.played || {})) if (typeof t === 'number' && t > (sp.get(app) || 0)) sp.set(app, t);
  sharedPlayed = sp;
  appOf = new Map();
  for (const [app, ids] of g) for (const id of ids) appOf.set(id, app);
  const t = new Set<number>();
  for (const [app, ids] of g) {
    if (!localIds.has(app)) continue;
    for (const id of ids) if (id !== localIds.get(app)) t.add(id);
  }
  // Only hidden by name: another PC's shortcut named like one of this PC's weener games (an older
  // weener there that keeps no list), so the library still shows one row per game.
  const byTitle = new Set<string>();
  for (const [, id] of localIds) {
    const o = overview(id);
    if (o && o.display_name) byTitle.add(o.display_name);
  }
  for (const o of appStore.allApps || []) {
    if (!o || o.app_type !== SHORTCUT || isLocalApp(o) || appOf.has(o.appid)) continue;
    if (byTitle.has(o.display_name)) t.add(o.appid);
  }
  const changed = t.size !== twins.size || [...t].some((id) => !twins.has(id));
  twins = t;
  if (changed) {
    try {
      (window as any).localStorage.setItem(TWINS_KEY, JSON.stringify([...t]));
    } catch {}
  }
}

/**
 * This PC's copy of a game shows the newest last played of any PC (set again on each update: Steam
 * replaces overviews). Steam's own time is kept aside, so this PC still publishes only its own.
 *
 * What Steam does with it, as for a Steam game played on another PC (Big Picture's Home, read from
 * Steam's code on the Deck, 2026-12-16): the big first tile is the game last played on this device
 * (rt_last_time_locally_played, never set here); games played or installed here follow, sorted by time
 * (an installed one by rt_last_time_played_or_installed); games only played elsewhere come from Steam's
 * Recent list, which takes only games with an mru_index (Steam gives one to games it saw played), sorted
 * by rt_recent_activity_time. Steam's desktop library and its "Last played" sorting read the same times.
 */
function markPlayed(o: any): boolean {
  const app = appOf.get(o.appid);
  if (!app || localIds.get(app) !== o.appid) return false;
  const best = sharedPlayed.get(app) || 0;
  const own = ownPlayed(o);
  if (!(best > own)) return false;
  const needMru = o.mru_index === undefined || o.mru_index === null;
  if (Number(o.rt_last_time_played) === best && !needMru) return false;
  try {
    // in Steam's Recent list (a slot number; the order comes from the times)
    if (needMru) {
      o.mru_index = 0;
      o.__weenerMru = true;
    }
    if (!o.__weenerPlayedSet) {
      o.__weenerSteamPlayed = Number(o.rt_last_time_played) || 0;
      o.__weenerPlayedSet = true;
    }
    o.rt_last_time_played = best;
    if (!(Number(o.rt_recent_activity_time) >= best)) o.rt_recent_activity_time = best;
    if (!(Number(o.rt_last_time_played_or_installed) >= best)) o.rt_last_time_played_or_installed = best;
    // Steam's cached library section ("Today", "This week"…) for the old time
    if ('__cachedLastPlayedTime' in o) o.__cachedLastPlayedTime = null;
    if ('__cachedLastPlayedSection' in o) o.__cachedLastPlayedSection = null;
    return true;
  } catch {
    return false;
  }
}

/** Steam's flag that keeps a game out of its lists, for other PCs' copies (set again on each update: Steam replaces overviews). */
function markTwins(apps: any[]): any[] {
  const changed: any[] = [];
  for (const o of apps) {
    if (!o || o.app_type !== SHORTCUT) continue;
    const copy = copies.has(o.appid);
    if (isLocalApp(o) && !copy) {
      if (markPlayed(o)) changed.push(o);
      continue;
    }
    const hide = copy || twins.has(o.appid);
    if (hide && o.visible_in_game_list !== false) {
      o.__weenerTwin = true;
      o.visible_in_game_list = false;
      changed.push(o);
    } else if (!hide && o.__weenerTwin) {
      o.__weenerTwin = false;
      o.visible_in_game_list = true;
      changed.push(o);
    }
  }
  return changed;
}
/** Looks at shortcuts not seen yet this session and hides the ones that are another PC's (foreignCopy). */
async function findCopies() {
  if (checking) return;
  checking = true;
  try {
    if (!ownExe) ownExe = String(((await call('paths').catch(() => null)) || {}).epicd || '');
    const mine = new Set(localIds.values());
    const todo: any[] = (appStore.allApps || []).filter((o: any) => o && o.app_type === SHORTCUT && !checked.has(o.appid) && !mine.has(o.appid) && isLocalApp(o));
    let found = 0;
    let i = 0;
    await Promise.all(
      Array.from({ length: Math.min(8, todo.length) }, async () => {
        while (i < todo.length) {
          const id = todo[i++].appid;
          const d = await cachedDetails(id);
          if (!d) continue; // (Steam didn't say in time: asked again next pass)
          const verdict = foreignCopy(d, ownExe);
          if (verdict === 'maybe') {
            // weener sets the options right after making a shortcut: still none after 10 s is a copy
            if (!suspects.has(id)) suspects.set(id, Date.now());
            if (Date.now() - suspects.get(id)! < 10000) continue;
          }
          checked.add(id);
          if (verdict === 'no') continue;
          copies.add(id);
          found++;
        }
      }),
    );
    acrossPcsStatus.copies = copies.size;
    if (found) {
      console.log(`[weener] ${found} copies of another PC's games left out of the library`);
      markAll();
    }
  } catch (e) {
    console.warn('[weener] copies of other PCs', e);
  } finally {
    checking = false;
  }
}
function markAll() {
  const changed = markTwins(appStore.allApps || []);
  // Steam's lists recompute on its own overview-change call
  if (changed.length) {
    try {
      collectionStore.OnAppOverviewChange(changed, []);
    } catch {}
  }
  refreshShown();
}

/**
 * A collection on screen keeps its list of shown games until its set of games changes, and Steam's
 * update call skips games that are left out of its lists: a copy hidden later stayed in Favorites
 * (user, 2026-12-29: "why do i have 3 fortnites"). Those collections get the same set again, as a new
 * one, so Steam works the list out anew. Nothing is saved.
 */
function refreshShown() {
  try {
    for (const c of collectionStore.collectionsFromStorage.values()) {
      if (!(c.m_setApps instanceof Set) && !(c.m_setApps && typeof c.m_setApps.has === 'function')) continue;
      if (c.id === 'hidden' || !(c.visibleApps || []).some((o: any) => o && o.visible_in_game_list === false)) continue;
      c.m_setApps = new Set(c.m_setApps);
      if (typeof c.ClearAppCounts === 'function') c.ClearAppCounts();
      acrossPcsStatus.refreshed = (acrossPcsStatus.refreshed || 0) + 1;
    }
  } catch {}
}

/**
 * Other PCs' copies get this PC's pictures under their ids, so Steam's stream screen for one shows the
 * game (user, 2026-12-15: the stream showed no picture). Once per copy and session; epicd copies only
 * where that id has no picture of that kind.
 */
const mirroredArt = new Set<number>();
/** Pairs epicd had nothing to copy for (no art here yet): tried again after 5 minutes. */
const artTried = new Map<number, number>();
async function mirrorArt() {
  let acct = '';
  try {
    acct = String(BigInt((window as any).App.m_CurrentUser.strSteamID) - 76561197960265728n);
  } catch {}
  if (!acct) return;
  const pairs: [number, number][] = [];
  for (const [app, ids] of groups) {
    const mine = localIds.get(app);
    if (mine === undefined) continue;
    for (const id of ids) if (id !== mine && !mirroredArt.has(id) && Date.now() - (artTried.get(id) || 0) > 5 * 60 * 1000) pairs.push([mine, id]);
  }
  if (!pairs.length) return;
  const r: any = await call('art.mirror', { steamAccount: acct, pairs }).catch(() => null);
  // done: ids that now have every kind this PC has (epicd says which); the rest wait and are tried again
  const done = new Set<number>(r && Array.isArray(r.complete) ? r.complete : []);
  for (const [, id] of pairs) {
    if (done.has(id)) mirroredArt.add(id);
    else artTried.set(id, Date.now());
  }
  if (r && r.copied) acrossPcsStatus.artCopied = (acrossPcsStatus.artCopied || 0) + r.copied;
}

// ---- Collections ---------------------------------------------------------------------------------

/** Each collection's ids of weener games last time, to tell a removal from an id not added yet. */
const SNAP_KEY = 'weener.collectionGroups';
function readSnap(): Record<string, number[]> {
  try {
    return JSON.parse((window as any).localStorage.getItem(SNAP_KEY) || '{}') || {};
  } catch {
    return {};
  }
}
/** Removals seen once wait for a second look (a collection still syncing from the cloud isn't a removal). */
let pendingRemovals = new Set<string>();

function members(c: any): Set<number> | null {
  const s = c && (c.apps || c.m_setApps);
  if (s && typeof s.has === 'function') return s as Set<number>;
  const a = c && c.allApps;
  return Array.isArray(a) ? new Set(a.map((o: any) => o.appid)) : null;
}

function collections(): any[] {
  const out: any[] = [];
  try {
    for (const c of collectionStore.collectionsFromStorage.values()) if (String(c.id).startsWith('uc-') && !c.bIsDynamic) out.push(c);
    for (const id of ['favorite', 'hidden']) {
      const c = collectionStore.GetCollection(id);
      if (c) out.push(c);
    }
  } catch {}
  return out;
}

function apply(c: any, ids: number[], add: boolean) {
  const known = ids.filter((id) => !!overview(id));
  if (!known.length) return;
  if (c.id === 'favorite') collectionStore.SetAppsAsFavorite(known, add);
  else if (c.id === 'hidden') collectionStore.SetAppsAsHidden(known, add);
  else {
    collectionStore.AddOrRemoveApp(known, add, c.id);
    void Promise.resolve(c.Save && c.Save()).catch(() => {});
  }
}

export const acrossPcsStatus: any = { groups: 0, twins: 0, added: 0, removed: 0, last: 0 };

function mirror() {
  const snap = readSnap();
  const next: Record<string, number[]> = {};
  const seen = new Set<string>();
  for (const c of collections()) {
    const m = members(c);
    if (!m) continue;
    const before = new Set(snap[c.id] || []);
    const kept: number[] = [];
    for (const [app, ids] of groups) {
      if (ids.size < 2) {
        for (const id of ids) if (m.has(id)) kept.push(id);
        continue;
      }
      const list = [...ids];
      const inNow = list.filter((id) => m.has(id));
      // Gone only if Steam still has the game: an id whose game is missing here (that PC off, its
      // shortcut re-made, loading late) says nothing about the collection (review 2026-12-16: that
      // removed this PC's own copy from Favorites).
      const unknown = list.filter((id) => before.has(id) && !m.has(id) && !overview(id));
      const gone = list.filter((id) => before.has(id) && !m.has(id) && !!overview(id));
      const key = c.id + '|' + app;
      if (gone.length && inNow.length) {
        // removed on some PC: removed everywhere, once still so 10 s or more after it was first seen
        seen.add(key);
        const since = pendingSince.get(key);
        if (since === undefined) pendingSince.set(key, Date.now());
        if (pendingRemovals.has(key) && since !== undefined && Date.now() - since >= 10000) {
          apply(c, inNow, false);
          acrossPcsStatus.removed++;
          pendingSince.delete(key);
          continue;
        }
        kept.push(...inNow, ...gone, ...unknown); // (the snapshot keeps them until it's sure)
        continue;
      }
      kept.push(...unknown);
      if (inNow.length && inNow.length < list.length) {
        const missing = list.filter((id) => !m.has(id) && overview(id));
        if (missing.length) {
          apply(c, missing, true);
          acrossPcsStatus.added++;
          kept.push(...missing);
        }
      }
      kept.push(...inNow);
    }
    next[c.id] = [...new Set(kept)];
  }
  pendingRemovals = seen;
  for (const k of [...pendingSince.keys()]) if (!seen.has(k)) pendingSince.delete(k);
  try {
    (window as any).localStorage.setItem(SNAP_KEY, JSON.stringify(next));
  } catch {}
}

let running = false;
async function pass() {
  if (running) return;
  running = true;
  try {
    await loadLocal();
    await publish();
    rebuild();
    markAll();
    await findCopies();
    await mirrorArt();
    // collections only once Steam has them (from its cloud) and this PC's games are known
    if (localIds.size && collectionStore.collectionsFromStorage && collectionStore.collectionsFromStorage.size) mirror();
    acrossPcsStatus.groups = [...groups.values()].filter((s) => s.size > 1).length;
    acrossPcsStatus.twins = twins.size;
    acrossPcsStatus.last = Date.now();
  } catch (e) {
    console.warn('[weener] across PCs', e);
  } finally {
    running = false;
  }
}

let started = false;
/** Still waiting to watch Steam's cloud storage. */
let watching = true;
export function startAcrossPcs() {
  if (started) return;
  started = true;
  beforeAppOverviewChanges((apps) => markTwins(apps));
  let t: any = null;
  const soon = () => {
    // a new copy is hidden at once, not at the next pass (it needs this PC's own ids first)
    if (localIds.size) void findCopies();
    clearTimeout(t);
    t = setTimeout(() => void pass(), 2000);
  };
  onAppOverviewChanges(soon);
  // (Steam's cloud storage is there only later in Steam's start: asked again until it is)
  const watch = setInterval(async () => {
    const c = await steamCloud();
    if (!c || !watching) return;
    watching = false;
    clearInterval(watch);
    try {
      typeof c.RegisterForChangeNotifications === 'function' && c.RegisterForChangeNotifications(soon);
    } catch {}
  }, 2000);
  // the first pass after Steam's start has settled (collections from the cloud), then every 15 s
  setTimeout(() => void pass(), 20000);
  setInterval(() => void pass(), 15000);
}
