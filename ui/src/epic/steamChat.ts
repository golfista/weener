// Epic chats in Steam's own chat window (user, 2026-12-08: "not like steam chat", "separate
// window", "reuse steam's and be 1:1"). Steam's chat window shows a FriendChat object from its
// FriendChatStore; for an Epic friend's stand-in id weener prepares that object so that:
// - history comes from epicd (Epic messages), built with Steam's own message builder;
// - sending goes to Epic (epicd social.send), through Steam's own send/echo/retry path;
// - nothing for the stand-in id reaches Steam's servers (acks, typing, history requests);
// - "you" in it is your Epic account, not your Steam one.
// Incoming Epic messages are appended to it when it exists.

import { call, on } from '../ipc';
import { steamReact } from '../steam/modules';
import { anyEpicGameRunning } from './launching';
import type { JsxPatch } from '../steam/jsxhook';
import { epicLogo } from './logo';
import { t } from '../i18n';

const prepared = new Map<number, any>(); // stand-in account id → FriendChat

function chatStore(): any {
  const a = (window as any).g_FriendsUIApp;
  const cs = a && (a.ChatStore || a.m_ChatStore);
  return cs && cs.FriendChatStore;
}

/** A Steam-shaped history response for Steam's own GetMessagesFromResponse. */
/**
 * Text from Epic is plain text: Steam's chat parser would read BBCode in it, so a friend typing
 * "[gameinvite …]" could forge an invite block (security review, 2026-12-09). Escaped the way
 * Steam's parser reads it (\\ a backslash, \[ a bracket), so it shows exactly as typed; only
 * weener's own invite blocks are BBCode.
 */
