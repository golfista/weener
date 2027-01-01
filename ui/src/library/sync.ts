// Puts the Epic library into Steam's own library, using Steam's own data:
//  - each Epic game is a non-Steam shortcut: `"<weener>\epicd.exe" launch <AppName>`;
//  - all of them are in a normal (not dynamic) user collection "Epic Games";
//  - artwork is applied with SetCustomArtworkForApp and kept current: epicd re-resolves it
//    when Epic's images or the game change (and every few days for Steam/SteamGridDB) and
//    says which assets changed; art the user set or cleared themselves is never touched.
// The AppName -> shortcut appid mapping lives in epicd (data\shortcuts.json). The shortcut's
// exe and name never change after creation, so its appid (and playtime, collections) stays
// stable.

import { isLocalApp } from '../steam/localApp';
import { iconSetNow } from './icons';
import { call } from '../ipc';
import { readAccount, writeAccount } from '../steam/accountStorage';
import { applySearchAliases } from './searchAliases';
import { onAppOverviewChanges, setPlaytimeProvider } from '../steam/clienthooks';
import { loadAchievements } from '../epic/achievements';
import { allEpicGames, epicGame } from '../epic/state';
import { loadPendingIds } from '../steam/restart';
import { applyStoreFields, setEpicReleaseDate } from './storeFields';

declare const SteamClient: any;
declare const appStore: any;
declare const collectionStore: any;

export const COLLECTION_NAME = 'Epic Games';
const ASSET_TYPE: Record<string, number> = { capsule: 0, hero: 1, logo: 2, header: 3 };

interface ShortcutEntry {
  appId: number;
  art?: boolean;
  /** The game left the library and its shortcut was removed (the art record is kept). */
  removed?: boolean;
}

const status: any = { running: false, last: null, errors: [] as string[] };
export const syncStatus = status;

/**
 * A shortcut on this PC. Another PC's shortcut on the same Steam account (same shared id, "Stream
 * from <PC>") is no shortcut here: taken for this PC's, it kept weener from adding the game's own
 * (Play showed only "Stream from" the main PC, no device arrow; second PC, 2026-12-15: "it showed
 * steam but no arrow to change it to the local pc").
 */
const isLocal = isLocalApp;

function overview(appId: number) {
  try {
    const o = appStore.GetAppOverviewByAppID(appId);
    return isLocal(o) ? o : null;
  } catch {
    return null;
  }
}

/** A shortcut's target (Steam's app details), or null. */
function shortcutExe(appId: number): Promise<string | null> {
  return shortcutDetails(appId).then((d) => d && d.exe);
}

