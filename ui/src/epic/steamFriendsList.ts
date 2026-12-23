// The Epic friends window drawn by Steam's own Friends List code (user, 2026-12-08: "read the
// code of the steam friends tab, and copy it 1:1"), still a separate, Epic-only window.
//
// Steam's Friends List is the component rendered as <CE ownerWindow><TE popup friends chats tabset
// container/></CE>; `friends` is Steam's friends store (MobX: player objects with personas, the
// group / favourites stores). weener makes a *second instance* of Steam's store class, never
// connected to Steam's servers, and fills it with Epic friends as Steam player objects: name,
// online / away / offline, and the game line ("Fortnite — Battle Royale Lobby") as a non-Steam
// game. Steam's own Friends List keeps Steam's store and stays Steam-only.

import type { JsxPatch } from '../steam/jsxhook';
import { composeOutfit, epicPictureUrl, onEpicPicturesChanged } from './avatars';
import { platformLogo } from './logo';
import { call } from '../ipc';
import { openInSteamBrowser } from '../steam/router';
import { addInviteToChat, prepareEpicChat, setEpicDndReader, setEpicResolver, setSenderResolver, noteInviteSent } from './steamChat';
import { allEpicGames } from './state';
import { t } from '../i18n';

/** Steam reads a player's picture from its persona (avatar_url / _medium / _full). */
function setPicture(persona: any, url: string | undefined) {
  if (!url || persona.__weenerPic === url) return;
  persona.__weenerPic = url;
  for (const k of ['avatar_url', 'avatar_url_medium', 'avatar_url_full']) Object.defineProperty(persona, k, { get: () => url, configurable: true });
  Object.defineProperty(persona, 'BHasAvatarSet', { value: () => true, configurable: true });
}

export interface SteamFriendsParts {
  List: any; // TE
  Frame: any; // CE
  Container: any; // RE (constructed with the window)
  StoreClass: any; // Steam's friends store class
  PlayerClass: any; // Steam's player class
  chats: any;
  tabset: any;
}

let parts: SteamFriendsParts | null = null;
export function steamFriendsParts(): SteamFriendsParts | null {
  if (parts) return parts;
  try {
    const fs = (window as any).friendStore && (window as any).friendStore.m_FriendsUIFriendStore;
    if (fs && captured.List && captured.Frame) {
      const any = fs.all_friends && fs.all_friends[0];
      parts = { ...captured, StoreClass: fs.constructor, PlayerClass: any ? any.constructor : null } as SteamFriendsParts;
    }
  } catch {}
  return parts;
}

const captured: any = {};
/** Learns Steam's Friends List component, its frame and container class when Steam draws it. */
export const steamFriendsCapturePatch: JsxPatch = {
  id: 'steam-friends-capture',
  apply(type, props) {
    if (!props) return;
    if (!captured.List && props.popup && props.friends && props.chats && 'tabset' in props && props.container && !props.__weener) {
      captured.List = type;
      captured.Container = props.container.constructor;
      captured.chats = props.chats;
      captured.tabset = props.tabset;
    }
    if (!captured.Frame && props.ownerWindow && props.children && props.children.props && props.children.props.tabset !== undefined && props.children.props.friends) {
      captured.Frame = type;
    }
  },
};

/** A stable 32-bit id per Epic account id, far above real Steam account ids. */
export function fakeAccountId(epicId: string): number {
  let h = 2166136261;
  for (let i = 0; i < epicId.length; i++) h = Math.imul(h ^ epicId.charCodeAt(i), 16777619);
  // The very top of Steam's 32-bit account ids (max 4,294,967,295), far above any real account.
  return 4_000_000_000 + ((h >>> 0) % 290_000_000);
}

let store: any = null;
const players = new Map<string, any>();
const byAccount = new Map<number, any>();

/**
 * Steam's friend groups look their members up in Steam's main friends store
 * (`X.FriendStore.GetPlayer(accountId)`): for Epic friends' ids (a range no Steam account uses)
 * that lookup answers with the Epic player. Steam's own ids are untouched.
 */
let lookupPatched = false;
/** True while the Epic friends window was the last friends window used (its menus act on Epic). */
let epicWindowActive = false;
export function isEpicWindowActive(): boolean {
  return epicWindowActive;
}
export function setEpicWindowActive(v: boolean) {
  epicWindowActive = v;
}
/**
 * Steam's friend-request actions (Accept = SendFriendInvite, Ignore / Cancel invite = RemoveFriend)
 * on an Epic person go to Epic. On the Epic window's own store (an unconnected copy of Steam's) they
 * never reach Steam's servers at all: anything that isn't an Epic person is refused there.
 */
function routeFriendRequests(target: any, epicOnly: boolean) {
  if (!target || target.__weenerRequests) return;
  target.__weenerRequests = true;
  if (typeof target.SendFriendInvite === 'function') {
    const o = target.SendFriendInvite.bind(target);
    target.SendFriendInvite = (player: any, ...rest: any[]) => {
      const id = player && player.__epicId;
      if (!id) return epicOnly ? Promise.resolve({ eResult: 2, eFriendRelationship: 0 }) : o(player, ...rest);
      // Steam's answer: the result and the new relationship (3 = friends, 4 = request sent).
      return call('social.addFriend', { id }, 30000)
        .then(() => ({ eResult: 1, eFriendRelationship: player.m_eFriendRelationship === 2 ? 3 : 4 }))
        .catch((e: any) => (console.warn('[weener] friend request', e), { eResult: 2, eFriendRelationship: player.m_eFriendRelationship }));
    };
  }
  if (typeof target.RemoveFriend === 'function') {
    const o = target.RemoveFriend.bind(target);
    target.RemoveFriend = (player: any, ...rest: any[]) => {
      const id = player && player.__epicId;
      if (!id) return epicOnly ? Promise.resolve(2) : o(player, ...rest);
      return call('social.removeFriend', { id }, 30000)
        .then(() => 1)
        .catch((e: any) => (console.warn('[weener] remove friend', e), 2));
    };
  }
  if (epicOnly && typeof target.BlockPlayer === 'function') {
    target.BlockPlayer = (player: any, unblock = false) => {
      const main = (window as any).friendStore && (window as any).friendStore.m_FriendsUIFriendStore;
      return player && player.__epicId && main ? main.BlockPlayer(player, unblock) : Promise.resolve(player ? player.m_eFriendRelationship : 0);
    };
  }
}

function patchLookup() {
  if (lookupPatched) return;
  const main = (window as any).friendStore && (window as any).friendStore.m_FriendsUIFriendStore;
  if (!main || typeof main.GetPlayer !== 'function') return;
  // Steam's status menu sets the status through Steam's global store: from the Epic window it
  // must set the Epic status, never Steam's.
  // Its "Offline" also signs out of Steam's Friends & Chat first: from the Epic window, only Epic
  // goes offline.
  const app = (window as any).g_FriendsUIApp;
  if (app && typeof app.SignOutOfFriends === 'function' && !app.__weenerSignOut) {
    app.__weenerSignOut = true;
    const origOut = app.SignOutOfFriends.bind(app);
    app.SignOutOfFriends = (...args: any[]) => (epicWindowActive ? undefined : origOut(...args));
  }
  // Steam opens a friend's chat (e.g. clicking a message toast) by Steam id: an Epic friend's
  // stand-in id opens the Epic conversation instead, never Steam's chat.
  const epicOf = (...args: any[]): string | undefined => {
    for (const x of args) {
      let aid: number | undefined;
      try {
        if (x && typeof x.GetAccountID === 'function') aid = x.GetAccountID();
        else if (typeof x === 'number') aid = x;
        else if (typeof x === 'string' && /^\d+$/.test(x)) aid = x.length > 12 ? Number(BigInt(x) - BigInt('76561197960265728')) : Number(x);
      } catch {}
      const pl = aid !== undefined ? byAccount.get(aid) : undefined;
      if (pl) return pl.__epicId;
    }
    return undefined;
  };
  for (const target of [app, app && app.UIStore]) {
    if (target && typeof target.ShowFriendChatDialog === 'function' && !target.__weenerChat) {
      target.__weenerChat = true;
      const orig = target.ShowFriendChatDialog.bind(target);
      target.ShowFriendChatDialog = (...args: any[]) => {
        const id = epicOf(...args);
        if (!id) return orig(...args);
        // In Big Picture: in the Quick Access menu's chat pane, as Steam opens its own friends' chats
        // there (a notification's Epic chat opened as a floating desktop chat window; 2026-12-14).
        if (openInBigPictureQam(id)) return;
        // An Epic friend: Steam's own chat window, on an Epic-backed conversation.
        openEpicChatInSteam(id, () => openingEpic(() => orig(...args)));
      };
    }
  }
  // Do Not Disturb: from the Epic window, Epic's own (Steam's stays as it is).
  const origGetDnd = main.GetUserDoNotDisturb.bind(main);
  const origSetDnd = main.SetUserDoNotDisturb.bind(main);
  main.GetUserDoNotDisturb = (...a: any[]) => (epicWindowActive ? epicDnd() : origGetDnd(...a));
  main.SetUserDoNotDisturb = (v: boolean, ...a: any[]) => (epicWindowActive ? setEpicDnd(!!v) : origSetDnd(v, ...a));
  const origSet = main.SetUserPersonaState.bind(main);
  main.SetUserPersonaState = (st: number, ...rest: any[]) => {
    if (epicWindowActive && store && typeof store.SetUserPersonaState === 'function') return store.SetUserPersonaState(st);
    return origSet(st, ...rest);
  };
  // Steam's "Change nickname" and "Block all communication" on an Epic friend go to Epic (its alias
  // and block list), never to Steam; Steam friends are left to Steam.
  if (typeof main.SetPlayerNickname === 'function') {
    const origNick = main.SetPlayerNickname.bind(main);
    main.SetPlayerNickname = (player: any, name: string, ...rest: any[]) => {
      const epicId = player && player.__epicId;
      if (!epicId) return origNick(player, name, ...rest);
      return call('social.setNickname', { id: epicId, name: String(name || '') }, 30000)
        .then(() => 1)
        .catch((e: any) => {
          console.warn('[weener] nickname', e);
          return 2;
        });
    };
  }
  if (typeof main.BlockPlayer === 'function') {
    const origBlock = main.BlockPlayer.bind(main);
    main.BlockPlayer = (player: any, unblock = false, ...rest: any[]) => {
      const epicId = player && player.__epicId;
      if (!epicId) return origBlock(player, unblock, ...rest);
      // Steam's answer is the new relationship: 5 = blocked (ignored), 0 = none.
      return call('social.block', { id: epicId, block: !unblock }, 30000)
        .then(() => (unblock ? 0 : 5))
        .catch((e: any) => {
          console.warn('[weener] block', e);
          return player.m_eFriendRelationship;
        });
    };
  }
  routeFriendRequests(main, false);
  const orig = main.GetPlayer.bind(main);
  main.GetPlayer = (id: number) => byAccount.get(Number(id)) || orig(id);
  // Steam's chat window looks friends up through these too.
  for (const name of ['GetFriend', 'GetPlayerIfCached', 'GetFriendIfCached']) {
    const f = main[name];
    if (typeof f !== 'function') continue;
    const bound = f.bind(main);
    main[name] = (id: number, ...rest: any[]) => byAccount.get(Number(id)) || bound(id, ...rest);
  }
  lookupPatched = true;
}