export function plainChatText(t: string): string {
  return String(t || '').replace(/\\/g, '\\\\').replace(/\[/g, '\\[');
}

function fakeResponse(list: Array<{ accountid: number; at: number; text: string }>) {
  const msgs = list.map((m, i) => ({
    accountid: () => m.accountid,
    timestamp: () => m.at,
    ordinal: () => i,
    message: () => m.text,
    reactions: () => [],
  }));
  // Steam reads them newest-first and reverses them.
  return { Body: () => ({ messages: () => msgs.slice().reverse() }) };
}

/**
 * Prepares Steam's FriendChat for an Epic friend. `epicId` = their Epic account id,
 * `selfPlayer` = your Epic account as a Steam player object (stand-in id).
 */
export function prepareEpicChat(standIn: number, epicId: string, selfPlayer: any, meEpicId: string) {
  const store = chatStore();
  if (!store) return null;
  const existing = prepared.get(standIn);
  if (existing) return existing;
  const fc = store.GetFriendChat(standIn, true);
  if (!fc) return null;
  patchFriendChatClass(fc);
  prepareEpicChatOn(fc, standIn, epicId, selfPlayer);
  (fc as any).__meEpicId = meEpicId;
  return fc;
}

/**
 * What Steam's desktop chat does for an incoming message besides the toast (FriendChat
 * OnReceivedNewMessage): its message sound, when the friend's settings allow it, and the chat
 * window's flash. (Steam's toast plays no sound on the desktop; only Big Picture's does.)
 */
export function epicMessageAlert(standIn: number) {
  const X = (window as any).g_FriendsUIApp;
  if (!X) return;
  const fc = prepared.get(standIn) || (X.ChatStore && X.ChatStore.FriendChatStore && X.ChatStore.FriendChatStore.GetFriendChat(standIn, false));
  try {
    const partner = fc ? fc.chat_partner : X.FriendStore.GetPlayer(standIn);
    const gamepad = typeof X.IsGamepadUIActive === 'function' && X.IsGamepadUIActive();
    const proto = fc ? Object.getPrototypeOf(fc) : friendChatProto;
    if (!gamepad && partner && partner.BPlayMessageSound() && proto && typeof proto.PlayFriendMessageSound === 'function') proto.PlayFriendMessageSound.call(fc);
  } catch (e) {
    console.warn('[weener] message sound', e);
  }
  if (!fc) return;
  // Steam's unread mark (the Friends & Chat button and the friend's row).
  try {
    const partner = fc.chat_partner;
    if (partner && partner.BShowMessageNotification() && !fc.m_bHasUnreadPriorityChatMessages && !X.FriendStore.GetUserDoNotDisturb()) {
      fc.m_bHasUnreadPriorityChatMessages = true;
      X.FriendStore.UpdateUnreadMessagesGlobal();
    }
  } catch {}
  try {
    if (X.FriendStore.GetUserDoNotDisturb()) return;
    const mode = X.SettingsStore.FriendsSettings.nChatFlashMode;
    const flash: Promise<boolean> = mode == 1 ? Promise.resolve(X.UIStore.IsChatWindowMinimized(fc)) : Promise.resolve(mode == 0);
    flash.then((yes) => yes && X.UIStore.FlashChatWindow(fc, true)).catch(() => {});
  } catch {}
}

/** An incoming Epic message, into the Steam chat window when that chat exists. */
on('social.message', (m: any) => {
  for (const [standIn, fc] of prepared) {
    if (fc.__epicId !== m.friend) continue;
    try {
      const msg = m.message || {};
      const [steamMsg] = fc.GetMessagesFromResponse(fakeResponse([{ accountid: standIn, at: Number(msg.at) || Math.floor(Date.now() / 1000), text: plainChatText(msg.text) }]));
      fc.InternalAppendChatMsg(steamMsg);
    } catch (e) {
      console.warn('[weener] epic chat append', e);
    }
  }
});

export function isPreparedEpicChat(standIn: number): boolean {
  return prepared.has(standIn);
}

// ---- Guard: every Epic conversation, however Steam created it -----------------------------------
// Steam re-creates chat tabs on its own (e.g. after its UI reloads) without weener's preparation,
// and would send their messages to Steam's servers. The FriendChat class itself is patched: for an
// Epic friend's stand-in id, sending / history / acks / typing always go the Epic way.

let resolveEpic: ((standIn: number) => { epicId: string; self: any } | null) | null = null;
/** How a stand-in id maps to an Epic friend (set by steamFriendsList). */
export function setEpicResolver(fn: (standIn: number) => { epicId: string; self: any } | null) {
  resolveEpic = fn;
}

let protoPatched = false;
/** Steam's FriendChat class (its message sound needs no conversation). */
let friendChatProto: any = null;
function patchFriendChatClass(sample: any) {
  if (protoPatched || !sample) return;
  const proto = Object.getPrototypeOf(sample);
  if (!proto || typeof proto.SendChatMessageInternal !== 'function') return;
  protoPatched = true;
  friendChatProto = proto;
  const epicOf = (fc: any) => {
    const id = Number(fc && fc.accountid_partner);
    if (fc && fc.__epicId) return true;
    const r = resolveEpic ? resolveEpic(id) : null;
    if (!r) return false;
    prepareEpicChatOn(fc, id, r.epicId, r.self);
    return true;
  };
  for (const name of ['SendChatMessageInternal', 'AckChatMsgOnServer', 'OnTyping', 'GetMessagesFromTimeRange', 'InitMessageSessionFromServer', 'LoadChatLogs']) {
    const orig = proto[name];
    if (typeof orig !== 'function') continue;
    proto[name] = function (this: any, ...args: any[]) {
      // An Epic conversation: its own (instance) method was just installed by prepareEpicChatOn.
      if (epicOf(this) && Object.prototype.hasOwnProperty.call(this, name)) return this[name](...args);
      // A stand-in id weener can't resolve yet (Epic friends still loading): never Steam's servers.
      const id = Number(this && this.accountid_partner);
      // Weener's stand-in range, old (3.9e9-) and current (4.0e9-4.29e9): never Steam's servers.
      if (id >= 3_900_000_000) {
        if (name === 'GetMessagesFromTimeRange') return Promise.resolve({ messages: [], moreAvailable: false });
        if (name === 'SendChatMessageInternal') return Promise.resolve(2);
        return undefined;
      }
      return orig.apply(this, args);
    };
  }
}

/** Installs the Epic behaviour on one FriendChat (instance methods). */
function prepareEpicChatOn(fc: any, standIn: number, epicId: string, selfPlayer: any) {
  if (fc.__epicId) return;
  fc.__epicId = epicId;
  fc.BIsVoiceAllowed = () => false;
  // No Steam notification while an Epic game runs here (the game shows its messages itself).
  const origNotify = fc.CheckShouldNotify;
  fc.CheckShouldNotify = function (this: any, ...a: any[]) {
    if (anyEpicGameRunning() || (epicDndFn && epicDndFn())) return;
    return origNotify && origNotify.apply(this, a);
  };
  // An Epic friend, never Steam's "not your friend" warning.
  fc.GetShowNonFriendWarning = () => false;
  fc.SetShowNonFriendWarning = () => {};
  try {
    Object.defineProperty(fc, 'is_friend_typing', { get: () => false, configurable: true });
  } catch {}
  prepared.set(standIn, fc);
  // "You" in this chat: your current Epic account (as a Steam player), never your Steam self.
  const epicSelf = () => (typeof selfPlayer === 'function' ? selfPlayer() : selfPlayer);
  const steamSelf = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Object.getPrototypeOf(fc)), 'self');
  Object.defineProperty(fc, 'self', { get: () => epicSelf() || (steamSelf && steamSelf.get ? steamSelf.get.call(fc) : undefined), configurable: true });
  const myId = () => (epicSelf() ? epicSelf().accountid : 0);
  fc.AckChatMsgOnServer = () => {};
  fc.OnTyping = () => {};
  fc.InitMessageSessionFromServer = () => {};
  fc.GetMessagesFromTimeRange = () =>
    call('social.history', { id: epicId }).then((h: any) => {
      // A party conversation ("party:<id>"): each message from its sender (their stand-in id).
      const party = epicId.startsWith('party:');
      // An open party invite (epicd keeps it in the history): Steam's own invite block.
      const g = fortniteGame && fortniteGame();
      const text = (m: any) => (m.invite && g ? `[gameinvite appid="${g.appId}" connect="weener-party:${m.invite}"][/gameinvite]` : plainChatText(m.text));
      const list = (Array.isArray(h) ? h : []).filter((m: any) => !m.invite || g).map((m: any) => ({ accountid: party ? (m.from === (fc.__meEpicId || '') ? myId() : senderAid ? senderAid(m.from) : standIn) : m.from === epicId ? standIn : myId(), at: Number(m.at) || 0, text: text(m) }));
      return { messages: fc.GetMessagesFromResponse(fakeResponse(list)), moreAvailable: false };
    });
  fc.LoadChatLogs = function () {
    if (this.m_bChatLogsLoaded) return Promise.resolve();
    this.m_bChatLogsLoaded = true;
    return this.InternalLoadChatLogs(false);
  };
  fc.SendChatMessageInternal = async function (text: string) {
    const echo = this.AppendLocalEchoChatMsg(text);
    this.m_strLastMessage = text;
    return this.SendWithRetries(echo, () =>
      (epicId.startsWith('party:') ? call('social.sendParty', { text }) : call('social.send', { to: epicId, text })).then(
        () => ({ GetEResult: () => 1, Body: () => ({ server_timestamp: () => Math.floor(Date.now() / 1000), ordinal: () => 0, message_without_bb_code: () => text, modified_message: () => '' }) }),
        () => ({ GetEResult: () => 2, Body: () => ({}) }),
      ),
    );
  };
}