/** weener's own program as a shortcut's target: `…\epicd.exe` on Windows, `…/epicd` on Linux (quoted or not). */
const WEENER_EXE = /(^|[\\/"])epicd(\.exe)?"?\s*$/i;

/** A shortcut's program and launch options (Steam's app details). */
function validLogoPosition(p: any): boolean {
  if (!p || typeof p !== 'object' || typeof p.pinnedPosition !== 'string' || !/^[A-Za-z]{1,24}$/.test(p.pinnedPosition)) return false;
  for (const k of ['nWidthPct', 'nHeightPct']) if (k in p && !(typeof p[k] === 'number' && p[k] >= 0 && p[k] <= 100)) return false;
  return true;
}

/** Shortcuts found not to be weener's this session (the clean-up pass skips them). */
const notWeeners = new Set<number>();

function shortcutDetails(appId: number): Promise<{ exe: string; options: string } | null> {
  return new Promise((resolve) => {
    const apps = (window as any).SteamClient && (window as any).SteamClient.Apps;
    if (!apps || typeof apps.RegisterForAppDetails !== 'function') return resolve(null);
    let reg: any = null;
    const done = (v: { exe: string; options: string } | null) => {
      clearTimeout(timer);
      try {
        reg && reg.unregister && reg.unregister();
      } catch {}
      resolve(v);
    };
    const timer = setTimeout(() => done(null), 4000);
    try {
      reg = apps.RegisterForAppDetails(appId, (d: any) => done(d && typeof d.strShortcutExe === 'string' ? { exe: d.strShortcutExe, options: typeof d.strLaunchOptions === 'string' ? d.strLaunchOptions : '' } : null));
    } catch {
      done(null);
    }
  });
}

/** Each shortcut's program and launch options this session (they never change for an id). */
const detailsCache = new Map<number, { exe: string; options: string } | null>();
async function cachedDetails(appId: number) {
  if (detailsCache.has(appId)) return detailsCache.get(appId)!;
  const d = await shortcutDetails(appId);
  if (d) detailsCache.set(appId, d);
  return d;
}

/** This PC's shortcuts, once Steam has loaded them (their number unchanged for 2 s, at most 30 s). */
async function localShortcuts(): Promise<any[]> {
  const list = () => ((window as any).appStore?.allApps || []).filter((o: any) => o && o.app_type === 1073741824 && isLocal(o));
  let last = -1;
  let since = Date.now();
  const end = Date.now() + 30000;
  while (Date.now() < end) {
    const n = list().length;
    if (n !== last) {
      last = n;
      since = Date.now();
    } else if (n > 0 && Date.now() - since >= 2000) break;
    await new Promise((r) => setTimeout(r, 250));
  }
  return list();
}

/**
 * weener's shortcut on this PC for each Epic game (AppName → app id), found by what it runs
 * (`epicd.exe` with `launch <AppName>`), not by the id weener recorded: Steam keeps shortcut ids
 * unique across all PCs signed in to one Steam account and gives a shortcut whose id another PC
 * already uses a new random one at start (second PC, 2026-12-16: its recorded ids had become the main
 * PC's, so the sync waited on them and would have made every game again). The id Steam gave is the
 * game's id here (user, 2026-12-16: Steam's own ids, not preset ones).
 */
async function weenerShortcutsHere(): Promise<{ ids: Map<string, number[]>; unresolved: Set<string> }> {
  const ids = new Map<string, number[]>();
  /** Names of this PC's shortcuts Steam didn't describe in time: maybe weener's, so not made again. */
  const unresolved = new Set<string>();
  const mine = await localShortcuts();
  await pool(mine, 8, async (o: any) => {
    let d = await cachedDetails(o.appid);
    if (!d && !notWeeners.has(o.appid)) d = await cachedDetails(o.appid); // (one more try: 4 s each)
    if (!d) {
      if (o.display_name) unresolved.add(o.display_name);
      return;
    }
    const m = WEENER_EXE.test(d.exe) ? /^\s*launch\s+(\S+)/.exec(d.options) : null;
    if (!m) return;
    ids.set(m[1], [...(ids.get(m[1]) || []), o.appid]);
  });
  return { ids, unresolved };
}

/** Of a game's shortcuts here, the one weener recorded if it's among them (it has the person's Steam
 * history), else the lowest id, so every run picks the same one (review 2026-12-16). */
function pickHere(candidates: number[] | undefined, recorded: number | undefined): number | undefined {
  if (!candidates || !candidates.length) return undefined;
  if (recorded !== undefined && candidates.includes(recorded)) return recorded;
  return Math.min(...candidates);
}

async function waitForOverview(appId: number, ms = 15000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const o = overview(appId);
    if (o) return o;
    await new Promise((r) => setTimeout(r, 200));
  }
  return null;
}

/** Steam's stored user collections (works before the Library page has ever been shown). */
function findCollection(): any {
  const all: any = collectionStore.collectionsFromStorage;
  for (const c of all ? all.values() : []) {
    if (String(c.id).startsWith('uc-') && c.displayName === COLLECTION_NAME) return c;
  }
  return null;
}

/** The id of weener's "Epic Games" collection, once it exists. */
export function epicCollectionId(): string | undefined {
  const c = findCollection();
  return c ? String(c.id) : undefined;
}

/**
 * The "Epic Games" shelf on the library Home page (user's choice, 2026-12-07): added once with
 * Steam's own call (showcaseStore.AddNewShowcase, the one behind Steam's EA Play shelf button).
 * Recorded in weener's settings, so a shelf the user removes is never added back.
 */
async function addHomeShelfOnce(collection: any) {
  try {
    const settings: any = await call('settings.get');
    if (settings && settings.homeShelfAdded) return;
    const store = (window as any).showcaseStore;
    const id = collection && collection.id && !String(collection.id).startsWith('uc-') ? null : collection && collection.id;
    if (!store || typeof store.AddNewShowcase !== 'function' || !id) return;
    if (!(store.showcases || []).some((s: any) => s && s.strCollectionId === id)) store.AddNewShowcase(id);
    await call('settings.set', { key: 'homeShelfAdded', value: true });
  } catch (e) {
    console.warn('[weener] home shelf', e);
  }
}

async function ensureCollection(): Promise<any> {
  let c = findCollection();
  if (!c) {
    c = collectionStore.NewUnsavedCollection(COLLECTION_NAME, undefined, []);
    await c.Save();
    c = findCollection() || c;
  }
  return c;
}

/** `top` (0..1): where a too-tall picture is cut, 0 = keep the top, 0.5 = the centre. */
function cropBase64(b64: string, ext: string, w: number, h: number, as: 'jpeg' | 'png' = 'jpeg', top = 0.5): Promise<string> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => {
      const target = w / h;
      const src = img.width / img.height;
      let sx = 0, sy = 0, sw = img.width, sh = img.height;
      if (src > target) {
        sw = img.height * target;
        sx = (img.width - sw) / 2;
      } else {
        sh = img.width / target;
        sy = (img.height - sh) * Math.min(1, Math.max(0, top));
      }
      const scale = Math.min(1, w / sw);
      const canvas = document.createElement('canvas');
      canvas.width = Math.round(sw * scale);
      canvas.height = Math.round(sh * scale);
      const ctx = canvas.getContext('2d')!;
      ctx.imageSmoothingQuality = 'high';
      ctx.drawImage(img, sx, sy, sw, sh, 0, 0, canvas.width, canvas.height);
      resolve((as === 'png' ? canvas.toDataURL('image/png') : canvas.toDataURL('image/jpeg', 0.92)).split(',')[1]);
    };
    img.onerror = () => reject(new Error('image decode failed'));
    img.src = `data:image/${ext === 'png' ? 'png' : 'jpeg'};base64,${b64}`;
  });
}

/** The signed-in Steam user's account id (userdata folder name). */
function steamAccount(): string {
  try {
    const sid = (window as any).App.m_CurrentUser.strSteamID;
    return String(BigInt(sid) - 76561197960265728n);
  } catch {
    return '';
  }
}