/** The Epic friends store (Steam's store class), created once. */
function storeClasses(): { StoreClass: any; PlayerClass: any } | null {
  try {
    const fs = (window as any).friendStore && (window as any).friendStore.m_FriendsUIFriendStore;
    const any = fs && fs.all_friends && fs.all_friends[0];
    if (fs && any) return { StoreClass: fs.constructor, PlayerClass: any.constructor };
  } catch {}
  return null;
}

let selfPictureHooked = false;
function setSelfPicture(id: string) {
  const ps = store && store.m_self && store.m_self.m_persona;
  const url = epicPictureUrl(id);
  if (!ps || !url || ps.__weenerPic === url) return;
  setPicture(ps, url);
  ps.m_strAvatarHash = 'weener-self-' + url.length; // Steam redraws on a new avatar
}

export function epicFriendsStore(me: { id: string; displayName: string } | null): any {
  // Steam's store and player classes come from Steam's own friends store (no need for its
  // Friends List to have been drawn): Epic friends load at startup.
  const p = storeClasses();
  if (!p) return null;
  if (!store) {
    store = new p.StoreClass();
    store.m_bReceivedFriendsList = true;
    routeFriendRequests(store, true);
    store.m_bReadyToRender = true;
    (window as any).__weenerEpicStore = store;
    // Pinned friends (Steam's favourites strip): kept by weener for Epic friends, never sent to
    // Steam's servers (Steam saves its own favourites to your Steam account).
    const Fv = store.FavoritesStore;
    Fv.SaveFavorites = () => {
      const ids = Fv.m_rgFavorites.map((x: any) => x && x.friend && x.friend.__epicId).filter(Boolean);
      try {
        localStorage.setItem('weener.epicFavorites', JSON.stringify(ids));
      } catch {}
      return Promise.resolve(true);
    };
    // The status menu in the Epic window sets the Epic status (Steam's own status isn't touched):
    // 1 Online, 3 Away, 7 Invisible / 0 Offline (disconnected from Epic).
    // The status menu marks the current status from the store's own state.
    store.m_eUserPersonaState = 1;
    store.SetUserPersonaState = (st: number) => {
      store.m_eUserPersonaState = st;
      const self = store.m_self;
      if (self) self.m_persona.m_ePersonaState = st === 7 ? 0 : st;
      call('social.status', { state: st }).catch(() => {});
    };
  }
  if (me && (!store.m_self || store.m_self.__epicId !== me.id)) {
    const self = new p.PlayerClass(fakeAccountId(me.id));
    self.__epicId = me.id;
    const ps = self.m_persona;
    ps.m_strPlayerName = me.displayName;
    ps.m_ePersonaState = 1;
    ps.m_bStatusInitialized = true;
    ps.m_bNameInitialized = true;
    ps.m_bInitialized = true; // never asks Steam's servers for this stand-in
    store.m_self = self;
  }
  // a renamed account (nickname set or cleared) shows its new name
  if (me && store.m_self && store.m_self.m_persona && me.displayName && store.m_self.m_persona.m_strPlayerName !== me.displayName)
    store.m_self.m_persona.m_strPlayerName = me.displayName;
  if (me && store.m_self) setSelfPicture(me.id);
  if (!selfPictureHooked) {
    // After a UI reload the Epic window can come up before your picture is ready: it is put in
    // (and Steam redraws it) as soon as it is (2026-12-09: a "?" stayed instead).
    selfPictureHooked = true;
    onEpicPicturesChanged(() => {
      const self = store && store.m_self;
      if (self && self.__epicId) setSelfPicture(self.__epicId);
    });
  }
  return store;
}

/** The library shortcut of an Epic game by EOS product id / title (e.g. "Fortnite"). */
function shortcutFor(product: string, name?: string | null): { gameid: string; title: string; appId: number; icon?: string; logo?: string } | null {
  if (!product && !name) return null;
  const norm = (x: string) => String(x || '').replace(/[^0-9a-z]/gi, '').toLowerCase();
  // EOS product ids look like "prod-fn": the part after "prod-" is the game's Epic namespace.
  const n = norm(product);
  const ns = String(product).replace(/^prod-/i, '').toLowerCase();
  const match = (x: any) => (x.lib && String(x.lib.namespace || '').toLowerCase() === ns) || norm(x.appName) === n || norm(x.title) === n;
  // Fortnite's modes and Unreal Editor for Fortnite share Fortnite's namespace: the base game first
  // (friends in Fortnite showed as playing "Fortnite Festival", 2026-12-14)
  const all = allEpicGames();
  // Some games' EOS product id isn't their namespace (Rocket League's is its own id): Epic's product
  // name then finds the game by title (friends in Rocket League showed under Other Games with N/A,
  // 2026-12-14)
  const named = norm(name || '');
  const byName = (x: any) => !!named && (norm(x.title) === named || norm(x.appName) === named);
  const base = (x: any) => !(x.lib && x.lib.standaloneOf);
  const g = (product ? all.find((x) => match(x) && base(x)) || all.find(match) : undefined) || all.find((x) => byName(x) && base(x)) || all.find(byName);
  if (!g) return null;
  try {
    const o = (window as any).appStore.GetAppOverviewByAppID(g.appId);
    const im = (g.lib && g.lib.images) || {};
    const icon = im.AndroidIcon || im.Thumbnail || im.DieselGameBoxTall || im.OfferImageTall;
    const logo = im.DieselGameBox || im.OfferImageWide || im.DieselStoreFrontWide || icon;
    return o ? { gameid: String(o.GetGameID()), title: g.title, appId: g.appId, icon, logo } : null;
  } catch {
    return null;
  }
}

function appOf(ps: any): number {
  if (!ps.m_gameid || ps.m_gameid === '0') return 0;
  // An Epic game in the library: its shortcut's app id, which Steam's app info answers for (name,
  // icon), so Steam forms the game's own group ("Fortnite") once two friends play it, with its party
  // blocks, as for a Steam game. A game not in the library stays a non-Steam game (-6).
  return ps.__epicAppId || -6;
}

let openChatHandler: ((epicId: string) => void) | null = null;

// True while weener has Steam open an Epic conversation: in Big Picture Steam then opens Quick
// Access on its Friends tab, which should be the Epic Friends tab for an Epic chat.
let epicChatOpening = false;
function openingEpic<T>(fn: () => T): T {
  epicChatOpening = true;
  try {
    return fn();
  } finally {
    epicChatOpening = false;
  }
}
export function isOpeningEpicChat(): boolean {
  // also the seconds after an Epic chat was sent to Big Picture's Quick Access pane: Steam asks for
  // its Friends tab again when the chat tab activates (bigPictureFriends.ts keeps it on the Epic tab)
  return epicChatOpening || !!(qamRouted && Date.now() - qamRouted.at < 4000);
}

/** The browser context of an in-game overlay whose Epic friends window is in front, if any. */
let overlayChatContext: () => any = () => null;
export function setOverlayChatContext(fn: () => any) {
  overlayChatContext = fn;
}

/** An Epic chat being opened in Big Picture's Quick Access pane (its panel then opens it itself). */
let qamRouted: { aid: number; at: number } | null = null;
/** Opens Big Picture's friends on the Epic sub-tab (bigPictureFriends.ts registers it). */
let openEpicSubTab: (ms: number) => boolean = () => false;
export function setEpicSubTabOpener(fn: (ms: number) => boolean) {
  openEpicSubTab = fn;
}

/**
 * Big Picture: opens an Epic friend's chat the way Steam's Big Picture opens a friend's chat (its
 * `ShowFriendChatDialog(window, steamID)` in Steam's UI, not exported): the Quick Access menu on
 * Friends (bigPictureFriends.ts turns it to the Epic tab for an Epic chat), the chat pane expanded,
 * and `FriendChatOpen` posted for the panel, which opens the friend's chat inside itself (its
 * `OpenChatDialog` comes back through ShowFriendChatDialog and goes through, see `qamRouted`).
 * False outside Big Picture.
 */
function openInBigPictureQam(epicId: string): boolean {
  const ui = (window as any).SteamUIStore;
  try {
    if (!ui || typeof ui.IsGamepadUIWindowActive !== 'function' || !ui.IsGamepadUIWindowActive()) return false;
    const inst = ui.ActiveWindowInstance;
    if (!inst || !inst.MenuStore || !inst.params || !inst.params.browserInfo) return false;
    const aid = fakeAccountId(epicId);
    // the panel's own calls coming back (through both of Steam's ShowFriendChatDialog layers, each
    // wrapped here): let every one through for a few seconds. Clearing it on the first one sent the
    // second layer round again, in a loop that froze Steam's UI (2026-12-14).
    if (qamRouted && qamRouted.aid === aid && Date.now() - qamRouted.at < 4000) return false;
    const self = store && store.m_self;
    if (!prepareEpicChat(aid, epicId, self, self ? self.__epicId : '')) return false;
    qamRouted = { aid, at: Date.now() };
    // Quick Access on Friends, its Epic sub-tab (bigPictureFriends.ts), kept while the chat settles
    openingEpic(() => openEpicSubTab(2500));
    const post = (message: string, extra: any = {}) => window.parent.postMessage({ message, ...extra }, 'https://steamloopback.host');
    post('QamFriendsExpanded');
    // a moment later (the Epic tab's panel mounts after the menu opens), and again once Steam's own
    // switch to its Friends tab has been put back: the Epic panel then opens the chat in its pane
    const pid = inst.params.browserInfo.m_unPID;
    // (the pane's width is the friends UI's own switch, as Steam's panel sets it when its chat opens)
    const expand = () => {
      try {
        const ui = (window as any).g_FriendsUIApp && (window as any).g_FriendsUIApp.UIStore;
        if (ui && typeof ui.SetQAMFriendsChatExpanded === 'function') ui.SetQAMFriendsChatExpanded(true);
      } catch {}
    };
    for (const ms of [250, 700, 1300]) setTimeout(() => (expand(), post('QamFriendsExpanded'), post('FriendChatOpen', { pid, accountID: aid })), ms);
    return true;
  } catch (e) {
    console.warn('[weener] big picture chat', e);
    return false;
  }
}

