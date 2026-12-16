// The Epic friends list: a window of its own, separate from Steam's Friends List (user,
// 2026-12-08: Steam's stays Steam-only, Epic's Epic-only), built exactly like Steam's.
//
// - The window is one of Steam's own pop-ups: a subclass of the class Steam's Friends List uses
//   (saved size/position, frameless, Steam's stylesheets copied in by Steam), found on any open
//   Steam pop-up's prototype chain.
// - Its contents are Steam's Friends List markup and class names (captured from the real one,
//   2026-12-08): title bar with window controls, the current user, the tab bar, and the
//   In Game / Online / Offline groups with Steam's friend rows and status colours.
// - Data: epicd social.state (friends, EOS presence) and social.presence events.

import { h, useEffect, useState } from '../h';
import { call, on } from '../ipc';
import { steamChunkExports, steamModules } from '../steam/modules';
import { emitFriendInviteRollup, emitFriendMessage } from '../steam/clienthooks';
import { epicDnd, setEpicParty, setEpicRequests, setEpicSelfState, setInEpicParty, updateEpicSelf, testEpicPlatform } from './steamFriendsList';
import { epicAway, epicOnline, epicPlayingElsewhere, onEpicPresenceChanged } from './social';
import { anyEpicGameRunning, onLaunchChanged, runningEpicAppId } from './launching';
import { epicGame, epicGameByName } from './state';
import { ensureEpicStranger, epicInviteToChat, isEpicWindowActive, resetEpicFriends, setOverlayChatContext } from './steamFriendsList';
import { setFortniteFinder } from './steamChat';
setFortniteFinder(() => epicGameByName('Fortnite'));
import { epicMessageAlert, isPreparedEpicChat, redrawChatWindows, rescanEpicChats } from './steamChat';
import { epicChatsView, epicFriendsStore, epicWindowContext, fakeAccountId, setEpicChatOpener, setEpicWindowActive, steamFriendsParts, updateEpicFriend } from './steamFriendsList';
import { EpicAvatar, onEpicPicturesChanged } from './avatars';
import { formatDate, steamText, t, type TKey } from '../i18n';

/** Steam's own text for a token (already in Steam's language), weener's own when this Steam build lacks it. */
function steamOr(token: string, key: TKey): string {
  const s = steamText(token);
  return s && !s.startsWith('#') ? s : t(key);
}

// Steam's hashed classes inside a friend row / label (from its Friends List, Steam build of
// 2026-12-08); the stable ones (friend, avatarHolder, labelHolder, …) carry most of the look.
const C = {
  avatarHolder: 'smhvevvCFp8- avatarHolder no-drag Medium',
  avatarStatus: 'EeWmhKXgAF8- avatarStatus',
  labelHolder: 'labelHolder nBCm-QvuKr8-',
  nameRow: 'JT7Tc3-HVD8-',
  name: 'DiM-YEuAiRQ-',
  richRow: '_9lhfreYH7b4-',
  rich: '-rLUGeiOB5k- KzNkmPbkAaI- no-drag',
};

// Steam's own icons from its Friends List (window buttons, group toggle).
const ICONS: Record<string, string> = {
  "closeButton": "<svg version=\"1.1\" id=\"Layer_2\" xmlns=\"http://www.w3.org/2000/svg\" class=\"SVGIcon_Button SVGIcon_X_Line\" x=\"0px\" y=\"0px\" width=\"256px\" height=\"256px\" viewBox=\"0 0 256 256\"><line fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"45\" stroke-miterlimit=\"10\" x1=\"212\" y1=\"212\" x2=\"44\" y2=\"44\"></line><line fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"45\" stroke-miterlimit=\"10\" x1=\"44\" y1=\"212\" x2=\"212\" y2=\"44\"></line></svg>",
  "maximizeButton": "<svg version=\"1.1\" id=\"base\" xmlns=\"http://www.w3.org/2000/svg\" class=\"SVGIcon_Button SVGIcon_Maximize\" x=\"0px\" y=\"0px\" width=\"256px\" height=\"256px\" viewBox=\"0 0 256 256\"><rect x=\"24\" y=\"42.167\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"18\" stroke-miterlimit=\"10\" width=\"208\" height=\"171.667\"></rect><line fill=\"none\" stroke=\"currentColor\" stroke-width=\"42\" stroke-miterlimit=\"10\" x1=\"24\" y1=\"54.01\" x2=\"232\" y2=\"54.01\"></line></svg>",
  "minimizeButton": "<svg version=\"1.1\" id=\"base\" xmlns=\"http://www.w3.org/2000/svg\" class=\"SVGIcon_Button SVGIcon_Minimize\" x=\"0px\" y=\"0px\" width=\"256px\" height=\"256px\" viewBox=\"0 0 256 256\"><line fill=\"none\" stroke=\"currentColor\" stroke-width=\"18\" stroke-miterlimit=\"10\" x1=\"24\" y1=\"209.01\" x2=\"232\" y2=\"209.01\"></line></svg>",
  "plus": "<svg version=\"1.1\" xmlns=\"http://www.w3.org/2000/svg\" class=\"SVGIcon_Button SVGIcon_PlusCircle\" x=\"0px\" y=\"0px\" width=\"256px\" height=\"256px\" viewBox=\"0 0 256 256\"><circle fill=\"none\" stroke-width=\"10\" stroke-miterlimit=\"10\" cx=\"128\" cy=\"128\" r=\"95.333\"></circle><line class=\"horizontalLine\" fill=\"none\" stroke-width=\"10\" stroke-linecap=\"round\" stroke-miterlimit=\"10\" x1=\"73.333\" y1=\"128\" x2=\"183.333\" y2=\"128\"></line><line class=\"verticalLine\" fill=\"none\" stroke-width=\"10\" stroke-linecap=\"round\" stroke-miterlimit=\"10\" x1=\"128.333\" y1=\"73.335\" x2=\"128.333\" y2=\"183.333\"></line></svg>"
};
const svg = (name: string) => ({ dangerouslySetInnerHTML: { __html: ICONS[name] } });