/** Games weener is applying art to right now (its own SetCustomArtworkForApp calls). */
const weenerArt = new Set<number>();
const KIND_OF_TYPE: Record<number, string> = Object.fromEntries(Object.entries(ASSET_TYPE).map(([k, t]) => [t, k]));

/**
 * Art the person sets or clears through Steam (Properties / the game page's "Set Custom Artwork",
 * "Clear"): set art is theirs and kept, cleared art goes back to weener's current art, like a
 * Steam game's (user, 2026-12-15: "it needs to detect changes and auto update, like a steam game").
 * Steam's own calls are watched; weener's own (applyArt) are told apart by `weenerArt`.
 */
export function watchUserArt() {
  const apps = (window as any).SteamClient?.Apps;
  if (!apps || apps.__weenerUserArt) return;
  const set = apps.SetCustomArtworkForApp;
  const clear = apps.ClearCustomArtworkForApp;
  if (typeof set !== 'function' || typeof clear !== 'function') return;
  const note = (appId: number, type: number, isSet: boolean) => {
    try {
      const g = epicGame(Number(appId));
      const kind = KIND_OF_TYPE[Number(type)];
      const acct = steamAccount();
      if (!g || !kind || !acct || weenerArt.has(Number(appId))) return;
      void call('art.userSet', { appName: g.appName, appId: Number(appId), steamAccount: acct, kind, set: isSet })
        .then(() => (isSet ? undefined : applyArt(Number(appId), g.appName)))
        .catch(() => {});
    } catch {}
  };
  apps.SetCustomArtworkForApp = function (appId: number, b64: string, ext: string, type: number, ...rest: any[]) {
    note(appId, type, true);
    return set.call(this, appId, b64, ext, type, ...rest);
  };
  apps.ClearCustomArtworkForApp = function (appId: number, type: number, ...rest: any[]) {
    const r = clear.call(this, appId, type, ...rest);
    Promise.resolve(r).finally(() => note(appId, type, false)).catch(() => {});
    return r;
  };
  apps.__weenerUserArt = true;
}

/** Applies whatever art epicd says is new for this game. Returns the kinds applied. */
async function applyArt(appId: number, appName: string, ready?: any): Promise<string[]> {
  const steamAccountId = steamAccount();
  if (!steamAccountId) return [];
  // epicd's answer from the batch (art.pendingAll) when there is one, else asked for this game alone
  const art = ready && typeof ready === 'object' && !ready.deferred && !ready.error ? ready : await call('art.pending', { appName, appId, steamAccount: steamAccountId }, 120000);
  const kinds: Record<string, string> = {};
  for (const [kind, a] of Object.entries<any>(art.assets || {})) {
    if (!a || !a.b64) continue;
    if (kind === 'icon') {
      // The library list icon: a square PNG file the shortcut points at.
      const [w, h, top] = a.crop || [256, 256];
      const png = await cropBase64(a.b64, a.ext, w, h, 'png', typeof top === 'number' ? top : 0.5);
      const saved = await call('art.saveIcon', { appName, b64: png, appId, steamAccount: steamAccountId, first: !!a.first });
      // Point the shortcut at weener's file once; an updated icon moves it to the file's other name
      // (`repoint`: Steam redraws an icon only when its path changes). An icon the user picked in
      // Properties stays theirs (epicd sees it in shortcuts.vdf and doesn't repoint).
      if (a.first || saved.repoint) {
        SteamClient.Apps.SetShortcutIcon(appId, saved.path);
        // shown now, not after Steam's next start (icons.ts)
        iconSetNow(appId, png, 'png');
      }
      kinds[kind] = a.fp;
      continue;
    }
    const type = ASSET_TYPE[kind];
    if (type === undefined) continue;
    let b64 = a.b64;
    let ext = a.ext === 'png' ? 'png' : 'jpg';
    if (a.crop) {
      b64 = await cropBase64(a.b64, a.ext, a.crop[0], a.crop[1], 'jpeg', typeof a.crop[2] === 'number' ? a.crop[2] : 0.5);
      ext = 'jpg';
    }
    weenerArt.add(appId);
    try {
      await SteamClient.Apps.SetCustomArtworkForApp(appId, b64, ext, type);
    } finally {
      weenerArt.delete(appId);
    }
    kinds[kind] = a.fp;
  }
  // kinds weener applied before and its art no longer has (an old logo over a banner with the title
  // painted in): cleared with Steam's own action
  const cleared: string[] = [];
  for (const kind of Array.isArray(art.clear) ? art.clear : []) {
    const type = ASSET_TYPE[kind];
    if (type === undefined) continue;
    weenerArt.add(appId);
    try {
      await SteamClient.Apps.ClearCustomArtworkForApp(appId, type);
      cleared.push(kind);
    } catch {
    } finally {
      weenerArt.delete(appId);
    }
  }
  if (Object.keys(kinds).length || cleared.length) await call('art.applied', { appName, appId, steamAccount: steamAccountId, kinds, cleared }, 30000);
  for (const k of cleared) kinds[k] = '';
  if (applyLogoPosition(appId, art.logoPosition)) kinds.logoPosition = '';
  return Object.keys(kinds);
}

