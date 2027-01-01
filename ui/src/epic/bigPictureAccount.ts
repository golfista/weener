// The Epic account in Big Picture (user, 2026-12-08: "the acc switcher thing has to show in big
// picture too").
//
// Big Picture's header shows your Steam avatar (`header_profile`); selecting it opens Steam's own
// account page (/account). weener puts the active Epic account's avatar right before it (Epic on
// the left, as the desktop pills are), and selecting that opens the same Steam page in Epic mode,
// where Steam's rows show the Epic account:
//   your picture and name           the Epic account; View Profile opens its Epic profile page
//   Your Status / Do Not Disturb    the Epic status (as the Epic friends window sets it)
//   Add Funds                       Epic's wallet; "Current Balance" = Epic wallet + Epic Rewards
//   Privacy Settings                → Redeem (Epic's redeem page)
//   Account Details                 Epic's account page
//   Account: <name>                 Steam's Sign Out (asks first) and Change Account (the signed-in
//                                   Epic accounts), each in Steam's own option menu
// Steam's Friend Code row has no Epic counterpart and is left out. Web pages open in Big Picture's
// own web view (its window Navigator's SteamWeb), like Steam's rows.

import type { JsxPatch } from '../steam/jsxhook';
import { steamModules } from '../steam/modules';
import { withBoundary } from '../patches/boundary';
import { useEffect, useState } from '../h';
import { call } from '../ipc';
import { openEpicAccountChooser } from './accountChooser';
import { epicPictureUrl } from './avatars';
import { epicDnd, epicFriendsStore, setEpicDnd } from './steamFriendsList';
import { onEpicPresenceChanged } from './social';
import {
  EPIC_ACCOUNT_URL,
  EPIC_REDEEM_URL,
  EPIC_WALLET_URL,
  epicAccounts,
  epicBalance,
  epicProfileUrl,
  epicPresenceClasses,
  onEpicAccountsChanged,
  onEpicBalanceChanged,
  refreshEpicBalance,
  switchEpicAccount, openChangeAccount } from '../patches/epicAccount';
import { learnSteamClass } from '../steam/classes';
import { startEpicSignIn } from './login';
import { epicBalanceShown, usePillPrefs } from './pillPrefs';
import { steamAround, steamOr } from '../patches/epicAccount';
import { t } from '../i18n';
import { settingsParts } from '../steam/settingsParts';

const EPIC_STORE_URL = 'https://store.epicgames.com/';
let epicMode = false;
const modeListeners = new Set<() => void>();
function setEpicMode(v: boolean) {
  if (epicMode === v) return;
  epicMode = v;
  modeListeners.forEach((cb) => cb());
}

function loc(token: string): string {
  const L = (window as any).LocalizationManager;
  return (L && L.m_mapTokens instanceof Map && L.m_mapTokens.get(token)) || '';
}

/** Big Picture's own web view for a page, as Steam's account rows open theirs. */
function openInBigPicture(url: string) {
  try {
    const w = (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
    if (w && w.Navigator && typeof w.Navigator.SteamWeb === 'function') return void w.Navigator.SteamWeb(url);
  } catch {}
}

function activeAccount() {
  const list = epicAccounts();
  return list.find((a) => a.active) || list[0];
}

/** The active Epic account as a Steam player's persona (the Epic friends store's "you"). */
function epicSelfPersona(): any {
  const a = activeAccount();
  if (!a) return null;
  // After a switch the store is rebuilt for the new account (it may not exist yet in Big Picture).
  const s = epicFriendsStore({ id: a.id, displayName: a.displayName });
  return s && s.m_self && s.m_self.__epicId === a.id ? s.m_self.m_persona : null;
}


/** Redraws when the accounts, the balance, the Epic presence or the balance setting change. */
function useEpicState() {
  usePillPrefs();
  const [, bump] = useState(0);
  useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    const offs = [onEpicAccountsChanged(cb), onEpicBalanceChanged(cb), onEpicPresenceChanged(cb)];
    return () => offs.forEach((off: any) => typeof off === 'function' && off());
  }, []);
}

// ---- The header avatar ------------------------------------------------------------------------

