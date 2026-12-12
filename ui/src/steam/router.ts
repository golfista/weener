// Steam's main-window router history (react-router history object), found through React's
// fiber tree from the main window's DOM: the Router provider's props carry `history`.

let cached: any;

export function mainWindow(): Window | undefined {
  const pm = (window as any).g_PopupManager;
  const popup = pm && pm.GetExistingPopup && pm.GetExistingPopup('SP Desktop_uid0');
  return popup && popup.m_popup && popup.m_popup.window;
}

function fiberOf(el: Element): any {
  const k = Object.keys(el).find((x) => x.startsWith('__reactFiber$'));
  return k ? (el as any)[k] : undefined;
}

/** First element in the main window that React manages (has a fiber). */
function firstReactElement(doc: Document): Element | undefined {
  const all = doc.querySelectorAll('*');
  for (let i = 0; i < all.length && i < 2000; i++) if (fiberOf(all[i])) return all[i];
  return undefined;
}

/** `fresh`: look it up again. Steam rebuilds its main window's router (a main window closed to the
 * tray and opened again), and pushing onto the old one does nothing: Epic's sign-in loaded in a
 * browser Steam wasn't showing (user, 2026-12-12: "add account while in my library does not go to
 * add an account"). */
export function mainHistory(fresh = false): any {
  if (!fresh && cached && cached.location) return cached;
  cached = undefined;
  const w = mainWindow();
  const start = w && w.document && firstReactElement(w.document);
  if (!start) return undefined;
  for (let f = fiberOf(start); f; f = f.return) {
    const h = f.memoizedProps && f.memoizedProps.history;
    if (h && h.location && typeof h.listen === 'function' && typeof h.push === 'function') {
      cached = h;
      return h;
    }
  }
  // The first div may sit above the Router; search downward from the root instead.
  const root = start && fiberOf(start);
  let top = root;
  while (top && top.return) top = top.return;
  const stack = top ? [top] : [];
  for (let n = 0; stack.length && n < 5000; n++) {
    const f = stack.pop();
    const h = f.memoizedProps && f.memoizedProps.history;
    if (h && h.location && typeof h.listen === 'function' && typeof h.push === 'function') {
      cached = h;
      return h;
    }
    if (f.sibling) stack.push(f.sibling);
    if (f.child) stack.push(f.child);
  }
  return undefined;
}

export function currentPath(): string {
  const h = mainHistory();
  return (h && h.location && h.location.pathname) || '';
}

export function navigate(path: string) {
  const h = mainHistory(true);
  if (h) h.push(path);
}

/**
 * Shows a web page inside Steam's main window, in the same embedded browser the Store and
 * Community tabs use (route `/browser/` + Steam's main browser manager). Unlike
 * `steam://openurl`, this never goes to the system browser.
 */
export function openInSteamBrowser(url: string) {
  navigate('/browser/');
  setTimeout(() => (window as any).MainWindowBrowserManager?.LoadURL(url), 150);
}