/** Where Steam draws the logo on the banner, as weener's art server says (Fortnite Festival's in the
 * middle; user, 2026-12-14), through Steam's own logo-position call (what its "Adjust logo position"
 * saves). Only while the game has no position or the one weener set: one the person picked is kept. */
const LOGO_POS_KEY = 'weener.logoPositions';
function applyLogoPosition(appId: number, want: any): boolean {
  try {
    const store = (window as any).appDetailsStore;
    const overview = (window as any).appStore?.GetAppOverviewByAppID(appId);
    if (!store || !overview || typeof store.GetCustomLogoPosition !== 'function') return false;
    const mine: Record<string, string> = readAccount<Record<string, string>>(LOGO_POS_KEY, {});
    const cur = store.GetCustomLogoPosition(overview); // null: Steam is still reading it
    if (cur === null) return false;
    const curJson = cur ? JSON.stringify(cur) : '';
    const ours = mine[appId] !== undefined && mine[appId] === curJson;
    const wantJson = want && typeof want === 'object' ? JSON.stringify(want) : '';
    if (wantJson === curJson) {
      // already there (weener's earlier run, or the same choice): weener's from now on
      if (wantJson && !ours) writeAccount(LOGO_POS_KEY, { ...mine, [appId]: wantJson });
      return false;
    }
    if (cur && !ours) return false; // the person's own position
    // the server's position goes to Steam only when it is a real one (review 2026-12-15)
    if (wantJson && validLogoPosition(want)) void Promise.resolve(store.SaveCustomLogoPosition(overview, want)).catch(() => {});
    else if (ours) void store.ClearCustomLogoPosition(overview);
    else return false;
    if (wantJson) mine[appId] = wantJson;
    else delete mine[appId];
    writeAccount(LOGO_POS_KEY, mine);
    return true;
  } catch {
    return false;
  }
}

// ---- Play time ---------------------------------------------------------------------------------
// Epic's play time for the account is the source of truth: sessions started from Steam are
// reported to Epic when the game closes (epicd launch), and the library is refreshed then.
// Every Steam view (game page, library sort, Home shelves) reads `minutes_playtime_forever`
// from the app overview, so for Epic games that field returns Epic's total (Steam's own count is
// kept underneath and used only for games Epic has no play time for). Nothing is written back
// to Steam.
const epicMinutes = new Map<number, number>();
/** Minutes played in the last two weeks, from Epic's daily totals (epicd epicPlaytimeTwoWeeks). */
const epicTwoWeeks = new Map<number, number>();
/** Epic's total play time for a game (minutes), if Epic has any. */
export function epicPlaytimeMinutes(appId: number): number | undefined {
  return epicMinutes.get(appId);
}
setPlaytimeProvider(epicPlaytimeMinutes);
/** Listeners told when an Epic game's play time changes (Steam doesn't redraw for it). */
const playtimeListeners = new Set<(appId: number) => void>();
export function onEpicPlaytimeChanged(cb: (appId: number) => void): () => void {
  playtimeListeners.add(cb);
  return () => playtimeListeners.delete(cb);
}
export function applyEpicPlaytime(appId: number, minutes: number, twoWeeks?: number) {
  const changed = (epicMinutes.has(appId) && epicMinutes.get(appId) !== minutes) || (twoWeeks !== undefined && epicTwoWeeks.get(appId) !== twoWeeks);
  epicMinutes.set(appId, minutes);
  if (twoWeeks !== undefined) epicTwoWeeks.set(appId, twoWeeks);
  if (changed) setTimeout(() => playtimeListeners.forEach((cb) => cb(appId)), 0);
  const o = overview(appId);
  if (o) applyEpicPlaytimeTo(o, appId);
}
// Controller support from Epic's store tag (epic/controller.ts): Steam's `xbox_controller_support`
// (2 = full) drives Big Picture's gamepad badge and Steam's "Controller support" filter.
const controllerSupport = new Map<number, number>();
export function setEpicControllerSupport(appId: number, level: number) {
  controllerSupport.set(appId, level);
  const o = overview(appId);
  if (o) applyEpicPlaytimeTo(o, appId);
}

function applyEpicPlaytimeTo(o: any, appId: number) {
  if (controllerSupport.has(appId)) overrideField(o, 'xbox_controller_support', () => controllerSupport.get(appId));
  // Play time is Epic's (user, 2026-12-16: "playtime should be with egs"): weener reports every session
  // to Epic from any PC, so Epic's total is the same everywhere; Steam's own count only for a game no
  // Epic account has a record of. The last two weeks: from Epic's daily totals (epicd), else Steam's.
  overrideField(o, 'minutes_playtime_forever', () => {
    const epic = epicMinutes.get(appId);
    return epic !== undefined ? epic : steamTotal.get(appId);
  });
  overrideField(o, 'minutes_playtime_last_two_weeks', () => {
    const epic = epicTwoWeeks.get(appId);
    return epic !== undefined ? epic : steamTwoWeeks.get(appId);
  });
}

/**
 * Gives an overview field weener's value (`value()`; undefined = Steam's own). Steam's newer
 * overview objects don't allow an accessor: the value is set directly there.
 */
