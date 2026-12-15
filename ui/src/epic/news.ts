// An Epic game's news in Steam's own game-page activity feed and news reader (CLAUDE.md 2.7
// "news feed"; epicd/src/news.rs supplies the posts).
//
// Steam's feed (appActivityStore) merges "posted announcement" items from its servers; each item
// names a post (partner event) by its announcement id, and the post itself lives in Steam's
// partner-event store, which also drives the full-post reader. For an Epic game weener:
//  - registers each post in the partner-event stores with Steam's own parser (RegisterClanEvents,
//    the clan-event data shape Steam's web API returns), under a stand-in clan id;
//  - answers the activity store's server fetch for the game with those posts (Steam's own
//    MergeUserNews builds the days and items) and gives each item its preview (title, summary,
//    picture) the way Steam caches it;
//  - keeps Steam's activity cache out of it (nothing for an Epic game is saved to Steam's files).
// Nothing about an Epic game reaches Steam's servers.

import { call } from '../ipc';
import { epicGame, allEpicGames } from './state';
import type { JsxPatch } from '../steam/jsxhook';
import { steamReact } from '../steam/modules';
import { openInSteamBrowser } from '../steam/router';

interface NewsItem {
  id: string;
  title: string;
  /** Steam BBCode (epicd converts Epic's post). */
  body?: string;
  summary?: string;
  image?: string | null;
  time: number;
  /** The post's thread on Fortnite Communities ("Discuss", "Share"). */
  url: string;
  /** Epic's reactions and replies: Steam's rating and comment counts. */
  votes?: number;
  comments?: number;
  kind?: 'patch' | 'news';
}

/** Steam's activity type for a posted announcement. */
const POSTED_ANNOUNCEMENT = 1002;
/** Steam's partner-event types: "News", and "Small Update / Patch Notes". */
const EVENT_TYPE_NEWS = 28;
const EVENT_TYPE_PATCH = 12;
const eventType = (it: NewsItem) => (it.kind === 'patch' ? EVENT_TYPE_PATCH : EVENT_TYPE_NEWS);
const CLAN_BASE = 103582791429521408n;

const news = new Map<number, NewsItem[]>();
const requested = new Map<number, Promise<NewsItem[]>>();
const listeners = new Set<() => void>();

function fnv(s: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h >>> 0;
}

/** A stand-in clan (Steam's posts belong to a group) per game, in a range no Steam group uses. */
function clanAccount(appId: number): number {
  return 4_100_000_000 + (fnv('weener-clan:' + appId) % 90_000_000);
}
function clanId64(appId: number): string {
  return (CLAN_BASE + BigInt(clanAccount(appId))).toString();
}
/** Post and announcement ids: numbers far above Steam's own (which are < 2^62). */
function gids(appId: number, id: string): { gid: string; ann: string } {
  const h = BigInt(fnv(appId + ':' + id)) * 4096n + BigInt(fnv(id + ':' + appId) & 0xfff);
  const base = 8_000_000_000_000_000_000n + h * 2n;
  return { gid: base.toString(), ann: (base + 1n).toString() };
}