// Patch the class as soon as any FriendChat exists (Steam's own or a restored Epic tab).
const guard = setInterval(() => {
  const store = chatStore();
  const sample = store && store.m_rgFriendChats && store.m_rgFriendChats[0];
  if (sample) {
    patchFriendChatClass(sample);
    // Already-restored Epic tabs: prepare them now.
    for (const fc of store.m_rgFriendChats) {
      const r = resolveEpic ? resolveEpic(Number(fc.accountid_partner)) : null;
      if (r) prepareEpicChatOn(fc, Number(fc.accountid_partner), r.epicId, r.self);
    }
  }
  if (protoPatched) clearInterval(guard);
}, 500);

// ---- Epic tabs in Steam's chat window: Steam-only buttons hidden --------------------------------
// Epic chat has no attachments ("Send Special"), voice or group chats. Each Steam component that
// draws an Epic conversation (props.chat is an Epic FriendChat) is wrapped in a marker element
// (display: contents, so layout is unchanged) and a style in the chat window hides those buttons
// inside the marker only; Steam tabs in the same window keep theirs.

export const epicChatMarkPatch: JsxPatch = {
  id: 'epic-chat-mark',
  apply(type, props, key, create) {
    if (typeof type !== 'function' || !props || props.__weenerMark) return;
    const chat = props.chat || (props.chatView && props.chatView.chat);
    if (!chat || !chat.__epicId) return;
    if ('refFileInput' in props) return; // Steam's Send Special menu: left to its own patch
    return create('div', { className: 'weener-epic-chat', style: { display: 'contents' }, children: create(type, { ...props, __weenerMark: true }) }, key);
  },
};

