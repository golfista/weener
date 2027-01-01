// Steam's own "Change account" window for Epic accounts, on the desktop and in Big Picture
// (user, 2026-12-08: "show the actual nice big picture account switcher", "not 1:1 with the steam
// one"). Steam opens that window with `steam://changeuser` (the same component in both modes);
// weener opens it the same way in Epic mode, where:
//   title / line under it   weener's ("Change account", "Play Fortnite" …)
//   tiles                   your signed-in Epic accounts (only the given ones; the active one too
//                           when it applies, as for a launch); choosing one makes it active
//   "+"                     adds an Epic account (Epic's sign-in, in Big Picture's web view there)
//   toggle                  weener's "Choose the Epic account when launching"
// The tiles' remove action (Steam's saved sign-ins) is left out, and while the window is in Epic
// mode Steam's restart-as-another-user is held back, so it can never restart Steam. Steam shows the
// window only with two or more saved Steam sign-ins (otherwise it restarts to its login screen):
// then the caller falls back (see openEpicAccountChooser).

import type { JsxPatch } from '../steam/jsxhook';
import { steamModules } from '../steam/modules';
import { useEffect } from '../h';
import { call } from '../ipc';
import { epicPictureUrl, prepareEpicPictures } from './avatars';
import { onLoginStatus, loginStatus, startEpicSignIn } from './login';
import { askAccountOnLaunchEnabled, setAskAccountOnLaunch } from './installs';
import { epicAccounts, switchEpicAccount } from '../patches/epicAccount';
import { t } from '../i18n';
import { mainWindow } from '../steam/router';

interface ChooserMode {
  title?: string;
  subtitle?: string;
  /** Only these accounts (e.g. the owners of a game). */
  only?: string[];
  /** Show the active account too (a launch picks among all owners). */
  includeActive?: boolean;
  /** After the chosen account is active. */
  onChosen?: (id: string) => void;
  /** The window closed without a choice (a launch waiting on it is cancelled). */
  onClosed?: () => void;
  /** Steam never showed it. */
  onMissing?: () => void;
  chosen?: boolean;
  /** Link mode (user, 2026-12-09): Steam's own tiles (its saved sign-ins); choosing one calls this
   *  with that Steam login name instead of switching anything. No "+", no toggle. */
  linkSteam?: (accountName: string) => void;
  /** Another PC's accounts (Stream from <PC>): these as tiles; choosing one calls onPick and
   *  switches nothing here. No "+". */
  pick?: { accounts: { id: string; displayName: string }[]; onPick: (id: string) => void };
}

let mode: ChooserMode | null = null;
/** Steam's saved sign-ins, as Steam lists them (link mode shows them all). */
let loginUsers: any[] = [];
let closeChooser: (() => void) | null = null;
let restoreRestarts: (() => void) | null = null;

function loc(token: string): string {
  const L = (window as any).LocalizationManager;
  return (L && L.m_mapTokens instanceof Map && L.m_mapTokens.get(token)) || '';
}