function EpicHeaderAvatar(p: { type: any; props: any }) {
  useEpicState();
  const create = steamModules()!.jsxRuntime.jsx;
  const active = activeAccount();
  const kids: any[] = [].concat(p.props.children || []);
  const frame = kids.find((k) => k && k.props && typeof k.props.className === 'string');
  // No Epic account yet (user, 2026-12-09): a "+" in the avatar's place, like the desktop
  // switcher's Add Account; selecting it opens Epic's sign-in in Big Picture's web view.
  if (!active) {
    const cls = frame ? String(frame.props.className).replace(/\b(online|offline|ingame|away|snooze|awayOrSnooze|invisible|InVoiceChat|speaking)\b/g, '').trim() : '';
    const plus = create('svg', {
      viewBox: '0 0 38 38',
      fill: 'none',
      style: { width: '55%', height: '55%' },
      children: [
        create('rect', { x: '16', y: '0', width: '6.3', height: '38', fill: 'currentColor' }, 'v'),
        create('rect', { x: '0', y: '16', width: '38', height: '6.3', fill: 'currentColor' }, 'h'),
      ],
    });
    return create(p.type, {
      ...p.props,
      id: 'header_profile_epic',
      description: t('account.bp.signIn'),
      onActivate: () => startEpicSignIn(false, openInBigPicture),
      children: create('div', { className: cls, style: { display: 'flex', alignItems: 'center', justifyContent: 'center', color: '#ffffff', background: 'transparent' }, children: plus }),
    });
  }
  const inner: any[] = frame ? [].concat(frame.props.children || []).filter((k: any) => k && k.type) : [];
  const urlAvatar = inner.find((k) => k.props && 'strAvatarURL' in k.props && !('persona' in k.props));
  const personaAvatar = inner.find((k) => k.props && 'persona' in k.props);
  const url = epicPictureUrl(active.id);
  const persona = epicSelfPersona();
  const avatar = urlAvatar
    ? create(urlAvatar.type, { ...urlAvatar.props, strAvatarURL: url || urlAvatar.props.strAvatarURL })
    : personaAvatar && persona
      ? create(personaAvatar.type, { ...personaAvatar.props, persona, animatedAvatar: undefined, avatarFrame: undefined, strBackupAvatarURL: url })
      : create('img', { src: url, style: { width: '100%', height: '100%', borderRadius: 'inherit' } });
  const base = frame ? String(frame.props.className).replace(/\b(online|offline|ingame|away|snooze|awayOrSnooze|invisible|InVoiceChat|speaking)\b/g, '').trim() : '';
  return create(p.type, {
    ...p.props,
    id: 'header_profile_epic',
    description: t('account.epicAccount'),
    onActivate: (e: any) => {
      setEpicMode(true);
      refreshEpicBalance();
      if (p.props.onActivate) p.props.onActivate(e);
    },
    children: create('div', { className: `${base} ${epicPresenceClasses(active)}`.trim(), children: avatar }),
  });
}

/** Big Picture's header pictures in the order weener's settings give; a hidden Epic one isn't drawn
 * (nothing else lives in it there). */
function HeaderRow(p: { epic: any; steam: any; create: any }) {
  const { showEpic, epicAfterSteam } = usePillPrefs();
  const children = !showEpic ? [p.steam] : epicAfterSteam ? [p.steam, p.epic] : [p.epic, p.steam];
  return p.create(steamModules()!.jsxRuntime.Fragment, { children });
}

export const bigPictureEpicHeaderPatch: JsxPatch = {
  id: 'bp-epic-account-header',
  apply(type, props, key, create) {
    if (!props || props.id !== 'header_profile' || typeof props.onActivate !== 'function' || props.__weenerEpic) return;
    const steam = create(type, { ...props, __weenerEpic: true, onActivate: (e: any) => (setEpicMode(false), props.onActivate(e)) }, 'steam');
    // a throw in weener's avatar leaves Steam's header as it is (review 2026-12-15)
    const epic = withBoundary(create, 'bp-epic-account-header', create(EpicHeaderAvatar, { type, props }), () => null, 'epic');
    return create(HeaderRow, { epic, steam, create }, key);
  },
};

// ---- Steam's account page in Epic mode -------------------------------------------------------

let dropdownType: any = null;
let hiddenMenus: any = null;
/** Opens Steam's option menu of one of the account row's hidden dropdowns (0 Sign Out, 1 Change Account). */
function openHiddenMenu(i: number) {
  const b = hiddenMenus && hiddenMenus.querySelectorAll('button')[i];
  if (b) b.click();
}
/** Big Picture's account page in Epic mode with its Change Account menu open (the account switcher
 *  after an account is added, when Steam's Change account window can't open). */