/**
 * An Epic friend's `OpenChatDialog(context)`, as Steam calls it: in that browser context when one is
 * given (Big Picture's friends panel passes its own: the chat opens in its Quick Access pane, like a
 * Steam friend's, instead of nowhere; 2026-12-14), else Steam's chat window as before.
 */
function openEpicChatIn(epicId: string, ctx?: any) {
  const ui = (window as any).SteamUIStore;
  const bigPicture = !!(ui && typeof ui.IsGamepadUIWindowActive === 'function' && ui.IsGamepadUIWindowActive());
  // On the desktop the context is the Epic window's own: Steam would open another chat window for it,
  // so Steam's chat window (its default context) as always.
  if (!bigPicture || !ctx || typeof ctx !== 'object' || !('m_unPID' in ctx)) return openEpicChatInSteam(epicId);
  const aid = fakeAccountId(epicId);
  const app = (window as any).g_FriendsUIApp;
  // the panel's own call: straight through (not sent round the Quick Access menu again), shown under
  // the Epic sub-tab (a chat opened from a notification comes this way too)
  qamRouted = { aid, at: Date.now() };
  openEpicSubTab(2500);
  openEpicChatInSteam(epicId, () =>
    openingEpic(() => {
      app.ShowFriendChatDialog(ctx, aid, true);
      if (app.UIStore && typeof app.UIStore.SetQAMFriendsChatExpanded === 'function') app.UIStore.SetQAMFriendsChatExpanded(true);
    }),
  );
  // Steam puts the controller's focus in the chat's text box after opening it; switching the list to
  // the Epic tab then pulled it back to the list (the previous friend stayed highlighted; PC2,
  // 2026-12-14). Into the text box again once the tab has switched, as Steam does.
  // (only while this chat is still the one shown: the person may have moved on)
  const focusChat = () => {
    try {
      const U = app.UIStore;
      const ts = U && typeof U.GetDefaultTabSetForContext === 'function' ? U.GetDefaultTabSetForContext(ctx) : null;
      const chat = ts && ts.activeTab && ts.activeTab.m_chat;
      if (!chat || Number(chat.accountid_partner || chat.accountid) !== aid) return;
      if (typeof U.FocusChatTextEntryByAccountID === 'function') U.FocusChatTextEntryByAccountID(ctx, aid);
    } catch {}
  };
  setTimeout(focusChat, 350);
  setTimeout(focusChat, 1100);
}

/** Opens Steam's own chat window for an Epic friend (prepared so it talks to Epic). */
/**
 * The friend's message notifications in Steam's notification list lose their "new" dot once their
 * chat is opened, as a Steam friend's do (PC2, 2026-12-14: "the unread dot stays after opening").
 * Only weener's own Epic items (the friend's stand-in Steam id); never removed, only marked seen.
 */
function markEpicNotificationsSeen(aid: number) {
  try {
    const ns = (window as any).NotificationStore;
    const tray: any[] = ns && ns.m_rgNotificationTray;
    if (!Array.isArray(tray)) return;
    const sid = (BigInt('76561197960265728') + BigInt(aid)).toString();
    let changed = false;
    for (const g of tray) {
      const n = g && g.eType === 8 && g.notifications && g.notifications[0];
      if (!n || !n.bNewIndicator || !n.data || typeof n.data.steamid !== 'function') continue;
      const id = n.data.steamid();
      const idStr = id && typeof id === 'object' && typeof id.ConvertTo64BitString === 'function' ? id.ConvertTo64BitString() : String(id);
      if (idStr !== sid) continue;
      n.bNewIndicator = false;
      changed = true;
    }
    if (changed && ns.m_cbkNotificationTray && typeof ns.m_cbkNotificationTray.Dispatch === 'function') ns.m_cbkNotificationTray.Dispatch(tray);
  } catch {}
}

/**
 * Steam's desktop chat context (where its chat window opens): the first one that isn't Big Picture's
 * (UI mode 4). After leaving Big Picture Steam keeps Big Picture's context too, and the first one was
 * sometimes that one: the chat opened nowhere on the desktop (PC2, regular Steam, 2026-12-14).
 */
function desktopChatContext(app: any): any {
  try {
    const all: any[] = (app.UIStore && typeof app.UIStore.GetAllBrowserContexts === 'function' && app.UIStore.GetAllBrowserContexts()) || [];
    const ui = (window as any).SteamUIStore;
    const inBigPicture = !!(ui && typeof ui.IsGamepadUIWindowActive === 'function' && ui.IsGamepadUIWindowActive());
    return (inBigPicture ? null : all.find((c) => c && c.m_eUIMode !== 4)) || all[0] || null;
  } catch {
    return null;
  }
}

export function openEpicChatInSteam(epicId: string, open?: () => void) {
  const aid = fakeAccountId(epicId);
  markEpicNotificationsSeen(aid);
  const self = store && store.m_self;
  if (self && !byAccount.has(self.accountid)) byAccount.set(self.accountid, self); // "you" in the chat
  const fc = prepareEpicChat(aid, epicId, self, self ? self.__epicId : '');
  if (!fc) return openChatHandler && openChatHandler(epicId); // Steam's chat store not ready
  if (open) return open();
  const app = (window as any).g_FriendsUIApp;
  // Steam's own call (as its friend rows make it): the default browser context, so chats open as
  // tabs of Steam's chat window.
  // From the Epic friends window inside a game's overlay: that overlay, like Steam's own list does
  // (the desktop's context opened a second chat window outside the game; user, 2026-12-11).
  const ctx = overlayChatContext() || desktopChatContext(app) || { m_unPID: 0, m_nBrowserID: -1 };
  try {
    openingEpic(() => app.ShowFriendChatDialog(ctx, aid, true));
  } catch (e) {
    console.warn('[weener] steam chat window', e);
  }
}
/** What opens an Epic friend's conversation (the Epic window's chat view). */
export function setEpicChatOpener(fn: (epicId: string) => void) {
  openChatHandler = fn;
}

/** True for weener's stand-in Steam ids of Epic friends (nothing for them may go to Steam). */
export function isEpicStandInId(accountId: number): boolean {
  return byAccount.has(Number(accountId));
}

/**
 * Steam's chat store as the Epic window's Friends List sees it: its "Unread Messages" group
 * (`chats.FriendChatStore.GetFriendsWithUnreadMessages`) lists only Epic friends' chats, so a Steam
 * friend's unread chat isn't shown among Epic friends (seen on stable Steam, second PC 2026-12-13;
 * the same code path on the beta). Everything else is Steam's own store, untouched (a read-only view).
 */
const UNREAD_LISTS = new Set(['GetFriendsWithUnreadMessages', 'GetUnfilteredFriendsWithUnreadMessages']);
const chatViews = new WeakMap<object, any>();
function chatFriendId(c: any): number {
  try {
    return Number((c && (c.m_unAccountIDFriend ?? c.accountid ?? (c.friend && c.friend.accountid))) || 0);
  } catch {
    return 0;
  }
}
function passThrough(target: any, prop: PropertyKey) {
  const v = Reflect.get(target, prop, target);
  return typeof v === 'function' ? v.bind(target) : v;
}
export function epicChatsView(chats: any): any {
  if (!chats || typeof chats !== 'object') return chats;
  let view = chatViews.get(chats);
  if (view) return view;
  const fcs = chats.FriendChatStore;
  const fcsView =
    fcs &&
    new Proxy(fcs, {
      get(target, prop) {
        if (typeof prop === 'string' && UNREAD_LISTS.has(prop) && typeof target[prop] === 'function') {
          return (...args: any[]) => {
            const out = target[prop](...args);
            return Array.isArray(out) ? out.filter((c: any) => isEpicStandInId(chatFriendId(c))) : out;
          };
        }
        return passThrough(target, prop);
      },
    });
  view = new Proxy(chats, {
    get(target, prop) {
      if (prop === 'FriendChatStore' && fcsView) return fcsView;
      return passThrough(target, prop);
    },
  });
  chatViews.set(chats, view);
  return view;
}

