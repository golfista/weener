// Epic friends in Big Picture (user, 2026-12-08: "start working on big picture, being steam native").
//
// On the desktop the Epic friends are a second window made of Steam's own Friends List. Big Picture
// has no second window; its friends live in the Quick Access menu's Friends tab, which is Steam's
// own friends panel drawing Steam's list component (`{ bQuickAccess, friends, chats, browserContext }`)
// with Steam's friends store. weener adds a tab of the same kind right after it, "Epic Friends" with
// the Epic logo, whose panel is Steam's own friends panel again, drawn inside the Epic window marker
// (EpicWindowContext): there Steam's list is given the Epic friends store instead, exactly as the
// desktop Epic window does. While that tab is open weener counts as "in the Epic window" (status
// menu, Do Not Disturb, presence go to Epic, never to Steam).

import type { JsxPatch } from '../steam/jsxhook';
import { epicChatsView, epicWindowContext, isEpicStandInId, isOpeningEpicChat, setEpicWindowActive } from './steamFriendsList';
import { epicLogo } from './logo';
import { steamReact } from '../steam/modules';
import { useContext, useEffect } from '../h';

/** The Epic Friends tab's key (Steam's own tabs are 0–8). */
const EPIC_TAB = 103;
/** Steam's Quick Access Friends tab. */
const STEAM_FRIENDS_TAB = 3;