interface Friend {
  id: string;
  name: string;
  online: boolean;
  away: boolean;
  playing: boolean;
  product?: string | null;
  status?: string;
}

let friends: Friend[] = [];
let me = '';
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((cb) => cb());

function load(): Promise<void> {
  return call('social.state')
    .then((s: any) => {
      friends = (s && s.friends) || [];
      setTimeout(() => {
        setEpicParty((s && s.party) || null);
        setEpicRequests((s && s.incoming) || [], (s && s.outgoing) || []);
      }, 0);
      me = (s && s.me) || '';
      // Steam's store is updated once here; afterwards only the friend that changed.
      for (const f of friends) updateEpicFriend(f);
      notify();
    })
    .catch(() => {});
}
on('social.presence', (f: any) => {
  updateEpicFriend(f);
  const i = friends.findIndex((x) => x.id === f.id);
  if (i >= 0) friends[i] = f;
  else friends.push(f);
  notify();
});
on('social.changed', () => load());

// Chat (Epic messages): per friend, newest last.
const chats = new Map<string, any[]>();
/** friend id → their pending Fortnite party invite */
const invites = new Map<string, any>();
let openChat: string | null = null;
on('social.message', (m: any) => {
  const list = chats.get(m.friend) || [];
  list.push(m.message);
  chats.set(m.friend, list);
  notify();
  // Steam's own message toast, unless that conversation is open in front.
  const f = friends.find((x) => x.id === m.friend);
  const focused = !!(popup && popup.BIsFocused && popup.BIsFocused());
  // Steam's toast finds the sender by Steam id: the Epic friend's stand-in id (Steam then shows
  // their name and picture; a click opens the Epic chat, never Steam's).
  const text = String(m.message && m.message.text ? m.message.text : '');
  const toast = (name: string) => {
    if (!f) ensureEpicStranger(m.friend, name); // not an Epic friend: a stand-in with their name
    const sid = (BigInt('76561197960265728') + BigInt(fakeAccountId(m.friend))).toString();
    if (!(openChat === m.friend && focused)) {
      emitFriendMessage(name, text, '', 'weener-epic-' + m.friend, sid);
      // After the message is in the conversation (steamChat's handler), like Steam's order.
      setTimeout(() => epicMessageAlert(fakeAccountId(m.friend)), 0);
    }
  };
  // In an Epic game (launched here) the game shows its messages itself: no Steam toast (user,
  // 2026-12-08); the message still goes into the Epic chat tab.
  if (anyEpicGameRunning() || epicDnd()) return;
  // A conversation Steam already has: the message goes into it and Steam notifies on its own.
  if (isPreparedEpicChat(fakeAccountId(m.friend))) return;
  if (f) toast(f.name);
  else call('social.name', { id: m.friend }).then((n: any) => toast(String(n || t('friends.name.user'))), () => toast(t('friends.name.user')));
});
function openChatWith(id: string) {
  openChat = id;
  call('social.history', { id }).then((h: any) => {
    if (Array.isArray(h) && h.length) chats.set(id, h);
    notify();
  }).catch(() => {});
  notify();
}

setEpicChatOpener((id) => {
  openChatWith(id);
  if (lastAccount) openEpicFriends(lastAccount); // the window comes up (or to the front) on that chat
});