/** Puts an Epic friend's presence into its Steam player object (and Steam's groups). */
export function updateEpicFriend(f: { id: string; name: string; lastOnline?: number | null; partySize?: number | null; session?: string | null; platform?: string | null; productName?: string | null; alias?: string | null; original?: string | null; links?: Array<{ type: string; name: string }> | null; avatar?: string | null; avatarColors?: [string, string] | null; online: boolean; away: boolean; playing: boolean; product?: string | null; status?: string }) {
  if (!store) return;
  const aid = fakeAccountId(f.id);
  let pl = players.get(f.id);
  const isNew = !pl;
  if (!pl) {
    patchLookup();
    pl = store.GetPlayer(aid);
    byAccount.set(aid, pl);
    // A placeholder Steam made for this id earlier (e.g. a chat tab it restored) is replaced in
    // Steam's own cache: what showed it redraws with the Epic friend.
    try {
      const main = (window as any).friendStore.m_FriendsUIFriendStore;
      const cached = main.m_mapPlayerCache && main.m_mapPlayerCache.get(aid);
      if (cached && cached !== pl) main.m_mapPlayerCache.set(aid, pl);
    } catch {}
    pl.__epicId = f.id;
    pl.m_eFriendRelationship = 3; // friend
    // Never through Steam: an Epic friend's chat opens the Epic conversation (in the browser context
    // Steam passes, e.g. Big Picture's Quick Access pane).
    pl.OpenChatDialog = (ctx?: any) => openEpicChatIn(f.id, ctx);
    players.set(f.id, pl);
  }
  // Unchanged since last time: nothing to do (every change makes a shown list re-sort).
  const stamp = JSON.stringify(f);
  if (pl.__epicStamp === stamp) return;
  pl.__epicStamp = stamp;
  const ps = pl.m_persona;
  const wasOnline = !isNew && ps.is_online;
  const oldApp = isNew ? 0 : appOf(ps);
  ps.m_bNameInitialized = true;
  ps.m_bInitialized = true; // never asks Steam's servers for this stand-in
  ps.m_bStatusInitialized = true;
  // Your nickname for them as Steam's nickname (Steam shows it with their own username).
  // Steam overwrites names of ids it restores chat tabs for (its cached name, empty for a stand-in)
  // and would apply server persona updates: neither touches an Epic friend.
  if (!ps.__weenerGuarded) {
    ps.__weenerGuarded = true;
    ps.SetCachedNameAndAvatar = () => {};
    ps.UpdateFromMessage = () => {};
  }
  ps.m_strPlayerName = f.alias && f.original ? f.original : f.name;
  pl.m_strNickname = f.alias && f.original ? f.alias : undefined;
  // Steam's search reads these prepared (normalised) forms; its own normaliser makes them.
  const norm = (x: string) => {
    const C: any = pl.constructor;
    try {
      return typeof C.NormalizeNameForSearch === 'function' ? C.NormalizeNameForSearch(x) : String(x).toLowerCase();
    } catch {
      return String(x).toLowerCase();
    }
  };
  pl.m_strPlayerNicknameNormalized = pl.m_strNickname ? norm(pl.m_strNickname) : undefined;
  // Search also finds them by their linked accounts' names (PlayStation, Xbox…), matched the way
  // Steam matches a nickname. Only this Epic player object is changed.
  pl.__epicOtherNames = ((f as any).links || []).map((l: any) => (l && l.name ? norm(String(l.name)) : '')).filter(Boolean);
  if (!pl.__epicSearch) {
    pl.__epicSearch = true;
    const proto = Object.getPrototypeOf(pl);
    pl.MatchSearchString = function (q: string) {
      const m = proto.MatchSearchString.call(this, q);
      if (m && m.match) return m;
      for (const n of this.__epicOtherNames || []) {
        const i = n.indexOf(q);
        if (i !== -1) return { match: 2, iOffset: i, bFullMatch: i === 0 && n.length === q.length };
      }
      return m;
    };
    pl.BMatchesSearchString = function (q: string, games: boolean) {
      return proto.BMatchesSearchString.call(this, q, games) || (this.__epicOtherNames || []).some((n: string) => n.indexOf(q) !== -1);
    };
  }
  // Where they play: Steam's own mobile flag (512) draws its phone icon; consoles use the same
  // element with their logo (epicPlatformIconPatch); PC shows nothing.
  const plat = f.online ? platformKind(f.platform) : '';
  pl.__epicPlatform = plat;
  ps.m_unPersonaStateFlags = ((ps.m_unPersonaStateFlags || 0) & ~512) | (plat ? 512 : 0);
  pl.m_strPlayerNameNormalized = undefined; // recomputed by Steam from the (new) name
  pl.m_strGameNameNormalized = undefined;
  // Their Fortnite outfit as the picture (fortnite-api.com's public cosmetic images).
  // On its background colours, like your own picture.
  if (f.avatar) {
    const src = `https://fortnite-api.com/images/cosmetics/br/${f.avatar.toLowerCase()}/smallicon.png`;
    if (!ps.__weenerPic) setPicture(ps, src);
    composeOutfit(src, f.avatarColors, (url) => {
      if (ps.__weenerPic === url) return;
      setPicture(ps, url);
      ps.m_strAvatarHash = 'weener-' + url.length + '-' + f.id; // Steam redraws on a new avatar
    });
  }
  ps.m_ePersonaState = !f.online ? 0 : f.away ? 3 : 1;
  // Offline: Steam's own "Last online 3 hours ago" from Epic's record (user, 2026-12-14); 0 = "Offline".
  const seen = !f.online && typeof f.lastOnline === 'number' && f.lastOnline > 0 ? f.lastOnline : 0;
  if (ps.m_rtLastSeenOnline !== seen) ps.m_rtLastSeenOnline = seen;
  // In a game: the Epic game's Steam shortcut when it's in the library (Steam then names the
  // group and shows its icon, as for a friend playing a non-Steam game); the status (island,
  // mode) is the rich-presence line.
  const playing = f.online && f.playing;
  const sc = playing ? shortcutFor(f.product || '', f.productName) : null;
  // A non-Steam game for Steam: its shortcut game id, app id 0 (is_in_nonsteam_game).
  ps.m_unGamePlayedAppID = 0;
  ps.m_gameid = playing ? (sc ? sc.gameid : '1') : '0';
  ps.__epicAppId = playing && sc ? sc.appId : 0;
  ps.m_strGameExtraInfo = playing ? (sc ? sc.title : f.productName || t('friends.name.game')) : '';
  // The game's icon and name in Steam's rows (Steam has no app info for a shortcut).
  const icon = playing && sc ? sc.icon : undefined;
  // A game not in your library: its name as Epic sends it (never the raw product id).
  const gname = playing ? (sc ? sc.title : f.productName || t('friends.name.game')) : '';
  pl.__epicGame = { icon: icon || '', name: gname, status: playing ? f.status || '' : '' };
  richPresenceFrom(pl);
  // The hover card's data (Steam fetches it from Steam's community site): the game's art, the
  // linked platforms; never Steam's level.
  const cd = {
    __epic: true,
    level: 0,
    level_class: steamLevelClass(),
    links: [{ type: 'epic', name: f.name }, ...(f.links || [])],
    in_game: playing && sc && sc.logo ? { logo: sc.logo, name: gname } : undefined,
  };
  // Steam's View Profile opens friend.GetCommunityProfileURL() (its menu method is bound when the
  // class is built, so replacing that method didn't take): an Epic friend's is their Epic profile.
  pl.GetCommunityProfileURL = () => 'https://store.epicgames.com/u/' + f.id;
  pl.m_miniProfileDataLoader = {
    m_accountid: aid,
    community_data: cd,
    community_data_ready: true,
    player_level: 0,
    player_level_class: cd.level_class,
    player_badge: undefined,
    profile_background: undefined,
    Reload() {},
    EnsureCommunityDataLoaded() {},
  };
  if (!pl.__epicGameProps) {
    // Defined once per player (Steam may lock a property after reading it); values come from
    // __epicGame, updated above.
    pl.__epicGameProps = true;
    try {
      Object.defineProperty(pl, 'current_game_icon_url', { get: () => (pl.__epicGame ? pl.__epicGame.icon : ''), configurable: false });
      Object.defineProperty(pl, 'current_game_name', { get: () => (pl.__epicGame ? pl.__epicGame.name : ''), configurable: false });
      // The game's own status ("Battle Royale Lobby", an island…) as Steam's rich-presence line.
      Object.defineProperty(pl, 'current_game_rich_presence', { get: () => (pl.__epicGame ? pl.__epicGame.status : ''), configurable: false });
    } catch {
      // regular Steam: not redefinable; the persona's methods answer instead (richPresenceFrom). It
      // logged once per friend at every start (890 lines on the Steam Deck, 2026-12-16).
    }
  }
  // Steam's own party grouping: friends with the same steam_player_group are drawn as one block
  // under the game, with Steam's "+N more" footer from steam_player_group_size. Fortnite gives the
  // match's session id (shared by everyone in that match) and the party size; in the lobby there is
  // no shared id, so the friend is a group of their own and Steam's footer shows the rest.
  if (playing) {
    const rp: [string, string][] = [];
    if (f.status) rp.push(['steam_display', f.status], ['status', f.status]);
    if (f.partySize && f.partySize > 1) {
      rp.push(['steam_player_group', f.session ? 'epic-match:' + f.session : 'epic-party:' + f.id]);
      rp.push(['steam_player_group_size', String(f.partySize)]);
    }
    if (rp.length) ps.m_mapRichPresence = new Map(rp);
  }
  const G = store.FriendGroupStore;
  try {
    if (isNew) {
      // Status first, then Steam sorts the friend into Online / Offline.
      store.m_setFriendAccountIDs.add(aid);
      // Steam's group functions take the account id.
      G.OnFriendAdded(aid);
      // Pinned before: back in the favourites strip.
      try {
        const saved: string[] = JSON.parse(localStorage.getItem('weener.epicFavorites') || '[]');
        const Fv = store.FavoritesStore;
        if (saved.includes(f.id) && !Fv.m_rgFavorites.some((x: any) => x && x.friend === pl)) {
          Fv.m_rgFavorites.push({ friend: pl });
          Fv.m_rgFavorites.sort((a: any, b: any) => saved.indexOf(a.friend.__epicId) - saved.indexOf(b.friend.__epicId));
        }
      } catch {}
    } else if (wasOnline !== ps.is_online) {
      G.OnFriendRemoved(aid);
      G.OnFriendAdded(aid);
    }
    // Steam's game groups: (account, old app, new app); 0 = none, -6 = a non-Steam game.
    const newApp = appOf(ps);
    if (oldApp !== newApp) G.OnFriendGameChanged(aid, oldApp, newApp);
  } catch (e) {
    console.warn('[weener] epic friend group', e);
  }
}

// ---- In Game groups: Steam's component reads Steam's main store directly ----------------------
//
// Steam renders each game group as <ACt group bSingletonGroup bOtherGroups groupDisplayPrefs
// bInOverlay/>, taking the groups from X.FriendStore.FriendGroupStore (Steam's store). Inside the
// Epic window (marked by EpicWindowContext) the first game-group element is replaced by the Epic
// store's game groups and Steam's are dropped. Steam's own window never has the marker.
import { steamReact } from '../steam/modules';
import { useContext, useEffect, useState } from '../h';

let ctx: any = null;
export function epicWindowContext(): any {
  if (!ctx) ctx = steamReact().createContext(false);
  return ctx;
}