const epicChatCss = () =>
  '.weener-epic-chat .inviteAnotherFriendButton, .weener-epic-chat .FriendChatTypingNotification { display: none !important; }' +
  // Voice: Steam's own disabled voice box (what Steam shows where voice isn't available), so the
  // entry row keeps Steam's layout; it takes no clicks.
  ' .weener-epic-chat .ChatMessageEntryVoice { pointer-events: none !important; }' +
  // The Send Special button is the "+" for Epic's party actions in Epic tabs.
  ' .weener-epic-chat .KRQYA30hbUE- > svg { display: none !important; }' +
  ' .weener-epic-chat .KRQYA30hbUE-::after { content: "+"; font-size: 26px; line-height: 1; font-weight: 300; color: currentColor; }' +
  // Epic's own notice at the top of a conversation (user, 2026-12-08): Epic doesn't record text chats.
  ' .weener-epic-chat .chatHistory::before { content: ' + JSON.stringify(t('friends.chat.reportingOff')) + '; display: block; text-align: center; color: #8b929a; font-size: 12px; letter-spacing: 0.3px; padding: 14px 0 6px; }';
setInterval(() => {
  const pm = (window as any).g_PopupManager;
  for (const p of pm ? pm.GetPopups() : []) {
    const d = p && p.m_popup && p.m_popup.document;
    if (!d || !/chat/i.test(p.m_strName)) continue;
    let st = d.getElementById('weener-epic-chat-css');
    if (!st) {
      st = d.createElement('style');
      st.id = 'weener-epic-chat-css';
      d.head.appendChild(st);
    }
    const css = epicChatCss();
    if (st.textContent !== css) st.textContent = css;
  }
}, 1000);

/** Prepares every Epic conversation Steam has (tabs it restored before Epic friends loaded). */
export function rescanEpicChats() {
  const store = chatStore();
  if (!store || !store.m_rgFriendChats) return;
  if (store.m_rgFriendChats[0]) patchFriendChatClass(store.m_rgFriendChats[0]);
  for (const fc of store.m_rgFriendChats) {
    const r = resolveEpic ? resolveEpic(Number(fc.accountid_partner)) : null;
    if (r) prepareEpicChatOn(fc, Number(fc.accountid_partner), r.epicId, r.self);
  }
}

// ---- A small Epic logo on Epic tabs (user, 2026-12-08), Steam and Epic chats share one window ---

export const epicChatTabPatch: JsxPatch = {
  id: 'epic-chat-tab',
  apply(type, props, key, create) {
    // Steam's tab name component: props { tab } only, and it reads the app context (contextType).
    if (typeof type !== 'function' || !props || props.__weenerTab || !props.tab || typeof props.tab.GetChatView !== 'function' || Object.keys(props).length !== 1 || !(type as any).contextType) return;
    let chat: any;
    try {
      const v = props.tab.GetChatView();
      chat = v && v.chat;
    } catch {}
    if (!chat || !chat.__epicId) return;
    return create('div', {
      style: { display: 'flex', alignItems: 'center', minWidth: 0 },
      children: [create(type, { ...props, __weenerTab: true }, 't'), create('div', { style: { marginLeft: 1, color: '#8f98a0', display: 'flex', flexShrink: 0 }, children: epicLogo(create, 11) }, 'e')],
    }, key);
  },
};

/**
 * Steam drew the chat tabs it restored at start-up before Epic friends existed (blank names, "not
 * your friend"): its chat windows' components redraw once Epic friends are known.
 */
export function redrawChatWindows() {
  const pm = (window as any).g_PopupManager;
  for (const p of pm ? pm.GetPopups() : []) {
    const d = p && p.m_popup && p.m_popup.document;
    if (!d || !/chat/i.test(p.m_strName)) continue;
    const seen = new Set<any>();
    for (const el of d.querySelectorAll('*')) {
      const k = Object.keys(el).find((x) => x.startsWith('__reactFiber'));
      let f = k ? (el as any)[k] : null;
      for (let i = 0; f && i < 6; i++, f = f.return) {
        const sn = f.stateNode;
        if (sn && typeof sn.forceUpdate === 'function' && !seen.has(sn)) {
          seen.add(sn);
          try {
            sn.forceUpdate();
          } catch {}
        }
      }
    }
  }
}

// ---- Fortnite party invites as Steam's own invite block (user, 2026-12-08) -----------------------
// An invite becomes a [gameinvite] message in the friend's Epic tab, which Steam draws as its native
// invite block; its Join (GameInvite.AcceptGameInvite) accepts the Epic party invite with the EOS
// token, then opens Fortnite through Steam (CLAUDE.md 11.1).