function dayLabel(at: number): string {
  const d = new Date(at * 1000), now = new Date();
  const same = (a: Date, b: Date) => a.toDateString() === b.toDateString();
  const y = new Date(now); y.setDate(now.getDate() - 1);
  return same(d, now) ? t('friends.chat.today') : same(d, y) ? t('friends.chat.yesterday') : formatDate(d, { month: 'long', day: 'numeric', year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric' });
}

/** A conversation with an Epic friend, in the friends window (Steam's single-window chat). */
function ChatPane(props: { f: Friend; account: any }) {
  const [text, setText] = useState('');
  const [err, setErr] = useState('');
  const list = chats.get(props.f.id) || [];
  const inv = invites.get(props.f.id);
  const rows: any[] = [h('div', { key: 'start', style: { textAlign: 'center', color: '#8b929a', fontSize: 12, margin: '16px 0' } }, t('friends.chat.start'))];
  let lastDay = '';
  list.forEach((m, i) => {
    const day = dayLabel(m.at);
    if (day !== lastDay) {
      lastDay = day;
      rows.push(h('div', { key: 'd' + i, style: { textAlign: 'center', margin: '12px 0 4px' } }, h('span', { style: { background: 'rgba(255,255,255,.08)', borderRadius: 12, padding: '2px 10px', fontSize: 12, color: '#b8bcbf' } }, day)));
      if (i === 0) rows.push(h('div', { key: 'tr', style: { textAlign: 'center', color: '#8b929a', fontSize: 12, marginBottom: 8 } }, t('friends.chat.reportingOff')));
    }
    const mine = m.from !== props.f.id;
    const time = formatDate(new Date(m.at * 1000), { hour: 'numeric', minute: '2-digit' });
    rows.push(h('div', { key: 'm' + i, style: { padding: '4px 12px' } }, h('div', { style: { fontSize: 13, color: mine ? '#6dcff6' : '#ebebeb' } }, mine ? (props.account ? props.account.displayName : t('friends.chat.you')) : props.f.name, h('span', { style: { color: '#6b7178', fontSize: 11, marginLeft: 8 } }, time)), h('div', { style: { color: '#dcdedf', fontSize: 14, whiteSpace: 'pre-wrap', wordBreak: 'break-word' } }, m.text)));
  });
  const send = () => {
    const t = text.trim();
    if (!t) return;
    call('social.send', { to: props.f.id, text: t })
      .then((m: any) => {
        const l = chats.get(props.f.id) || [];
        l.push(m);
        chats.set(props.f.id, l);
        setText('');
        setErr('');
        notify();
      })
      .catch((e: any) => setErr(String((e && e.message) || e)));
  };
  return h(
    'div',
    { style: { display: 'flex', flexDirection: 'column', height: '100%', background: '#1e2025' } },
    h('div', { style: { display: 'flex', alignItems: 'center', gap: 8, padding: '8px 12px', background: '#2a2e36' } },
      h('div', { className: 'title-area-icon windowControlButton', style: { cursor: 'pointer', color: '#b8bcbf', fontSize: 18 }, onClick: () => ((openChat = null), notify()) }, '‹'),
      h('div', { className: `labelHolder ${state(props.f)} nBCm-QvuKr8-` }, h('div', { className: C.nameRow }, h('div', { className: C.name }, props.f.name)), h('div', { className: C.richRow }, h('div', { className: C.rich }, props.f.online ? (props.f.playing ? props.f.status || steamOr('#FriendGroup_InGame', 'friends.status.inGame') : props.f.away ? steamOr('#Menu_Status_Away', 'friends.status.away') : steamOr('#Menu_Status_Online', 'friends.status.online')) : steamOr('#Menu_Status_Offline', 'friends.status.offline'))))),
    h('div', { style: { flex: 1, overflowY: 'auto' } }, ...rows),
    inv
      ? h('div', { style: { margin: '6px 12px', padding: 10, background: '#2a2e36', borderRadius: 3, display: 'flex', alignItems: 'center', gap: 10 } },
          h('div', { style: { flex: 1, color: '#dcdedf', fontSize: 13 } }, t('friends.chat.invitedYou', { name: props.f.name })),
          h('button', { className: 'DialogButton _DialogLayout Primary', style: { width: 'auto', padding: '4px 14px' }, onClick: () => joinInvite(props.f.id) }, t('friends.chat.join')))
      : null,
    err ? h('div', { style: { color: '#d94126', fontSize: 12, padding: '0 12px' } }, err) : null,
    h('div', { style: { padding: 10 } }, h('input', { className: 'DialogInput DialogTextInputBase', placeholder: t('friends.chat.inputPlaceholder'), value: text, onChange: (e: any) => setText(e.target.value), onKeyDown: (e: any) => e.key === 'Enter' && send(), style: { width: '100%', boxSizing: 'border-box' } })),
  );
}

function state(f: Friend): 'ingame' | 'online' | 'offline' {
  return !f.online ? 'offline' : f.playing ? 'ingame' : 'online';
}

/**
 * Steam's pop-up base class: the saved-size one its Friends List uses when a Friends List is
 * open, else the plain one every Steam window (the main window included) is made from.
 */
let savedBase: any = null;
/** Steam's saved-size pop-up class from its loaded code, also while no Friends List is open (the
 * Epic window opened from the plain class forgot its size at every start; user, 2026-12-15: "this
 * friend's tab resets the size i set everytime i close steam"). */
function savedBaseFromChunks(): any {
  if (savedBase) return savedBase;
  for (const m of steamChunkExports()) {
    for (const k of Object.keys(m)) {
      let v: any;
      try {
        const d = Object.getOwnPropertyDescriptor(m, k);
        v = d && 'value' in d ? d.value : undefined;
      } catch {
        continue;
      }
      if (typeof v !== 'function' || !v.prototype) continue;
      try {
        if (Object.prototype.hasOwnProperty.call(v.prototype, 'SetSavedDimensionsKey')) return (savedBase = v);
      } catch {}
    }
  }
  return null;
}

function popupBase(): { Base: any; saved: boolean } | null {
  const pm = (window as any).g_PopupManager;
  let plain: any = null;
  for (const p of pm ? pm.GetPopups() : []) {
    let c = p && p.constructor;
    for (let i = 0; i < 6 && c && c !== Object; i++) {
      // The class that defines these itself (not Steam's Friends List class, which inherits them
      // and takes its own arguments).
      const own = (m: string) => c.prototype && Object.prototype.hasOwnProperty.call(c.prototype, m);
      if (own('SetSavedDimensionsKey')) return { Base: (savedBase = c), saved: true };
      if (own('Show') && own('RenderInternal')) plain = c;
      c = Object.getPrototypeOf(c.prototype)?.constructor;
    }
  }
  const fromChunks = savedBaseFromChunks();
  if (fromChunks) return { Base: fromChunks, saved: true };
  return plain ? { Base: plain, saved: false } : null;
}

let popup: any = null;
// The window's element: the content is drawn there through a portal from Steam's main window
// (EpicFriendsHost), inside Steam's own React tree.
let target: { win: any; el: any; account: any; container?: any } | null = null;
const hostListeners = new Set<() => void>();

/**
 * Steam's Friends List drawing the Epic store, as a portal into each open Epic window: the desktop
 * one and one inside each game overlay that has it open.
 */
function epicListPortals(mods: any, parts: any, st: any, withDesktop: boolean) {
  const all = [...(withDesktop && target ? [{ t: target, pop: popup, key: 'desktop' }] : []), ...[...overlayWindows].filter(([, o]) => o.target).map(([key, o]) => ({ t: o.target!, pop: o.popup, key }))];
  return h(
    mods.React.Fragment,
    null,
    ...all.map(({ t, pop, key }) => {
      if (!t.container) t.container = new parts.Container(t.win);
      // Steam's chat store as a view whose "Unread Messages" holds only Epic chats (epicChatsView).
      const list = h(parts.List, { __weener: true, popup: pop, friends: st, chats: epicChatsView(parts.chats), tabset: parts.tabset, container: t.container });
      // Marked as the Epic window (Steam's game groups are swapped for Epic's inside it).
      return mods.ReactDOM.createPortal(h(epicWindowContext().Provider, { value: true }, h(parts.Frame, { ownerWindow: t.win }, list)), t.el, key);
    }),
  );
}

/** Mounted once in Steam's main window (next to the Epic account pill). */
export function EpicFriendsHost() {
  const [, bump] = useState(0);
  useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    hostListeners.add(cb);
    // Only the chat view (and the fallback list) needs a redraw on data changes; Steam's own
    // Friends List follows its store by itself.
    const dataCb = () => openChat && cb();
    listeners.add(dataCb);
    const off = onEpicPicturesChanged(cb); // the picture finished drawing
    return () => (hostListeners.delete(cb), listeners.delete(dataCb), off());
  }, []);
  const mods = steamModules();
  if (!mods || (!target && ![...overlayWindows.values()].some((o) => o.target))) return null;
  if (!target) {
    // Only overlay windows are open: Steam's Friends List with the Epic store in each.
    const parts = steamFriendsParts();
    const st = parts ? epicFriendsStore(lastAccount) : null;
    return parts && st ? epicListPortals(mods, parts, st, false) : null;
  }
  // Steam's own Friends List drawing the Epic store, when its parts are known.
  const parts = steamFriendsParts();
  const st = parts ? epicFriendsStore(target.account) : null;
  // An Epic conversation open: the Epic chat view (never Steam's chat for an Epic friend).
  const chatWith = openChat ? friends.find((x) => x.id === openChat) : undefined;
  if (chatWith) return mods.ReactDOM.createPortal(h(ChatPane, { f: chatWith, account: target.account }), target.el);
  if (parts && st) {
    return epicListPortals(mods, parts, st, true);
  }
  // Only ever Steam's own Friends List (user, 2026-12-08: no hand-made list).
  return null;
}