/** The post's text (BBCode from epicd); its summary while the full text isn't fetched yet. */
function bbBody(it: NewsItem): string {
  if (it.body && it.body.trim()) return it.body;
  return `[p]${String(it.summary || '').replace(/\[/g, '&#91;')}[/p]`;
}
/** Plain text for the feed's summary line. */
function plain(bb: string): string {
  return String(bb || '')
    .replace(/\[img\][^[]*\[\/img\]/g, ' ')
    .replace(/\[[^\]]*\]/g, ' ')
    .replace(/&#91;/g, '[');
}

/** A post's thread on Fortnite Communities, by Steam's post id ("Discuss", "Share"). */
const threadUrls = new Map<string, string>();
export function newsThreadUrl(model: any): string {
  return (model && threadUrls.get(String(model.GID))) || 'https://communities.epicgames.com/community/HNsq/epic-games';
}
const isThreadUrl = (u: any) => typeof u === 'string' && u.startsWith('https://communities.epicgames.com/');

function stores(): any[] {
  const w = window as any;
  return [w.partnerEventStore, w.g_PartnerEventStore].filter((s, i, a) => s && typeof s.RegisterClanEvents === 'function' && a.indexOf(s) === i);
}

function register(appId: number, items: NewsItem[]) {
  installAdjacent();
  const data = items.map((it) => {
    const { gid, ann } = gids(appId, it.id);
    return {
      gid,
      clan_steamid: clanId64(appId),
      event_name: it.title,
      event_type: eventType(it),
      appid: appId,
      rtime32_start_time: it.time,
      rtime32_end_time: it.time,
      rtime32_last_modified: it.time,
      rtime_created: it.time,
      published: true,
      hidden: false,
      unlisted: false,
      jsondata: '{}',
      comment_count: 0,
      forum_topic_id: '0',
      announcement_body: {
        gid: ann,
        clanid: String(clanAccount(appId)),
        headline: it.title,
        body: bbBody(it),
        posttime: it.time,
        updatetime: it.time,
        tags: [],
        voteupcount: 0,
        votedowncount: 0,
        forum_topic_id: '0',
      },
    };
  });
  for (const s of stores()) {
    try {
      s.RegisterClanEvents(data);
      // Steam files a post's text by language number; English (0) is its fallback for every
      // language. All of it is here, so Steam never asks its servers for other languages.
      for (const d of data) {
        const m = s.m_mapExistingEvents.get(d.gid);
        if (!m) continue;
        for (const map of [m.name, m.description]) if (map && typeof map.delete === 'function') map.delete(null), map.delete(undefined);
        m.name.set(0, d.announcement_body.headline);
        m.description.set(0, d.announcement_body.body);
        m.loadedAllLanguages = true;
        // Steam's rate / discuss / share bar reads these: Epic's reactions and replies; "Discuss"
        // opens the post's thread on Fortnite Communities.
        const it = items.find((x) => gids(appId, x.id).gid === d.gid);
        m.nCommentCount = (it && it.comments) || 0;
        m.nVotesUp = (it && it.votes) || 0;
        m.nVotesDown = 0;
        if (it) threadUrls.set(String(d.gid), it.url);
        m.GetDiscussionURL = () => newsThreadUrl(m);
      }
    } catch (e) {
      console.warn('[weener] news register', e);
    }
  }
}

/** Whether Epic has older posts for the game than the ones loaded. */
const moreHistory = new Map<number, boolean>();

function take(appId: number, r: any): NewsItem[] {
  const items: NewsItem[] = (r && r.items) || [];
  const had = (news.get(appId) || []).length;
  news.set(appId, items);
  moreHistory.set(appId, !!(r && r.more));
  if (items.length) register(appId, items);
  if (items.length !== had) listeners.forEach((cb) => cb());
  return items;
}

/** The game's news (cached; fetched from epicd once per session, then on Steam's refreshes). */
export function loadEpicNews(appId: number, force = false): Promise<NewsItem[]> {
  const g = epicGame(appId);
  if (!g) return Promise.resolve([]);
  if (!force && requested.has(appId)) return requested.get(appId)!;
  // a first load on a slow, high-ping line can take minutes (second PC, 2026-12-12)
  const p = call('games.news', { appName: g.appName }, 240000)
    .then((r: any) => take(appId, r))
    .catch(() => news.get(appId) || []);
  requested.set(appId, p);
  return p;
}

/** Older posts (Steam's feed or reader scrolled past the last one); one load at a time. */
const olderLoads = new Map<number, Promise<NewsItem[]>>();
function loadOlderEpicNews(appId: number): Promise<NewsItem[]> {
  const g = epicGame(appId);
  if (!g || moreHistory.get(appId) === false) return Promise.resolve(news.get(appId) || []);
  let p = olderLoads.get(appId);
  if (!p) {
    p = call('games.news', { appName: g.appName, older: true }, 240000)
      .then((r: any) => take(appId, r))
      .catch(() => news.get(appId) || [])
      .finally(() => olderLoads.delete(appId));
    olderLoads.set(appId, p);
  }
  return p;
}

/** Posts known for the game (for the game page's sections); a Steam twin always has a feed. */
export function epicNewsCount(appId: number): number {
  if (steamTwinOf(appId)) return Math.max(1, twinCounts.get(appId) || 0);
  return (news.get(appId) || []).length;
}
export function onEpicNewsChanged(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/** A news record shaped like the one Steam's servers send (the fields Steam's merge reads). */
function userNews(appId: number, it: NewsItem): any {
  const { ann } = gids(appId, it.id);
  const t = it.time;
  return {
    eventtime: () => t,
    eventtype: () => POSTED_ANNOUNCEMENT,
    event_post_time: () => t,
    steamid_actor: () => clanId64(appId),
    clan_announcementid: () => ann,
    event_last_mod_time: () => t,
    gameid: () => String(appId),
    appid: () => appId,
    toObject: () => ({ eventtime: t, appid: appId }),
    serializeBinary: () => new Uint8Array(0),
  };
}

function summary(body: string): string {
  const s = String(body || '').replace(/\s+/g, ' ').trim();
  return s.length > 220 ? s.slice(0, 217).replace(/\s+\S*$/, '') + '…' : s;
}

/** Puts the game's posts into Steam's feed object (Steam's own merge builds days and items). */
async function mergeInto(act: any, appId: number, items: NewsItem[]) {
  if (items.length) {
    const recs = items.map((it) => userNews(appId, it));
    await act.MergeUserNews(recs, []);
    // Each item's preview (what Steam keeps from its server for the feed): title, summary, picture.
    const byAnn = new Map<string, { it: NewsItem; rec: any }>();
    items.forEach((it, i) => byAnn.set(gids(appId, it.id).ann, { it, rec: recs[i] }));
    act.m_mapActivityByDay.forEach((day: any) => {
      for (const ev of day.allEvents || day.m_rgEvents || []) {
        const hit = ev && ev.announcementGID && byAnn.get(ev.announcementGID);
        if (!hit) continue;
        const { gid, ann } = gids(appId, hit.it.id);
        const model = ev.eventModel;
        ev.SetUserNews(hit.rec, {
          gid,
          gidAnnouncement: ann,
          unTimeLastMod: hit.it.time,
          appid: appId,
          clanAccountID: clanAccount(appId),
          eType: eventType(hit.it),
          strCategory: model && typeof model.GetCategoryAsString === 'function' ? model.GetCategoryAsString() : '',
          strTitle: hit.it.title,
          strSummary: summary(hit.it.summary || plain(hit.it.body || '')),
          strSubTitle: '',
          rtPostTime: hit.it.time,
          rgCapsuleImages: hit.it.image ? [hit.it.image] : [],
        });
      }
    });
  }
  // Steam asks for more history (MergeActivityHistory) while this is false.
  act.m_bNoMoreHistoryAvailable = moreHistory.get(appId) === false;
}

async function mergeEpic(store: any, appId: number) {
  const act = store.m_mapAppActivity.get(appId);
  if (!act) return;
  await mergeInto(act, appId, await loadEpicNews(appId, true));
}

/** The game whose stand-in clan this is. */
function appOfClan(clan: any): number {
  let acct = 0;
  try {
    acct = clan && typeof clan.GetAccountID === 'function' ? clan.GetAccountID() : 0;
  } catch {}
  if (!(acct >= 4_100_000_000 && acct < 4_190_000_000)) return 0;
  const g = allEpicGames().find((x) => clanAccount(x.appId) === acct);
  return g ? g.appId : 0;
}

/**
 * Steam's reader shows the open post and keeps going to newer and older ones as you scroll or
 * use its arrows; it asks the partner-event store for the posts around one
 * (InternalLoadAdjacentPartnerEvents(gidEvent, gidAnnouncement, clan, appid, newer, older), which
 * asks Steam's store server). For an Epic post weener answers from Epic's posts, newest first,
 * loading older pages from epicd when the reader reaches the end.
 */
async function adjacentEpicEvents(store: any, appId: number, gidEvent: any, gidAnn: any, newer: number, older: number): Promise<any[]> {
  let items = news.get(appId) || (await loadEpicNews(appId));
  const at = () => items.findIndex((it) => {
    const g = gids(appId, it.id);
    return (gidEvent && g.gid === String(gidEvent)) || (gidAnn && g.ann === String(gidAnn));
  });
  let i = gidEvent || gidAnn ? at() : 0;
  if (i < 0) return [];
  for (let n = 0; n < 4 && i + older >= items.length && moreHistory.get(appId) !== false; n++) {
    const before = items.length;
    items = await loadOlderEpicNews(appId);
    i = gidEvent || gidAnn ? at() : 0;
    if (items.length === before) break;
  }
  return items
    .slice(Math.max(0, i - Math.max(0, newer)), Math.min(items.length, i + Math.max(0, older) + 1))
    .map((it) => store.m_mapExistingEvents.get(gids(appId, it.id).gid))
    .filter(Boolean);
}

function installAdjacent(): void {
  for (const s of stores()) {
    if (s.__weenerAdjacent || typeof s.InternalLoadAdjacentPartnerEvents !== 'function') continue;
    s.__weenerAdjacent = true;
    const orig = s.InternalLoadAdjacentPartnerEvents;
    s.InternalLoadAdjacentPartnerEvents = function (this: any, gidEvent: any, gidAnn: any, clan: any, appid: any, newer: any, older: any, ...rest: any[]) {
      const appId = appOfClan(clan);
      if (!appId) return orig.call(this, gidEvent, gidAnn, clan, appid, newer, older, ...rest);
      return adjacentEpicEvents(this, appId, gidEvent, gidAnn, Number(newer) || 0, Number(older) || 0).catch(() => []);
    };
  }
}

// ---- The Steam page's news on an Epic game that is also on Steam -----------------------------
// (user, 2026-12-08: "for egs games with a steam page, show its news tab on the egs game"). The
// same game's Steam app (its "twin", found by the art pipeline) has its news on Steam; Steam's
// activity store fetches the twin's feed the normal way (a Steam request about a Steam app), and
// its news items, with Steam's own previews, go into the Epic game's feed. Only news: the twin's
// other activity (your or your friends' Steam play) stays the Steam app's.

const steamTwins = new Map<string, number>();
function loadSteamTwins() {
  call('games.steamApps')
    .then((m: any) => {
      for (const [app, id] of Object.entries(m || {})) if (Number(id) > 0) steamTwins.set(app, Number(id));
      listeners.forEach((cb) => cb());
    })
    .catch(() => setTimeout(loadSteamTwins, 2000));
}
setTimeout(loadSteamTwins, 0);

/** Called once the Steam twins are known (the list loads after start). */
export function onSteamTwins(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/** The Steam app of the same game, for an Epic game without Epic news of its own (Fortnite has). */
export function steamTwinOf(appId: number): number {
  const g = epicGame(appId);
  if (!g || g.appName === 'Fortnite') return 0;
  return steamTwins.get(g.appName) || 0;
}

/** A Steam news item (the twin's feed) as a record for the Epic game's feed. */
function twinRecord(appId: number, twin: number, ev: any): any {
  const t = Number(ev.rtEventTime) || 0;
  let actor = '';
  try {
    actor = ev.steamIDActor && typeof ev.steamIDActor.ConvertTo64BitString === 'function' ? ev.steamIDActor.ConvertTo64BitString() : String(ev.steamIDActor || '');
  } catch {}
  const ann = String(ev.m_gidAnnouncement || ev.announcementGID || '');
  return {
    eventtime: () => t,
    eventtype: () => POSTED_ANNOUNCEMENT,
    event_post_time: () => t,
    steamid_actor: () => actor,
    clan_announcementid: () => ann,
    event_last_mod_time: () => Number(ev.m_unTimeLastMod) || t,
    gameid: () => String(appId),
    appid: () => twin,
    toObject: () => ({ eventtime: t, appid: twin }),
    serializeBinary: () => new Uint8Array(0),
  };
}

/** Copies the twin's news items into the Epic game's feed (Steam's merge builds days and items). */
async function mergeTwin(self: any, appId: number, twin: number, older: boolean, origLatest: any, origHistory: any) {
  if (!self.m_mapAppActivity.get(twin)) {
    await self.RestoreActivity(twin); // Steam's own: makes the twin's feed and fetches it
  } else {
    await (older ? origHistory : origLatest).call(self, twin);
  }
  const src = self.m_mapAppActivity.get(twin);
  const act = self.m_mapAppActivity.get(appId);
  if (!src || !act) return;
  const items: any[] = [];
  src.m_mapActivityByDay.forEach((day: any) => {
    for (const ev of day.allEvents || day.m_rgEvents || []) if (ev && ev.eEventType === POSTED_ANNOUNCEMENT && (ev.m_gidAnnouncement || ev.announcementGID)) items.push(ev);
  });
  if (items.length) {
    const recs = items.map((ev) => twinRecord(appId, twin, ev));
    await act.MergeUserNews(recs, []);
    const byAnn = new Map<string, { ev: any; rec: any }>();
    items.forEach((ev, i) => byAnn.set(String(ev.m_gidAnnouncement || ev.announcementGID), { ev, rec: recs[i] }));
    act.m_mapActivityByDay.forEach((day: any) => {
      for (const e of day.allEvents || day.m_rgEvents || []) {
        const hit = e && e.announcementGID && byAnn.get(String(e.announcementGID));
        // A copy of Steam's preview that belongs to the Epic game: a click opens Steam's news reader
        // on the app the preview names (navigator.App(appid, { gidPartnerEvent })), and the Steam
        // twin usually isn't in the library, so the click did nothing (2026-12-08).
        if (hit && hit.ev.m_preview) {
          e.SetUserNews(hit.rec, { ...hit.ev.m_preview, appid: appId });
          if (hit.ev.m_preview.gid) twinPosts.set(String(hit.ev.m_preview.gid), twin);
        }
      }
    });
  }
  act.m_bNoMoreHistoryAvailable = !!src.m_bNoMoreHistoryAvailable;
  twinCounts.set(appId, items.length);
}
const twinCounts = new Map<number, number>();
/** Posts in an Epic game's feed that are its Steam twin's (post gid → twin app id). */
const twinPosts = new Map<string, number>();

/**
 * Steam's news reader ({ appid, initialEventID, clanSteamID, onClose, showAppIcon, … }) opened on
 * an Epic game for one of its Steam twin's posts: the reader loads posts by app, so it gets the
 * twin's (a Steam app with that post); the Epic game's own posts keep the Epic game's.
 */
export const epicNewsReaderTwinPatch: JsxPatch = {
  id: 'epic-news-reader-twin',
  apply(type, props, key, create) {
    if (!props || props.__weenerTwin || !('initialEventID' in props) || !('showAppIcon' in props) || typeof type !== 'function') return;
    if (!epicGame(Number(props.appid))) return;
    const twin = twinPosts.get(String(props.initialEventID));
    if (!twin) return;
    return create(type, { ...props, appid: twin, __weenerTwin: true }, key);
  },
};

export function installEpicNews(): boolean {
  const A = (window as any).appActivityStore;
  if (!A || typeof A.MergeLatestActivityFromServer !== 'function' || A.__weenerNews) return false;
  A.__weenerNews = true;
  const origLatest = A.MergeLatestActivityFromServer;
  const origHistory = A.MergeActivityHistory;
  const wrap = (name: string, epic: (self: any, appId: number, args: any[]) => any) => {
    const orig = A[name];
    if (typeof orig !== 'function') return;
    A[name] = function (this: any, appId: any, ...args: any[]) {
      let isEpic = false;
      try {
        isEpic = !!epicGame(Number(appId));
      } catch {}
      return isEpic ? epic(this, Number(appId), args) : orig.call(this, appId, ...args);
    };
  };
  wrap('MergeLatestActivityFromServer', async (self, appId) => {
    try {
      const twin = steamTwinOf(appId);
      if (twin) await mergeTwin(self, appId, twin, false, origLatest, origHistory);
      else await mergeEpic(self, appId);
    } catch (e) {
      console.warn('[weener] news merge', e);
    } finally {
      self.m_setAppFetchRequested.delete(appId);
    }
  });
  // Scrolling to the end of the feed: older posts (Epic's, or the Steam twin's).
  wrap('MergeActivityHistory', async (self, appId) => {
    const act = self.m_mapAppActivity.get(appId);
    if (!act) return;
    try {
      const twin = steamTwinOf(appId);
      if (twin) await mergeTwin(self, appId, twin, true, origLatest, origHistory);
      else await mergeInto(act, appId, await loadOlderEpicNews(appId));
    } catch (e) {
      act.m_bNoMoreHistoryAvailable = true;
      console.warn('[weener] news history', e);
    }
  });
  // Steam's activity cache stays Steam's: nothing for an Epic game is written or read there.
  wrap('SaveActivity', async () => {});
  wrap('RestoreCachedActivity', async () => {});
  return true;
}

const t = setInterval(() => {
  installAdjacent();
  if (installEpicNews()) {
    clearInterval(t);
    // Games with news get their activity section without waiting for a page visit.
    setTimeout(() => {
      for (const g of allEpicGames()) if (g.appName === 'Fortnite') loadEpicNews(g.appId);
    }, 5000);
  }
}, 1000);

/** A post weener made (its stand-in clan). */
export function isEpicNewsModel(m: any): boolean {
  try {
    const a = m && m.clanSteamID && m.clanSteamID.GetAccountID();
    return a >= 4_100_000_000 && a < 4_190_000_000;
  } catch {
    return false;
  }
}

/**
 * The news reader's rate / discuss / share bar, Steam's own, for an Epic post:
 * - Share: Steam's share dialog with the post's Epic page instead of a Steam store link
 *   (Steam's { eventModel, strEventLink, bActive, closeModal } dialog);
 * - Rate: Steam's buttons and count, the vote kept on this PC (Epic has no votes for these
 *   posts and nothing goes to Steam). The bar is recognised by its Discuss link, which for an
 *   Epic post is the game's news page (GetDiscussionURL above).
 */
export const epicNewsShareLinkPatch: JsxPatch = {
  id: 'epic-news-share',
  apply(type, props, key, create) {
    if (!props || !props.eventModel || !('strEventLink' in props) || !('closeModal' in props)) return;
    if (!isEpicNewsModel(props.eventModel) || props.__weenerShare) return;
    return create(type, { ...props, strEventLink: newsThreadUrl(props.eventModel), __weenerShare: true }, key);
  },
};

const VOTES_KEY = 'weener.newsVotes';
function savedVote(id: string): 'up' | 'down' | undefined {
  try {
    return JSON.parse(localStorage.getItem(VOTES_KEY) || '{}')[id];
  } catch {
    return undefined;
  }
}
function saveVote(id: string, v: 'up' | 'down' | undefined) {
  try {
    const all = JSON.parse(localStorage.getItem(VOTES_KEY) || '{}');
    if (v) all[id] = v;
    else delete all[id];
    localStorage.setItem(VOTES_KEY, JSON.stringify(all));
  } catch {}
}
let postCtx: any = null;
function postContext(): any {
  if (!postCtx) postCtx = steamReact().createContext(null);
  return postCtx;
}
function EpicVoteBar(pp: { __type: any; __props: any; __create: any }) {
  const React = steamReact();
  const model: any = React.useContext(postContext());
  const id = String((model && model.GID) || '');
  const [vote, setVote] = React.useState(savedVote(id));
  const onVote = (v: 'up' | 'down') => {
    const next = vote === v ? undefined : v;
    saveVote(id, next);
    setVote(next);
  };
  // Epic's reaction count, plus this PC's own vote (kept here; nothing goes to Steam or Epic).
  const base = Number((model && model.nVotesUp) || 0);
  const count = base + (vote === 'up' ? 1 : 0);
  return pp.__create(pp.__type, { ...pp.__props, myVote: vote, onVote, nVoteCount: count, __weenerVote: true });
}
const voteWrapper = (pp: any) => EpicVoteBar(pp);
export const epicNewsVotePatch: JsxPatch = {
  id: 'epic-news-vote',
  apply(type, props, key, create) {
    if (!props || props.__weenerVote || !('onVote' in props) || !('nVoteCount' in props) || !isThreadUrl(props.strDiscussionURL)) return;
    return create(voteWrapper, { __type: type, __props: props, __create: create }, key);
  },
};

/**
 * Links in an Epic post (its text, Discuss) open in Steam's own browser: Steam's reader hands other
 * sites to the person's default browser (user, 2026-12-09). The reader is recognised by the marker
 * the footer patch puts in it; the click is caught before Steam's own handler.
 */
const watchedDocs = new WeakSet<Document>();
function inEpicPost(el: Element | null): boolean {
  for (let n: Element | null = el, i = 0; n && i < 16; n = n.parentElement, i++) {
    if (n.querySelector && n.querySelector('[data-weener-epic-post]')) return true;
  }
  return false;
}
function watchClicks(marker: Element | null) {
  const doc = marker && marker.ownerDocument;
  if (!doc || watchedDocs.has(doc)) return;
  watchedDocs.add(doc);
  doc.addEventListener(
    'click',
    (e: MouseEvent) => {
      try {
        const t = e.target as Element | null;
        const a = t && t.closest ? (t.closest('a[href]') as HTMLAnchorElement | null) : null;
        if (!a || !inEpicPost(a)) return;
        let url = a.getAttribute('href') || '';
        // Steam's two forms: steam://openurl/<url> and steam://openurl_external/<url> (the latter
        // through Steam's link filter, for outside sites).
        url = url.replace(/^steam:\/\/openurl(?:_external)?\//, '');
        const filter = url.match(/linkfilter\/\?(?:u|url)=([^&]+)/);
        if (filter) url = decodeURIComponent(filter[1]);
        if (!/^https?:\/\//i.test(url)) return;
        // Links to Steam's own pages (another post in Steam's news reader) stay Steam's.
        if (/^https?:\/\/(store\.steampowered\.com|steamcommunity\.com)\//i.test(url)) return;
        e.preventDefault();
        e.stopPropagation();
        openInSteamBrowser(url);
      } catch (err) {
        console.warn('[weener] epic post link', err);
      }
    },
    true,
  );
}

/** The reader's footer ({ eventModel, emoticonStore }) tells the vote bar which post it is. */
const footerTypes = new WeakSet<any>();
export const epicNewsFooterPatch: JsxPatch = {
  id: 'epic-news-footer',
  apply(type, props, key, create) {
    if (!props || props.__weenerFooter || !props.eventModel || !('emoticonStore' in props) || typeof type !== 'function') return;
    if (!isEpicNewsModel(props.eventModel)) return;
    if (!footerTypes.has(type)) {
      if (!String(type).includes('onDiscussionUnavailable')) return;
      footerTypes.add(type);
    }
    // The marker tells the click handler below that this reader shows an Epic post.
    const marker = create('span', { 'data-weener-epic-post': '1', hidden: true, ref: watchClicks }, 'weener-marker');
    return create(postContext().Provider, { value: props.eventModel, children: [marker, create(type, { ...props, __weenerFooter: true }, 'footer')] }, key);
  },
};

/**
 * The activity section's "Say something about this game…" box posts a status to Steam friends
 * about the app: not for an Epic game (Steam's section without its text box, as Steam's own
 * launcher-type pages show it).
 */
export const epicActivityPostBoxPatch: JsxPatch = {
  id: 'epic-activity-postbox',
  apply(type, props, key, create) {
    if (!props || props.showTextBox === false || !('nDaysToDisplay' in props) || !('setDaysToDisplay' in props)) return;
    if (typeof type !== 'function' || !type.prototype || typeof type.prototype.OnPostStatusClicked !== 'function') return;
    if (!epicGame(Number(props.appid))) return;
    return create(type, { ...props, showTextBox: false }, key);
  },
};

/**
 * The reader's game-icon button ({ appid, clanID, onAppIconClick }): Steam fills it with the app's
 * community icon from its store data, which a shortcut has none of. An Epic game gets its icon
 * (the one Steam's app info answers with, appinfo.ts), filling the button as Steam's <img> does.
 */
export const epicNewsAppIconPatch: JsxPatch = {
  id: 'epic-news-app-icon',
  apply(type, props, key, create) {
    if (!props || props.__weenerIcon || !('onAppIconClick' in props) || !('clanID' in props) || typeof type !== 'function') return;
    const appid = Number(props.appid);
    if (!epicGame(appid)) return;
    let icon = '';
    try {
      const info = (window as any).appInfoStore.GetAppInfo(appid);
      icon = (info && (info.icon_url || info.m_strIconURL)) || '';
    } catch {}
    if (!icon) return;
    return create(
      'div',
      {
        style: { position: 'relative', width: 'fit-content', height: 'fit-content' },
        onClick: props.onAppIconClick,
        children: [
          create(type, { ...props, __weenerIcon: true }, 'b'),
          create('img', { src: icon, alt: '', style: { position: 'absolute', top: 0, left: 0, width: '100%', aspectRatio: '1', objectFit: 'cover', pointerEvents: 'none' } }, 'i'),
        ],
      },
      key,
    );
  },
};