export function inBigPicture(): boolean {
  try {
    const w = (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
    const d = w && w.BrowserWindow && w.BrowserWindow.document;
    return !!d && d.visibilityState === 'visible' && d.hasFocus();
  } catch {
    return false;
  }
}

/**
 * Big Picture is what's on screen, focused or not: in front, or visible while Steam's desktop window
 * isn't (Steam started in Big Picture with another app focused: the setup guide went to a desktop
 * window nobody could see, 2026-12-15; weener's settings page drawn without the focus got the
 * desktop's rows and Sign out ran off the Steam Deck's screen, 2026-12-26).
 */
export function bigPictureOnScreen(): boolean {
  if (inBigPicture()) return true;
  try {
    const bp = (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
    const shown = (w: Window | undefined) => !!w && w.document.visibilityState === 'visible';
    return shown(bp && bp.BrowserWindow) && !shown(mainWindow());
  } catch {
    return false;
  }
}

/** Big Picture's own window. */
export function bigPictureWindow(): Window | undefined {
  try {
    return (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance.BrowserWindow || undefined;
  } catch {
    return undefined;
  }
}

/** A page in Big Picture's own browser. */
export function openInBigPicture(url: string) {
  try {
    (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance.Navigator.SteamWeb(url);
  } catch {}
}

/**
 * Opens Steam's Change account window with the Epic accounts. Resolves false (nothing opened) when
 * Steam has fewer than two saved sign-ins, where Steam would restart to its login screen instead.
 */
/** Steam's restart-as-another-user held back (the Epic account window, and an Epic sign-in started
 *  from it). */
function guardRestarts() {
  const U = (window as any).SteamClient.User;
  if (restoreRestarts) return;
  // the undo is set before anything is replaced, so a replacement that fails half way is undone
  // too, and a function Steam didn't have isn't "restored" as undefined (review 2026-12-15)
  const kept = ['RestartAsUser', 'RestartToLoginScreen'].map((n) => ({ n, own: Object.prototype.hasOwnProperty.call(U, n), v: U[n] }));
  restoreRestarts = () => {
    for (const k of kept) {
      try {
        if (k.own) U[k.n] = k.v;
        else delete U[k.n];
      } catch {}
    }
    restoreRestarts = null;
  };
  try {
    U.RestartAsUser = (...a: any[]) => console.warn('[weener] Steam restart held back in the Epic account window', a.length);
    U.RestartToLoginScreen = () => console.warn('[weener] Steam login screen held back in the Epic account window');
  } catch {
    restoreRestarts();
  }
}

/**
 * An Epic sign-in started from the window's "+": the hold stays until it ends. Steam switched to
 * another saved Steam account 8 s into such a sign-in in Big Picture (second PC, stable Steam,
 * 2026-12-15: Steam's own Change account screen, no longer in Epic mode, was most likely still there
 * under Epic's page, and choosing a tile there restarted Steam as that Steam account).
 */
let signInHold: (() => void) | null = null;
/**
 * The window Steam brings back by itself while that sign-in runs or just after (Big Picture restores
 * it from its history when Epic's page is left) comes back in Epic mode, never with Steam's own tiles:
 * pressing what looked like an Epic account there restarted Steam as a saved Steam account (second
 * PC, stable Steam, 2026-12-15, user: "it was egs acc").
 */
let reopenAs: { m: ChooserMode; until: number } | null = null;
// Only while Big Picture can still bring it back (leaving Epic's page, which the sign-in's end does at
// once): Steam's own Change account opened later, on the desktop or in Big Picture, is Steam's (it
// came up in Epic mode within the minute this was before; user, 2026-12-15, "even out of big picture").
const REOPEN_AFTER_SIGN_IN = 5 * 1000;
function holdDuringSignIn() {
  if (signInHold) signInHold();
  guardRestarts();
  let off: (() => void) | null = null;
  const timer = setTimeout(() => end(), 16 * 60 * 1000);
  const end = () => {
    clearTimeout(timer);
    if (off) off();
    signInHold = null;
    if (reopenAs) reopenAs.until = Date.now() + REOPEN_AFTER_SIGN_IN;
    setTimeout(() => restoreRestarts && !mode && !signInHold && restoreRestarts(), 2000);
  };
  signInHold = end;
  off = onLoginStatus(() => {
    const s = loginStatus();
    if (!s || s.state === 'done' || s.state === 'error' || s.state === 'left') end();
  });
}

export async function openEpicAccountChooser(m: ChooserMode): Promise<boolean> {
  let steamUsers = 0;
  try {
    const list = await (window as any).SteamClient.User.GetLoginUsers();
    steamUsers = Array.isArray(list) ? list.length : 0;
    loginUsers = Array.isArray(list) ? list : [];
  } catch {}
  if (steamUsers < 2) return false;
  // Steam's tiles read each picture once: have them drawn first.
  await prepareEpicPictures(epicAccounts().map((a) => a.id));
  guardRestarts();
  mode = m;
  try {
    (window as any).SteamClient.URL.ExecuteSteamURL('steam://changeuser');
  } catch (e) {
    console.warn('[weener] change account window', e);
    endChooser();
    return false;
  }
  // If Steam never shows it (nothing rendered the window), Epic mode and the guard end anyway.
  setTimeout(() => {
    if (mode !== m || closeChooser) return;
    if (m.onMissing) m.onClosed = undefined;
    endChooser();
    if (m.onMissing) m.onMissing();
  }, 5000);
  return true;
}

/** Closes the window without a choice and without a word to who opened it (answered somewhere else). */
export function closeEpicAccountChooser() {
  const m = mode;
  if (!m) return;
  m.chosen = true;
  m.onClosed = m.onMissing = undefined;
  if (closeChooser) return closeChooser();
  // Still on its way: closed once it's there, never left to Steam's own tiles.
  const wait = setInterval(() => {
    if (mode !== m) return clearInterval(wait);
    if (closeChooser) clearInterval(wait), closeChooser();
  }, 100);
}

function endChooser() {
  const m = mode;
  if (m && !m.chosen && m.onClosed) {
    const cb = m.onClosed;
    m.onClosed = undefined;
    setTimeout(cb, 0);
  }
  mode = null;
  closeChooser = null;
  if (restoreRestarts) setTimeout(() => restoreRestarts && !mode && !signInHold && restoreRestarts(), 500);
}

/** Steam's window in Epic mode; when it goes away (however it closes) Epic mode and the guard end. */
function ChooserWindow(p: { type: any; props: any }) {
  useEffect(() => () => endChooser(), []);
  return steamModules()!.jsxRuntime.jsx(p.type, p.props);
}

function chooserPart(type: any, props: any, create: any): any {
  const m = mode!;
  // The window: its title, and closing it ends Epic mode.
  if (typeof props.strTitle === 'string' && typeof props.onNewUser === 'function' && typeof props.onCancel === 'function' && !props.__weenerEpic) {
    const close = () => {
      props.onCancel();
      endChooser();
    };
    closeChooser = close;
    return create(ChooserWindow, { type, props: { ...props, strTitle: m.title || props.strTitle, onCancel: close, __weenerEpic: true } });
  }
  // The line under the title.
  if (m.subtitle && typeof props.id === 'string' && props.children === loc('Login_CachedUsers')) {
    return create(type, { ...props, children: m.subtitle });
  }
  // The tiles: the Epic accounts.
  const first = props.role === 'list' && Array.isArray(props.children) && Array.isArray(props.children[0]) ? props.children[0][0] : null;
  if (first && first.props && first.props.user && m.linkSteam) {
    const pick = m.linkSteam;
    // Every saved sign-in, the signed-in one included (Steam leaves it out: you can't switch to it),
    // each drawn with Steam's own tile.
    const users = loginUsers.length ? loginUsers : (props.children[0] as any[]).map((t: any) => t && t.props && t.props.user).filter(Boolean);
    const tiles = users.map((u: any) =>
      create(first.type, { ...first.props, user: u, activationHandling: { onActivate: () => (closeChooser && closeChooser(), pick(u.accountName)) } }, 'link-' + u.accountName),
    );
    return create(type, { ...props, children: [tiles, ...props.children.slice(1)] });
  }
  if (first && first.props && first.props.user && m.pick) {
    const pick = m.pick;
    const tiles = pick.accounts.map((a) =>
      create(
        first.type,
        {
          ...first.props,
          user: { accountName: a.id, personaName: a.displayName, avatarUrl: epicPictureUrl(a.id) || '', rememberPassword: true, hasPin: false },
          activationHandling: {
            onActivate: () => {
              m.chosen = true;
              if (closeChooser) closeChooser();
              pick.onPick(a.id);
            },
          },
        },
        'pick-' + a.id,
      ),
    );
    return create(type, { ...props, children: [tiles, ...props.children.slice(1)] });
  }
  if (first && first.props && first.props.user) {
    const tiles = epicAccounts()
      .filter((a) => (m.includeActive || !a.active) && (!m.only || m.only.includes(a.id)))
      .map((a) =>
        create(
          first.type,
          {
            ...first.props,
            user: { accountName: a.id, personaName: a.displayName, avatarUrl: epicPictureUrl(a.id) || '', rememberPassword: true, hasPin: false },
            activationHandling: {
              onActivate: (id: string) => {
                const done = m.onChosen;
                m.chosen = true;
                if (closeChooser) closeChooser();
                switchEpicAccount(id)
                  .then(() => done && done(id))
                  .catch((err) => console.warn('[weener] switch', err));
              },
            },
          },
          a.id,
        ),
      );
    return create(type, { ...props, children: [tiles, ...props.children.slice(1)] });
  }
  // "+": add an Epic account.
  if (typeof props.onShowSignInForAccount === 'function' && Object.keys(props).length === 1) {
    if (m.linkSteam || m.pick) return null;
    return create(type, {
      onShowSignInForAccount: () => {
        const bp = inBigPicture();
        // (the way it looked, without what it was opened for: a launch waiting on it was cancelled)
        // (the hold first: ending a previous one shortens reopenAs, which must be the new one's after;
        // review 2026-12-16)
        holdDuringSignIn();
        reopenAs = { m: { title: m.title, subtitle: m.subtitle, only: m.only, includeActive: m.includeActive }, until: Infinity };
        if (closeChooser) closeChooser();
        if (bp) startEpicSignIn(true, openInBigPicture);
        else startEpicSignIn(true);
      },
    });
  }
  // A tile's remove action would act on Steam's saved sign-ins: not for Epic tiles.
  if ('onSecondaryButton' in props && (props.role === 'button' || typeof props.onActivate === 'function')) {
    return create(type, { ...props, onSecondaryButton: undefined, onSecondaryActionDescription: undefined });
  }
  // The toggle: weener's "Choose the Epic account when launching".
  if ('checked' in props && props.label === loc('ChangeUser_ShouldShowUserChooser')) {
    if (m.linkSteam) return null;
    return create(type, {
      ...props,
      label: t('account.chooser.askOnLaunch'),
      checked: askAccountOnLaunchEnabled(),
      onChange: (v: boolean) => {
        setAskAccountOnLaunch(!!v);
        void call('settings.set', { key: 'askAccountOnLaunch', value: !!v }).catch(() => {});
      },
    });
  }
  return undefined;
}

export const epicAccountChooserPatch: JsxPatch = {
  id: 'epic-account-chooser',
  hosts: true,
  apply(type, props, key, create) {
    if (!props) return;
    if (!mode) {
      const isWindow = typeof props.strTitle === 'string' && typeof props.onNewUser === 'function' && typeof props.onCancel === 'function' && !props.__weenerEpic;
      if (!isWindow || !reopenAs || Date.now() > reopenAs.until || !inBigPicture()) return;
      mode = { ...reopenAs.m };
      guardRestarts();
      void prepareEpicPictures(epicAccounts().map((x) => x.id));
    }
    const part = chooserPart(type, props, create);
    if (part === undefined) return;
    return part && part.key == null && key != null ? create(part.type, part.props, key) : part;
  },
};