/** Opens (or brings forward) the Epic friends window. */
let filledOnce = false;
/** The hidden (closed) Epic window, shown again. */
function bringBack() {
  try {
    const W = popup.m_popup.SteamClient.Window;
    W.ShowWindow();
    W.BringToFront();
  } catch {}
  popup.Focus?.();
}
let lastAccount: any = null;
export function openEpicFriends(account: any) {
  if (account) lastAccount = account;
  // Steam's Friends List parts are known only once Steam has drawn its Friends List: if not yet,
  // open Steam's (it was closed) to learn them, close it again, then open the Epic window (one
  // click). There is no other list: the Epic window is only ever Steam's own.
  if (!steamFriendsParts()) {
    return void ensureSteamParts().then(() => {
      if (!steamFriendsParts()) return; // Steam didn't draw its Friends List: nothing to show yet
      hostListeners.forEach((cb) => cb());
      openEpicFriends(account);
    });
  }
  if (popup && !popup.BIsClosed?.()) {
    load();
    return void bringBack();
  }
  // Steam's Friends List parts are known only once Steam has drawn its Friends List: if not yet,
  // open Steam's (it was closed) to learn them, close it again, then open the Epic window.
  // Fill Steam's store before its list is drawn: while nothing shows it, changes are cheap (each
  // change to a shown list makes Steam re-sort it). Later opens only touch friends that changed.
  if (steamFriendsParts()) epicFriendsStore(account);
  setTimeout(syncSelf, 0);
  const ready = filledOnce ? (load(), Promise.resolve()) : load();
  ready.finally(() => {
    filledOnce = true;
    showEpicFriends(account);
  });
}

function showEpicFriends(account: any) {
  if (popup && !popup.BIsClosed?.()) return void popup.Focus?.();
  const found = popupBase();
  if (!found) return;
  const { Base, saved } = found;
  const main = (window as any).g_PopupManager.GetExistingPopup('SP Desktop_uid0');
  class EpicFriendsPopup extends Base {
    constructor() {
      const params = {
          dimensions: { width: 300, height: 650 },
          minWidth: 226,
          minHeight: 400,
          title: t('friends.window.title'),
          html_class: 'friendsui-container client_chat_frame fullheight SavedDimensionsPopup',
          body_class: 'fullheight',
          target_browser: main && main.m_rgParams ? main.m_rgParams.target_browser : undefined,
          eCreationFlags: 18,
        };
      if (saved) super('weener_epicfriends', 'PopupWeenerEpicFriendsDimensions', params, false);
      else super('weener_epicfriends', params);
    }
    // Steam's saved-size base asks its subclass for the key (its Friends List class has one).
    GetSavedDimensionsKey() {
      return (this as any).m_strSavedDimensionsKey || 'PopupWeenerEpicFriendsDimensions';
    }
    Render(win: any, el: any) {
      el.setAttribute('class', 'fullheight popup_chat_frame');
      // Which friends window was used last (Steam's status menu acts on it): Epic while this one
      // has focus, Steam again when Steam's Friends List or the main window gets it.
      win.addEventListener('focus', () => setEpicWindowActive(true));
      win.document.addEventListener('visibilitychange', () => win.document.hidden && setEpicWindowActive(false));
      for (const n of ['friendslist_uid0', 'SP Desktop_uid0']) {
        const other = (window as any).g_PopupManager.GetExistingPopup(n);
        const w = other && (other.m_popup || other.window);
        if (w && !w.__weenerFocusHook) {
          w.__weenerFocusHook = true;
          w.addEventListener('focus', () => setEpicWindowActive(false));
        }
      }
      // Closing hides the window (Steam's own switch), so reopening is instant.
      try {
        win.SteamClient.Window.SetHideOnClose(true);
      } catch {}
      // Steam's Friends List code names its window "Friends List": keep this one "Epic Friends".
      const keepTitle = () => {
        if (win.document.title !== t('friends.window.title')) win.document.title = t('friends.window.title');
      };
      keepTitle();
      const head = win.document.querySelector('title') || win.document.head;
      if (head) new win.MutationObserver(keepTitle).observe(head, { childList: true, characterData: true, subtree: true });
      // Steam-only parts of Steam's Friends List (group chats).
      // The favourites strip (.quickAccessFriends) stays: Epic friends can be pinned there (kept by weener,
      // never sent to Steam), on the beta and on stable alike (user, 2026-12-13: the same on both).
      const css = win.document.createElement('style');
      css.textContent = '.FriendsListChatSection, .ChatRoomListContainerParent { display: none !important; }';
      win.document.head.appendChild(css);
      target = { win, el, account };
      hostListeners.forEach((cb) => cb());
    }
    OnClose() {
      target = null;
      hostListeners.forEach((cb) => cb());
      if (super.OnClose) super.OnClose();
    }
  }
  popup = new EpicFriendsPopup();
  popup.Show();
  // In front (after Steam's Friends List was hidden, focus could stay behind it).
  setTimeout(bringBack, 80);
}