const gameGroupWrappers = new WeakMap<any, any>();
function epicGroupsSignature(): string {
  try {
    const G = store && store.FriendGroupStore;
    if (!G) return '';
    const ids = (g: any) => ((g && g.member_list) || []).map((m: any) => m.accountid).join(',');
    return (G.game_groups || []).map((g: any) => g.id + ':' + ids(g)).join(';') + '|' + ids(G.singleton_game_group) + '|' + (partyGroup ? [...partyGroup.m_rgAccountIDMembers].join(',') : '');
  } catch {
    return '';
  }
}
function EpicAwareGameGroup(props: { __orig: any; __props: any; __create: any }) {
  const inEpic = useContext(epicWindowContext());
  const { __orig: Orig, __props: p, __create: create } = props;
  // Steam's in-game section is an observer of Steam's own friends store only, so it never redraws
  // when Epic friends start or stop a game: bo started Fortnite and vanished from the list, in no
  // group (2026-12-10). Redraw when the Epic store's game groups change.
  const [, setTick] = useState(0);
  useEffect(() => {
    if (!inEpic) return;
    let last = epicGroupsSignature();
    const redraw = () => setTick((n: number) => n + 1);
    partyViewListeners.add(redraw);
    const t = setInterval(() => {
      const now = epicGroupsSignature();
      if (now !== last) {
        last = now;
        setTick((n: number) => n + 1);
      }
    }, 1000);
    return () => {
      clearInterval(t);
      partyViewListeners.delete(redraw);
    };
  }, [inEpic]);
  if (!inEpic) return create(Orig, p);
  if (!p.bSingletonGroup) return null; // Steam's per-game groups: not in the Epic window
  const G = store && store.FriendGroupStore;
  if (!G) return null;
  const list: any[] = [];
  // Like Steam: a game gets its own group only with two or more friends in it; a friend alone in a
  // game is listed under "Other Games" (the singleton group) instead. Drawing a one-friend group too
  // listed that friend twice (2026-12-09).
  for (const g of G.game_groups || []) {
    const n = (g && g.member_list && g.member_list.length) || 0;
    if (n < 2) continue;
    list.push(create(Orig, { ...p, group: g, bSingletonGroup: false, bOtherGroups: true, groupDisplayPrefs: G.groupDisplayPrefs }, 'g' + g.id));
  }
  // Your party first, above the games (user, 2026-12-10: "show the party at the top").
  if (partyGroup && partyGroupView) list.unshift(create(partyGroupView.type, { ...partyGroupView.props, group: partyGroup, __weenerTop: true }, 'epic-party'));
  const single = G.singleton_game_group;
  if (single) list.push(create(Orig, { ...p, group: single, bSingletonGroup: true, bOtherGroups: list.length > 0, groupDisplayPrefs: G.groupDisplayPrefs }, 'single'));
  return create(steamReact().Fragment, { children: list });
}

export const epicGameGroupsPatch: JsxPatch = {
  id: 'epic-game-groups',
  apply(type, props, key, create) {
    if (!props || !props.group || !('bSingletonGroup' in props) || !('bOtherGroups' in props) || props.__weener) return;
    let W = gameGroupWrappers.get(type);
    if (!W) {
      W = (pp: any) => EpicAwareGameGroup(pp);
      gameGroupWrappers.set(type, W);
    }
    return create(W, { __orig: type, __props: { ...props, __weener: true }, __create: create }, key);
  },
};

// ---- In-game icon beside a friend: Steam's component only knows Steam games ("N/A") -----------
// The friend row ({friend, …}) provides the friend; the icon component (it has
// OnShowGameIconContextMenu) draws the Epic game's icon for an Epic friend.
let friendCtx: any = null;
function epicFriendContext(): any {
  if (!friendCtx) friendCtx = steamReact().createContext(null);
  return friendCtx;
}

export function platformKind(p: string | null | undefined): '' | 'mobile' | 'psn' | 'xbl' | 'nintendo' {
  const P = String(p || '').toUpperCase();
  if (/^(PSN|PS4|PS5)/.test(P)) return 'psn';
  if (/^(XBL|XB1|XSX|XBOX)/.test(P)) return 'xbl';
  if (/^(SWT|SWITCH|NSW)/.test(P)) return 'nintendo';
  if (/^(IOS|AND)/.test(P)) return 'mobile';
  return '';
}

const PLATFORM_NAMES: Record<string, string> = { psn: 'PlayStation', xbl: 'Xbox', nintendo: 'Nintendo Switch' };
let mobileHint: string | null = null;
function mobileHintText(): string {
  if (mobileHint === null) {
    const lm = (window as any).LocalizationManager;
    mobileHint = String((lm && lm.LocalizeString && lm.LocalizeString('#Platform_Hint_Mobile')) || '');
  }
  return mobileHint;
}

function EpicPlatformIcon(props: { __props: any; __create: any }) {
  const friend: any = useContext(epicFriendContext());
  const kind = friend && friend.__epicPlatform;
  const c = props.__create;
  if (!kind || kind === 'mobile') return c('div', props.__props);
  const logo = platformLogo(c, kind, 13);
  if (!logo) return c('div', props.__props);
  // Steam's own platform element (classes, place, title tooltip), the console's logo inside.
  // (the phone's own offsets suit the phone drawing; a logo is centred in the same 16px box with
  // Steam's usual gap, like its other platform icons)
  return c('div', {
    ...props.__props,
    title: PLATFORM_NAMES[kind] || kind,
    style: { ...(props.__props.style || {}), display: 'flex', alignItems: 'center', justifyContent: 'center', marginTop: 0, marginInlineStart: '4px', opacity: 0.8 },
    children: logo,
  });
}
const platformIconWrapper = (pp: any) => EpicPlatformIcon(pp);

export const epicPlatformIconPatch: JsxPatch = {
  id: 'epic-platform-icon',
  hosts: true,
  apply(type, props, key, create) {
    if (type !== 'div' || !props || props.__weenerPlat || !props.title) return;
    const hint = mobileHintText();
    if (!hint || props.title !== hint) return;
    return create(platformIconWrapper, { __props: { ...props, __weenerPlat: undefined }, __create: create }, key);
  },
};

/**
 * Big Picture's friend-message toast for an Epic friend (messages and party invites; user, 2026-12-12:
 * "in the big picture overlay with the big picture styling and platform icons", 2026-12-14: "start
 * with that"): Epic's logo where Steam draws its chat icon, right before the name, and the platform
 * they're on when it isn't a PC (PlayStation, Xbox, Switch, phone), as in the friends list. Steam's
 * toast component is found by what it takes, `{ steamID, bodySuffixToken:
 * "#Notification_FriendMessage_RollupCount" }` (only Big Picture's toast passes that token with a
 * steamID; the same on regular and beta Steam).
 */
export const epicToastPlatformPatch: JsxPatch = {
  id: 'epic-toast-platform',
  apply(type, props, key, create) {
    if (!props || props.__weenerToast || props.bodySuffixToken !== '#Notification_FriendMessage_RollupCount' || !props.steamID) return;
    let aid: number | undefined;
    try {
      const s = props.steamID;
      aid = typeof s.GetAccountID === 'function' ? s.GetAccountID() : undefined;
    } catch {}
    const pl: any = aid !== undefined ? byAccount.get(Number(aid)) : undefined;
    if (!pl || !pl.__epicId) return;
    return create(type, { ...props, icon: epicNotificationIcon(pl, create), __weenerToast: true }, key);
  },
};

/**
 * The icon in Steam's slot before an Epic friend's name in Big Picture's notifications. The slot holds
 * one icon (a second one ran into the name). On a console or phone only that platform's logo (user,
 * 2026-12-14: "always show the ps, xbox, switch, or phone icon since steam is not in consoles so it
 * makes sense not to show egs but rather platform icon only"); on a PC Epic's logo.
 */
function epicNotificationIcon(pl: any, create: (t: any, p: any, k?: any) => any) {
  const kind = String(pl.__epicPlatform || '');
  const main = kind === 'mobile' ? phoneLogo(create, 16, 'phone') : kind ? platformLogo(create, kind, 16, 'platform') : null;
  return create('span', {
    title: main ? PLATFORM_NAMES[kind] || (kind === 'mobile' ? t('friends.platform.phone') : kind) : 'Epic Games',
    style: { display: 'inline-block', width: 16, height: 16, opacity: 0.9 },
    children: main || platformLogo(create, 'epic', 16, 'epic'),
  });
}

/**
 * Big Picture's Quick Access → Notifications row for an Epic friend's messages: the same icon as the
 * toast where Steam puts its chat icon (PC2, 2026-12-14: the rows showed Steam's chat icon while the
 * toasts had the platform). Steam's row is found by what it takes, `{ location, steamID, count,
 * bNewIndicator, children: [<header { icon, title, location, timestamp }>, body] }`.
 */
export const epicNotificationRowPatch: JsxPatch = {
  id: 'epic-notification-row',
  apply(type, props, key, create) {
    if (!props || props.__weenerNoteRow || !props.steamID || !('bNewIndicator' in props) || !('count' in props) || !Array.isArray(props.children)) return;
    let aid: number | undefined;
    try {
      const s = props.steamID;
      aid = typeof s.GetAccountID === 'function' ? s.GetAccountID() : undefined;
    } catch {}
    const pl: any = aid !== undefined ? byAccount.get(Number(aid)) : undefined;
    if (!pl || !pl.__epicId) return;
    const React = steamReact();
    const [head, ...rest] = props.children;
    if (!React || !head || !head.props || !('icon' in head.props) || !('title' in head.props)) return;
    const children = [React.cloneElement(head, { icon: epicNotificationIcon(pl, create) }), ...rest];
    return create(type, { ...props, children, __weenerNoteRow: true }, key);
  },
};

/** Testing only (`__weener.testEpicToast`): shows an Epic friend on `kind` for 15 s. */
export function testEpicPlatform(epicId: string, kind: string) {
  const pl: any = byAccount.get(fakeAccountId(epicId));
  if (!pl) return;
  const before = pl.__epicPlatform;
  pl.__epicPlatform = kind;
  setTimeout(() => (pl.__epicPlatform = before), 15000);
}

/** A phone outline, for friends on Epic's mobile apps (Steam's own phone icon isn't exported). */
function phoneLogo(create: (t: any, p: any, k?: any) => any, size: number, key?: string) {
  return create('svg', { viewBox: '0 0 24 24', width: size, height: size, fill: 'none', stroke: '#ffffff', strokeWidth: 2, role: 'img', style: { display: 'block' }, children: [create('rect', { key: 'r', x: 6, y: 2, width: 12, height: 20, rx: 2.5 }), create('line', { key: 'l', x1: 10.5, y1: 18.5, x2: 13.5, y2: 18.5 })] }, key);
}

