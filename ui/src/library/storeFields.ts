// Steam's store data in the overview of an Epic game, so Steam's own library filters (Genre,
// Features, Store tags, Players, Languages, Controller, Steam Deck), sorts (Metacritic, Steam Review,
// Size on Disk, Release Date) and the game page's Steam Deck Compatibility block work for Epic games
// (user, 2026-12-15: "Steam store details (tags, reviews, Metacritic) and size on disk for Epic
// games", "Steam Deck compatibility labels"; steam-parity.md section 1, P2).
//
// An Epic game is a Steam shortcut, so Steam's overview of it has no store data. epicd works the data
// out (epicd/src/storedata.rs: the Steam twin's store answer, else Epic's tags, ProtonDB for the Deck
// label) and answers `store.fields`; this file writes it into the overview and puts it back each time
// Steam replaces or re-reads the overview (the pattern of the release date, which now lives here too):
//  - `m_setStoreCategories` / `m_setStoreTags` (Sets; `store_category`, `store_tag`, `BHasStoreCategory`,
//    `BHasStoreTag`, the controller and local-multiplayer getters all read them)
//  - `metacritic_score`, `review_score_*` / `review_percentage_*` (the same pair for bombs and not)
//  - `bitfield_supported_languages` (decimal string of Steam's language ids)
//  - `steam_hw_compat_category_packed` (Deck bits 0-1, SteamOS 4-5, Machine 6-7, Frame 8-9)
//  - `size_on_disk` (bytes as a string) and `library_id` (the drive, "D:") for installed games only;
//    removed again when the game is uninstalled
//  - `rt_original_release_date` (Epic's date, only when Steam has none)
// Every write compares first. Only Epic overviews are written, never a Steam twin's. Code that runs
// inside Steam's lookups never throws.

import { call, on } from '../ipc';
import { allEpicGames, onInstalledChanged } from '../epic/state';
import { onAppOverviewChanges } from '../steam/clienthooks';

declare const appStore: any;

interface Rec {
  key: string;
  catSet: Set<number>;
  tagSet: Set<number>;
  review?: [number, number];
  metacritic?: number;
  langs?: string;
  hw: number;
  deck?: { source: 'valve' | 'protondb'; tier?: string };
}

const recs = new Map<number, Rec>();
/** Every Set weener put on an overview: a new record may replace these (Steam's own sets are never replaced unless empty). */
const ours = new WeakSet<object>();
const released = new Map<number, number>();
const disk = new Map<number, { size: string; drive: string }>();

function overview(appId: number): any {
  try {
    return appStore.GetAppOverviewByAppID(appId);
  } catch {
    return null;
  }
}

function toRec(raw: any): Rec {
  const nums = (a: any): number[] => (Array.isArray(a) ? a.map(Number).filter((n) => Number.isFinite(n)) : []);
  const rec: Rec = {
    key: JSON.stringify(raw),
    catSet: new Set(nums(raw.cats)),
    tagSet: new Set(nums(raw.tags)),
    hw: Number(raw.hw) || 0,
  };
  ours.add(rec.catSet);
  ours.add(rec.tagSet);
  if (Array.isArray(raw.review) && raw.review.length === 2) rec.review = [Number(raw.review[0]) || 0, Number(raw.review[1]) || 0];
  if (Number(raw.metacritic) > 0) rec.metacritic = Number(raw.metacritic);
  if (typeof raw.langs === 'string' && /^\d+$/.test(raw.langs) && raw.langs !== '0') rec.langs = raw.langs;
  if (raw.deck && (raw.deck.source === 'valve' || raw.deck.source === 'protondb')) rec.deck = { source: raw.deck.source, tier: typeof raw.deck.tier === 'string' ? raw.deck.tier : undefined };
  return rec;
}

/** Sets `o[k]` when it differs. */
function put(o: any, k: string, v: any): boolean {
  if (o[k] === v) return false;
  o[k] = v;
  return true;
}

