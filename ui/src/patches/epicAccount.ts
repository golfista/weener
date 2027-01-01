// The Epic account menu at the top right, next to Steam's account menu, built from Steam's own
// account-menu component.
//
// Steam's account pill is a menu component rendered with `{ title: 'Account Menu', menuItems,
// menuContent, popupClass, … children }` (children = avatar, name, chevron, wallet). weener
// renders the same component again, just before it, with the active Epic account and Steam's
// menu-item data format ({ name, onClick, children } / a separator entry):
//   Account Details: <name>  → Epic's account page, in Steam's browser
//   View My Wallet           → Epic's wallet (payments) page, in Steam's browser
//   Epic Rewards Balance     → Epic's rewards page (user, 2026-12-08)
//   Redeem                   → https://www.epicgames.com/redeem, in Steam's browser
//   Change Account…          → a "Change account" dialog like Steam's, switching Epic accounts
//   Sign Out of Account…     → signs the active Epic account out (asks first)
//   View My Profile          → the account's Epic profile page (store.epicgames.com/u/<id>)

import { h, useEffect, useState } from '../h';
import { VERSION_LABEL } from '../version';
import { steamText, t, type TKey } from '../i18n';
/** The menus' entry for weener's settings page: "weener <version>" (user, 2026-12-10, instead of "weener Settings"). */
const MENU_LABEL = `weener ${VERSION_LABEL}`;
import type { JsxPatch } from '../steam/jsxhook';
import { call, on } from '../ipc';
import { mainWindow, navigate, openInSteamBrowser } from '../steam/router';
import { steamModules } from '../steam/modules';
import { withBoundary } from './boundary';
import { openEpicPage, startEpicSignIn, loginStatus, setAfterAccountAdded } from '../epic/login';
import { EpicAvatar, epicPictureUrl } from '../epic/avatars';
import { EpicDialogHost, EpicFriendsHost, epicOnlineCount, onEpicFriendsChanged, openEpicFriends } from '../epic/friendsWindow';
import { epicAway, epicOnline, epicPlayingElsewhere, onEpicPresenceChanged } from '../epic/social';
import { anyEpicGameRunning, launchUnderWay, onLaunchChanged } from '../epic/launching';
import { epicGame } from '../epic/state';
import { epicOwners } from '../epic/ownership';
import { setLaunchAccountChooser } from '../epic/installs';
import { LABEL_NAME_USE, LABEL_ROW_USE, WALLET_BALANCE_USE, learnSteamClass, steamAvatarClasses } from '../steam/classes';
import { bigPictureOnScreen, bigPictureWindow, closeEpicAccountChooser, openEpicAccountChooser, openInBigPicture } from '../epic/accountChooser';
import { epicLogo } from '../epic/logo';
import { findSteamParts, openGuide } from '../pages/Onboarding';
import { settingsParts } from '../steam/settingsParts';
import { askAccountOnLaunchEnabled, setAskAccountOnLaunch } from '../epic/installs';
import { epicBalanceShown, usePillPrefs } from '../epic/pillPrefs';
import { openWeenerSettings } from './settingsPage';

export const EPIC_ACCOUNT_URL = 'https://accounts.epicgames.com/account/personal';
// Epic redirects this to its wallet page (www.epicgames.com/site/wallet).
export const EPIC_WALLET_URL = 'https://accounts.epicgames.com/account/payments?p=epicgames';
export const EPIC_REWARDS_URL = 'https://accounts.epicgames.com/account/rewards';
export const EPIC_REDEEM_URL = 'https://www.epicgames.com/redeem';
/** An account's Epic profile page (Epic's store profiles). */
export const epicProfileUrl = (id: string) => `https://store.epicgames.com/u/${id}`;

// Steam's classes for the account menu's "label: <blue name>" items (from its account menu).
// Found in Steam's code by pattern (both builds); the beta's values until then (review 2026-12-15).
let LABEL_ROW = 'D2uFEpx2-Y4-';
let LABEL_NAME = 'B-2aWlfRh60-';
learnSteamClass('label-row', LABEL_ROW_USE, LABEL_ROW, (c) => (LABEL_ROW = c));
learnSteamClass('label-name', LABEL_NAME_USE, LABEL_NAME, (c) => (LABEL_NAME = c));

export interface Account {
  id: string;
  displayName: string;
  active: boolean;
  needsSignIn?: boolean;
}

let accounts: Account[] = [];
let accountsAsked = false;
const listeners = new Set<() => void>();
function loadAccounts() {
  call('accounts.list')
    .then((r: any) => ((accounts = r.accounts || []), listeners.forEach((cb) => cb()), setTimeout(checkWebSession, 1500)))
    .catch(() => {});
}
on('accounts.changed', (r: any) => ((accounts = r.accounts || []), listeners.forEach((cb) => cb())));

function useAccounts(): Account[] {
  const [, bump] = useState(0);
  useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    listeners.add(cb);
    if (!accounts.length) loadAccounts();
    return () => listeners.delete(cb);
  }, []);
  return accounts;
}

const Avatar = EpicAvatar;

/** The signed-in Epic accounts and their changes (Big Picture's account page uses them too). */
export function epicAccounts(): Account[] {
  // (Loaded on first use: Big Picture can ask before the desktop pill was ever drawn.)
  if (!accounts.length && !accountsAsked) (accountsAsked = true), loadAccounts();
  return accounts;
}
export function onEpicAccountsChanged(cb: () => void): () => void {
  listeners.add(cb);
  return () => void listeners.delete(cb);
}
/** Makes another signed-in Epic account the active one. */
export function switchEpicAccount(id: string): Promise<unknown> {
  // (picked in weener's window: an answer from elsewhere comes too late)
  if (outside) outside.stop();
  const a = accounts.find((x) => x.id === id);
  return !a || a.active ? Promise.resolve() : call('accounts.setActive', { id }, 120000);
}

/** One of Steam's own texts with its values filled in; weener's `fallback` text (with {value}) only if Steam's table lacks the token. */
export function steamOr(token: string, fallback: TKey, ...args: (string | number)[]): string {
  const s = steamText(token, ...args);
  return s === token ? t(fallback, { value: args[0] ?? '' }) : s;
}
const AT = '\u0001';
/** A Steam text with one value (%1$s) as the text before it and after it, for rows that draw the value in their own element. */
export function steamAround(token: string, fallback: TKey): [before: string, after: string] {
  const s = steamOr(token, fallback, AT);
  const i = s.indexOf(AT);
  return i < 0 ? [s, ''] : [s.slice(0, i), s.slice(i + 1)];
}

/** Steam's own "View Friends List (14 Online)" (its Friends menu), with the Epic count. */
function steamFriendsLabel(n: number): string {
  return n > 0 ? steamOr('#Menu_ViewFriendsList', 'account.fallback.friendsOnline', n) : steamOr('#Friends_GoToFriends', 'account.fallback.friends');
}

/**
 * The pill's picture in Steam's own avatar frame (as on Steam's account pill: X-Small, with the
 * status line on the right); the Epic picture drawn on its colours. Until that picture is drawn,
 * the plain Epic avatar.
 */