export function openBigPictureAccountSwitcher() {
  setEpicMode(true);
  refreshEpicBalance();
  hiddenMenus = null;
  try {
    (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance.Navigator.Account();
  } catch {
    return;
  }
  const t0 = Date.now();
  const tick = () => {
    if (hiddenMenus && hiddenMenus.isConnected) return openHiddenMenu(1);
    if (Date.now() - t0 < 4000) setTimeout(tick, 150);
  };
  setTimeout(tick, 150);
}
let optionLabelType: any = null;
let amountClass = '-hjN0N-oUHA-';
setTimeout(() => {
  learnSteamClass('wallet-amount', /#UserManagement_WalletBalance`,\(0,[\w$]+\.jsx\)\(`span`,\{className:([\w$]+)/, amountClass, (c) => (amountClass = c));
}, 0);

/** The page: redrawn from scratch when the mode changes; Steam mode again when it closes. */
function AccountPage(p: { type: any; props: any }) {
  const [, bump] = useState(0);
  useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    modeListeners.add(cb);
    return () => {
      modeListeners.delete(cb);
      setEpicMode(false);
    };
  }, []);
  useEpicState();
  const create = steamModules()!.jsxRuntime.jsx;
  // Keyed to the active account: after an Epic account switch Steam's page draws again with the new
  // one (its rows kept the old account until Big Picture was reopened).
  const active = activeAccount();
  return create(p.type, p.props, epicMode ? 'epic-' + (active ? active.id : '') : 'steam');
}

