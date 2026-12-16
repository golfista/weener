// Epic friends in Big Picture (user, 2026-12-08: "start working on big picture, being steam native";
// 2026-12-14: "instead of being a separate tab, why dont you just build a egs tab here in the actual
// steam friends?: at the right, same stuff steam has but egs", "make sure the big picture gui is
// consistent too and navigation is consistent too").
//
// Big Picture's friends live in the Quick Access menu's Friends panel: Steam's own panel with its
// row of sub-tabs, Favorites · Friends · Groups · Chats (`rgTabs` of `{ eTab, strTabContentTitle,
// tabElement, tabContentElement }`, L1/R1 between them). weener adds a fifth sub-tab at the right,
// "Epic Friends" with the Epic logo, whose content is the Friends sub-tab's own list component given
// the Epic friends store (as the desktop Epic window does): Steam's look, Steam's focus and
// navigation, and an Epic friend's chat opens in the same chat pane as a Steam friend's. (It used to
// be its own Quick Access tab, whose panel Steam kept switching back to its Friends tab.)

import type { JsxPatch } from '../steam/jsxhook';
import { epicChatsView, epicWindowContext, setEpicSubTabOpener } from './steamFriendsList';
import { EPIC_LOGO_PATH } from './logo';
import { steamReact } from '../steam/modules';
import { t } from '../i18n';

/** The Epic sub-tab's id (Steam's own: Favorites 0, Friends 1, Groups 2, Chats 3). */
export const EPIC_SUBTAB = 4;
/** Steam's Friends sub-tab, whose list component the Epic sub-tab reuses. */
const STEAM_FRIENDS_SUBTAB = 1;
/** Steam's Quick Access Friends tab. */
const QAM_FRIENDS_TAB = 3;

function epicStore(): any {
  return (window as any).__weenerEpicStore || null;
}

function friendsUI(): any {
  const app = (window as any).g_FriendsUIApp;
  return app && app.UIStore;
}

/**
 * The Epic logo as a tab icon, sized and placed like Steam's own (24 px inline SVGs) in Steam's icon
 * colour (currentColor), so it dims and lights like them.
 */
function epicTabIcon(create: (t: any, p: any, k?: any) => any) {
  // (down to Steam's icons' line: 51 px from the panel top; it sat at 47 on both Steam builds)
  return create('svg', { className: 'SVGIcon_Button', viewBox: '0 0 24 24', width: 24, height: 24, fill: 'currentColor', 'aria-label': 'Epic Games', role: 'img', style: { marginTop: 6, position: 'relative', top: 1 }, children: create('path', { d: EPIC_LOGO_PATH }) }, 'epic-subtab-icon');
}

/**
 * Steam reads the sub-tab list by the active sub-tab's number (`rgTabs[active]`): with the Epic one
 * chosen but not drawn (no Epic store: signed out, an account switch) its panel would throw. Back to
 * Steam's Friends sub-tab then.
 */
function leaveMissingEpicSubTab() {
  try {
    const U = friendsUI();
    if (U && U.FriendsListSteamDeckActiveTab === EPIC_SUBTAB) U.FriendsListSteamDeckActiveTab = STEAM_FRIENDS_SUBTAB;
  } catch {}
}

/** The Epic sub-tab's content: Steam's Friends list component with the Epic store, in the Epic marker. */
function EpicSubTab(p: { el: any }) {
  const React = steamReact();
  const store = epicStore();
  const el = p.el;
  if (!store || !el || !React) return el || null;
  const props = el.props || {};
  return React.createElement(epicWindowContext().Provider, { value: true }, React.cloneElement(el, { friends: store, chats: epicChatsView(props.chats), __weenerEpicList: true }));
}

// L1/R1: Steam's sibling-tab step stops at its last tab (Chats, 3); with the Epic sub-tab it goes one
// further, and back.
let switchingInstalled = false;
function installSubTabSwitching() {
  if (switchingInstalled) return;
  const U = friendsUI();
  const proto = U && Object.getPrototypeOf(U);
  if (!proto || typeof proto.SelectFriendsListSteamDeckSiblingTab !== 'function') return;
  switchingInstalled = true;
  const orig = proto.SelectFriendsListSteamDeckSiblingTab;
  proto.SelectFriendsListSteamDeckSiblingTab = function (this: any, step: number, ...rest: any[]) {
    try {
      const cur = Number(this.m_eFriendsListSteamDeckActiveTab);
      const next = cur + Number(step);
      if (epicStore() && (next === EPIC_SUBTAB || cur === EPIC_SUBTAB) && next >= 0 && next <= EPIC_SUBTAB) {
        this.FriendsListSteamDeckActiveTab = next;
        return;
      }
    } catch {}
    return orig.call(this, step, ...rest);
  };
}

/** Steam's friends panel sub-tab list: the Epic sub-tab after Chats. */
export const bigPictureEpicSubTabPatch: JsxPatch = {
  id: 'bp-epic-subtab',
  apply(type, props, key, create) {
    if (!props || props.__weenerEpicSub || !Array.isArray(props.rgTabs)) return;
    const tabs: any[] = props.rgTabs;
    const friends = tabs.find((t) => t && t.eTab === STEAM_FRIENDS_SUBTAB && t.tabContentElement);
    // (Steam passes the list on to its own children: added once)
    if (tabs.some((t) => t && t.eTab === EPIC_SUBTAB)) return;
    if (!friends || !epicStore() || tabs.length !== EPIC_SUBTAB) return leaveMissingEpicSubTab();
    installSubTabSwitching();
    const epic = {
      eTab: EPIC_SUBTAB,
      strTabContentTitle: t('friends.window.title'),
      tabElement: epicTabIcon(create),
      tabContentElement: create(EpicSubTab, { el: friends.tabContentElement }, 'epic-subtab'),
    };
    return create(type, { ...props, rgTabs: [...tabs, epic], __weenerEpicSub: true }, key);
  },
};

/**
 * Opens Big Picture's friends on the Epic sub-tab (an Epic chat opened from a notification): Quick
 * Access on Friends, the Epic sub-tab chosen, kept there for `ms` while Steam's own chat activation
 * settles.
 */
function openEpicSubTab(ms: number): boolean {
  const ui = (window as any).SteamUIStore;
  const U = friendsUI();
  if (!ui || !U || !epicStore()) return false;
  try {
    const inst = ui.ActiveWindowInstance;
    if (inst && inst.MenuStore) inst.MenuStore.OpenQuickAccessMenu(QAM_FRIENDS_TAB, true);
    const until = Date.now() + ms;
    const tick = () => {
      try {
        if (U.FriendsListSteamDeckActiveTab !== EPIC_SUBTAB) U.FriendsListSteamDeckActiveTab = EPIC_SUBTAB;
      } catch {}
      if (Date.now() < until) setTimeout(tick, 50);
    };
    tick();
    return true;
  } catch (e) {
    console.warn('[weener] big picture epic sub-tab', e);
    return false;
  }
}
setEpicSubTabOpener(openEpicSubTab);