function overrideField(o: any, field: string, value: () => number | undefined) {
  const cur = Object.getOwnPropertyDescriptor(o, field);
  if (cur && cur.configurable === false) {
    const v = value();
    if (v !== undefined && o[field] !== v) {
      try {
        o[field] = v;
      } catch {}
    }
    return;
  }
  if (cur && cur.get && (cur.get as any).__weener) return;
  let steam = Number(o[field]) || 0;
  const get: any = () => {
    const v = value();
    return v === undefined ? steam : v;
  };
  get.__weener = true;
  Object.defineProperty(o, field, {
    get,
    set: (v: any) => {
      steam = Number(v) || 0;
    },
    enumerable: true,
    configurable: true,
  });
}

// Steam's own play time for Epic shortcuts (it records it, by the shortcut's app id as a signed
// number, in localconfig.vdf, but never puts it on a shortcut's overview): "Last two weeks" in Big
// Picture and Steam's total where Epic has none. Read from epicd; Steam writes the file as it goes.
const steamTwoWeeks = new Map<number, number>();
const steamTotal = new Map<number, number>();
async function loadSteamShortcutPlaytime() {
  const acct = steamAccount();
  if (!acct) return;
  let m: Record<string, { twoWeeks?: number; total?: number }>;
  try {
    m = await call('steam.shortcutPlaytime', { steamAccount: acct });
  } catch {
    return;
  }
  for (const g of allEpicGames()) {
    const r = m[String(g.appId | 0)];
    if (!r) continue;
    if (r.twoWeeks !== undefined) steamTwoWeeks.set(g.appId, Number(r.twoWeeks) || 0);
    if (r.total !== undefined) steamTotal.set(g.appId, Number(r.total) || 0);
    const o = overview(g.appId);
    if (o) applyEpicPlaytimeTo(o, g.appId);
  }
}
setTimeout(() => {
  void loadSteamShortcutPlaytime();
  setInterval(() => void loadSteamShortcutPlaytime(), 120000);
}, 8000);
// A replaced overview object (Steam updates an app) gets the values again.
onAppOverviewChanges(() => {
  for (const appId of new Set([...epicMinutes.keys(), ...steamTwoWeeks.keys()])) {
    const o = overview(appId);
    if (o) applyEpicPlaytimeTo(o, appId);
  }
});

/**
 * When the game was added to the Epic account, as Steam's acquired date (`rt_purchased_time`,
 * used by "Date acquired" sorting and Steam's acquired labels). Steam never sets one for
 * shortcuts; if it ever does, Steam's value wins.
 */
const epicAcquired = new Map<number, number>();
/** Recently acquired games Steam was asked to re-sort this session. */
const resorted = new Set<number>();
// Steam resets a shortcut's activity time when it updates the app: put it back each time.
onAppOverviewChanges(() => {
  for (const [appId, rt] of epicAcquired) {
    const o = overview(appId);
    if (o && (Number(o.rt_recent_activity_time) || 0) < rt) applyEpicAcquired(appId, rt);
  }
});
export function applyEpicAcquired(appId: number, rt: number) {
  epicAcquired.set(appId, rt);
  const o = overview(appId);
  if (!o || !rt) return;
  const curAcq = Object.getOwnPropertyDescriptor(o, 'rt_purchased_time');
  if (curAcq && curAcq.configurable === false) {
    // Steam's newer overview objects have fixed fields (MobX observables): set the values the
    // way Steam's own updates do. Recent activity too, or a just-claimed game (whose shortcut
    // Steam made seconds ago, activity 0) never reaches the top of Recent.
    try {
      if (!Number(o.rt_purchased_time)) o.rt_purchased_time = rt;
      if ((Number(o.rt_recent_activity_time) || 0) < rt) o.rt_recent_activity_time = rt;
    } catch {}
    return;
  }
  // Each field on its own: Steam's next overview can carry one of them over and not the other.
  let changed = false;
  if (!(curAcq && curAcq.get && (curAcq.get as any).__weener)) {
    let steam = Number(o.rt_purchased_time) || 0;
    const get: any = () => steam || rt;
    get.__weener = true;
    Object.defineProperty(o, 'rt_purchased_time', {
      get,
      set: (v: any) => {
        steam = Number(v) || 0;
      },
      enumerable: true,
      configurable: true,
    });
    changed = true;
  }
  // Steam's Recent sort and month groups use rt_recent_activity_time, which for a Steam game is
  // also set by its purchase: a newly bought or claimed Epic game goes to the top the same way.
  const act = Object.getOwnPropertyDescriptor(o, 'rt_recent_activity_time');
  if (act && act.configurable === false) {
    // An observable overview (Steam makes one after some updates): set it as Steam does; MobX
    // tells Steam's lists, which re-sort by themselves.
    try {
      if ((Number(o.rt_recent_activity_time) || 0) < rt) o.rt_recent_activity_time = rt;
    } catch {}
  } else if (!(act && act.get && (act.get as any).__weener)) {
    let steamAct = Number(o.rt_recent_activity_time) || 0;
    const getAct: any = () => Math.max(steamAct, rt);
    getAct.__weener = true;
    Object.defineProperty(o, 'rt_recent_activity_time', {
      get: getAct,
      set: (v: any) => {
        steamAct = Number(v) || 0;
      },
      enumerable: true,
      configurable: true,
    });
    changed = true;
  }
  // Steam's Recent order is computed once and only redone when Steam updates an app; a value set
  // here doesn't redo it. For a game bought or claimed lately, Steam is asked once per session to
  // update the shortcut the native way: its name with an invisible zero-width character, then its
  // name again (nothing visible changes; Steam re-sorts with the times above).
  if (rt > Date.now() / 1000 - 14 * 86400 && !resorted.has(appId)) {
    resorted.add(appId);
    void changed;
    setTimeout(() => {
      try {
        const cur = overview(appId);
        const name = String((cur && cur.display_name) || '').replace(/​/g, '');
        if (!name) return;
        const SC = (window as any).SteamClient;
        SC.Apps.SetShortcutName(appId, name + '​');
        setTimeout(() => {
          try {
            SC.Apps.SetShortcutName(appId, name);
          } catch {}
        }, 400);
      } catch {}
    }, 2000);
  }
}