/** Writes a record's fields; true when something changed. */
function applyRec(o: any, r: Rec): boolean {
  let changed = false;
  // Steam's own update gives a shortcut empty sets: ours go back in. A set weener put there earlier is
  // replaced by a newer record's; a set Steam filled is never touched.
  const replaceable = (s: any) => !s || s.size === 0 || ours.has(s);
  const cur = o.m_setStoreCategories;
  if (cur !== r.catSet && replaceable(cur) && r.catSet.size) (o.m_setStoreCategories = r.catSet), (changed = true);
  const tags = o.m_setStoreTags;
  if (tags !== r.tagSet && replaceable(tags) && r.tagSet.size) (o.m_setStoreTags = r.tagSet), (changed = true);
  if (r.metacritic !== undefined && put(o, 'metacritic_score', r.metacritic)) changed = true;
  if (r.review) {
    // (Steam keeps one pair with review bombs and one without; the store's filtered summary is both)
    for (const k of ['review_score_with_bombs', 'review_score_without_bombs']) if (put(o, k, r.review[0])) changed = true;
    for (const k of ['review_percentage_with_bombs', 'review_percentage_without_bombs']) if (put(o, k, r.review[1])) changed = true;
  }
  if (r.langs !== undefined && put(o, 'bitfield_supported_languages', r.langs)) changed = true;
  if (r.hw && put(o, 'steam_hw_compat_category_packed', r.hw)) changed = true;
  return changed;
}

function releaseDateTo(o: any, rt: number): boolean {
  if (!rt || Number(o.rt_original_release_date) > 0) return false;
  try {
    o.rt_original_release_date = rt;
    // its cached year label is dropped so it is worked out again
    if (Object.prototype.hasOwnProperty.call(o, '__cachedReleaseYearString')) delete o.__cachedReleaseYearString;
    return true;
  } catch {
    return false;
  }
}

function applyDisk(o: any, id: number): boolean {
  const d = disk.get(id);
  if (d) {
    let c = put(o, 'size_on_disk', d.size);
    if (d.drive && put(o, 'library_id', d.drive)) c = true;
    return c;
  }
  // not installed (any more): Steam's sort and "12 GB" label read a missing size as none
  let c = false;
  if (o.size_on_disk != null) (o.size_on_disk = undefined), (c = true);
  if (o.library_id != null) (o.library_id = undefined), (c = true);
  return c;
}

/**
 * Gives an Epic game's overview its store fields. Cheap when nothing is missing (called on every
 * read of an Epic overview). Steam replaces sets and may reset fields in place, so nothing is
 * remembered per object: each call looks at the values.
 */
export function applyStoreFields(o: any): boolean {
  try {
    if (!o || typeof o !== 'object') return false;
    const id = Number(o.appid);
    let changed = false;
    const r = recs.get(id);
    if (r && applyRec(o, r)) changed = true;
    if (applyDisk(o, id)) changed = true;
    const rd = released.get(id);
    if (rd && releaseDateTo(o, rd)) changed = true;
    return changed;
  } catch (e) {
    console.warn('[weener] store fields', e);
    return false;
  }
}

/** Epic's release date as the game's release date (Steam's Release Date sort and year groups). */
export function setEpicReleaseDate(appId: number, rt: number) {
  if (!(rt > 0)) return;
  released.set(appId, rt);
  const o = overview(appId);
  if (o) releaseDateTo(o, rt);
}

function applyAll() {
  for (const id of new Set<number>([...recs.keys(), ...released.keys(), ...disk.keys()])) {
    const o = overview(id);
    if (o) applyStoreFields(o);
  }
}

// ---- size on disk ---------------------------------------------------------------------------------

function refreshDisk() {
  const next = new Map<number, { size: string; drive: string }>();
  for (const g of allEpicGames()) {
    const inst = g.installed && g.lib && g.lib.installed;
    const size = inst ? Number(inst.size || inst.install_size || 0) : 0;
    if (!inst || !(size > 0)) continue;
    const m = /^([A-Za-z]:)/.exec(String(inst.path || ''));
    next.set(g.appId, { size: String(Math.round(size)), drive: m ? m[1].toUpperCase() : '' });
  }
  // an uninstalled game's size has to be taken off its overview
  const gone = [...disk.keys()].filter((id) => !next.has(id));
  const same = gone.length === 0 && next.size === disk.size && [...next].every(([id, d]) => disk.get(id)?.size === d.size && disk.get(id)?.drive === d.drive);
  disk.clear();
  for (const [id, d] of next) disk.set(id, d);
  if (!same) {
    applyAll();
    for (const id of gone) {
      const o = overview(id);
      if (o) applyStoreFields(o);
    }
  }
}

// ---- the record from epicd ------------------------------------------------------------------------