function pillAvatar(create: any, active: any, offline: boolean, presence: string, badge: any = null) {
  // No Epic account yet: the Epic logo itself (user, 2026-12-09), on a dark tile the avatar's size.
  if (!active)
    return create('div', { style: { width: 24, height: 24, borderRadius: 2, background: '#202227', display: 'flex', alignItems: 'center', justifyContent: 'center', flexShrink: 0 }, children: epicLogo(create, 18, 'logo') }, 'a');
  const url = active ? epicPictureUrl(active.id) : undefined;
  if (!url) return create('div', { style: { position: 'relative', display: 'flex' }, children: [create(Avatar, { account: active, size: 24, dim: offline }, 'img'), badge] }, 'a');
  // Steam's avatar frame classes for this Steam build (stable Steam's differ from the beta's)
  const ac = steamAvatarClasses();
  return create(
    'div',
    {
      className: `${ac.holder} avatarHolder no-drag X-Small ${presence}`,
      children: [
        create('div', { className: `${ac.status} avatarStatus right` }, 's'),
        create('img', { className: `${ac.avatar} avatar`, draggable: false, src: url, style: offline ? { filter: 'grayscale(1)', opacity: 0.6 } : undefined }, 'i'),
        badge,
      ],
      style: { position: 'relative' },
    },
    'a',
  );
}

// ---- "Change account" dialog (Steam's look, from a capture of the real one) -----------------

// Dialogs open in Steam's own modal layer: Steam's modal host component (`{active, children}`,
// which asks the window's modal manager for a portal; Steam's Sign Out dialog uses it) around
// Steam's confirm dialog (`{strTitle, strDescription, strOKButtonText, onOK, onCancel, …}`).
// Both are picked up by props shape when Steam renders its Sign Out dialog. Steam's modal layer
// handles the Store/Community web view itself: weener's own overlay did not (it showed over the
// store but took no clicks, 2026-12-07).
let steamModal: { Host: any; Dialog: any } | null = null;
function captureSteamModal(type: any, props: any) {
  if (steamModal || typeof type !== 'function' || !props || typeof props.active !== 'boolean') return;
  const c = props.children;
  const cp = c && c.props;
  if (!cp || typeof c.type !== 'function' || typeof cp.onOK !== 'function' || typeof cp.onCancel !== 'function' || !('strTitle' in cp) || !('strDescription' in cp)) return;
  if (Object.keys(props).some((k) => k !== 'active' && k !== 'children')) return;
  steamModal = { Host: type, Dialog: c.type };
}

export interface DialogSpec {
  title: string;
  description: string;
  /** OK button text; without it the dialog has one button that closes it. */
  okText?: string;
  onOK?: () => void;
  body?: (close: () => void) => any;
  /** Title and text centered (Steam's account switcher). */
  centered?: boolean;
  /** Only the × closes it (no OK/Cancel). */
  noButtons?: boolean;
  /** The body brings its own title and text (Steam's switcher markup): no dialog header. */
  bare?: boolean;
  /** In Big Picture: another title, text and body (made for a controller), instead of the desktop's. */
  big?: { title: string; text: string; body: (close: () => void) => any };
  /** However it was closed. */
  onClosed?: () => void;
}
let modal: DialogSpec | null = null;
const modalListeners = new Set<() => void>();
/** Steam's own confirm dialog in its modal layer (used by WEENER's page too). Returns what closes it. */
export function openModal(spec: DialogSpec): () => void {
  const closeBig = openModalInBigPicture(spec);
  if (closeBig) return closeBig;
  modal = spec;
  modalListeners.forEach((cb) => cb());
  return () => void (modal === spec && closeModalNow());
}
function closeModalNow() {
  const was = modal;
  modal = null;
  modalListeners.forEach((cb) => cb());
  if (was && was.onClosed) was.onClosed();
}

/**
 * Big Picture: the dialog in Big Picture's own window, with Steam's own showModal and dialog. The host
 * above lives in Steam's desktop window, which nobody sees then: with one saved Steam sign-in (Steam's
 * own Change account window needs two) Play waited for a choice that was never on screen (user,
 * 2027-01-01: "if I hit change account, it doesn't show the pop-up"; Fortnite "did nothing").
 */
function openModalInBigPicture(spec: DialogSpec): (() => void) | null {
  if (!bigPictureOnScreen()) return null;
  const parts = findSteamParts();
  const w = bigPictureWindow();
  if (!parts || !w) return null;
  let handle: any = null;
  let closeIt: (() => void) | null = null;
  const Body = (p: { closeModal?: () => void }) => {
    const close = () => (p.closeModal ? p.closeModal() : handle && handle.Close());
    closeIt = close;
    const ok = spec.onOK;
    return h(parts.Dialog, {
      strTitle: spec.big ? spec.big.title : spec.title,
      strDescription: spec.big ? spec.big.text : spec.description,
      ...(ok ? { strOKButtonText: spec.okText, onOK: () => (ok(), close()) } : { bAlertDialog: true, strOKButtonText: steamText('#Button_Cancel'), onOK: close }),
      onCancel: close,
      closeModal: close,
      children: spec.big ? spec.big.body(close) : spec.body ? spec.body(close) : null,
    });
  };
  Promise.resolve(parts.show(h(Body, null), w, { strTitle: 'weener', fnOnClose: () => spec.onClosed && spec.onClosed() }))
    .then((hd: any) => (handle = hd || null))
    .catch((e: any) => console.warn('[weener] dialog in Big Picture', e));
  return () => (closeIt ? closeIt() : handle && handle.Close());
}

// Steam's account switcher centers its title and text; its confirm dialog doesn't.
function ensureDialogCss() {
  const w: any = mainWindow();
  const doc = w && w.document;
  if (!doc || doc.getElementById('weener-dialog-css')) return;
  const el = doc.createElement('style');
  el.id = 'weener-dialog-css';
  el.textContent = '.weener-centered-dialog .DialogHeader, .weener-centered-dialog .DialogBody { text-align: center; } .weener-bare-dialog .DialogHeader, .weener-bare-dialog .DialogFooter { display: none; }';
  doc.head.appendChild(el);
}