/**
 * Steam replaces an app's overview object when it changes (e.g. after a play session), which
 * drops the accessors above: re-apply them whenever an Epic overview is seen again.
 */
export function ensureEpicOverview(o: any) {
  try {
    ensureEpicOverviewUnsafe(o);
  } catch (e) {
    // Never let this break Steam's own views.
    console.warn('[weener] overview fields', e);
  }
}
// Overview objects already given weener's fields (Steam's list rows call this on every draw).
const prepared = new WeakSet<object>();
function ensureEpicOverviewUnsafe(o: any) {
  if (!o || typeof o !== 'object') return;
  // store data, size on disk, release date (storeFields.ts); looks at the values every time, as Steam can reset them in place
  applyStoreFields(o);
  if (prepared.has(o)) return;
  const id = Number(o.appid);
  if (epicMinutes.has(id)) {
    const d = Object.getOwnPropertyDescriptor(o, 'minutes_playtime_forever');
    if (!(d && d.get && (d.get as any).__weener)) applyEpicPlaytimeTo(o, id);
  }
  if (epicAcquired.has(id)) {
    applyEpicAcquired(id, epicAcquired.get(id)!); // (each field only when missing)
    // (Later play time changes reach the overview directly: applyEpicPlaytime.)
    prepared.add(o);
  }
}

/** Runs `fn` over `items`, `n` at a time. */
async function pool<T>(items: T[], n: number, fn: (x: T) => Promise<void>) {
  let i = 0;
  await Promise.all(Array.from({ length: Math.min(n, items.length) }, async () => {
    while (i < items.length) await fn(items[i++]);
  }));
}