// ---- The Epic friends window inside a game's overlay --------------------------------------------
// (user, 2026-12-08: "both egs and steam friends in the overlay"). Steam's overlay opens its Friends
// List as a pop-up of the game's overlay browser; the overlay toolbar's Epic Friends button opens
// the Epic window the same way (target_browser = that overlay's browser), drawn by the same host.

const overlayWindows = new Map<string, { popup: any; target: { win: any; el: any; account: any; container?: any } | null; hidden?: boolean; browserInfo?: any }>();
const overlayListeners = new Set<() => void>();
/** Redraws the overlay toolbar's Epic Friends button (pressed or not). */
export function onEpicOverlayChanged(cb: () => void): () => void {
  overlayListeners.add(cb);
  return () => void overlayListeners.delete(cb);
}
function overlayKey(browserInfo: any): string {
  return `${browserInfo.m_unPID}/${browserInfo.m_nBrowserID}`;
}
/** Whether that overlay shows the Epic friends window. */
export function epicFriendsInOverlayOpen(browserInfo: any): boolean {
  const o = browserInfo && overlayWindows.get(overlayKey(browserInfo));
  return !!(o && o.popup && !o.popup.BIsClosed?.() && !o.hidden);
}
/** Big Picture is open (its window exists only then). */
function bigPictureOpen(): boolean {
  try {
    const w = (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
    const b = w && (w.BrowserWindow || w.m_BrowserWindow);
    return !!b && !b.closed;
  } catch {
    return false;
  }
}
/**
 * The desktop overlay's Epic window belongs to the desktop overlay: opened before switching to Big
 * Picture, it went on showing and hiding with Big Picture's overlay as an empty black box
 * (second-PC tester, 2026-12-11). Big Picture has its own Epic Friends tab (bigPictureFriends.ts),
 * so these windows close when Big Picture opens, and the desktop button doesn't open one there.
 */
function closeOverlayEpicWindows() {
  for (const [key, o] of overlayWindows) {
    try {
      o.popup.m_popup.SteamClient.Window.SetHideOnClose(false);
    } catch {}
    try {
      o.popup.Close();
    } catch {}
    overlayWindows.delete(key);
  }
  hostListeners.forEach((cb) => cb());
  overlayListeners.forEach((cb) => cb());
}
setInterval(() => {
  if (overlayWindows.size && bigPictureOpen()) closeOverlayEpicWindows();
}, 1500);

// A chat opened from the Epic window inside an overlay opens in that overlay.
setOverlayChatContext(() => {
  for (const o of overlayWindows.values()) {
    try {
      const w = o.target && o.target.win;
      if (!o.hidden && w && w.document && w.document.hasFocus() && o.browserInfo) return o.browserInfo;
    } catch {}
  }
  return null;
});

/** Opens or closes the Epic friends window in a game's overlay. */
export function toggleEpicFriendsInOverlay(browserInfo: any) {
  if (!browserInfo || bigPictureOpen()) return;
  const key = overlayKey(browserInfo);
  const cur = overlayWindows.get(key);
  // Pressed again: hidden, not closed (like the desktop Epic window), so the next press shows the
  // same window at once instead of drawing the whole list again.
  if (cur && cur.popup && !cur.popup.BIsClosed?.()) {
    try {
      const W = cur.popup.m_popup.SteamClient.Window;
      if (cur.hidden) {
        cur.hidden = false;
        W.ShowWindow();
        W.BringToFront();
      } else {
        cur.hidden = true;
        W.HideWindow();
      }
    } catch {
      try {
        cur.popup.Close();
      } catch {}
    }
    overlayListeners.forEach((cb) => cb());
    return;
  }
  if (!steamFriendsParts()) return void ensureSteamParts().then(() => steamFriendsParts() && toggleEpicFriendsInOverlay(browserInfo));
  const found = popupBase();
  if (!found || !lastAccount) return;
  epicFriendsStore(lastAccount);
  const ready = filledOnce ? Promise.resolve() : load();
  ready.finally(() => {
    filledOnce = true;
    const { Base, saved } = found;
    const entry: { popup: any; target: any; hidden?: boolean; browserInfo?: any } = { popup: null, target: null, browserInfo };
    class EpicFriendsOverlayPopup extends Base {
      constructor() {
        const params = {
          dimensions: { width: 300, height: 650, left: 60, top: 150 },
          minWidth: 226,
          minHeight: 400,
          title: t('friends.window.title'),
          html_class: 'friendsui-container client_chat_frame fullheight SavedDimensionsPopup',
          body_class: 'fullheight',
          target_browser: browserInfo,
          eCreationFlags: 18,
        };
        if (saved) super('weener_epicfriends_overlay_' + key, 'PopupWeenerEpicFriendsOverlayDimensions', params, false);
        else super('weener_epicfriends_overlay_' + key, params);
      }
      GetSavedDimensionsKey() {
        return (this as any).m_strSavedDimensionsKey || 'PopupWeenerEpicFriendsOverlayDimensions';
      }
      Render(win: any, el: any) {
        el.setAttribute('class', 'fullheight popup_chat_frame');
        win.addEventListener('focus', () => setEpicWindowActive(true));
        // Its close button hides it too (reopening is instant).
        try {
          win.SteamClient.Window.SetHideOnClose(true);
        } catch {}
        win.addEventListener('visibilitychange', () => {
          if (win.document.hidden && !entry.hidden) {
            entry.hidden = true;
            overlayListeners.forEach((cb) => cb());
          }
        });
        // Steam's Friends List code names its window "Friends List": keep this one "Epic Friends".
        const keepTitle = () => {
          if (win.document.title !== t('friends.window.title')) win.document.title = t('friends.window.title');
        };
        keepTitle();
        const head = win.document.querySelector('title') || win.document.head;
        if (head) new win.MutationObserver(keepTitle).observe(head, { childList: true, characterData: true, subtree: true });
        const css = win.document.createElement('style');
        css.textContent = '.FriendsListChatSection, .ChatRoomListContainerParent { display: none !important; }';
        win.document.head.appendChild(css);
        entry.target = { win, el, account: lastAccount };
        hostListeners.forEach((cb) => cb());
        overlayListeners.forEach((cb) => cb());
      }
      OnClose() {
        overlayWindows.delete(key);
        hostListeners.forEach((cb) => cb());
        overlayListeners.forEach((cb) => cb());
        if (super.OnClose) super.OnClose();
      }
    }
    entry.popup = new EpicFriendsOverlayPopup();
    overlayWindows.set(key, entry);
    entry.popup.Show();
    // Shown and in front in the overlay (it opens hidden behind it otherwise).
    setTimeout(() => {
      try {
        const W = entry.popup.m_popup.SteamClient.Window;
        W.ShowWindow();
        W.BringToFront();
      } catch {}
    }, 80);
    overlayListeners.forEach((cb) => cb());
  });
}

// Your own header follows what you play (another device, or an Epic game here).
function syncSelf() {
  // Offline while weener isn't connected to Epic; away like Steam; online otherwise. Playing (an
  // Epic game here, or your account on another device) is in game even while weener's own Epic
  // connection waits (it isn't made while a game runs; 2026-12-09).
  const el = epicPlayingElsewhere();
  const playing = !!el || anyEpicGameRunning();
  setEpicSelfState(!epicOnline() && !playing ? 0 : epicAway() ? 3 : 1);
  updateEpicSelf(el ? { product: el.product, status: el.status } : anyEpicGameRunning() ? { product: (epicGame(runningEpicAppId() || 0) || ({} as any)).title || '', status: '' } : null);
}
onEpicPresenceChanged(syncSelf);
onLaunchChanged(syncSelf);
setTimeout(syncSelf, 3000);

// Prefetch: the Epic friends data loads in the background once Steam's parts are known, so the
// first "Friends & Chat" click opens at once (it waited for this before, ~1 s after a start).
const prefetch = setInterval(() => {
  if (filledOnce) return clearInterval(prefetch);
  if (!epicFriendsStore(null as any)) return; // Steam's friends store not ready yet
  clearInterval(prefetch);
  // Your active Epic account first ("you" in Epic chats and the window's header).
  call('accounts.list')
    .then((r: any) => {
      const list: any[] = (r && r.accounts) || (Array.isArray(r) ? r : []);
      const a = list.find((x) => x.active) || list[0];
      if (a) {
        lastAccount = lastAccount || a;
        epicFriendsStore(a);
      }
    })
    .catch(() => {})
    .then(() => load())
    .finally(() => {
    filledOnce = true;
    rescanEpicChats(); // Epic tabs Steam restored on its own
    setTimeout(redrawChatWindows, 300);
    // Invites that came in before this UI loaded (e.g. before a reload): their blocks again.
    call('social.invites')
      .then((list: any[]) => {
        for (const inv of list || []) {
          if (!inv || !inv.from || invites.has(String(inv.from))) continue;
          // (Its block comes with the conversation's history, which epicd serves with it.)
          invites.set(String(inv.from), inv);
        }
        notify();
      })
      .catch(() => {});
  });
}, 2000);

let learning: Promise<void> | null = null;
let learningHidden = false;
let showPatched = false;
function patchShowForLearning() {
  if (showPatched) return;
  const found = popupBase();
  let o = found && found.Base && found.Base.prototype;
  while (o && !Object.prototype.hasOwnProperty.call(o, 'Show')) o = Object.getPrototypeOf(o);
  if (!o) return;
  showPatched = true;
  const orig = o.Show;
  o.Show = function (this: any, ...args: any[]) {
    const r = orig.apply(this, args);
    if (learningHidden && /^friendslist/.test(String(this.m_strName))) {
      const W = this.m_popup && this.m_popup.SteamClient && this.m_popup.SteamClient.Window;
      if (W) {
        for (const m of ['ShowWindow', 'BringToFront', 'SetForegroundWindow', 'Restore']) if (typeof W[m] === 'function') W[m] = () => {};
        W.__weenerHidden = true;
      }
      this.Focus = () => {};
      this.__weenerHidden = true;
    }
    return r;
  };
}
function ensureSteamParts(): Promise<void> {
  if (learning) return learning;
  learning = new Promise<void>((resolve) => {
    const pm = (window as any).g_PopupManager;
    const wasOpen = !!pm.GetExistingPopup('friendslist_uid0');
    // Steam creates its pop-ups hidden and shows them once loaded: for this one window "show" is
    // switched off, so Steam's Friends List draws (all weener needs) without ever appearing.
    learningHidden = !wasOpen;
    patchShowForLearning();
    try {
      (window as any).SteamClient.URL.ExecuteSteamURL('steam://open/friends');
    } catch {}
    const started = Date.now();
    const t = setInterval(() => {
      if (!steamFriendsParts() && Date.now() - started < 8000) return;
      clearInterval(t);
      if (!wasOpen) {
        // Hidden, not closed: closing Steam's Friends List also closes the windows that belong to
        // it, the Epic one included ("opened and closed instantly", user 2026-12-08).
        // Closed (it was never shown): the Epic window doesn't exist yet, so nothing else closes with
        // it, and Steam's Friends List opens normally next time.
        try {
          pm.GetExistingPopup('friendslist_uid0').Close();
        } catch {}
      }
      learning = null;
      learningHidden = false;
      // Steam's Friends List shows normally again next time.
      const fl = pm.GetExistingPopup('friendslist_uid0');
      const W = fl && fl.m_popup && fl.m_popup.SteamClient && fl.m_popup.SteamClient.Window;
      if (W && W.__weenerHidden) {
        for (const m of ['ShowWindow', 'BringToFront', 'SetForegroundWindow', 'Restore', '__weenerHidden']) delete W[m];
      }
      if (fl && fl.__weenerHidden) {
        delete fl.Focus;
        delete fl.__weenerHidden;
      }
      resolve();
    }, 50);
  });
  return learning;
}

// A Fortnite party invite (epicd, EOS party messages): Steam's message toast from that friend.
// Join (accept with the EOS token, then open Fortnite) is next: CLAUDE.md 11.1.
on('social.invite', (inv: any) => {
  invites.set(String(inv.from), inv);
  notify();
  // Steam's own invite block in the inviter's Epic tab.
  epicInviteToChat(String(inv.from), String(inv.fromName || t('friends.name.friend')), String(inv.partyId));
  // In an Epic game the game shows its own invites: no Steam toast or sound (user, 2026-12-10: "do not
  // notify while in game since in game chat notifies already"); the block stays in the chat tab.
  if (anyEpicGameRunning() || epicDnd()) return;
  const sid = (BigInt('76561197960265728') + BigInt(fakeAccountId(String(inv.from || '')))).toString();
  emitFriendMessage(String(inv.fromName || t('friends.name.friend')), t('friends.toast.invite'), '', 'weener-epic-invite-' + inv.partyId, sid);
  // An invite is a chat message in Steam: its message sound and the chat window's flash.
  setTimeout(() => epicMessageAlert(fakeAccountId(String(inv.from || ''))), 0);
});

/**
 * Testing the toasts (`__weener.testEpicToast(epicId, 'message' | 'invite')`): only Steam's toast from
 * that Epic friend, as a real message or invite raises it; nothing goes into the chat or to Epic.
 */
export function testEpicToast(epicId: string, kind: 'message' | 'invite' = 'message', platform?: string) {
  if (platform) testEpicPlatform(epicId, platform);
  const f = friends.find((x) => x.id === epicId);
  const name = f ? String(f.name || t('friends.name.friend')) : t('friends.name.friend');
  const sid = (BigInt('76561197960265728') + BigInt(fakeAccountId(epicId))).toString();
  if (kind === 'invite') emitFriendMessage(name, t('friends.toast.invite'), '', 'weener-epic-invite-test-' + Date.now(), sid);
  else emitFriendMessage(name, 'weener test message', '', 'weener-epic-test-' + Date.now(), sid);
  return name;
}

/** Join: accept the party invite with the EOS token (epicd), then open Fortnite through Steam. */
function joinInvite(friendId: string) {
  const inv = invites.get(friendId);
  if (!inv) return;
  invites.delete(friendId);
  notify();
  call('social.joinParty', { partyId: inv.partyId })
    .catch((e: any) => console.warn('[weener] party join', e))
    .finally(() => {
      try {
        const g = epicGameByName('Fortnite');
        const o = g && (window as any).appStore.GetAppOverviewByAppID(g.appId);
        if (o) (window as any).SteamClient.URL.ExecuteSteamURL('steam://rungameid/' + o.GetGameID());
      } catch (e) {
        console.warn('[weener] open Fortnite', e);
      }
    });
}

// Another Epic account became active: the Epic window shows that account's friends.
let activeEpic = '';
on('accounts.changed', (r: any) => {
  const id = r && (r.active || (r.accounts && (r.accounts.find((a: any) => a.active) || {}).id));
  if (!id || id === activeEpic) return;
  const first = !activeEpic;
  activeEpic = id;
  if (first) return;
  resetEpicFriends();
  friends = [];
  me = '';
  const acct = r.accounts && r.accounts.find((a: any) => a.id === id);
  if (acct) lastAccount = acct;
  if (steamFriendsParts()) epicFriendsStore(lastAccount);
  load();
  hostListeners.forEach((cb) => cb());
});

// Menus opened from the Epic window (its right-click menu, Steam's status menu) are created through
// the main window, so Steam gives them the main window's DesktopUI style (wider, 13px). Steam's own
// Friends List menus carry friendsui-container (compact, 14px): menus from the Epic window get that,
// the moment they appear.
function friendsStyle(d: any) {
  if (d.body.classList.contains('DesktopUI')) d.body.classList.remove('DesktopUI');
  if (!d.body.classList.contains('friendsui-container')) d.body.classList.add('friendsui-container');
}
// Checked every 30 ms only while the Epic window is open (it was 33 wake-ups a second for good;
// performance review 2026-12-15): a 1 s check starts the quick one when the window shows.
let menuStyler: any = null;
setInterval(() => {
  const open = !!popup && isEpicWindowActive();
  if (open && !menuStyler) menuStyler = setInterval(styleEpicMenus, 30);
  else if (!open && menuStyler) (clearInterval(menuStyler), (menuStyler = null));
}, 1000);
function styleEpicMenus() {
  if (!popup || !isEpicWindowActive()) return;
  const pm = (window as any).g_PopupManager;
  for (const p of pm ? pm.GetPopups() : []) {
    const d = p && p.m_popup && p.m_popup.document;
    if (!d || !d.body || !/contextmenu/i.test(p.m_strName) || d.__weenerStyled) continue;
    d.__weenerStyled = true;
    friendsStyle(d);
    // Steam may set the class again when it reuses the menu window: keep it.
    new p.m_popup.MutationObserver(() => isEpicWindowActive() && friendsStyle(d)).observe(d.body, { attributes: true, attributeFilter: ['class'] });
  }
}

// Your Epic party: a "Fortnite Party" group in the Epic window (Steam's category group).
on('social.party', (party: any) => {
  setEpicParty(party || null);
  setInEpicParty(!!(party && Array.isArray(party.members) && party.members.length));
});

/** Epic friends online now (for "Friends & Chat (25 Online)" in the Epic account menu). */
export function epicOnlineCount(): number {
  return friends.filter((f) => f.online).length;
}
/** Called when Epic friends or their presence change. */
export function onEpicFriendsChanged(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

// ---- Small dialog windows (Steam's own pop-up class and dialog styles), e.g. "Add a Friend" ------
// Steam opens its own dialogs (Add a Non-Steam Game, …) as separate windows: weener's Epic dialogs
// do the same instead of covering the main window.
let dialog: { win: any; el: any; render: (close: () => void) => any; popup: any } | null = null;

export function openDialogWindow(name: string, title: string, width: number, height: number, render: (close: () => void) => any) {
  if (dialog && dialog.popup && !dialog.popup.BIsClosed?.()) {
    dialog.render = render;
    hostListeners.forEach((cb) => cb());
    return void dialog.popup.Focus?.();
  }
  const found = popupBase();
  if (!found) return;
  const { Base, saved } = found;
  class DialogPopup extends Base {
    constructor() {
      const params = { dimensions: { width, height }, minWidth: width, minHeight: height, title, html_class: 'client_chat_frame fullheight', body_class: 'fullheight DesktopUI', eCreationFlags: 18 };
      if (saved) super('weener_' + name, 'PopupWeener_' + name, params, false);
      else super('weener_' + name, params);
    }
    GetSavedDimensionsKey() {
      return 'PopupWeener_' + name;
    }
    Render(win: any, el: any) {
      el.setAttribute('class', 'fullheight');
      dialog = { win, el, render, popup: this };
      hostListeners.forEach((cb) => cb());
    }
    OnClose() {
      dialog = null;
      hostListeners.forEach((cb) => cb());
      if (super.OnClose) super.OnClose();
    }
  }
  const p = new DialogPopup();
  p.Show();
  setTimeout(() => {
    try {
      p.m_popup.SteamClient.Window.BringToFront();
    } catch {}
  }, 80);
}

/** Mounted with EpicFriendsHost: draws the open dialog window's content. */
export function EpicDialogHost() {
  const [, bump] = useState(0);
  useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    hostListeners.add(cb);
    return () => (hostListeners.delete(cb), undefined);
  }, []);
  const mods = steamModules();
  if (!dialog || !mods) return null;
  const close = () => {
    try {
      dialog && dialog.popup.Close();
    } catch {}
  };
  return mods.ReactDOM.createPortal(dialog.render(close), dialog.el);
}