function ModalHost() {
  const [, bump] = useState(0);
  useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    modalListeners.add(cb);
    return () => modalListeners.delete(cb);
  }, []);
  if (!modal) return null;
  const spec = modal;
  ensureDialogCss();
  const close = closeModalNow;
  const body = spec.body ? spec.body(close) : null;
  if (steamModal) {
    const ok = spec.onOK;
    const dialog = h(steamModal.Dialog, {
      strTitle: spec.title,
      strDescription: spec.description,
      ...(spec.noButtons ? { bProgressDialog: true } : ok ? { strOKButtonText: spec.okText, onOK: () => (ok(), close()) } : { bAlertDialog: true, strOKButtonText: steamText('#Button_Cancel'), onOK: close }),
      ...(spec.bare ? { className: 'weener-bare-dialog' } : spec.centered ? { className: 'weener-centered-dialog' } : {}),
      onCancel: close,
      closeModal: close,
      children: body,
    });
    return h(steamModal.Host, { active: true, children: dialog });
  }
  // Fallback (Steam's modal host not found): a plain overlay in the main window.
  const w: any = mainWindow();
  const mods = steamModules();
  if (!w || !mods) return null;
  const box = h(
    'div',
    { onClick: (e: any) => e.target === e.currentTarget && close(), style: { position: 'fixed', inset: 0, background: 'rgba(0,0,0,0.75)', zIndex: 10000, display: 'flex', alignItems: 'center', justifyContent: 'center' } },
    h(
      'div',
      { style: { position: 'relative', width: 810, background: 'radial-gradient(ellipse at top, #3d4450 0%, #23262e 70%)', boxShadow: '0 0 40px rgba(0,0,0,0.8)', padding: '36px 40px', color: '#dcdedf', textAlign: 'center' } },
      h('div', { onClick: close, style: { position: 'absolute', right: 16, top: 10, fontSize: 22, color: '#8b929a', cursor: 'pointer' } }, '×'),
      h('div', { style: { fontSize: 28, fontWeight: 700, color: '#ffffff' } }, spec.title),
      h('div', { style: { fontSize: 16, color: '#b8bcbf', marginTop: 10 } }, spec.description),
      body,
      h(
        'div',
        { style: { display: 'flex', justifyContent: 'center', gap: 12, marginTop: 30 } },
        spec.onOK ? h('button', { className: 'DialogButton _DialogLayout Primary Focusable', style: { width: 'auto', minWidth: 160 }, onClick: () => (spec.onOK!(), close()) }, spec.okText) : null,
        h('button', { className: 'DialogButton _DialogLayout Focusable', style: { width: 'auto', minWidth: 160 }, onClick: close }, steamText('#Button_Cancel')),
      ),
    ),
  );
  return mods.ReactDOM.createPortal(box, w.document.body);
}

// Steam's own account switcher, its markup and classes copied from the real one (captured
// 2026-12-08): `form > DialogBody > SW.root > [SW.head > h2 + text] + SW.list > tiles`, each tile
// `SW.tile SW.user Panel > SW.frame > picture` + name + second line; Steam's CSS gives the hover
// (frame border, names fade in) and the boxed + of "Add Account". The class names come from
// Steam's build: if an update renames them (no CSS rule for SW.root), the inline version below is
// used instead.
const SW = {
  root: 'J2EqT-H6LPA-',
  head: 'Catu-Nc52Eg-',
  title: 'xtBr-L5Owus- h7ttK49pfIk-',
  text: '_9t3IjTej7UM-',
  list: 'JP-uQ9bgt4Q- Panel',
  tile: 'NYFwsUw3zBw-',
  user: 'AEJ-hUMSXr0-',
  add: 'Rkk7CwqzO4E-',
  frame: 'wgcVdagL2Lo-',
  name: 'JDKRfeNuz4w- fp-GXibSTwI-',
  sub: 'JDKRfeNuz4w- AykEVOIpXsk-',
};
let swCss: boolean | null = null;
function steamSwitcherCss(): boolean {
  if (swCss !== null) return swCss;
  const w: any = mainWindow();
  if (!w) return false;
  for (const sheet of w.document.styleSheets) {
    let rules: any;
    try {
      rules = sheet.cssRules;
    } catch {
      continue;
    }
    for (const r of rules) if (String(r.cssText).includes('.' + SW.root)) return (swCss = true);
  }
  // not loaded yet: weener's tiles this time, looked for again next time (review 2026-12-15)
  return false;
}
// Steam's plus icon from its "Add Account" tile.
const plusSvg = () => h('svg', { viewBox: '0 0 38 38', fill: 'none', xmlns: 'http://www.w3.org/2000/svg' }, h('rect', { x: '16.1289', y: '0.00195312', width: '6.29152', height: '37.1457', fill: 'currentColor' }), h('rect', { x: '37.8477', y: '15.4292', width: '6.29152', height: '37.1457', transform: 'rotate(90 37.8477 15.4292)', fill: 'currentColor' }));

/** `only`: just these accounts and no "Add Account" (Switch for a game another account owns). */
/** An account picked in a switcher: it becomes active, then (if given) what the pick was for. */
function choose(a: Account, props: { close: () => void; onChosen?: (id: string) => void }) {
  const done = switchEpicAccount(a.id);
  props.close();
  if (props.onChosen) done.then(() => props.onChosen!(a.id)).catch((e: any) => console.warn('[weener] switch', e));
}

function SteamSwitcher(props: { close: () => void; title?: string; text?: string; only?: string[]; onChosen?: (id: string) => void; onAdd?: () => void; pick?: StreamPick }) {
  const all = useAccounts();
  const list: Account[] = props.pick ? (props.pick.accounts as Account[]) : props.only ? all.filter((a) => props.only!.includes(a.id)) : all;
  const pick = props.pick;
  const item = (key: string, cls: string, role: string, onClick: () => void, frame: any, name: string, sub: string) =>
    h(
      'div',
      { key, role: 'listitem', style: { display: 'contents' } },
      h(
        'div',
        { className: `${SW.tile} ${cls} Panel Focusable`, role, tabIndex: 0, onClick, onKeyDown: (e: any) => (e.key === 'Enter' || e.key === ' ') && onClick() },
        h('div', { className: SW.frame }, frame),
        h('div', { className: SW.name }, name),
        h('div', { className: SW.sub }, sub),
      ),
    );
  return h(
    'div',
    { className: SW.root, 'data-weener-accounts': '' },
    h('div', { className: SW.head }, h('h2', { className: SW.title }, props.title || steamText('#ChangeUser_Title')), h('div', { className: SW.text }, props.text || t('account.chooser.subtitle'))),
    h(
      'div',
      { className: SW.list, role: 'list' },
      ...list.map((a) =>
        item(a.id, SW.user, 'button', () => (pick ? (props.close(), pick.onPick(a.id)) : choose(a, props)), h(Avatar, { account: a, size: 96, fill: true }), a.displayName, a.active ? t('account.chooser.current') : t('account.epicAccount')),
      ),
      pick ? null : props.onAdd ? item('+add', SW.add, 'link', props.onAdd, plusSvg(), steamText('#Login_AddAccount'), '') : props.only ? null : item('+add', SW.add, 'link', () => (props.close(), startSignIn()), plusSvg(), steamText('#Login_AddAccount'), ''),
    ),
  );
}