export async function syncLibrary(): Promise<void> {
  watchUserArt();
  if (status.running) return;
  status.running = true;
  status.errors = [];
  status.progress = { shortcuts: 0, art: 0, total: 0 };
  try {
    const [lib, map, paths] = await Promise.all([call('library.list'), call('shortcuts.get'), call('paths')]);
    const games: any[] = lib.games || [];
    // an empty list from a real refresh (the last account signed out) still cleans up; a missing
    // library file (updatedAt 0) does nothing (review 2026-12-15)
    if (!games.length && !(Number(lib.updatedAt) > 0)) return;
    status.progress.total = games.length;
    const exe = `"${paths.epicd}"`;
    const dir = `"${paths.weenerDir}"`;
    const collection = await ensureCollection();
    void addHomeShelfOnce(collection);
    const inCollection = new Set((collection.allApps || []).map((a: any) => a.appid));
    const toCollect: any[] = [];
    const ready: { g: any; appId: number }[] = [];
    // The collection fills as games are added, in batches, not once at the end (second-PC tester,
    // 2026-12-11: after adding an account with 177 new games, the collection stayed unchanged for 2 min).
    const target = collection.AsDragDropCollection ? collection.AsDragDropCollection() : collection;
    let saving: Promise<void> = Promise.resolve();
    const flush = () => {
      if (!toCollect.length) return saving;
      const batch = toCollect.splice(0);
      saving = saving.then(async () => {
        try {
          target.AddApps(batch);
          await collection.Save();
        } catch (e) {
          console.warn('[weener] collection batch', e);
        }
      });
      return saving;
    };
    const flushTimer = setInterval(() => void flush(), 1500);

    // weener's shortcuts as they really are on this PC; a recorded id that isn't this PC's follows it.
    const here = await weenerShortcutsHere();
    const adopted: { appId: number; title: string }[] = [];
    let waitedForSteam = false;
    // Pass 1: every game in Steam's library and in the collection, right away. Games that need a new
    // shortcut are added several at a time (Steam takes ~200 ms to show each one; one by one, 177 new
    // games took over two minutes).
    const fresh: any[] = [];
    const one = async (g: any, create: boolean) => {
      try {
        // A game needs a name to become a shortcut (second-PC tester, 2026-12-09: launcher games
        // with no title made nameless shortcuts with no id); epicd always sends one now.
        if (!g.title) return;
        let entry: ShortcutEntry | undefined = map[g.appName];
        // An entry saved without Steam's app id is no entry.
        if (entry && typeof entry.appId !== 'number') entry = undefined;
        const local = pickHere(here.ids.get(g.appName), entry && !entry.removed ? entry.appId : undefined);
        if (local !== undefined && (!entry || entry.removed || entry.appId !== local)) {
          if (entry && !entry.removed) console.log(`[weener] ${g.title}: this PC's shortcut is ${local}, not ${entry.appId}`);
          entry = { appId: local, removed: false };
          map[g.appName] = { ...(map[g.appName] || {}), ...entry };
          await call('shortcuts.set', { appName: g.appName, entry });
          status.adopted = (status.adopted || 0) + 1;
          adopted.push({ appId: local, title: g.title });
        }
        // A recorded id that another PC's shortcut has now (and no shortcut of this game here): no
        // wait for it, it isn't coming.
        const elsewhere = (id: number) => {
          try {
            const o = appStore.GetAppOverviewByAppID(id);
            return !!o && !isLocal(o);
          } catch {
            return false;
          }
        };
        if (entry && local === undefined && elsewhere(entry.appId)) {
          // A shortcut of that name here that Steam didn't describe in time may be this game's:
          // nothing is made this run (a duplicate, then the real one removed as a leftover; review
          // 2026-12-16). The next sync looks again.
          if (here.unresolved.has(g.title)) return;
          entry = undefined;
        }
        // Steam may still be loading shortcuts (just after a start or a restart): the first known one
        // that's missing gets up to 30 s, later ones 5 s, before it counts as gone and is made again
        // (a second "Fortnite" appeared after a Restart Steam; second-PC tester, 2026-12-09).
        if (!create && entry && !overview(entry.appId)) {
          await waitForOverview(entry.appId, waitedForSteam ? 5000 : 30000);
          waitedForSteam = true;
        }
        if (entry && entry.removed) entry = undefined;
        // A shortcut of this name here that Steam didn't describe in time may be this game's: none is
        // made this run (review 2026-12-16), the next sync looks again.
        if ((!entry || !overview(entry.appId)) && here.unresolved.has(g.title)) return;
        if (!create && (!entry || !overview(entry.appId))) {
          fresh.push(g);
          return;
        }
        if (!entry || !overview(entry.appId)) {
          // Steam's AddShortcut(name, exe, arguments, command line): no arguments; the start folder is set after.
          const appId: number = await SteamClient.Apps.AddShortcut(g.title, exe, '', `launch ${g.appName}`);
          if (typeof appId !== 'number' || !appId) throw new Error('Steam gave no id for the new shortcut');
          SteamClient.Apps.SetShortcutName(appId, g.title);
          SteamClient.Apps.SetShortcutLaunchOptions(appId, `launch ${g.appName}`);
          SteamClient.Apps.SetShortcutStartDir(appId, dir);
          entry = { appId, removed: false };
          await call('shortcuts.set', { appName: g.appName, entry });
        }
        const o = await waitForOverview(entry.appId);
        if (o && !inCollection.has(entry.appId)) toCollect.push(o);
        if (g.epicPlaytime) applyEpicPlaytime(entry.appId, Math.round(g.epicPlaytime / 60), typeof g.epicPlaytimeTwoWeeks === 'number' ? Math.round(g.epicPlaytimeTwoWeeks / 60) : undefined);
        if (g.acquired) applyEpicAcquired(entry.appId, Number(g.acquired));
        if (g.releaseDate) setEpicReleaseDate(entry.appId, Number(g.releaseDate));
        ready.push({ g, appId: entry.appId });
        // Short names for Steam's library search (uefn, rl, fn…; searchAliases.ts).
        applySearchAliases(entry.appId, g.title, o);
        status.progress.shortcuts++;
      } catch (e: any) {
        status.errors.push(`${g.title}: ${e && e.message ? e.message : e}`);
      }
    };
    try {
      for (const g of games) await one(g, false);
      await pool(fresh, 8, (g) => one(g, true));
    } finally {
      clearInterval(flushTimer);
    }
    await flush();
    // Steam doesn't write the id it gave a clashing shortcut back to its file, so the clash and a new
    // random id came back at every start. Steam writes its whole shortcut list whenever one changes:
    // one unchanged-name update keeps the ids it gave (and the next start has no clash).
    if (adopted.length) {
      try {
        SteamClient.Apps.SetShortcutName(adopted[0].appId, adopted[0].title);
        status.persisted = adopted.length;
      } catch {}
    }
    // Leftover weener shortcuts: same name as an Epic game, pointing at weener's epicd.exe, but not
    // the one weener recorded for it (a sync cut off between AddShortcut and saving its id left one
    // with no launch options). Removed, as only weener makes shortcuts to epicd.exe.
    try {
      const mine = new Set(Object.values(map as Record<string, ShortcutEntry>).map((e) => e && e.appId).concat(ready.map((r) => r.appId)));
      const titles = new Set(games.map((g) => g.title));
      const all: any[] = (window as any).appStore && (window as any).appStore.allApps ? (window as any).appStore.allApps : [];
      for (const o of all) {
        if (!o || !o.appid || mine.has(o.appid) || !titles.has(o.display_name) || !(o.appid > 0x7fffffff) || !isLocal(o)) continue;
        // (not one Steam didn't describe at the start of this sync: it may be the game's own, not adopted yet)
        if (here.unresolved.has(o.display_name)) continue;
        const d = await cachedDetails(o.appid);
        const exe = d && d.exe;
        if (exe && WEENER_EXE.test(exe)) {
          console.warn('[weener] removing a leftover shortcut', o.appid, o.display_name);
          SteamClient.Apps.RemoveShortcut(o.appid);
        }
      }
    } catch {}
    // weener shortcuts weener no longer tracks (`launch <AppName>` to epicd.exe, the game in no
    // signed-in account's library and not installed): removed like any game that left the library
    // (user, 2026-12-15, the second PC: ~192 shortcuts of an account no longer signed in there, with
    // no EPIC badge, still counted in the EPIC GAMES collection). If the account comes back, they're
    // made again, with new ids from Steam (Steam's own ids since 2026-12-16).
    try {
      const mine = new Set(Object.values(map as Record<string, ShortcutEntry>).map((e) => e && e.appId).concat(ready.map((r) => r.appId)));
      const inLibrary = new Set(games.map((g) => g.appName));
      const all: any[] = (window as any).appStore && (window as any).appStore.allApps ? (window as any).appStore.allApps : [];
      // the person's own shortcuts are asked about once a session (a shortcut's exe doesn't change)
      const candidates = all.filter((o) => o && o.appid > 0x7fffffff && !mine.has(o.appid) && o.app_type === 1073741824 && isLocal(o) && !notWeeners.has(o.appid));
      await pool(candidates, 8, async (o: any) => {
        const d = await cachedDetails(o.appid);
        if (d && !WEENER_EXE.test(d.exe)) notWeeners.add(o.appid);
        const m = d && WEENER_EXE.test(d.exe) ? /^\s*launch\s+(\S+)/.exec(d.options) : null;
        if (!m || inLibrary.has(m[1])) return;
        console.warn('[weener] removing the shortcut of a game no signed-in account has', o.appid, o.display_name);
        SteamClient.Apps.RemoveShortcut(o.appid);
        status.removed = (status.removed || 0) + 1;
      });
    } catch {}
    // Games no longer in the Epic library (an account signed out, or items that aren't games,
    // such as Unreal Engine assets) leave Steam's library too, as a lost licence does for a Steam
    // game. If the game comes back, Steam gives its new shortcut a new id (Steam's own ids since
    // 2026-12-16): Steam's play time and screenshots under the old id stay with that id.
    const current = new Set(games.map((g) => g.appName));
    for (const [appName, entry] of Object.entries(map as Record<string, ShortcutEntry>)) {
      if (current.has(appName) || !entry || entry.removed || typeof entry.appId !== 'number') continue;
      try {
        if (overview(entry.appId)) SteamClient.Apps.RemoveShortcut(entry.appId);
        await call('shortcuts.remove', { appName });
        status.removed = (status.removed || 0) + 1;
      } catch (e: any) {
        status.errors.push(`${appName}: ${e && e.message ? e.message : e}`);
      }
    }

    // New shortcuts wait for their shared id until Steam restarts: Restart Steam turns orange now,
    // not at the next minute's check or the next Steam start (user, 2026-12-12: the first start's
    // sync added every game and no restart was asked for until Steam was restarted again).
    if (fresh.length) setTimeout(() => void loadPendingIds(), 2000);

    // Pass 2: artwork and icons. epicd answers 20 games at a time (art.pendingAll reads its files once
    // for all of them; performance review 2026-12-15), then a few are applied at once.
    // The games the person has on this PC and plays most come first, in small batches: on a first sync
    // (every picture still to be looked up) Fortnite's came after 100 others (user, 2027-01-01: "while
    // Fortnite shows, the image don't load").
    const account = steamAccount();
    const num = (x: any) => Number(x) || 0;
    const order = [...ready].sort(
      (a, b) => num(!!b.g.installed) - num(!!a.g.installed) || num(b.g.epicPlaytimeTwoWeeks) - num(a.g.epicPlaytimeTwoWeeks) || num(b.g.epicPlaytime) - num(a.g.epicPlaytime),
    );
    for (let i = 0, size = 4; i < order.length; i += size, size = Math.min(20, size * 2)) {
      const chunk = order.slice(i, i + size);
      let answers: Record<string, any> = {};
      if (account)
        answers = await call('art.pendingAll', { steamAccount: account, games: chunk.map(({ g, appId }) => ({ appName: g.appName, appId })), maxBytes: 16 * 1024 * 1024 }, 120000).catch(() => ({}));
      await pool(chunk, 4, async ({ g, appId }) => {
        try {
          const applied = await applyArt(appId, g.appName, answers && answers[g.appName]);
          if (applied.length) console.log(`[weener] ${g.title}: art applied (${applied.join(', ')})`);
        } catch (e: any) {
          status.errors.push(`${g.title} art: ${e && e.message ? e.message : e}`);
        }
        status.progress.art++;
      });
    }
    // Achievements for the games the user plays (installed or with Epic play time), so their
    // pages show them at once; others load when their page is opened. Not games no signed-in account
    // owns (installed by the Epic launcher for another account): Epic has no achievements to give
    // for them, only "Sign in to an Epic account that owns this game first" (PC2, 2026-12-15).
    const played = ready.filter(({ g }) => (g.installed || g.epicPlaytime) && (!Array.isArray(g.owners) || g.owners.length > 0));
    await pool(played, 2, async ({ g }) => loadAchievements(g.appName));
    status.last = { at: Date.now(), games: games.length, added: fresh.length };
  } finally {
    status.running = false;
  }
}