let inviteClassPatched = false;
// Installed as soon as Steam's invite store exists: invite blocks also come with a conversation's
// history, and Steam's own accept would try to launch the Fortnite shortcut as a Steam game
// ("Game configuration unavailable").
const invitePatchTimer = setInterval(() => {
  // (Only after weener's start-up: never while Steam is still building its stores.)
  const w = window as any;
  if (!w.__weener || !w.__weener.readyAt) return;
  try {
    patchInviteClass();
  } catch {}
  if (inviteClassPatched) clearInterval(invitePatchTimer);
}, 1000);

function patchInviteClass() {
  if (inviteClassPatched) return;
  const a = (window as any).g_FriendsUIApp;
  const gis = a && a.ChatStore && a.ChatStore.GameInviteStore;
  if (!gis) return;
  // A sample invite (for an id no account has) gives the invite class.
  const sample = gis.RegisterGameInvite(1, 1, 0, 'weener-sample', '', undefined);
  const proto = sample && Object.getPrototypeOf(sample);
  if (!proto || typeof proto.AcceptGameInvite !== 'function') return;
  inviteClassPatched = true;
  // Steam shows its full invite block (with the button) only while the inviter plays that Steam
  // app: an Epic party invite stays pending until accepted, dismissed or old.
  const storeProto = Object.getPrototypeOf(gis);
  const origPending = storeProto.GetPendingInvite;
  storeProto.GetPendingInvite = function (this: any, id: number, ...rest: any[]) {
    const t = this.m_mapLatestInvite && this.m_mapLatestInvite.get(id);
    if (t && /^weener-party:/.test(String(t.connectString || ''))) return t.bDismissed || t.bAccepted || t.bOld ? undefined : t;
    return origPending.call(this, id, ...rest);
  };
  const orig = proto.AcceptGameInvite;
  proto.AcceptGameInvite = function (this: any, ...args: any[]) {
    const m = /^weener-party:(.+)$/.exec(String(this.connectString || ''));
    if (!m) return orig.apply(this, args);
    this.bAccepted = true;
    // As Steam's own accept does: recorded with the invite store, which redraws the block as
    // "You accepted an invitation" at once.
    try {
      gis.RecordDismissTime(this);
    } catch {}
    const partyId = m[1];
    call('social.joinParty', { partyId })
      .catch((e: any) => console.warn('[weener] party join', e))
      .finally(() => {
        try {
          const g = fortniteGame && fortniteGame();
          const o = g && (window as any).appStore.GetAppOverviewByAppID(g.appId);
          if (o) (window as any).SteamClient.URL.ExecuteSteamURL('steam://rungameid/' + o.GetGameID());
        } catch (e) {
          console.warn('[weener] open Fortnite', e);
        }
      });
  };
}

let fortniteGame: (() => { appId: number } | undefined) | null = null;
/** How to find the Fortnite library entry (set by the UI that knows the library). */
export function setFortniteFinder(fn: () => { appId: number } | undefined) {
  fortniteGame = fn;
}

/** Puts a Fortnite invite into the inviter's Epic tab (prepared Steam chat). */
export function addInviteToChat(standIn: number, fc: any, partyId: string) {
  patchInviteClass();
  const g = fortniteGame && fortniteGame();
  if (!fc || !g) return;
  const text = `[gameinvite appid="${g.appId}" connect="weener-party:${partyId}"][/gameinvite]`;
  try {
    const [msg] = fc.GetMessagesFromResponse(fakeResponse([{ accountid: standIn, at: Math.floor(Date.now() / 1000), text }]));
    fc.InternalAppendChatMsg(msg);
  } catch (e) {
    console.warn('[weener] invite into chat', e);
  }
}

/**
 * You invited an Epic friend to your party (Invite to Party in the "+" menu or the friend menu):
 * Steam's own invite block from you ("You invited … to play Fortnite") goes into their Epic chat,
 * as Steam does for a Steam game invite (user, 2026-12-09).
 */
