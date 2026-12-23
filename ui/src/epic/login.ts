// Epic sign-in inside Steam's browser, shared by WEENER → Epic accounts and the top-right Epic
// account menu.
//
// - "Add Epic account" (an account is already signed in) first signs Steam's browser out of
//   Epic's website, otherwise Epic would hand back the account it's already signed in with.
//   weener's own logins are separate and stay.
// - As soon as epicd has the authorization code, Epic's code page is cleared from Steam's
//   browser (it shows the code) and the user is taken back to WEENER.

import { call, on } from '../ipc';
import { mainHistory, navigate, openInSteamBrowser } from '../steam/router';
import { steamText, t } from '../i18n';

export interface LoginStatus {
  state: 'waiting' | 'signing-in' | 'done' | 'error' | 'left';
  message?: string;
  displayName?: string;
  already?: boolean;
}

let status: LoginStatus | null = null;
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((cb) => cb());

export function loginStatus(): LoginStatus | null {
  return status;
}

export function onLoginStatus(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/** Opens Epic's login in Steam's browser. \`add\`: sign in a different account. */
/** Starts Epic's sign-in; `open` shows its page (Steam's desktop browser, or Big Picture's web view). */
let openedInBigPicture = false;
/** Big Picture's screen when its sign-in page opened (Home, the library, Settings…): where it goes back to. */
let bigPictureReturn: string | null = null;

function bigPictureWindow(): any {
  try {
    return (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
  } catch {
    return null;
  }
}

/**
 * Leaves Big Picture's browser for the screen the sign-in started from. Back alone wasn't enough:
 * Epic's sign-in loads several pages in that browser, and back only stepped to the one before, so
 * the browser stayed up behind the guide (Steam Deck, user 2026-12-16: "after signing in, browser
 * stays on the background instead of closing, it should close and go back to where it was, for
 * example home"). Big Picture keeps the screens it came through (m_arrBackstack):
 * NavigateBackToRoute goes straight back to that one.
 */
function leaveBigPictureSignIn() {
  const bp = bigPictureWindow();
  const to = bigPictureReturn;
  bigPictureReturn = null;
  if (!bp) return;
  try {
    if (to && typeof bp.NavigateBackToRoute === 'function') return void bp.NavigateBackToRoute(to);
  } catch {}
  try {
    if (typeof bp.NavigateBack === 'function') bp.NavigateBack();
  } catch {}
}
/** The Steam window the sign-in was started from (Settings, the guide, …), brought back after it. */
let returnTo: any = null;

/** Steam's own window calls: show it (restored if minimized) and bring it to the front. */
export function windowToFront(w: any) {
  try {
    const sw = w && w.SteamClient && w.SteamClient.Window;
    if (!sw) return;
    if (typeof sw.ShowWindow === 'function') sw.ShowWindow();
    if (typeof sw.BringToFront === 'function') sw.BringToFront();
  } catch {}
}

function mainWindow(): any {
  const W = (window as any).SteamUIStore && (window as any).SteamUIStore.WindowStore;
  return W && W.MainWindowInstance && W.MainWindowInstance.BrowserWindow;
}

/** The Steam pop-up (Settings, the guide, …) that has focus, if it isn't the main window. */
function focusedPopup(): any {
  const main = mainWindow();
  try {
    const pm = (window as any).g_PopupManager;
    const popups: any[] = pm && pm.m_mapPopups ? [...pm.m_mapPopups.values()] : [];
    for (const p of popups) {
      const w = p && p.m_popup;
      if (w && w !== main && !w.closed && w.document && w.document.hasFocus()) return w;
    }
  } catch {}
  return null;
}

/** The Steam browser the sign-in page is in: Big Picture's, or the desktop window's. Steam started in
 *  Big Picture has no MainWindowBrowserManager until its desktop window opens (second PC, stable
 *  Steam, 2026-12-15); both windows also have their store browser. */
function signInBrowser(): any {
  try {
    const W = (window as any).SteamUIStore && (window as any).SteamUIStore.WindowStore;
    if (openedInBigPicture) return W && W.GamepadUIMainWindowInstance && W.GamepadUIMainWindowInstance.m_StoreBrowser;
    return (window as any).MainWindowBrowserManager || (W && W.MainWindowInstance && W.MainWindowInstance.m_StoreBrowser);
  } catch {
    return undefined;
  }
}

/** While a sign-in waits, Steam's browser address goes to epicd twice a second: Steam can stop
 *  listing its browser pages as debug targets, and then the address is how epicd knows the person is
 *  still signing in and when Epic's code page is showing (login.rs; 2026-12-12). */
let reportUrl: ReturnType<typeof setInterval> | null = null;
function reportBrowserUrl() {
  if (reportUrl) clearInterval(reportUrl);
  reportUrl = setInterval(() => {
    if (!status || (status.state !== 'waiting' && status.state !== 'signing-in')) {
      if (reportUrl) clearInterval(reportUrl);
      reportUrl = null;
      return;
    }
    const url = String(signInBrowser()?.m_URL || '');
    if (url) void call('accounts.browserUrl', { url }).catch(() => {});
  }, 500);
}

/** After an account is added, Steam's account switcher with it (user, 2026-12-15: "on desktop mode
 *  and big picture, after adding an account it should show the account switcher with the new
 *  account, only exception is onboarding"); epicAccount.ts sets what opens. */
let adding = false;
let addFromGuide = false;
let afterAdd: (() => void) | null = null;
export function setAfterAccountAdded(fn: () => void) {
  afterAdd = fn;
}

export function startEpicSignIn(add: boolean, open: (url: string) => void = openInSteamBrowser, opts: { guide?: boolean } = {}) {
  status = { state: 'waiting' };
  adding = add;
  addFromGuide = !!opts.guide;
  openedInBigPicture = open !== openInSteamBrowser;
  if (openedInBigPicture) {
    try {
      const bp = bigPictureWindow();
      const level = bp && Array.isArray(bp.m_arrBackstack) ? bp.m_arrBackstack[bp.m_currentBackstackLevel] : null;
      const path = bp && bp.m_history && bp.m_history.location ? String(bp.m_history.location.pathname || '') : '';
      bigPictureReturn = typeof level === 'string' && level ? level : path || null;
    } catch {
      bigPictureReturn = null;
    }
  }
  reportBrowserUrl();
  // Epic's page opens in Steam's main window: it comes to the front, and the window the person
  // clicked in comes back when the sign-in ends (user, 2026-12-09).
  returnTo = openedInBigPicture ? null : focusedPopup();
  notify();
  call('accounts.login', { browserUrl: signInBrowser()?.m_URL || '', fresh: add })
    .then((r: any) => (open(r.loginUrl), openedInBigPicture || (windowToFront(mainWindow()), setTimeout(watchLeaving, 1000))))
    .catch((e: any) => ((status = { state: 'error', message: String(e && e.message ? e.message : e) }), notify()));
}

/**
 * Leaving Steam's browser (Library, Store, …) while Epic's sign-in waits cancels the add, and the
 * account in use comes back (user, 2026-12-12: "when the user switches to library or exits out of the
 * epic games sign in page, it goes back to the last account it was signed in of, automatically").
 */
let stopWatching: (() => void) | null = null;
function watchLeaving() {
  if (stopWatching) stopWatching();
  const hist = mainHistory(true);
  if (!hist || typeof hist.listen !== 'function') return;
  const un = hist.listen((loc: any) => {
    const l = loc && loc.location ? loc.location : loc;
    const path = String((l && l.pathname) || '');
    if (status && status.state === 'waiting' && !path.startsWith('/browser')) {
      void call('accounts.loginCancel').catch(() => {});
      if (stopWatching) stopWatching();
    }
  });
  stopWatching = () => {
    try {
      un();
    } catch {}
    stopWatching = null;
  };
}

on('accounts.login', (s: LoginStatus) => {
  if (s.state === 'waiting' && status && status.state === 'waiting') return;
  if (s.state !== 'waiting' && stopWatching) stopWatching();
  // The code arrived (Epic's code page): the window the sign-in started from comes back at once,
  // not when the whole sign-in has finished (user, 2026-12-12: "it has to do it instantly after
  // 'showing' the auth token").
  if (returnTo && s.state === 'signing-in') {
    const w = returnTo;
    if (!w.closed) windowToFront(w);
  }
  if (returnTo && ['done', 'error', 'left'].includes(s.state)) {
    const w = returnTo;
    returnTo = null;
    if (!w.closed) setTimeout(() => windowToFront(w), 300);
  }
  // The person left the sign-in page: nothing to report (epicd put the store sign-in back).
  if (s.state === 'left') {
    status = null;
    notify();
    return;
  }
  status = s;
  notify();
  if (s.state === 'done' || s.state === 'error') {
    // (after accounts.changed, which follows 'done', and after Big Picture has left Epic's page)
    if (s.state === 'done' && adding && !addFromGuide && !s.already && afterAdd) setTimeout(afterAdd, 900);
    adding = false;
  }
  if (s.state === 'signing-in' || s.state === 'done' || s.state === 'error') {
    // Don't leave Epic's code page (it shows the code) in Steam's browser.
    try {
      const m = signInBrowser();
      if (m && typeof m.m_URL === 'string' && m.m_URL.includes('/id/api/redirect')) m.LoadURL('about:blank');
    } catch {}
    // Big Picture: leave its web view (it showed Epic's code page; user, 2026-12-09) and go back
    // to where the sign-in started.
    if (openedInBigPicture) {
      openedInBigPicture = false;
      leaveBigPictureSignIn();
      return;
    }
    // Back to the library (weener's settings are a page of Steam's Settings window, which stays
    // open if the sign-in started there).
    navigate('/library/home');
  }
});

// ---- Steam's browser follows the active Epic account -----------------------------------------
//
// Switching accounts clears the old account's Epic website cookies (epicd). The next time Steam's
// browser shows an Epic page (at once if one is open, when weener opens one, or when the user
// browses there), it goes through Epic's exchange page with a one-time code from the active
// account's login, which signs the website in as that account and continues to the page.

const EPIC_HOST = /^https:\/\/([a-z0-9-]+\.)*epicgames\.com\//i;
// Epic's own sign-in pages: never redirected (sign-in in progress, or our exchange running).
const EPIC_AUTH_PAGE = /^https:\/\/www\.epicgames\.com\/id\/(exchange|login|logout|api|register|mfa)/i;

let lastActive: string | undefined;
let webSignedIn = false; // Steam's browser is signed in to Epic's website as the active account
let following = false;

function browserUrl(): string {
  try {
    return String((window as any).MainWindowBrowserManager?.m_URL || '');
  } catch {
    return '';
  }
}

// Off for now (2026-12-07): weener's Epic login was revoked during tests of the exchange
// sign-in, cause unknown. Until it's known, no exchange codes are made automatically.
const WEB_SIGN_IN = false;

/** Opens an Epic page in Steam's browser, signed in as the active Epic account. */
export function openEpicPage(url: string) {
  if (!WEB_SIGN_IN) return openInSteamBrowser(url);
  call('accounts.webSession', { url })
    .then((r: any) => ((webSignedIn = true), openInSteamBrowser(r.url)))
    .catch(() => openInSteamBrowser(url));
}

function followActive() {
  if (following || !WEB_SIGN_IN) return;
  following = true;
  const tick = () => {
    if (webSignedIn) return void (following = false);
    const url = browserUrl();
    if (EPIC_HOST.test(url) && !EPIC_AUTH_PAGE.test(url)) {
      webSignedIn = true;
      following = false;
      call('accounts.webSession', { url })
        .then((r: any) => (window as any).MainWindowBrowserManager?.LoadURL(r.url))
        .catch(() => (webSignedIn = false));
      return;
    }
    setTimeout(tick, 1000);
  };
  tick();
}

on('accounts.changed', (r: any) => {
  const list: any[] = (r && r.accounts) || [];
  const active = (list.find((a) => a.active) || list[0] || {}).id;
  if (lastActive !== undefined && active !== lastActive) {
    webSignedIn = false;
    if (active) followActive();
  }
  lastActive = active;
});
call('accounts.list')
  .then((r: any) => (lastActive = ((r.accounts || []).find((a: any) => a.active) || (r.accounts || [])[0] || {}).id))
  .catch(() => {});

// ---- Epic's updated terms during a sign-in (user approved accepting them here, 2026-12-09) --------
//
// Epic may refuse to finish a sign-in until the account accepts its updated Privacy Policy (or
// EULA): its redirect page answers "corrective action required" instead of the code (epicd
// login.rs). Steam's own dialog asks; Accept records it with Epic (epicd accounts.acceptTerms) and
// Steam's browser goes back to the redirect page, which now gives the code, and the sign-in ends.

// The texts are in locales/<lang>/account.json (terms.<kind>.title / description / read), one set per kind.
type TermsKind = { kind: 'privacy' | 'eula' | 'other'; url: string };
const TERMS: Record<string, TermsKind> = {
  PRIVACY_POLICY_ACCEPTANCE: { kind: 'privacy', url: 'https://www.epicgames.com/site/privacypolicy' },
  EULA_ACCEPTANCE: { kind: 'eula', url: 'https://www.epicgames.com/site/eula' },
};

on('accounts.terms', (terms: any) => {
  if (!terms || !terms.continuation) return;
  const kind: TermsKind = TERMS[String(terms.action)] || { kind: 'other', url: 'https://www.epicgames.com/site/privacypolicy' };
  void import('../steam/restart').then(({ activeWindow }) =>
    import('../pages/Onboarding').then(({ findSteamParts }) => import('../h').then(({ h }) => showTerms(terms, kind, findSteamParts(), activeWindow, h))),
  );
});

function showTerms(terms: any, kind: TermsKind, parts: any, activeWindow: () => any, h: any) {
  if (!parts) return void call('accounts.loginCancel').catch(() => {});
  const dialog = h(parts.Dialog, {
    strTitle: t(`account.terms.${kind.kind}.title`),
    strDescription: t(`account.terms.${kind.kind}.description`),
    strOKButtonText: steamText('#Button_Accept'),
    strCancelButtonText: steamText('#Button_Cancel'),
    // Epic's text in Steam's own browser (no extra windows; user, 2026-12-09); the sign-in stays
    // open, and Steam's back button returns to it, where this dialog shows again.
    strMiddleButtonText: t(`account.terms.${kind.kind}.read`),
    onMiddleButton: () => openInSteamBrowser(kind.url),
    onOK: () =>
      void call('accounts.acceptTerms', { action: terms.action, continuation: terms.continuation }, 30000)
        .then((r: any) => {
          // Back to Epic's redirect page: it answers with the code now.
          const m = signInBrowser();
          if (m && typeof m.LoadURL === 'function') m.LoadURL(r.redirect);
        })
        .catch((e: any) => {
          status = { state: 'error', message: String((e && e.message) || e) };
          notify();
          void call('accounts.loginCancel').catch(() => {});
        }),
    onCancel: () => void call('accounts.loginCancel').catch(() => {}),
  });
  void Promise.resolve(parts.show(dialog, activeWindow(), {})).catch(() => {});
}