/** "Add a Friend" (Epic): Steam's dialog look, in its own window. */
export function openAddEpicFriendWindow() {
  openDialogWindow('addfriend', steamOr('#FriendInvites_AddFriend_Title', 'friends.window.addFriend.title'), 460, 230, (close) => h(AddFriendDialog, { close }));
}

function AddFriendDialog(props: { close: () => void }) {
  const [name, setName] = useState('');
  const [msg, setMsg] = useState('');
  const [busy, setBusy] = useState(false);
  const send = () => {
    const n = name.trim();
    if (!n || busy) return;
    setBusy(true);
    setMsg('');
    call('social.addByName', { name: n })
      .then(() => props.close())
      .catch((e: any) => setMsg(String((e && e.message) || e)))
      .finally(() => setBusy(false));
  };
  return h(
    'div',
    { className: 'DialogContent _DialogLayout', style: { height: '100%', boxSizing: 'border-box', padding: 24, display: 'flex', flexDirection: 'column' } },
    h('div', { className: 'DialogHeader' }, steamOr('#FriendInvites_AddFriend_Title', 'friends.window.addFriend.title')),
    h('div', { className: 'DialogBodyText', style: { marginBottom: 12 } }, t('friends.window.addFriend.description')),
    h('input', {
      className: 'DialogInput DialogTextInputBase',
      autoFocus: true,
      placeholder: t('friends.window.addFriend.placeholder'),
      value: name,
      style: { width: '100%', boxSizing: 'border-box', outline: 'none' },
      onChange: (e: any) => setName(e.target.value),
      onKeyDown: (e: any) => e.key === 'Enter' && send(),
    }),
    msg ? h('div', { style: { color: '#d94126', marginTop: 8, fontSize: 13 } }, msg) : null,
    h('div', { style: { flex: 1 } }),
    h(
      'div',
      { className: 'DialogFooter', style: { display: 'flex', gap: 12, justifyContent: 'flex-end' } },
      h('button', { className: 'DialogButton _DialogLayout Primary', style: { width: 150 }, disabled: busy || !name.trim(), onClick: send }, t('friends.window.addFriend.send')),
      h('button', { className: 'DialogButton _DialogLayout Secondary', style: { width: 150 }, onClick: props.close }, steamOr('#Button_Cancel', 'friends.window.addFriend.cancel')),
    ),
  );
}

// ---- New Epic friend requests: Steam's own "new friend invite" notification -----------------------
// Its click navigates to Steam's Invites; right after an Epic one, that opens the Epic window (whose
// "Friend Requests" group has Accept / Ignore) instead.
let epicInviteToastAt = 0;
on('social.friendRequest', (r: any) => {
  load();
  if (anyEpicGameRunning() || epicDnd()) return; // the game shows it / Epic's Do Not Disturb
  epicInviteToastAt = Date.now();
  emitFriendInviteRollup(Array.isArray(r && r.new) ? r.new.length : 1);
});
const navGuard = setInterval(() => {
  const ui = (window as any).SteamUIStore;
  if (!ui || typeof ui.Navigate !== 'function' || ui.__weenerInvites) return;
  ui.__weenerInvites = true;
  clearInterval(navGuard);
  const orig = ui.Navigate.bind(ui);
  ui.Navigate = (path: any, ...rest: any[]) => {
    if (typeof path === 'string' && /invite/i.test(path) && Date.now() - epicInviteToastAt < 60000) {
      epicInviteToastAt = 0;
      if (lastAccount) return openEpicFriends(lastAccount);
    }
    return orig(path, ...rest);
  };
}, 1000);