/** Whether Big Picture's Quick Access menu has the Epic tab chosen. */
function epicTabSelected(): boolean {
  try {
    const w = (window as any).SteamUIStore && (window as any).SteamUIStore.WindowStore && (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
    return !!(w && w.MenuStore && w.MenuStore.GetQuickAccessTab() === EPIC_TAB);
  } catch {
    return false;
  }
}

function epicStore(): any {
  return (window as any).__weenerEpicStore || null;
}

// ---- Each tab keeps its own place (user, 2026-12-08: "very inconsistent movement wise") ---------
// Steam's friends panel keeps its L1/R1 sub-tab (Favorites / Friends / Groups / Chats) in one
// store field and shows the active tab of the window's one chat tab set. The Epic tab uses the
// same panel, so on entering it Steam's values are put aside and the Epic tab's own come back
// (its own sub-tab, an Epic conversation), and the other way round on leaving.

const saved: { steamSubTab: number | undefined; epicSubTab: number; steamChat: any; epicChat: any } = { steamSubTab: undefined, epicSubTab: 0, steamChat: null, epicChat: null };

function friendsUI(): any {
  const app = (window as any).g_FriendsUIApp;
  return app && app.UIStore;
}
/** Big Picture's chat tab set (its browser context, UI mode 4). */
function bigPictureTabset(): any {
  const U = friendsUI();
  if (!U || typeof U.GetAllBrowserContexts !== 'function') return null;
  const ctx = U.GetAllBrowserContexts().find((c: any) => c && c.m_eUIMode === 4);
  return ctx ? U.GetDefaultTabSetForContext(ctx) : null;
}
function tabIsEpic(t: any): boolean {
  const c = t && t.m_chat;
  return !!c && isEpicStandInId(Number(c.accountid_partner || c.accountid || 0));
}
/** Makes a chat tab the shown one, without moving focus into the chat (Steam's ActivateTab does). */
function showChatTab(ts: any, t: any) {
  if (!ts || !t || ts.activeTab === t || ts.m_vecTabs.indexOf(t) < 0) return;
  try {
    if (ts.activeTab && typeof ts.activeTab.OnTabDeactivate === 'function') ts.activeTab.OnTabDeactivate();
    ts.m_activeTab = t;
    if (typeof t.OnTabActivate === 'function') t.OnTabActivate();
  } catch (e) {
    console.warn('[weener] chat tab', e);
  }
}
/** The chat this tab should show: the one it showed last, else its most recent conversation. */
function chatFor(ts: any, epic: boolean, last: any): any {
  if (last && ts.m_vecTabs.indexOf(last) >= 0) return last;
  const mine = ts.m_vecTabs.filter((t: any) => tabIsEpic(t) === epic);
  return mine.sort((a: any, b: any) => (b.m_msLastActive || 0) - (a.m_msLastActive || 0))[0] || null;
}
function swapTo(epic: boolean) {
  const U = friendsUI();
  try {
    if (U && 'FriendsListSteamDeckActiveTab' in U) {
      const cur = Number(U.FriendsListSteamDeckActiveTab) || 0;
      if (epic) (saved.steamSubTab = cur), (U.FriendsListSteamDeckActiveTab = saved.epicSubTab);
      else (saved.epicSubTab = cur), (U.FriendsListSteamDeckActiveTab = saved.steamSubTab === undefined ? cur : saved.steamSubTab);
    }
  } catch {}
  const ts = bigPictureTabset();
  if (!ts) return;
  const active = ts.activeTab;
  if (active && tabIsEpic(active) !== epic) {
    if (epic) saved.steamChat = active;
    else saved.epicChat = active;
    showChatTab(ts, chatFor(ts, epic, epic ? saved.epicChat : saved.steamChat));
  }
}

// Whether the Epic tab is the chosen Quick Access tab. Steam keeps a visited tab's panel mounted
// after you leave it, so this follows Quick Access's own tab changes, not the panel's lifetime.
let inEpic = false;
function enterEpic() {
  if (inEpic) return;
  inEpic = true;
  setEpicWindowActive(true);
  swapTo(true);
}
function leaveEpic() {
  if (!inEpic) return;
  inEpic = false;
  swapTo(false);
  setEpicWindowActive(false);
}

// Quick Access tab changes (Steam's own calls): entering or leaving the Epic tab. An Epic chat
// opened in Big Picture makes Steam ask for its Friends tab: that's the Epic tab then.
let qamWrapped = false;
function wrapQuickAccessOpen() {
  if (qamWrapped) return;
  const w = (window as any).SteamUIStore && (window as any).SteamUIStore.WindowStore && (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
  const proto = w && w.MenuStore && Object.getPrototypeOf(w.MenuStore);
  if (!proto || typeof proto.OpenQuickAccessMenu !== 'function' || typeof proto.SetQuickAccessTab !== 'function') return;
  qamWrapped = true;
  const follow = (store: any, call: () => any) => {
    const r = call();
    try {
      if (store === (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance.MenuStore) {
        if (store.GetQuickAccessTab() === EPIC_TAB) enterEpic();
        else leaveEpic();
      }
    } catch {}
    return r;
  };
  const origOpen = proto.OpenQuickAccessMenu;
  proto.OpenQuickAccessMenu = function (this: any, tab: any, ...rest: any[]) {
    let t = tab;
    try {
      if (t === STEAM_FRIENDS_TAB && isOpeningEpicChat()) t = EPIC_TAB;
    } catch {}
    return follow(this, () => origOpen.call(this, t, ...rest));
  };
  const origSet = proto.SetQuickAccessTab;
  proto.SetQuickAccessTab = function (this: any, ...args: any[]) {
    return follow(this, () => origSet.apply(this, args));
  };
}

/** The tab's panel: Steam's friends panel, inside the Epic window marker. */
function EpicFriendsPanel(props: { panel: any }) {
  // (Also when Quick Access opens straight onto the Epic tab.)
  useEffect(() => {
    if (epicTabSelected()) enterEpic();
  }, []);
  const React = steamReact();
  return React.createElement(epicWindowContext().Provider, { value: true }, props.panel);
}

/** Steam's friends list component: the Epic store inside the Epic marker, Steam's otherwise. */
const listWrappers = new WeakMap<any, any>();
function EpicAwareList(p: { __orig: any; __props: any }) {
  const inEpic = useContext(epicWindowContext());
  const React = steamReact();
  const store = inEpic ? epicStore() : null;
  if (!store) return React.createElement(p.__orig, p.__props);
  return React.createElement(p.__orig, { ...p.__props, friends: store, chats: epicChatsView(p.__props.chats), __weenerEpicList: true });
}

/** Big Picture's Quick Access tab lists (`{ tabs, activeTab, … }`): the Epic Friends tab after Friends. */
export const bigPictureEpicTabPatch: JsxPatch = {
  id: 'bp-epic-friends-tab',
  apply(type, props, key, create) {
    if (!props || !Array.isArray(props.tabs) || !('activeTab' in props) || props.__weenerEpicTab) return;
    const tabs: any[] = props.tabs;
    const friends = tabs.find((t) => t && t.key === STEAM_FRIENDS_TAB && 'panel' in t && 'vrLocation' in t);
    if (!friends || tabs.some((t) => t && t.key === EPIC_TAB) || !epicStore()) return;
    wrapQuickAccessOpen();
    const epicTab = {
      ...friends,
      key: EPIC_TAB,
      tab: epicLogo(create, 24, 'epic-tab-icon'),
      title: friends.title,
      strTitle: 'Epic Friends',
      panel: create(EpicFriendsPanel, { panel: friends.panel }),
    };
    const i = tabs.indexOf(friends);
    const next = [...tabs.slice(0, i + 1), epicTab, ...tabs.slice(i + 1)];
    // Steam's menu store keeps the chosen tab; its parent only knows Steam's own tabs and would fall
    // back to the first, so the Epic tab stays selected here when the store says so.
    const active = epicTabSelected() ? EPIC_TAB : props.activeTab;
    return create(type, { ...props, tabs: next, activeTab: active, __weenerEpicTab: true }, key);
  },
};

/** Steam's friends list in Big Picture's panel: answered with the Epic store inside the Epic tab. */
export const bigPictureEpicListPatch: JsxPatch = {
  id: 'bp-epic-friends-list',
  apply(type, props, key, create) {
    if (!props || props.__weenerEpicList || !('bQuickAccess' in props) || !('friends' in props) || !('chats' in props)) return;
    let W = listWrappers.get(type);
    if (!W) {
      W = (p: any) => EpicAwareList({ __orig: type, __props: p });
      listWrappers.set(type, W);
    }
    return create(W, { ...props, __weenerEpicList: true }, key);
  },
};