export function noteInviteSent(epicId: string) {
  patchInviteClass();
  const g = fortniteGame && fortniteGame();
  const fc = [...prepared.values()].find((c) => c && c.__epicId === epicId);
  const self = (window as any).__weenerEpicStore && (window as any).__weenerEpicStore.m_self;
  if (!fc || !g || !self) return;
  const text = `[gameinvite appid="${g.appId}" connect="weener-sent:${Date.now()}"][/gameinvite]`;
  try {
    const [msg] = fc.GetMessagesFromResponse(fakeResponse([{ accountid: Number(self.accountid), at: Math.floor(Date.now() / 1000), text }]));
    fc.InternalAppendChatMsg(msg);
  } catch (e) {
    console.warn('[weener] sent invite into chat', e);
  }
}

/**
 * Steam's invite block shows its full form (with its button) only while the inviter's persona plays
 * the invite's app id. For an Epic party invite it gets a read-only view of the inviter that plays
 * that app (the Epic friend's data itself is unchanged).
 */
export const epicInviteBlockPatch: JsxPatch = {
  id: 'epic-invite-block',
  apply(type, props, key, create) {
    const inv = props && props.gameInvite;
    if (!inv || props.__weenerInvite || !props.inviter || !/^weener-party:/.test(String(inv.connectString || ''))) return;
    const inviter = props.inviter;
    // Objects that inherit everything from the real ones, with only the played app id set.
    const persona = Object.create(inviter.persona);
    Object.defineProperty(persona, 'm_unGamePlayedAppID', { value: inv.appID });
    const view = Object.create(inviter);
    Object.defineProperty(view, 'persona', { value: persona });
    return create(type, { ...props, inviter: view, __weenerInvite: true }, key);
  },
};

// ---- "+" in Epic tabs: Steam's Send Special button and menu, with Epic's party actions ------------
// Steam's button (paperclip, OnEmbedClick) opens its menu component { chatView, refFileInput,
// fnInsertText }; for an Epic chat that menu lists Invite to Party / Ask to Join Party instead of
// Steam's attachments (Epic chat has none). Its items are created right after the menu element.
let embedEpicId = '';
let embedAt = 0;
let embedIndex = 0;

export const epicEmbedMenuPatch: JsxPatch = {
  id: 'epic-embed-menu',
  hosts: true,
  apply(type, props, key, create) {
    if (!props) return;
    if (props.chatView && 'refFileInput' in props && 'fnInsertText' in props) {
      const chat = props.chatView.chat;
      embedEpicId = chat && chat.__epicId ? chat.__epicId : '';
      embedAt = Date.now();
      embedIndex = 0;
      return;
    }
    if (!embedEpicId || Date.now() - embedAt > 500 || props.__weenerEmbed || !('onSelected' in props)) return;
    // Steam's menu gives each of its items a ref, so each of Steam's items is swapped for one of
    // Epic's (a Fragment can't hold a ref and made the menu fail to open): the first becomes
    // Invite to Party, the second Ask to Join Party, any others go.
    const id = embedEpicId;
    const n = embedIndex++;
    const epicItems: [string, string][] = [
      [t('friends.party.invite'), 'social.inviteToParty'],
      [t('friends.party.ask'), 'social.askToJoin'],
    ];
    if (n >= epicItems.length) return null;
    const [text, rpc] = epicItems[n];
    return create(type, { ...props, disabled: false, onSelected: () => call(rpc, { id }).then(() => rpc === 'social.inviteToParty' && noteInviteSent(id)).catch((e: any) => console.warn('[weener] ' + rpc, e)), children: text, __weenerEmbed: true }, key);
  },
};

/** The stand-in Steam id of an Epic account (made if needed): set by steamFriendsList. */
let senderAid: ((epicId: string) => number) | null = null;
export function setSenderResolver(fn: (epicId: string) => number) {
  senderAid = fn;
}

/** A party chat message: into the party conversation (if Steam has it), from its sender. */
on('social.partyMessage', (m: any) => {
  const fc = [...prepared.values()].find((c) => c.__epicId === 'party:' + m.party);
  if (!fc || !senderAid) return;
  try {
    const msg = m.message || {};
    const [steamMsg] = fc.GetMessagesFromResponse(fakeResponse([{ accountid: senderAid(String(msg.from || '')), at: Number(msg.at) || Math.floor(Date.now() / 1000), text: plainChatText(msg.text) }]));
    fc.InternalAppendChatMsg(steamMsg);
  } catch (e) {
    console.warn('[weener] party chat append', e);
  }
});

let epicDndFn: (() => boolean) | null = null;
/** Epic's own Do Not Disturb (no Steam notification for Epic chats while on). */
export function setEpicDndReader(fn: () => boolean) {
  epicDndFn = fn;
}
