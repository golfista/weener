// "Friends who play" on an Epic game's page (CLAUDE.md 2.7), Steam's own section fed with Epic
// friends.
//
// Steam's section asks its server once per game (GetFriendsGameplayInfo: friends in game, played
// in the last two weeks with minutes, played before, wishlist) and looks each friend up in Steam's
// friend store, which answers Epic friends' stand-in ids with the Epic players (steamFriendsList).
// For an Epic game weener answers that call itself from epicd (played.rs: in game now from Epic
// presence, the rest from what weener has seen friends play) and the "in game" list reads the Epic
// friends' game group. Nothing about an Epic game goes to Steam. Clicking a friend opens their
// Epic profile.

import { scanChunks, steamChunkExports } from '../steam/modules';
import { call } from '../ipc';
import { epicGame } from './state';
import { epicFriendsLoaded, fakeAccountId, knownEpicFriend } from './steamFriendsList';
import { openInSteamBrowser } from '../steam/router';
import type { JsxPatch } from '../steam/jsxhook';
import { openEpicFriends } from './friendsWindow';
import { epicAccounts } from '../patches/epicAccount';

const STEAMID_BASE = 76561197960265728n;
const id64 = (epicId: string) => (STEAMID_BASE + BigInt(fakeAccountId(epicId))).toString();

function productOf(appId: number): string {
  const g = epicGame(appId);
  const ns = g && g.lib && g.lib.namespace;
  return ns ? 'prod-' + String(ns).toLowerCase() : '';
}

/** Steam's reply shape for GetFriendsGameplayInfo, built from epicd's lists. */
async function gameplayInfo(appId: number): Promise<any> {
  // Right after an account switch the Epic store is rebuilt with the new account's friends: wait
  // for it (a few seconds at most), and list only friends it has. Ids it doesn't know drew as "?"
  // with no name (user, 2026-12-12, after switching accounts several times).
  for (let i = 0; i < 20 && !epicFriendsLoaded(); i++) await new Promise((res) => setTimeout(res, 250));
  const r: any = await call('social.played', { product: productOf(appId) }, 15000).catch(() => null);
  const known = (x: any) => x && typeof x.id === 'string' && knownEpicFriend(x.id);
  if (r) for (const k of ['played_recently', 'played_ever']) if (Array.isArray(r[k])) r[k] = r[k].filter(known);
  const row = (id: string, recent: number, total: number) => ({ steamid: id64(id), minutes_played: recent, minutes_played_forever: total });
  return {
    // Steam draws "playing right now" from its friend store (GetFriendsInGame, the Epic game
    // group), and "played recently" from in_game + played_recently minus friends whose
    // m_unGamePlayedAppID is this app. Epic friends play a shortcut (app id 0, like any non-Steam
    // game), so they would be listed twice: in_game stays empty and friends playing now are left
    // out of played_recently, which is what Steam shows for its own games.
    in_game: [],
    played_recently: ((r && r.played_recently) || []).filter((x: any) => !((r && r.in_game) || []).includes(x.id)).map((x: any) => row(x.id, x.recent || 0, x.total || 0)),
    played_ever: ((r && r.played_ever) || []).map((x: any) => row(x.id, 0, x.total || 0)),
    in_wishlist: [],
    owns: [],
  };
}

/**
 * Steam's friends service (its GetFriendsGameplayInfo call), among the chunks weener's module scan
 * already loaded (only chunks Steam had run). Only an export's own properties are looked at: reading
 * a missing property through one of Steam's MobX objects goes through MobX itself, and doing that for
 * every export during Steam's start-up could leave MobX stuck mid-batch, freezing Steam's redraws
 * (2026-12-08).
 */
async function findService(): Promise<any> {
  await scanChunks();
  for (const m of steamChunkExports()) {
    for (const k of Object.keys(m)) {
      const v = m[k];
      if (!v || (typeof v !== 'function' && typeof v !== 'object')) continue;
      try {
        const d = Object.getOwnPropertyDescriptor(v, 'GetFriendsGameplayInfo');
        if (d && typeof d.value === 'function') return v;
      } catch {}
    }
  }
  return null;
}