export const epicFriendRowPatch: JsxPatch = {
  id: 'epic-friend-row',
  apply(type, props, key, create) {
    if (!props || props.__weenerRow || !props.friend || !props.friend.__epicId) return;
    // Steam's friend menu also takes { friend }: left to the menu patch.
    if (typeof type === 'function' && type.prototype && typeof type.prototype.ShowFriendProfile === 'function') return;
    return create(epicFriendContext().Provider, { value: props.friend, children: create(type, { ...props, __weenerRow: true }) }, key);
  },
};

function EpicGameIcon(props: { __orig: any; __props: any; __create: any }) {
  const friend: any = useContext(epicFriendContext());
  const g = friend && friend.__epicGame;
  if (!g || !g.icon) return props.__create(props.__orig, props.__props);
  return props.__create('div', { className: 'FriendInGameIcon', children: props.__create('img', { className: 'gameIcon', alt: '', src: g.icon }) });
}
const iconWrapper = (pp: any) => EpicGameIcon(pp);

export const epicGameIconPatch: JsxPatch = {
  id: 'epic-game-icon',
  apply(type, props, key, create) {
    if (!props || props.__weenerIcon || typeof type !== 'function' || !type.prototype || typeof type.prototype.OnShowGameIconContextMenu !== 'function') return;
    return create(iconWrapper, { __orig: type, __props: { ...props, __weenerIcon: true }, __create: create }, key);
  },
};


/** The level circle's class Steam uses (from a real friend's hover data), for the platform rows. */
function steamLevelClass(): string {
  try {
    const f = (window as any).friendStore.m_FriendsUIFriendStore.all_friends.find((x: any) => x.m_miniProfileDataLoader && x.m_miniProfileDataLoader.community_data && x.m_miniProfileDataLoader.community_data.level_class);
    if (f) return String(f.m_miniProfileDataLoader.community_data.level_class).replace(/lvl_d+/, 'lvl_0');
  } catch {}
  return 'friendPlayerLevel lvl_0';
}

const PLATFORM: Record<string, [string, string]> = {
  epic: ['EG', 'Epic Games'],
  psn: ['PS', 'PlayStation'],
  xbl: ['XB', 'Xbox'],
  nintendo: ['NS', 'Nintendo'],
  steam: ['ST', 'Steam'],
};

/**
 * The hover card's "Steam Level" row (its component's text names #Hover_SteamLevel): for an Epic
 * friend, one row per linked platform instead, made from Steam's own row (same classes), with the
 * platform where the level is and "Platform: name" where "Steam Level" is.
 */
const levelTypes = new WeakSet<any>();
export const epicHoverLevelPatch: JsxPatch = {
  id: 'epic-hover-level',
  apply(type, props, key, create) {
    const cd = props && props.community_data;
    if (!cd || !cd.__epic || typeof type !== 'function' || !type.prototype || !type.prototype.render) return;
    // (render itself is wrapped by Steam's observer; the class source still names the token)
    if (!levelTypes.has(type)) {
      if (!String(type).includes('#Hover_SteamLevel')) return;
      levelTypes.add(type);
    }
    // The Epic row would repeat the name shown above it: linked platforms only.
    const rows = (cd.links || []).filter((l: any) => String(l && l.type).toLowerCase() !== 'epic').map((l: any, i: number) => {
      const [abbr, label] = PLATFORM[String(l.type).toLowerCase()] || [String(l.type).slice(0, 2).toUpperCase(), String(l.type)];
      let row: any;
      try {
        // Where Steam shows the level number: the platform (Epic's logo for the Epic row).
        // Steam centres the level number as text (line-height): the logo sits on that line the same
        // way, centred in the circle, in the number's colour.
        const logo = platformLogo(create, String(l.type), 15);
        const mark = logo
          ? create('span', { style: { display: 'inline-flex', alignItems: 'center', justifyContent: 'center', width: '100%', height: '100%', verticalAlign: 'middle', opacity: 0.85 }, children: logo })
          : abbr;
        row = type.prototype.render.call({ props: { ...props, community_data: { ...cd, level: mark } } });
      } catch {
        return null;
      }
      return swapLabel(row, label + (l.name ? ': ' + l.name : ''), create, 'p' + i);
    });
    return create(steamReact().Fragment, { children: rows }, key);
  },
};

let levelText: string | null = null;
function steamLevelText(): string {
  if (levelText === null) {
    const lm = (window as any).LocalizationManager;
    levelText = String((lm && lm.LocalizeString && lm.LocalizeString('#Hover_SteamLevel')) || 'Steam Level').trim();
  }
  return levelText;
}

/** Copies a rendered row, replacing its "Steam Level " text with `label`. */
function swapLabel(el: any, label: string, create: any, key?: string): any {
  if (typeof el === 'string') {
    const steam = steamLevelText();
    return el.trim() && (el.trim() === steam || /s$/.test(el)) ? label : el;
  }
  if (!el || typeof el !== 'object' || !el.props) return el;
  const kids = el.props.children;
  const next = Array.isArray(kids) ? kids.map((k: any) => swapLabel(k, label, create)) : swapLabel(kids, label, create);
  return create(el.type, { ...el.props, children: next }, key !== undefined ? key : el.key);
}

/**
 * Your own row at the top of the Epic window: in game (Steam's green, the game and its status,
 * e.g. "Fortnite" / "In Lobby") while your account plays here or on another device.
 */
export function updateEpicSelf(game: { product?: string | null; status?: string | null } | null) {
  const self = store && store.m_self;
  if (!self) return;
  const ps = self.m_persona;
  const sc = game ? shortcutFor(game.product || '') : null;
  const name = game ? (sc ? sc.title : game.product || '') : '';
  const stamp = JSON.stringify([name, game && game.status]);
  if (self.__epicSelfStamp === stamp) return;
  self.__epicSelfStamp = stamp;
  self.__epicGame = { icon: sc && sc.icon ? sc.icon : '', name, status: game ? game.status || '' : '' };
  richPresenceFrom(self);
  if (!self.__epicGameProps) {
    self.__epicGameProps = true;
    try {
      Object.defineProperty(self, 'current_game_name', { get: () => self.__epicGame.name, configurable: false });
      Object.defineProperty(self, 'current_game_rich_presence', { get: () => self.__epicGame.status, configurable: false });
      Object.defineProperty(self, 'current_game_icon_url', { get: () => self.__epicGame.icon, configurable: false });
    } catch {}
  }
  ps.m_unGamePlayedAppID = 0;
  ps.m_gameid = game ? (sc ? sc.gameid : '1') : '0';
  ps.m_strGameExtraInfo = name;
}


/** Steam reads the rich-presence line (e.g. a Fortnite mode or island) from the persona. */
function richPresenceFrom(player: any) {
  const ps = player.m_persona;
  if (ps.__weenerRich) return;
  ps.__weenerRich = true;
  ps.HasCurrentGameRichPresence = () => !!(player.__epicGame && player.__epicGame.status);
  ps.GetCurrentGameRichPresence = () => (player.__epicGame ? player.__epicGame.status : '');
  // The game's name and icon the same way. Regular Steam (webpack, 2026-12-16 on the Steam Deck) makes
  // the player's current_game_* MobX computeds that can't be redefined, and they read these persona
  // methods; the beta's can be redefined (below, in the callers). Reading the persona's game fields
  // keeps Steam's computeds following a change of game.
  ps.GetCurrentGameName = () => (void ps.m_gameid, void ps.m_strGameExtraInfo, player.__epicGame ? player.__epicGame.name : '');
  ps.GetCurrentGameIconURL = () => (void ps.m_gameid, void ps.m_strGameExtraInfo, player.__epicGame ? player.__epicGame.icon : '');
}

// Steam's chat code asks which stand-in ids are Epic friends (and who "you" is in them).
setEpicResolver((id: number) => {
  const pl = byAccount.get(Number(id));
  if (!pl || !pl.__epicId || (store && pl === store.m_self)) return null;
  return { epicId: pl.__epicId, self: () => store && store.m_self };
});

/**
 * Switching Epic accounts: the Epic window starts fresh (a new store for the new account's friends;
 * the old account's players stay out of Steam's lookups).
 */
/** Epic friends the Epic store has now (the active account's), and whether it has any yet. */
export function knownEpicFriend(epicId: string): boolean {
  return players.has(epicId);
}
export function epicFriendsLoaded(): boolean {
  return players.size > 0;
}

export function resetEpicFriends() {
  if (!store) return;
  for (const [aid] of byAccount) byAccount.delete(aid);
  players.clear();
  store = null;
}

/**
 * A stand-in Steam player for an Epic account that isn't your friend (only Steam's lookups know
 * it: name and picture for its message toast and chat tab, not in the friends list).
 */
export function ensureEpicStranger(epicId: string, name: string): number {
  const aid = fakeAccountId(epicId);
  if (byAccount.has(aid) || !store) return aid;
  patchLookup();
  const pl = store.GetPlayer(aid);
  pl.__epicId = epicId;
  const ps = pl.m_persona;
  ps.m_strPlayerName = name;
  ps.m_bNameInitialized = true;
  ps.m_bInitialized = true;
  ps.m_bStatusInitialized = true;
  ps.m_ePersonaState = 1;
  byAccount.set(aid, pl);
  return aid;
}

/**
 * Steam's other hover card (chat windows, mini profiles) gets its own data loader, which would ask
 * Steam's community site about the stand-in id ("Steam Level 0"): an Epic friend's card uses the
 * Epic data (linked platforms, game art) instead.
 */
export const epicHoverLoaderPatch: JsxPatch = {
  id: 'epic-hover-loader',
  apply(type, props, key, create) {
    if (!props || props.__weenerLoader || !props.data_loader || !props.persona || !props.persona.m_steamid) return;
    let aid: number | undefined;
    try {
      aid = props.persona.m_steamid.GetAccountID();
    } catch {}
    const pl = aid !== undefined ? byAccount.get(Number(aid)) : undefined;
    if (!pl || !pl.m_miniProfileDataLoader) return;
    return create(type, { ...props, data_loader: pl.m_miniProfileDataLoader, __weenerLoader: true }, key);
  },
};

/** A Fortnite invite from `epicId`: into their Epic tab in Steam's chat (as Steam's invite block). */
export function epicInviteToChat(epicId: string, name: string, partyId: string) {
  const aid = fakeAccountId(epicId);
  if (!byAccount.has(aid)) ensureEpicStranger(epicId, name);
  const fc = prepareEpicChat(aid, epicId, () => store && store.m_self, '');
  addInviteToChat(aid, fc, partyId);
}