let loading = false;
let loadAgain = false;
async function load() {
  if (loading) {
    loadAgain = true;
    return;
  }
  loading = true;
  try {
    // (the library may not be in yet this early: try again shortly rather than in six hours)
    if (!allEpicGames().length) {
      setTimeout(() => void load(), 5000);
      return;
    }
    const r: any = await call('store.fields', {}, 30000);
    const games = (r && r.games) || {};
    let changed = false;
    for (const g of allEpicGames()) {
      const raw = games[g.appName];
      if (!raw || typeof raw !== 'object') continue;
      const rec = toRec(raw);
      const prev = recs.get(g.appId);
      if (prev && prev.key === rec.key) continue;
      recs.set(g.appId, rec);
      changed = true;
    }
    refreshDisk();
    if (changed) applyAll();
  } catch (e) {
    console.warn('[weener] store.fields', e);
  } finally {
    loading = false;
    if (loadAgain) {
      loadAgain = false;
      setTimeout(() => void load(), 2000);
    }
  }
}

let started = false;
/** Starts the store fields: asks epicd a few seconds after start, again when it has more or the library changes. */
export function startStoreFields() {
  if (started) return;
  started = true;
  // A replaced overview object gets the fields again.
  onAppOverviewChanges(() => applyAll());
  onInstalledChanged(refreshDisk);
  setTimeout(() => void load(), 6000);
  on('store.changed', () => void load());
  on('library.changed', () => setTimeout(() => void load(), 8000));
  // epicd refreshes entries older than a few days when asked: keep asking in a long session
  setInterval(() => void load(), 6 * 3600 * 1000);
}

// ---- the game page's Steam Deck Compatibility block --------------------------------------------------

// Steam's block shows the overview's category (Verified / Playable / Unsupported / Unknown) and, under
// Details, a list of test results: { test_result, test_loc_token } (read from Valve's own reports,
// 2026-12-15: 4 = passed, with a tick; 3 = caution; 2 = does not work; 1 = a note in the dialog's boxed
// area, no icon, text through Localize as is). An Epic game's list says where the rating comes from: Valve's, for the game's Steam
// version, or ProtonDB's (user, 2026-12-15: the game page must say the rating comes from ProtonDB).
// Each line is a localization token weener adds to Steam's own table.
const deckLists = new Map<string, any[]>();
function tierName(t: string) {
  return t.charAt(0).toUpperCase() + t.slice(1);
}
function deckText(r: Rec): { key: string; text: string } | null {
  const d = r.deck;
  if (!d) return null;
  if (d.source === 'valve') return { key: 'weener_deck_valve', text: "Valve's rating of this game's Steam version. The Epic version itself has not been tested by Valve." };
  const tier = String(d.tier || '').toLowerCase();
  if (!/^[a-z]{3,12}$/.test(tier)) return null;
  const note = tier === 'silver' || tier === 'bronze' ? ' It runs, but may need tweaks.' : tier === 'borked' ? ' It does not run.' : '';
  return { key: 'weener_deck_protondb_' + tier, text: `Rated ${tierName(tier)} by ProtonDB players, not by Valve.${note}` };
}
/** `vecDeckCompatTestResults` of an Epic game's app details, or undefined (Steam's own value stands). */
export function epicDeckResults(appId: number): any[] | undefined {
  try {
    const r = recs.get(appId);
    const t = r && deckText(r);
    if (!t) return undefined;
    const L: any = (window as any).LocalizationManager;
    const map = L && L.m_mapTokens instanceof Map ? (L.m_mapTokens as Map<string, string>) : null;
    if (!map) return undefined;
    if (map.get(t.key) !== t.text) map.set(t.key, t.text);
    let list = deckLists.get(t.key);
    if (!list) {
      list = [{ test_result: 1, test_loc_token: '#' + t.key }];
      deckLists.set(t.key, list);
    }
    return list;
  } catch {
    return undefined;
  }
}

/** What epicd's record says about a game's Deck rating (for debugging: `__weener.storeRecord(appId)`). */
export function storeRecord(appId: number): any {
  const r = recs.get(appId);
  return r ? { cats: [...r.catSet], tags: [...r.tagSet], review: r.review, metacritic: r.metacritic, langs: r.langs, hw: r.hw, deck: r.deck, disk: disk.get(appId) } : null;
}