// Fallback when Steam's switcher classes aren't there: pictures in a row; hovering one shows its
// name under it (bold) with a grey second line; hovering + boxes it and shows "Add Account".
function AccountTiles(props: { close: () => void; only?: string[]; onChosen?: (id: string) => void }) {
  const all = useAccounts();
  const list = props.only ? all.filter((a) => props.only!.includes(a.id)) : all;
  const [hover, setHover] = useState<string | null>(null);
  const label = (title: string, sub?: string) =>
    h(
      'div',
      { style: { position: 'absolute', left: 0, top: 70, textAlign: 'left', whiteSpace: 'nowrap', pointerEvents: 'none' } },
      h('div', { style: { fontSize: 20, fontWeight: 700, color: '#ffffff' } }, title),
      sub ? h('div', { style: { fontSize: 16, color: '#8b929a' } }, sub) : null,
    );
  const tile = (id: string, child: any, onClick: () => void, name: string, sub: string, active: boolean) =>
    h(
      'div',
      { key: id, style: { position: 'relative' }, onMouseEnter: () => setHover(id), onMouseLeave: () => setHover((x: string | null) => (x === id ? null : x)) },
      h(
        'div',
        {
          onClick,
          className: 'Focusable',
          tabIndex: 0,
          onFocus: () => setHover(id),
          style: { cursor: 'pointer', outline: hover === id ? '2px solid #ffffff' : active ? '2px solid #1a9fff' : 'none', outlineOffset: 1, boxShadow: '0 6px 14px rgba(0,0,0,0.6)' },
        },
        child,
      ),
      hover === id ? label(name, sub) : null,
    );
  const addId = '+add';
  return h(
    'div',
    { style: { paddingBottom: 64 }, 'data-weener-accounts': '' },
    h(
      'div',
      { style: { display: 'flex', justifyContent: 'center', alignItems: 'center', gap: 28, marginTop: 24, flexWrap: 'wrap' } },
      ...list.map((a) => tile(a.id, h(Avatar, { account: a, size: 60 }), () => choose(a, props), a.displayName, a.active ? t('account.chooser.current') : t('account.epicAccount'), a.active)),
      h(
        'div',
        { key: addId, style: { position: 'relative' }, onMouseEnter: () => setHover(addId), onMouseLeave: () => setHover((x: string | null) => (x === addId ? null : x)) },
        h(
          'div',
          {
            onClick: () => (props.close(), startSignIn()),
            className: 'Focusable',
            tabIndex: 0,
            onFocus: () => setHover(addId),
            style: { cursor: 'pointer', width: 40, height: 40, margin: 10, boxSizing: 'border-box', border: hover === addId ? '3px solid #ffffff' : '3px solid transparent', color: '#ffffff', fontSize: 40, lineHeight: '30px', textAlign: 'center', fontWeight: 300 },
          },
          '+',
        ),
        hover === addId ? label(steamText('#Login_AddAccount')) : null,
      ),
    ),
  );
}

interface SwitcherOptions {
  title: string;
  text: string;
  only?: string[];
  onChosen?: (id: string) => void;
  pick?: StreamPick;
  /** With weener's "Choose the Epic account when launching" (the question before a launch). */
  ask?: boolean;
  /** Closed without a choice. */
  onCancel?: () => void;
}