let installed = false;
export async function installFriendsWhoPlay(): Promise<boolean> {
  if (installed) return true;
  const svc = await findService();
  const fs = (window as any).friendStore;
  if (!svc || !fs || typeof fs.GetFriendsInGame !== 'function') return false;
  installed = true;
  const orig = svc.GetFriendsGameplayInfo;
  svc.GetFriendsGameplayInfo = function (this: any, transport: any, req: any, ...rest: any[]) {
    let appId = 0;
    try {
      appId = Number(req && req.Body && req.Body().appid());
    } catch {}
    if (!appId || !epicGame(appId)) return orig.call(this, transport, req, ...rest);
    return gameplayInfo(appId).then((data) => ({
      BSuccess: () => true,
      GetEResult: () => 1,
      GetErrorMessage: () => '',
      Body: () => ({ toObject: () => data }),
    }));
  };
  // Friends in the game now: the Epic friends' game group (Steam reads its own store's). The group
  // empties for a moment while Epic presence refreshes (or the Epic store is rebuilt), and Steam
  // hides the whole section when every list is empty: the last list is kept for 30 s then.
  const origInGame = fs.GetFriendsInGame.bind(fs);
  const lastInGame = new Map<number, { at: number; list: any[] }>();
  fs.GetFriendsInGame = (appId: number) => {
    try {
      const id = Number(appId);
      if (epicGame(id)) {
        const S = (window as any).__weenerEpicStore;
        const g = S && S.FriendGroupStore && S.FriendGroupStore.GetGameGroup(id);
        const list = (g && g.member_list) || [];
        if (list.length) {
          lastInGame.set(id, { at: Date.now(), list });
          return list;
        }
        const last = lastInGame.get(id);
        return last && Date.now() - last.at < 30_000 ? last.list : list;
      }
    } catch {}
    return origInGame(appId);
  };
  return true;
}

// After weener's start-up, once Steam's friends store exists; then every 10 s until found.
const t = setInterval(() => {
  const w = window as any;
  if (!w.__weener || !w.__weener.readyAt || !w.friendStore) return;
  installFriendsWhoPlay().then((ok) => ok && clearInterval(t));
}, 10000);

/**
 * A friend in the section ({ appid, friendAndPlaytime, onActivate, … }) opens their Steam profile;
 * an Epic friend's opens their Epic profile instead.
 */
export const epicFriendsPlayRowPatch: JsxPatch = {
  id: 'epic-friends-play-row',
  apply(type, props, key, create) {
    const f = props && props.friendAndPlaytime && props.friendAndPlaytime.friend;
    if (!f || !f.__epicId || props.__weenerPlayRow || !('onActivate' in props)) return;
    const open = () => openInSteamBrowser('https://store.epicgames.com/u/' + f.__epicId);
    return create(type, { ...props, onActivate: open, __weenerPlayRow: true }, key);
  },
};

/** The Epic game a page section is about: the first `details.unAppID` in its children. */
function sectionApp(node: any, depth = 0): number {
  if (!node || depth > 6) return 0;
  if (Array.isArray(node)) {
    for (const c of node) {
      const a = sectionApp(c, depth + 1);
      if (a) return a;
    }
    return 0;
  }
  const p = node.props;
  if (!p) return 0;
  if (p.details && typeof p.details.unAppID === 'number') return p.details.unAppID;
  return sectionApp(p.children, depth + 1);
}

/**
 * The section's "View all friends who play" ({ feature: 4, primaryAction, rightColumnSection }):
 * Steam opens its community page for the app, which knows nothing of an Epic game. For an Epic
 * game it opens the Epic Friends window instead, where Steam's list groups friends by game.
 */
export const epicFriendsViewAllPatch: JsxPatch = {
  id: 'epic-friends-view-all',
  apply(type, props, key, create) {
    if (!props || props.__weenerViewAll || props.feature !== 4 || !props.primaryAction || !props.rightColumnSection) return;
    const appId = sectionApp(props.children);
    if (!appId || !epicGame(appId)) return;
    const action = () => openEpicFriends(epicAccounts().find((a: any) => a.active) || epicAccounts()[0]);
    return create(type, { ...props, primaryAction: { ...props.primaryAction, action }, __weenerViewAll: true }, key);
  },
};