function epicRow(type: any, props: any, create: any): any {
  const active = activeAccount();
  if (!active) return undefined;
  // Your picture and name; View Profile opens your Epic profile page.
  if (props.feature === 3 && props.autoFocus && props.label && props.label.props && Array.isArray(props.label.props.children)) {
    const parts: any[] = props.label.props.children.filter((c: any) => c && c.type);
    const name = parts.find((c) => c.props && 'bIsSelf' in c.props);
    const pic = parts.find((c) => c.props && ('strAvatarURL' in c.props || 'loopDuration' in c.props));
    const persona = epicSelfPersona();
    const url = epicPictureUrl(active.id);
    const avatar = pic
      ? 'loopDuration' in pic.props && persona
        ? create(pic.type, { ...pic.props, persona, animatedAvatar: undefined, avatarFrame: undefined }, 'a')
        : create(pic.type, { size: pic.props.size || 'Large', strAvatarURL: url }, 'a')
      : null;
    const label = create('div', { className: props.label.props.className, children: [avatar, name && persona ? create(name.type, { ...name.props, persona, strNickname: undefined }, 'n') : active.displayName] });
    // Under View Profile: the Epic Games Store in Big Picture's web view (user, 2026-12-09), Steam's
    // own button in the row's own column (ButtonField draws its fieldChildren after its button, so
    // the controller goes down to it).
    const Btn = settingsParts().Button;
    const store = Btn ? create(Btn, { onClick: () => openInBigPicture(EPIC_STORE_URL), style: { marginTop: 8 }, children: t('account.menu.epicStore') }, 'store') : undefined;
    return create(type, { ...props, label, disabled: false, onClick: () => openInBigPicture(epicProfileUrl(active.id)), fieldChildren: store });
  }
  // Your Status: the Epic status (1 Online, 3 Away, 7 Invisible, 0 Offline).
  // (The field, not the dropdown inside it, which gets the same options.)
  if (Array.isArray(props.rgOptions) && props.menuLabel === loc('UserManagement_FriendsStatus_Change') && 'description' in props) {
    dropdownType = type;
    optionLabelType = props.rgOptions[0] && props.rgOptions[0].label ? props.rgOptions[0].label.type : null;
    const store = (window as any).__weenerEpicStore;
    return create(type, { ...props, selectedOption: store ? store.m_eUserPersonaState : 1, onChange: (e: any) => store && store.SetUserPersonaState(Number(e && e.data)) });
  }
  // Do Not Disturb: the Epic window's own setting.
  if ('checked' in props && props.label === loc('User_ToggleDoNotDisturb')) {
    return create(type, { ...props, checked: epicDnd(), onChange: (v: boolean) => setEpicDnd(!!v) });
  }
  // Add Funds (with the Epic balance), Privacy → Redeem, Account Details.
  if ('details' in props && typeof props.label === 'string') {
    if (props.label === loc('UserManagement_AddFunds')) {
      const b = epicBalance();
      const [before, after] = steamAround('#UserManagement_WalletBalance', 'account.fallback.walletBalance');
      const details = b && b.total && epicBalanceShown() ? create('span', { children: [before, create('span', { className: amountClass, children: b.total }, 'b'), after] }) : props.details;
      return create(type, { ...props, details, onClick: () => openInBigPicture(EPIC_WALLET_URL) });
    }
    if (props.label === loc('UserManagement_Privacy')) {
      return create(type, { ...props, label: t('account.menu.redeem'), details: t('account.bp.redeemDetails'), onClick: () => openInBigPicture(EPIC_REDEEM_URL) });
    }
    if (props.label === loc('UserManagement_AccountDetails')) {
      return create(type, { ...props, details: t('account.bp.accountDetails'), onClick: () => openInBigPicture(EPIC_ACCOUNT_URL) });
    }
  }
  // Friend Code: no Epic counterpart.
  if (props.feature === 4 && props.children === loc('UserManagement_AddFriends')) return null;
  // Account: <name> with Steam's own Sign Out and Change Account buttons. Each opens Steam's own
  // option menu (the one its dropdowns open, so a controller works): Change Account lists the
  // signed-in Epic accounts; Sign Out asks first, as the desktop menu does.
  if (props.accessibilityId === 'SignOutOrChangeUser' && props.children && props.children.props) {
    const box = props.children;
    const [signOut, change] = [].concat(box.props.children || []).filter((c: any) => c && c.type) as any[];
    const [before, after] = steamAround('#UserManagement_CurrentAccount', 'account.fallback.currentAccount');
    const label = create('div', { children: [before, create('span', { className: amountClass, children: active.displayName }, 'n'), after] });
    const menus = dropdownType
      ? create('div', {
          style: { display: 'none' },
          ref: (el: any) => (hiddenMenus = el),
          children: [
            create(dropdownType, {
              label: '',
              rgOptions: [{ data: 'signout', label: optionLabelType ? create(optionLabelType, { title: t('account.bp.signOutOf', { name: active.displayName }) }) : t('account.bp.signOutOf', { name: active.displayName }) }],
              selectedOption: null,
              onChange: (e: any) => e && e.data === 'signout' && void call('accounts.remove', { id: active.id }).catch((err: any) => console.warn('[weener] sign out', err)),
              menuLabel: steamOr('#SignOut_Title', 'account.fallback.signOut'),
            }, 'so'),
            create(dropdownType, {
              label: '',
              rgOptions: epicAccounts().map((a) => ({ data: a.id, label: optionLabelType ? create(optionLabelType, { title: a.displayName }) : a.displayName })),
              selectedOption: active.id,
              onChange: (e: any) => e && e.data && void switchEpicAccount(String(e.data)).catch((err) => console.warn('[weener] switch', err)),
              menuLabel: steamOr('#ChangeUser', 'account.fallback.changeAccount'),
            }, 'ca'),
          ],
        }, 'menus')
      : null;
    const children = create(box.type, {
      ...box.props,
      children: [
        signOut ? create(signOut.type, { ...signOut.props, onClick: () => openHiddenMenu(0) }, 's') : null,
        change ? create(change.type, { ...change.props, onClick: () => void openEpicAccountChooser({}).then((ok) => ok || openChangeAccount()) }, 'c') : null,
        menus,
      ],
    });
    return create(type, { ...props, label, children });
  }
  return undefined;
}

export const bigPictureEpicAccountPatch: JsxPatch = {
  id: 'bp-epic-account-page',
  apply(type, props, key, create) {
    if (!props) return;
    // The page's list: ten rows, one of them Steam's profile row with your equipped items (the
    // profile row's own label also holds an element with them, so the row count tells them apart).
    if (!props.__weenerAccountPage && Array.isArray(props.children) && props.children.length >= 6 && props.children.some((c: any) => c && c.props && 'equippedItems' in c.props)) {
      return withBoundary(create, 'bp-epic-account-page', create(AccountPage, { type, props: { ...props, __weenerAccountPage: true } }), () => create(type, props), key);
    }
    if (!epicMode) return;
    const row = epicRow(type, props, create);
    if (row === undefined) return;
    return row === null ? null : row.key == null && key != null ? create(row.type, row.props, key) : row;
  },
};