// ---- Steam's friend menu for an Epic friend (user, 2026-12-08: 1:1 with Steam's) -----------------
// Steam's own menu, with Steam-only items left out (voice chat, games to play together, trading,
// report) and View Profile opening the Epic profile. The menu element is created just before its
// items, so the last created friend menu says whether the items belong to an Epic friend.

let menuForEpic = false;
let menuFriendEpicId = '';
let inParty = false;
/** Whether you're in an Epic party now (the menu offers "Invite to Party"). */
export function setInEpicParty(v: boolean) {
  inParty = v;
}
const HIDDEN_TOKENS = ['#Friend_Menu_BlockIncomingInvite', '#Friend_Menu_StartVoiceChat', '#Friend_Menu_StopVoiceChat', '#Chat_Actions_InviteFriend_VoiceChat', '#Friend_Menu_GamesToPlayTogether', '#FriendMenu_Trading', '#Chat_Actions_Report'];
let hiddenLabels: Set<string> | null = null;
function hidden(): Set<string> {
  if (!hiddenLabels) {
    const lm = (window as any).LocalizationManager;
    hiddenLabels = new Set(HIDDEN_TOKENS.map((t) => (lm && lm.LocalizeString ? lm.LocalizeString(t) : t)).filter((x: any) => typeof x === 'string' && !x.startsWith('#')));
  }
  return hiddenLabels;
}
const patchedMenus = new WeakSet<any>();
function sendMessageLabel(): string {
  const lm = (window as any).LocalizationManager;
  return (lm && lm.LocalizeString && lm.LocalizeString('#Friend_Menu_SendMessage')) || 'Send Message';
}
const Nothing = () => null;

export const epicFriendMenuPatch: JsxPatch = {
  id: 'epic-friend-menu',
  apply(type, props, key, create) {
    if (typeof type === 'function' && type.prototype && typeof type.prototype.ShowFriendProfile === 'function' && typeof type.prototype.ShowFriendFiltereredLibrary === 'function' && props && props.friend) {
      menuForEpic = !!props.friend.__epicId;
      menuFriendEpicId = props.friend.__epicId || '';
      if (!patchedMenus.has(type)) {
        patchedMenus.add(type);
        const orig = type.prototype.ShowFriendProfile;
        type.prototype.ShowFriendProfile = function (this: any, ...args: any[]) {
          const f = this.props && this.props.friend;
          if (f && f.__epicId) return openInSteamBrowser('https://store.epicgames.com/u/' + f.__epicId);
          return orig.apply(this, args);
        };
        // Steam's accept (InviteFriend) / ignore-or-remove (RemoveFriend) for an Epic person: Epic.
        const route = (name: string, rpc: string) => {
          const o = type.prototype[name];
          if (typeof o !== 'function') return;
          type.prototype[name] = function (this: any, ...args: any[]) {
            const f = this.props && this.props.friend;
            if (f && f.__epicId) return call(rpc, { id: f.__epicId }).catch((e: any) => console.warn('[weener] ' + rpc, e));
            return o.apply(this, args);
          };
        };
        route('InviteFriend', 'social.addFriend');
        route('RemoveFriend', 'social.removeFriend');
      }
      return;
    }
    if (!menuForEpic || !props || !('onSelected' in props || 'label' in props)) return;
    const label = typeof props.label === 'string' ? props.label : typeof props.children === 'string' ? props.children : Array.isArray(props.children) ? props.children.find((c: any) => typeof c === 'string') : undefined;
    if (label && hidden().has(label)) return create(Nothing, {}, key);
    // Epic's own item, right after Send Message (Steam's menu item component and look).
    // Epic's party items first, then Send Message (as Epic's menu orders them), in Steam's look.
    if (label && 'onSelected' in props && label === sendMessageLabel() && !props.__weenerParty) {
      const id = menuFriendEpicId;
      const item = (k: string, text: string, rpc: string) => create(type, { onSelected: () => call(rpc, { id }).then(() => rpc === 'social.inviteToParty' && noteInviteSent(id)).catch((e: any) => console.warn('[weener] ' + rpc, e)), children: text, __weenerParty: true }, k);
      // Leave Party (user, 2026-12-10) on the party's own rows: its members and Party Chat.
      const partyChat = id.startsWith('party:');
      const inThisParty = partyChat || partyMemberIds.has(id);
      return create(steamReact().Fragment, {
        children: [
          !partyChat && !partyMemberIds.has(id) && item('invite', t('friends.party.invite'), 'social.inviteToParty'),
          !partyChat && !partyMemberIds.has(id) && item('ask', t('friends.party.ask'), 'social.askToJoin'),
          inThisParty && item('leave', t('friends.party.leave'), 'social.leaveParty'),
          create(type, { ...props, __weenerParty: true }, 'send'),
        ].filter(Boolean),
      }, key);
    }
  },
};

/** Your status in the Epic window's header: Epic's real connection (offline when disconnected). */
export function setEpicSelfState(state: number) {
  const self = store && store.m_self;
  if (!self) return;
  if (self.m_persona.m_ePersonaState !== state) self.m_persona.m_ePersonaState = state;
  store.m_eUserPersonaState = state;
}

// ---- Your Epic party as a group in the Epic window (Steam's own category group) -------------------
const PARTY_GROUP_ID = -910; // a group id Steam never uses

/** A stand-in player for the party's chat ("Party Chat", Fortnite's icon), opening the party tab. */
function partyChatPlayer(partyId: string): number {
  const key = 'party:' + partyId;
  const aid = ensureEpicStranger(key, t('friends.party.chat'));
  const pl = byAccount.get(aid);
  if (pl && !pl.__partyChat) {
    pl.__partyChat = true;
    pl.m_eFriendRelationship = 3;
    pl.m_persona.m_ePersonaState = 1;
    try {
      const fn = (window as any).appInfoStore && (window as any).appInfoStore.GetAppInfo;
      const g = allEpicGames().find((x) => x.appName === 'Fortnite');
      const info = g && fn ? (window as any).appInfoStore.GetAppInfo(g.appId) : null;
      if (info && info.icon_url) setPicture(pl.m_persona, info.icon_url);
    } catch {}
    pl.OpenChatDialog = (ctx?: any) => openEpicChatIn(key, ctx);
  }
  return aid;
}
let partyGroup: any = null;
/** Epic ids of the other members of your party (their menu offers Leave Party). */
const partyMemberIds = new Set<string>();
/** Steam's category-group component and its props, learned when Steam draws the party group among
 * the categories; the party is then drawn at the top of the list instead (user, 2026-12-10). */
let partyGroupView: { type: any; props: any } | null = null;
const partyViewListeners = new Set<() => void>();
export const epicPartyTopPatch: JsxPatch = {
  id: 'epic-party-top',
  apply(type, props, key, create) {
    if (!partyGroup || !props || props.group !== partyGroup || props.__weenerTop || typeof type !== 'function') return;
    // The top spot is inside Steam's in-game section, which Steam leaves out when in-game friends
    // aren't categorized by game: the party then stays where Steam puts it.
    const X = (window as any).g_FriendsUIApp;
    if (!(X && X.SettingsStore && X.SettingsStore.FriendsSettings && X.SettingsStore.FriendsSettings.bCategorizeInGameFriendsByGame)) return;
    const fresh = !partyGroupView;
    const { group: _g, ...rest } = props;
    partyGroupView = { type, props: rest };
    if (fresh) partyViewListeners.forEach((cb) => cb());
    return create(Nothing, {}, key);
  },
};

/** Shows your current Epic party's other members as Steam's category group "Fortnite Party". */
export function setEpicParty(party: { id: string; members: Array<{ id: string; name?: string | null; me?: boolean }> } | null) {
  if (!store) return;
  const G = store.FriendGroupStore;
  const map = G && G.m_mapGroups;
  if (!map) return;
  const others = party && Array.isArray(party.members) ? party.members.filter((m) => !m.me) : [];
  partyMemberIds.clear();
  for (const m of others) partyMemberIds.add(m.id);
  if (!others.length) {
    if (partyGroup) map.delete(PARTY_GROUP_ID);
    partyGroup = null;
    return;
  }
  if (!partyGroup) {
    // Steam's own category class, from one of your Steam categories (or the online group's base).
    const main = (window as any).friendStore.m_FriendsUIFriendStore.FriendGroupStore;
    const sample = (main.user_groups && main.user_groups[0]) || main.m_groupAllFriends;
    const C = sample.constructor;
    partyGroup = new C(t('friends.party.group'), PARTY_GROUP_ID);
    partyGroup.m_bModifiable = false;
    partyGroup.m_bAcceptsGroupRemovals = false;
    map.set(PARTY_GROUP_ID, partyGroup);
  }
  const want = new Set(others.map((m) => (byAccount.has(fakeAccountId(m.id)) ? fakeAccountId(m.id) : ensureEpicStranger(m.id, m.name || t('friends.name.player')))));
  // "Party Chat" as the group's first row: opens the party conversation in Steam's chat window.
  if (party) want.add(partyChatPlayer(party.id));
  for (const aid of [...partyGroup.m_rgAccountIDMembers]) if (!want.has(aid)) partyGroup.RemoveMember(aid);
  for (const aid of want) if (!partyGroup.HasMember(aid)) partyGroup.AddMember(aid);
}

/**
 * Steam's status menu in the Epic window: "Edit Profile Name" opens Epic's account page (where Epic
 * names are changed) instead of Steam's name editor.
 */