/** weener's account list for Big Picture: Steam's own buttons in a column, so a controller reaches them. */
function BigPictureAccounts(props: SwitcherOptions & { close: () => void }) {
  const all = useAccounts();
  const [ask, setAsk] = useState(askAccountOnLaunchEnabled());
  const S = settingsParts();
  const Panel = S.Focusable;
  const Button = S.Button || 'button';
  const list: Account[] = props.pick ? (props.pick.accounts as Account[]) : props.only ? all.filter((a) => props.only!.includes(a.id)) : all;
  const row = (key: string, icon: any, name: string, sub: string, onClick: () => void, first = false) =>
    h(
      Button,
      { key, onClick, autoFocus: first, style: { width: '100%', height: 'auto', padding: '10px 16px', marginBottom: 8 } },
      h(
        'div',
        { style: { display: 'flex', alignItems: 'center', gap: 16, textAlign: 'left' } },
        h('div', { style: { width: 48, height: 48, flexShrink: 0, display: 'flex', alignItems: 'center', justifyContent: 'center' } }, icon),
        h('div', { style: { minWidth: 0 } }, h('div', { style: { fontSize: 18, lineHeight: '24px', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' } }, name), sub ? h('div', { style: { fontSize: 13, lineHeight: '18px', opacity: 0.7 } }, sub) : null),
      ),
    );
  const rows = list.map((a, i) =>
    row(a.id, h(Avatar, { account: a, size: 48 }), a.displayName, a.active ? t('account.chooser.current') : t('account.epicAccount'), () => (props.pick ? (props.close(), props.pick.onPick(a.id)) : choose(a, props)), i === 0),
  );
  if (!props.only && !props.pick) rows.push(row('+add', h('div', { style: { width: 22, height: 22 } }, plusSvg()), steamText('#Login_AddAccount'), '', () => (props.close(), startEpicSignIn(true, openInBigPicture))));
  const toggle =
    props.ask && S.ToggleField
      ? h(S.ToggleField, {
          key: 'ask',
          label: t('account.chooser.askOnLaunch'),
          checked: ask,
          bottomSeparator: 'none',
          onChange: (v: boolean) => {
            setAsk(v);
            setAskAccountOnLaunch(v);
            void call('settings.set', { key: 'askAccountOnLaunch', value: !!v }).catch(() => {});
          },
        })
      : null;
  const style = { marginTop: 16 };
  return h('div', { 'data-weener-accounts': '', style }, Panel ? h(Panel, { 'flow-children': 'column', children: [...rows, toggle] }) : h('div', null, ...rows, toggle));
}

/** weener's own account window, for when Steam can't show its Change account window. */
function accountDialog(o: SwitcherOptions): DialogSpec {
  // The lists close the window themselves only when something in them was picked.
  let picked = false;
  const p = (close: () => void) => ({ close: () => ((picked = true), close()), title: o.title, text: o.text, only: o.only, onChosen: o.onChosen, pick: o.pick });
  return {
    ...(steamSwitcherCss()
      ? { title: '', description: '', body: (close: () => void) => h(SteamSwitcher, p(close)), bare: true, noButtons: true }
      : { title: o.title, description: o.text, body: (close: () => void) => h(AccountTiles, p(close)), centered: true, noButtons: true }),
    big: { title: o.title, text: o.text, body: (close) => h(BigPictureAccounts, { ...p(close), ask: o.ask }) },
    onClosed: () => void (!picked && o.onCancel && o.onCancel()),
  };
}

/** Switch (Steam's Borrow state): the game is owned by another signed-in Epic account. */
export function openSwitchForGame(appId: number) {
  const g = epicGame(appId);
  const owners = epicOwners(appId);
  if (!owners.length) return openEpicStorePage(appId);
  const title = t('account.chooser.switchTitle');
  const text = t('account.chooser.switchText', { game: g ? g.title : t('account.chooser.thisGame') });
  // Steam's own Change account window with the owning accounts (weener's copy only when Steam can't).
  void openEpicAccountChooser({ title, subtitle: text, only: owners }).then((ok) => ok || openModal(accountDialog({ title, text, only: owners })));
}

/**
 * WEENER → Settings "Choose the Epic account when launching": Steam's account picker with the
 * accounts that own the game; the chosen one becomes active, then the game starts.
 */
/** Steam's "Play <game>", the launch account window's title. */
function playTitle(g: { title: string } | null | undefined): string {
  return g ? steamOr('#Steam_LaunchOption_Game', 'account.fallback.play', g.title) : t('account.chooser.playGame');
}
interface StreamPick {
  accounts: { id: string; displayName: string; active?: boolean }[];
  onPick: (id: string) => void;
}
/**
 * "Stream from <PC>" with "Choose the Epic account when launching": which of that PC's accounts
 * plays is asked here, on the PC about to stream, not on that PC's screen nobody sees (user,
 * 2026-12-15: "can you make it show locally in the pc that's about to stream?"). Steam's Change
 * account window with that PC's accounts; weener's copy when Steam can't show it.
 */
export function chooseAccountForStream(appId: number, device: string, accounts: StreamPick['accounts'], onPick: (id: string) => void) {
  const g = epicGame(appId);
  const title = playTitle(g);
  const text = t('account.chooser.streamText', { device });
  void openEpicAccountChooser({ title, subtitle: text, pick: { accounts, onPick } }).then(
    (ok) => ok || (steamSwitcherCss() || bigPictureOnScreen() ? openModal(accountDialog({ title, text, pick: { accounts, onPick } })) : onPick('')),
  );
}
/** Opens a launch's account window; returns what closes it without an answer. */
type LaunchQuestion = (appId: number, launch: () => void, cancel?: () => void) => () => void;

/**
 * The open question as a PC's own program over Steam shows it too (a game streaming PC; user, 2027-01-01:
 * "do like a overlay", "like a selector i mean"; epicd ask.rs). weener's window opens as always; the first
 * answer wins. `seen`: that program has it on a screen.
 */
let outside: { seen: boolean; stop: () => void; drop: () => void } | null = null;
function alsoOutside(ask: LaunchQuestion, launcher = false): LaunchQuestion {
  return (appId, launch, cancel) => {
    // (Play pressed again, or for another game: the question before it is cancelled)
    if (outside) outside.drop();
    const g = epicGame(appId);
    const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('');
    const offs: (() => void)[] = [];
    const me = {
      seen: false,
      stop: () => {
        if (outside !== me) return;
        outside = null;
        offs.forEach((off) => off());
        void opened.then(() => call('ask.close', { id })).catch(() => {});
      },
      drop: () => (me.stop(), close(), cancel && cancel()),
    };
    outside = me;
    const over = (then?: () => void) => () => (me.stop(), then && then());
    offs.push(
      on('ask.answer', (r: any) => {
        if (!r || r.id !== id || outside !== me) return;
        if (r.seen) return void (me.seen = true);
        if (!r.account) me.drop();
        else me.stop(), close();
        if (r.ask === false) {
          setAskAccountOnLaunch(false);
          void call('settings.set', { key: 'askAccountOnLaunch', value: false }).catch(() => {});
        }
        if (r.account) switchEpicAccount(r.account).then(launch, (e: any) => (console.warn('[weener] switch', e), cancel && cancel()));
      }),
    );
    // The launcher asked and was stopped, or ended: nothing is left to answer.
    if (launcher) offs.push(onLaunchChanged(() => void (outside === me && !launchUnderWay(appId) && (me.stop(), close()))));
    const opened: Promise<unknown> = g
      ? call('ask.open', { id, appName: g.appName, appId, title: playTitle(g), text: t('account.chooser.playText'), accounts: epicOwners(appId), askLabel: t('account.chooser.askOnLaunch'), ask: askAccountOnLaunchEnabled() }).catch(() => {})
      : Promise.resolve();
    const close = ask(appId, over(launch), over(cancel));
    return () => (me.stop(), close());
  };
}

function chooseAccountForLaunch(appId: number, launch: () => void, cancel?: () => void): () => void {
  const g = epicGame(appId);
  const owners = epicOwners(appId);
  const title = playTitle(g);
  const text = t('account.chooser.playText');
  // A question nobody can see must not keep the game from starting: it starts with the active account.
  let over = false;
  const unseen = (why: string) => {
    // (on a screen of the PC's own program: that's where the answer comes from)
    if (over || (outside && outside.seen)) return;
    over = true;
    console.warn('[weener] the account window', why, '- starting with the active account');
    launch();
  };
  const chosen = () => {
    if (over) return;
    over = true;
    launch();
  };
  const closed = () => {
    if (over) return;
    over = true;
    if (cancel) cancel();
  };
  let closeIt: (() => void) | null = null;
  // Steam's own Change account window (desktop and Big Picture), the owners as tiles.
  void openEpicAccountChooser({ title, subtitle: text, only: owners, includeActive: true, onChosen: chosen, onClosed: closed, onMissing: () => unseen('never opened') }).then((ok) => {
    if (ok) {
      closeIt = closeEpicAccountChooser;
      if (over) closeIt();
      return;
    }
    if (over) return;
    const shut = (closeIt = openModal(accountDialog({ title, text, only: owners, onChosen: chosen, ask: true, onCancel: closed })));
    setTimeout(() => {
      if (over || accountListOnScreen()) return;
      unseen('is not on screen');
      if (over) shut();
    }, 2500);
  });
  return () => {
    if (over) return;
    over = true;
    if (closeIt) closeIt();
  };
}

/** Whether weener's own account list is where somebody can see it: in a visible window, with a size. */
function accountListOnScreen(): boolean {
  for (const w of [bigPictureWindow(), mainWindow() as Window | undefined]) {
    try {
      const el = w && w.document.visibilityState === 'visible' && w.document.querySelector('[data-weener-accounts]');
      const r = el && el.getBoundingClientRect();
      if (r && r.width > 0 && r.height > 0 && r.bottom > 0 && r.top < w!.innerHeight) return true;
    } catch {}
  }
  return false;
}
/** The account window for a launch Steam's Play didn't ask for (a desktop shortcut or a
 *  steam://rungameid link): the same window, as its own Steam window, so Steam's main window isn't
 *  taken over (user, 2026-12-12: "make the account selector its own window instead of taking the
 *  whole steam one, it has to look the same"). Steam's own Change account window can't be popped
 *  out (Steam opens it as a modal of its main window), so this is weener's copy drawn with Steam's
 *  switcher classes plus Steam's switch row. Closing it cancels the launch. */
function LaunchChooser(props: { closeModal?: () => void; title: string; only: string[]; onChosen: () => void; onPicked: () => void; onAdd: () => void }) {
  const [ask, setAsk] = useState(askAccountOnLaunchEnabled());
  const T = settingsParts().ToggleField;
  const label = t('account.chooser.askOnLaunch');
  const onToggle = (v: boolean) => {
    setAsk(v);
    setAskAccountOnLaunch(v);
    void call('settings.set', { key: 'askAccountOnLaunch', value: !!v }).catch(() => {});
  };
  return h(
    'div',
    {
      className: 'weener-launch-chooser',
      // Steam's dialog: its background and the blue line along the top
      style: { padding: '28px 24px 28px', minHeight: '100vh', boxSizing: 'border-box', display: 'flex', flexDirection: 'column', justifyContent: 'center', gap: 56, background: 'radial-gradient(circle at top left, rgba(74, 81, 92, 0.4) 0%, rgba(75, 81, 92, 0) 60%), #25282e', borderTop: '2px solid #1a9fff' },
    },
    // the switch row without the settings box around it, as in Steam's window
    h('style', null, '.weener-launch-toggle > div { background: transparent !important; box-shadow: none !important; padding: 0 !important; } body { margin: 0; }'),
    h(SteamSwitcher, {
      close: () => (props.onPicked(), props.closeModal && props.closeModal()),
      title: props.title,
      text: t('account.chooser.playText'),
      only: props.only,
      onChosen: props.onChosen,
      onAdd: props.onAdd,
    }),
    h(
      'div',
      { style: { display: 'flex', justifyContent: 'center' } },
      T
        ? h('div', { className: 'weener-launch-toggle', style: { width: 470 } }, h(T, { label, checked: ask, onChange: onToggle, bottomSeparator: 'none' }))
        : h('label', { style: { display: 'flex', gap: 12, alignItems: 'center', fontSize: 15, color: '#dcdedf' } }, label, h('input', { type: 'checkbox', checked: ask, onChange: (e: any) => onToggle(!!e.target.checked) })),
    ),
  );
}

function chooseAccountInOwnWindow(appId: number, launch: () => void, cancel?: () => void): () => void {
  // Big Picture: Steam's own Change account window there (its pop-up over Big Picture, made for
  // the controller); a desktop window would open behind it (user, 2026-12-12: "make sure big picture
  // also works as intended too with its own pop up").
  if (bigPictureOnScreen()) return chooseAccountForLaunch(appId, launch, cancel);
  const parts = findSteamParts();
  const w = mainWindow();
  if (!parts || !w || !steamSwitcherCss()) return chooseAccountForLaunch(appId, launch, cancel);
  const g = epicGame(appId);
  const title = playTitle(g);
  // closing without a pick (or with "+") cancels the launch
  let picked = false;
  let adding = false;
  let handle: any = null;
  let closing = false;
  let closeOther: (() => void) | null = null;
  const onAdd = () => {
    adding = true;
    try {
      handle && handle.Close();
    } catch {}
    startSignIn();
  };
  const body = h(LaunchChooser, { title, only: epicOwners(appId), onChosen: launch, onPicked: () => (picked = true), onAdd });
  Promise.resolve(
    parts.show(body, w, {
      strTitle: title,
      bForcePopOut: true,
      popupWidth: 820,
      popupHeight: 420,
      fnOnClose: () => {
        if (!picked && !closing && cancel) cancel();
        void adding;
      },
    }),
  )
    .then((hd: any) => {
      handle = hd || null;
      if (closing && handle) handle.Close();
    })
    .catch((e: any) => {
      console.warn('[weener] launch account window', e);
      if (!closing) closeOther = chooseAccountForLaunch(appId, launch, cancel);
    });
  return () => {
    if (picked || closing) return;
    closing = true;
    if (closeOther) closeOther();
    try {
      handle && handle.Close();
    } catch {}
  };
}
const askForLaunch = alsoOutside(chooseAccountForLaunch);
const askInOwnWindow = alsoOutside(chooseAccountInOwnWindow, true);
export function openLaunchAccountWindow(appId: number, launch: () => void, cancel?: () => void) {
  alsoOutside(chooseAccountInOwnWindow)(appId, launch, cancel);
}

// After every module has loaded (installs.ts would otherwise reset it while loading).
setTimeout(() => setLaunchAccountChooser((appId) => epicOwners(appId).length >= 2, askForLaunch, askInOwnWindow), 0);
// A question from before this start of weener's page is over.
setTimeout(() => void call('ask.close').catch(() => {}), 0);

/** Purchase: the game's page on the Epic store, in Steam's browser. */
export function openEpicStorePage(appId: number) {
  const g = epicGame(appId);
  if (!g) return;
  call('games.links', { appName: g.appName }, 30000)
    .then((l: any) => openInSteamBrowser((l && l.store) || `https://store.epicgames.com/en-US/browse?q=${encodeURIComponent(g.title)}`))
    .catch(() => openInSteamBrowser(`https://store.epicgames.com/en-US/browse?q=${encodeURIComponent(g.title)}`));
}

const changeAccountDialog = (): DialogSpec => accountDialog({ title: steamText('#ChangeUser_Title'), text: t('account.chooser.subtitle') });

/** weener's own Change account window (Steam's needs two saved Steam sign-ins). */
export function openChangeAccount() {
  openModal(changeAccountDialog());
}

// After adding an account: Steam's Change account window with the accounts not in use (the new one
// among them); without it, weener's copy.
setAfterAccountAdded(() => {
  if (epicAccounts().length < 2) return;
  void openEpicAccountChooser({}).then((ok) => ok || openChangeAccount());
});

const signOutDialog = (account: Account): DialogSpec => ({
  title: t('account.signOut.title'),
  description: t('account.signOut.description', { name: account.displayName }),
  okText: t('account.signOut.ok'),
  onOK: () => call('accounts.remove', { id: account.id }),
});

// ---- Expired sign-ins ------------------------------------------------------------------------
//
// An account stays signed in for as long as Epic keeps renewing its login (every library
// refresh renews it). Nothing pops up when a sign-in ends: the Epic pill shows it quietly, like
// an offline friend: the name turns grey and a red "!" sits on the picture; the menu's first
// item signs in again.
// - Login expired (legendary dropped it): grey name + "!", "Sign in again..." (Epic's login in
//   Steam's browser, which also signs the website in).
// - Only the website/store sign-in in Steam's browser ended (cleared by weener only on a switch
//   or sign-out; checked every 5 minutes from its cookies): "!", "Sign in to Epic Games Store...".

const EPIC_WEB_LOGIN = 'https://www.epicgames.com/id/login?redirectUrl=' + encodeURIComponent('https://store.epicgames.com/en-US/');
let webWasSignedIn: boolean | null = null;
let webExpired = false;
let webActive: string | undefined;
// Signed-out answers in a row: one alone (Steam's browser still starting after a restart) doesn't flag the
// account; a second check a minute later decides (PC2, 2026-12-15: a "!" during four Steam restarts).
let webMisses = 0;
let webRecheck: ReturnType<typeof setTimeout> | undefined;

function checkWebSession() {
  // During a sign-in (adding an account signs Steam's browser out of Epic's website for a while)
  // the store being signed out means nothing; it is checked again when the sign-in ends.
  const ls = loginStatus();
  if (ls && (ls.state === 'waiting' || ls.state === 'signing-in')) return;
  const active = accounts.find((a) => a.active);
  if (active?.id !== webActive) {
    // Switch (weener cleared the old account's website session): the store should be signed in
    // as the new account, so a signed-out store is flagged ("Sign in to Epic Games Store...").
    // At startup (no previous account) only a sign-in that later ends is flagged.
    const switched = webActive !== undefined;
    webActive = active?.id;
    webWasSignedIn = switched ? true : null;
    webExpired = false;
    webMisses = 0;
  }
  call('accounts.webStatus')
    .then((r: any) => {
      const now = !!(r && r.signedIn);
      let expired = now ? false : webExpired || webWasSignedIn === true;
      if (now) webMisses = 0;
      else if (expired && !webExpired && ++webMisses < 2) {
        // first signed-out answer: asked again in a minute before showing anything
        expired = false;
        if (webRecheck) clearTimeout(webRecheck);
        webRecheck = setTimeout(checkWebSession, 60 * 1000);
        return;
      }
      if (expired !== webExpired) {
        console.log(`[weener] Epic website sign-in ${expired ? 'ended' : 'back'} for the active account`);
        webExpired = expired;
        listeners.forEach((cb) => cb());
      }
      webWasSignedIn = now;
    })
    .catch(() => {});
}

on('accounts.changed', () => setTimeout(checkWebSession, 1500));
// A sign-in ended (added, failed, or left unfinished, after which epicd put the active account's
// website session back): checked again at once, so a "!" from the add doesn't linger (2026-12-09).
// Checked a few times: epicd puts the session's cookies back while this runs, and one early check
// left the active account flagged until the next switch (user, 2026-12-12: "did add account, left,
// and it treated my main account as not logged in").
on('accounts.login', (st: any) => st && ['done', 'error', 'left'].includes(st.state) && [2500, 8000, 20000].forEach((ms) => setTimeout(checkWebSession, ms)));
setInterval(checkWebSession, 5 * 60 * 1000);
// While the "!" shows, checked every 10 s (only Steam's cookies, nothing goes out): signing in to the
// store in Steam's browser clears it at once, not up to 5 minutes later (user, 2026-12-15: "i just
// signed in and welp", the "!" still on the pill with the store showing the account signed in).
setInterval(() => webExpired && checkWebSession(), 10 * 1000);

// Steam's red for warnings, as a small "!" badge on the account picture.
function warningBadge(create: any) {
  return create(
    'div',
    {
      style: { position: 'absolute', right: -5, bottom: -4, width: 13, height: 13, borderRadius: '50%', background: '#d94126', color: '#fff', fontSize: 10, fontWeight: 900, lineHeight: '13px', textAlign: 'center', boxShadow: '0 0 0 2px #171d25' },
      children: '!',
    },
    'warn',
  );
}

/** Starts the in-Steam Epic sign-in; with an account already signed in, adds a different one. */
function startSignIn() {
  startEpicSignIn(accounts.length > 0);
}

// ---- Balance ---------------------------------------------------------------------------------
// The active account's Epic wallet + Epic Rewards as one amount, where Steam shows its own wallet
// balance: in the pill (only when there is one, like Steam) and in "View My Wallet" (user,
// 2026-12-08). epicd reads it on start, with each library refresh (purchases, switches) and
// when the menu opens.

let balance: { total: string; totalMinor: number } | null = null;
let balanceClass = '_36OzmTZ5Kwo-';
const balanceListeners = new Set<() => void>();
function setBalance(v: any) {
  const next = v && typeof v.total === 'string' ? { total: v.total, totalMinor: Number(v.totalMinor) || 0 } : null;
  if (JSON.stringify(next) === JSON.stringify(balance)) return;
  balance = next;
  balanceListeners.forEach((cb) => cb());
}
function loadBalance() {
  call('wallet.get').then(setBalance).catch(() => {});
}
on('wallet.changed', setBalance);
// a new active account has its own balance: clear it and ask again. Other account changes (a nickname, a failed
// refresh) leave it: epicd sends wallet.changed only when the value changes (review 2026-12-15).
let balanceAccount: string | null | undefined;
on('accounts.changed', (r: any) => {
  const list: any[] = (r && r.accounts) || [];
  const active = (list.find((a) => a && a.active) || list[0] || {}).id || null;
  if (balanceAccount !== undefined && active === balanceAccount) return;
  const first = balanceAccount === undefined;
  balanceAccount = active;
  if (first) return;
  setBalance(null);
  loadBalance();
});
setTimeout(() => {
  learnSteamClass('wallet-balance', WALLET_BALANCE_USE, balanceClass, (c) => ((balanceClass = c), balanceListeners.forEach((cb) => cb())));
  loadBalance();
}, 0);

export function epicBalance(): { total: string; totalMinor: number } | null {
  return balance;
}
export function onEpicBalanceChanged(cb: () => void): () => void {
  balanceListeners.add(cb);
  return () => void balanceListeners.delete(cb);
}
export { loadBalance as refreshEpicBalance };

/** Steam's persona classes for the active Epic account: in-game green, online blue, offline grey. */
export function epicPresenceClasses(active: Account | undefined): string {
  if (!active || active.needsSignIn) return 'offline';
  return anyEpicGameRunning() || epicPlayingElsewhere() ? 'ingame' : !epicOnline() ? 'offline' : epicAway() ? 'online awayOrSnooze away' : 'online';
}

/** Steam's "View My Wallet %1$s" row, with the balance in Steam's balance style. */
function walletItem(create: any) {
  const [before, after] = steamAround('#Menu_ViewMyWallet', 'account.fallback.walletMenu');
  return create('div', { className: LABEL_ROW, children: [before, create('div', { className: balanceClass, children: balance && epicBalanceShown() ? balance.total : '' }, 'b'), after] });
}

// ---- The pill ------------------------------------------------------------------------------

function warnItem(action: string) {
  return h(
    'div',
    { style: { display: 'flex', alignItems: 'center', gap: 8 } },
    h('span', { style: { width: 14, height: 14, borderRadius: '50%', background: '#d94126', color: '#fff', fontSize: 10, fontWeight: 900, lineHeight: '14px', textAlign: 'center', flexShrink: 0 } }, '!'),
    h('span', null, action),
  );
}

/** Steam's "Account Details: <blue name>" row: its text around the name. */
function labelItem(name: string) {
  const [before, after] = steamAround('#Menu_ViewMyAccount', 'account.fallback.accountDetails');
  return h('div', { className: LABEL_ROW }, before, h('div', { className: LABEL_NAME }, name), after || null);
}

function makeEpicPill(create: any, type: any, steamProps: any) {
  return function EpicAccountPill() {
    const list = useAccounts();
    // redrawn when "Show Epic wallet balance" changes (turned back on, the balance stayed hidden)
    usePillPrefs();
    // Redraw when the Epic presence changes (connected, a game started or ended).
    const [, bump] = useState(0);
    useEffect(() => onEpicPresenceChanged(() => bump((n: number) => n + 1)), []);
    useEffect(() => onEpicFriendsChanged(() => bump((n: number) => n + 1)), []);
    useEffect(() => onLaunchChanged(() => bump((n: number) => n + 1)), []);
    useEffect(() => (balanceListeners.add(bumpBalance), () => void balanceListeners.delete(bumpBalance)), []);
    function bumpBalance() {
      bump((n: number) => n + 1);
    }
    const active = list.find((a) => a.active) || list[0];
    const kids: any[] = [].concat(steamProps.children && steamProps.children.props ? steamProps.children.props.children : []);
    const nameEl = kids[1];
    const chevron = kids[2];
    // Like an offline friend: grey name and picture when the login is gone; red "!" for either.
    const offline = !!(active && active.needsSignIn);
    const warn = offline || (!!active && webExpired);
    const items = active
      ? [
          ...(active.needsSignIn
            ? [{ name: t('account.menu.signInAgain'), onClick: () => startEpicSignIn(false), children: warnItem(t('account.menu.signInAgain')) }, { name: 'Separator0' }]
            : webExpired
              ? [{ name: t('account.menu.signInStore'), onClick: () => openInSteamBrowser(EPIC_WEB_LOGIN), children: warnItem(t('account.menu.signInStore')) }, { name: 'Separator0' }]
              : []),
          { name: steamText('#Menu_ViewMyProfile'), onClick: () => openEpicPage(epicProfileUrl(active.id)) },
          { name: steamOr('#Menu_ViewMyAccount', 'account.fallback.accountDetails', active.displayName), onClick: () => openEpicPage(EPIC_ACCOUNT_URL), children: labelItem(active.displayName) },
          { name: steamOr('#Menu_ViewMyWallet', 'account.fallback.walletMenu', '').trim(), onClick: () => openEpicPage(EPIC_WALLET_URL), children: walletItem(create) },
          { name: t('account.menu.rewards'), onClick: () => openEpicPage(EPIC_REWARDS_URL) },
          { name: t('account.menu.redeem'), onClick: () => openEpicPage(EPIC_REDEEM_URL) },
          { name: 'Separator1' },
          { name: steamFriendsLabel(epicOnlineCount()), onClick: () => openEpicFriends(active) },
          { name: MENU_LABEL, onClick: () => openWeenerSettings() },
          { name: 'Separator2' },
          { name: steamText('#Menu_ChangeAccount'), onClick: () => void openEpicAccountChooser({}).then((ok) => ok || openModal(changeAccountDialog())) },
          { name: steamText('#Menu_Logout'), onClick: () => openModal(signOutDialog(active)) },
        ]
      : // No account yet: a real menu (user, 2026-12-09), signing in first.
        [
          { name: t('account.menu.signInEpic'), onClick: () => startSignIn() },
          { name: t('account.menu.setupGuide'), onClick: () => openGuide(true) },
          { name: 'Separator1' },
          { name: t('account.menu.epicStore'), onClick: () => openInSteamBrowser('https://store.epicgames.com/') },
          { name: t('account.menu.redeem'), onClick: () => openEpicPage(EPIC_REDEEM_URL) },
          { name: 'Separator2' },
          { name: MENU_LABEL, onClick: () => openWeenerSettings() },
        ];
    // Steam's own persona-state classes on the pill: in-game green, online blue, offline grey.
    const presence = epicPresenceClasses(active);
    const baseClass = String((steamProps.children && steamProps.children.props && steamProps.children.props.className) || '').replace(/\b(online|offline|ingame|away|snooze|awayOrSnooze|invisible)\b/g, '').trim();
    const pill = create('div', {
      className: `${baseClass} ${presence}`.trim(),
      children: [
        // The frame is a direct child of the pill, as in Steam's (its status line needs that).
        pillAvatar(create, active, offline, presence, warn ? warningBadge(create) : null),
        nameEl && nameEl.props
          ? create(nameEl.type, { ...nameEl.props, style: { ...(nameEl.props.style || {}), ...(offline ? { color: '#898989' } : {}) }, children: active ? active.displayName : t('account.menu.addAccounts') }, 'n')
          : create('div', { children: active ? active.displayName : t('account.menu.addAccounts') }, 'n'),
        chevron || null,
        // Steam shows its balance in the pill only when there is one.
        balance && balance.totalMinor > 0 && epicBalanceShown() ? create('div', { className: balanceClass, children: balance.total }, 'bal') : null,
      ],
    });
    // Steam's menu component keeps the items it was first given: the key rebuilds it when the
    // active account or its sign-in state changes (else it shows the previous account).
    return create(steamModules()!.jsxRuntime.Fragment, {
      children: [create(type, { __weener: true, title: 'weener Epic Account Menu', popupClass: steamProps.popupClass, parentalFeature: 0, menuItems: items, onShow: loadBalance, children: pill }, `menu-${active ? active.id : 'none'}-${offline ? 'off' : warn ? 'warn' : 'ok'}-${epicOnlineCount()}-${balance ? balance.total : ''}-${epicBalanceShown() ? 'b' : 'nb'}`), create(ModalHost, {}, 'modal'), create(EpicFriendsHost, {}, 'friends'), create(EpicDialogHost, {}, 'dialogs')],
    });
  };
}

/** Side by side, like Steam's own pills in the title bar, in the order weener's settings give; a
 * hidden Epic pill stays mounted (it hosts the Epic friends window and weener's dialogs), unseen. */
function PillRow(p: { epic: any; original: any; create: any }) {
  const { showEpic, epicAfterSteam } = usePillPrefs();
  const epic = showEpic ? p.epic : p.create('div', { style: { display: 'none' }, children: p.epic }, 'epic-hidden');
  return p.create('div', { style: { display: 'flex', alignItems: 'center' }, children: epicAfterSteam ? [p.original, epic] : [epic, p.original] });
}

const pills = new WeakMap<Function, Function>();
export const epicAccountPatch: JsxPatch = {
  id: 'epic-account-menu',
  apply(type, props, key, create) {
    captureSteamModal(type, props);
    if (!props || props.__weener || props.title !== 'Account Menu' || !('menuContent' in props)) return;
    let Pill = pills.get(type);
    if (!Pill) {
      Pill = makeEpicPill(create, type, props);
      pills.set(type, Pill);
    }
    const original = create(type, props, 'steam-account');
    const epic = withBoundary(create, 'epic-account-menu', create(Pill, {}), () => null, 'epic-account');
    return create(PillRow, { epic, original, create }, key);
  },
};

/** "Add a friend" from the Epic window: an Epic display name, sent through Epic's friends service. */
export function openAddEpicFriend() {
  let name = '';
  let err = '';
  const Body = () => {
    const [, bump] = useState(0);
    return h(
      'div',
      null,
      h('input', {
        className: 'DialogInput DialogTextInputBase',
        autoFocus: true,
        placeholder: t('account.addFriend.placeholder'),
        style: { width: '100%', boxSizing: 'border-box' },
        onChange: (e: any) => {
          name = e.target.value;
          err = '';
          bump((n: number) => n + 1);
        },
      }),
      err ? h('div', { style: { color: '#d94126', marginTop: 8, fontSize: 13 } }, err) : null,
    );
  };
  openModal({
    title: steamText('#FriendInvites_AddFriend_Title'),
    description: t('account.addFriend.description'),
    okText: t('account.addFriend.ok'),
    body: () => h(Body, null),
    onOK: () => {
      const n = name.trim();
      if (n) call('social.addByName', { name: n }).catch((e: any) => console.warn('[weener] add friend', e));
    },
  });
}