const patchedStatusMenus = new WeakSet<any>();
export const epicStatusMenuPatch: JsxPatch = {
  id: 'epic-status-menu',
  apply(type) {
    if (typeof type !== 'function' || !type.prototype || patchedStatusMenus.has(type)) return;
    if (typeof type.prototype.EditName !== 'function' || typeof type.prototype.SetUserInvisible !== 'function') return;
    patchedStatusMenus.add(type);
    const orig = type.prototype.EditName;
    type.prototype.EditName = function (this: any, ...args: any[]) {
      if (isEpicWindowActive()) return openInSteamBrowser('https://accounts.epicgames.com/account/personal');
      return orig.apply(this, args);
    };
    // The ticked state: Steam reads its own store's self (your Steam status). In the Epic window the
    // menu draws against a read-only view of self with your Epic status (the menu's choices already
    // go to Epic); Steam's own objects are never changed.
    const origRender = type.prototype.render;
    type.prototype.render = function (this: any, ...args: any[]) {
      const fs = (window as any).g_FriendsUIApp && (window as any).g_FriendsUIApp.FriendStore;
      const epicSelf = store && store.m_self;
      // (Only while `self` is Steam's getter on the store's class: an own property is never replaced.)
      if (!isEpicWindowActive() || !fs || !epicSelf || !fs.self || Object.getOwnPropertyDescriptor(fs, 'self')) return origRender.apply(this, args);
      const real = fs.self;
      const persona = Object.create(real.persona, { m_ePersonaState: { value: epicSelf.persona ? epicSelf.persona.m_ePersonaState : 1 } });
      const view = Object.create(real, { persona: { value: persona } });
      Object.defineProperty(fs, 'self', { value: view, configurable: true });
      try {
        return origRender.apply(this, args);
      } finally {
        delete fs.self;
      }
    };
  },
};

// ---- Epic friend requests, as Steam's own (user, 2026-12-09: "like steam … 1:1") -------------
// Requests to you go in the Epic store's own incoming-invites group (relationship 2), the ones you
// sent in its outgoing group (4). Steam's Friends List draws them its own way: the requests button
// beside search (with the Epic counts, below), the requests view with Accept / Ignore / Block and
// Cancel invite, which go to Epic (routeFriendRequests).
/** Mutual friends of Epic requests, as Steam keeps its own (steamid64 → account ids). */
const epicMutual = new Map<string, Set<number>>();
let mutualHooked = false;
/** Steam's request row reads "N mutual friends" from Steam's main store (its incoming-invites
 *  group); Epic requests' entries are added there, and kept when Steam replaces its own. */
function applyEpicMutual() {
  try {
    const g = (window as any).friendStore.m_FriendsUIFriendStore.FriendGroupStore.incoming_invites_group;
    if (!g || !g.map_steamid_to_mutual_friends) return;
    if (!mutualHooked && typeof g.SetMutualFriends === 'function') {
      mutualHooked = true;
      const orig = g.SetMutualFriends;
      g.SetMutualFriends = function (this: any, m: any) {
        const r = orig.call(this, m);
        try {
          applyEpicMutual();
        } catch {}
        return r;
      };
    }
    const m = g.map_steamid_to_mutual_friends;
    for (const [k, v] of epicMutual) if (!m.has(k) || m.get(k).size !== v.size) m.set(k, v);
  } catch {}
}

function syncInviteGroup(group: any, list: Array<{ id: string; name: string }>, relationship: number) {
  if (!group) return;
  const want = new Set<number>();
  for (const r of list) {
    const aid = ensureEpicStranger(r.id, r.name);
    const pl = byAccount.get(aid);
    if (pl) {
      pl.m_eFriendRelationship = relationship;
      pl.__epicRequest = true;
    }
    want.add(aid);
  }
  for (const aid of [...(group.m_rgAccountIDMembers || [])]) if (!want.has(aid)) group.RemoveMember(aid);
  for (const aid of want) if (!group.HasMember(aid)) group.AddMember(aid);
}

let requestCounts = { incoming: 0, outgoing: 0 };
export function setEpicRequests(incoming: Array<{ id: string; name: string; mutual?: string[] }>, outgoing: Array<{ id: string; name: string }> = []) {
  if (!store) return;
  const G = store.FriendGroupStore;
  if (!G) return;
  syncInviteGroup(G.m_groupIncomingInvites, incoming, 2);
  syncInviteGroup(G.m_groupOutgoingInvites, outgoing, 4);
  requestCounts = { incoming: incoming.length, outgoing: outgoing.length };
  epicMutual.clear();
  for (const r of incoming) {
    const ids = (r.mutual || []).map((m) => fakeAccountId(m)).filter((aid) => byAccount.has(aid));
    // None: left out, so Steam's own "No mutual friends" shows.
    if (ids.length) epicMutual.set(String(76561197960265728n + BigInt(fakeAccountId(r.id))), new Set(ids));
  }
  applyEpicMutual();
  try {
    const own = G.m_groupIncomingInvites && G.m_groupIncomingInvites.map_steamid_to_mutual_friends;
    if (own) for (const [k, v] of epicMutual) own.set(k, v);
  } catch {}
  for (const cb of requestListeners) cb();
}
const requestListeners = new Set<() => void>();

/** Steam's requests button (its friend-request icon, copied exactly) with the Epic counts. Steam's
 *  own reads Steam's counts from Steam's store. */
function EpicRequestButton(props: { __orig: any; __props: any; __create: any }) {
  const inEpic = useContext(epicWindowContext());
  const { __orig: Orig, __props: p, __create: create } = props;
  const R = steamReact();
  const [, bump] = R.useState(0);
  R.useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    requestListeners.add(cb);
    return () => void requestListeners.delete(cb);
  }, []);
  const any = requestCounts.incoming > 0 || requestCounts.outgoing > 0;
  R.useEffect(() => {
    if (inEpic && !any && p.bViewingIncomingInvites) p.fnToggleViewingIncomingInvites();
  }, [inEpic, any, p.bViewingIncomingInvites]);
  if (!inEpic) return create(Orig, p);
  if (!any) return null;
  const d = requestCounts.incoming;
  let cls = 'friendRequestButton';
  if (p.bViewingIncomingInvites) cls += ' friendRequestViewActive';
  if (requestCounts.outgoing > 0 && d === 0) cls += ' friendRequestOutgoingOnly';
  const L = (window as any).LocalizationManager;
  const tip = String((L && L.m_mapTokens instanceof Map && L.m_mapTokens.get('#Tooltip_FriendRequest')) || '').replace(/%1\$s/g, String(d));
  const svg = (t: string, pr: any) => create(t, pr);
  const icon = svg('svg', {
    version: '1.1', id: 'Layer_4', xmlns: 'http://www.w3.org/2000/svg', className: 'SVGIcon_Button SVGIcon_FriendRequest', x: '0px', y: '0px', width: '256px', height: '256px', viewBox: '0 0 256 256',
    children: [
      svg('g', { key: 'h', className: 'friendHead', transform: 'matrix(1.34048,0,0,1.34048,-10.0942,-5.50445)', children: svg('circle', { cx: '85.923', cy: '47.419', r: '33.526' }) }),
      svg('path', { key: 'b', className: 'friendBody', d: 'M100.353,170.882c0-23.589,10.397-44.736,26.842-59.152c-3.352-0.423-6.773-0.649-10.257-0.649H94.231\tc-39.775,0-56.481,28.271-56.481,63.099v41.88c0,0-0.3,16.369,35.917,21.813c36.217,5.444,73.651,5,73.651,5 C119.666,230.681,100.353,203.044,100.353,170.882z' }),
      svg('path', { key: 'f', className: 'friendBodyFull', d: 'M176.504,217.922v-42.624c0-35.443-17.002-64.217-57.483-64.217H106.96h-1.017H94.898 c-40.48,0.001-57.484,28.774-57.484,64.217v42.624c0,0,0,22.197,69.544,22.197C177.521,240.121,176.504,217.922,176.504,217.922z' }),
      svg('path', { key: 'a', className: 'friendArm', d: 'M18.167,63.833c6.53-0.734,39.348,39.127,50.007,47.647s21.327,16.686,15.16,25.353s-20.646,16.74-36.167,2.5 S-1.349,90.532,0,85.333S8.599,64.909,18.167,63.833z' }),
      svg('path', { key: 'r', className: 'redCircle', d: 'M178.51,103.892c-36.998,0-66.99,29.992-66.99,66.99s29.994,66.99,66.99,66.99c36.997,0,66.99-29.992,66.99-66.99 S215.508,103.892,178.51,103.892z' }),
    ],
  });
  return create('div', { className: cls, onClick: p.fnToggleViewingIncomingInvites, title: tip, children: [icon, d > 0 ? create('div', { key: 'n', className: 'requestsNumber', children: d }) : null] });
}
const requestButtonWrappers = new WeakMap<any, any>();
export const epicRequestButtonPatch: JsxPatch = {
  id: 'epic-request-button',
  apply(type, props, key, create) {
    if (!props || props.__weener || !('fnToggleViewingIncomingInvites' in props) || !('bViewingIncomingInvites' in props)) return;
    let W = requestButtonWrappers.get(type);
    if (!W) {
      W = (pp: any) => EpicRequestButton(pp);
      requestButtonWrappers.set(type, W);
    }
    return create(W, { __orig: type, __props: { ...props, __weener: true }, __create: create }, key);
  },
};

/** The Epic window's "Add a friend" (Steam's link to its web page) opens the Epic add dialog. */
let addFriendOpener: (() => void) | null = null;
export function setAddFriendOpener(fn: () => void) {
  addFriendOpener = fn;
}
function AddFriendLink(props: any) {
  const inEpic = useContext(epicWindowContext());
  const { __create: create, ...rest } = props;
  if (!inEpic) return create('a', rest);
  return create('a', { ...rest, href: undefined, onClick: (e: any) => (e.preventDefault(), addFriendOpener && addFriendOpener()) });
}
export const epicAddFriendPatch: JsxPatch = {
  id: 'epic-add-friend',
  hosts: true,
  apply(type, props, key, create) {
    if (type !== 'a' || !props || typeof props.href !== 'string' || !/\/friends\/add\/?$/.test(props.href)) return;
    return create(AddFriendLink, { ...props, __create: create }, key);
  },
};

setSenderResolver((epicId: string) => (byAccount.has(fakeAccountId(epicId)) ? fakeAccountId(epicId) : ensureEpicStranger(epicId, t('friends.name.player'))));

/** Epic's own Do Not Disturb (kept on this PC; epicd publishes Epic's "dnd" status). */
export function epicDnd(): boolean {
  try {
    return localStorage.getItem('weener.epicDnd') === '1';
  } catch {
    return false;
  }
}
export function setEpicDnd(v: boolean) {
  try {
    localStorage.setItem('weener.epicDnd', v ? '1' : '0');
  } catch {}
  call('social.dnd', { on: v }).catch(() => {});
}
setTimeout(() => call('social.dnd', { on: epicDnd() }).catch(() => {}), 3000);
setEpicDndReader(epicDnd);
