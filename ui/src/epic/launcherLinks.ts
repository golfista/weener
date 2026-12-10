// Epic Games Launcher links (com.epicgames.launcher://…) opened inside Steam's browser: Epic's
// pages (the store, fortnite.com) use them for "library", "launch" and "install". Steam's browser
// can't open them and shows its own "We encountered an error while talking to the server" screen
// (user, 2026-12-08). The system's link handler (epicd/src/uri.rs) only sees links opened outside
// Steam, so the UI watches Steam's main browser for a failed load of such a link and handles it:
// the library link opens Steam's library, a store link opens that store page, a game link plays or
// installs it through Steam (epicd `links.open`), and the browser goes back to the page it was on.

import { call } from '../ipc';
import { navigate } from '../steam/router';

const SCHEME = 'com.epicgames.launcher:';
/** Set while a launcher link is on Steam's browser: one link is handled once. */
let handling = false;

function check() {
  const m = (window as any).MainWindowBrowserManager;
  if (!m) return;
  // The failed address (m_URL, with m_loadError), or the one just requested.
  const url = [m.m_URL, m.m_URLRequested].map((u) => String(u || '')).find((u) => u.toLowerCase().startsWith(SCHEME));
  if (!url) return void (handling = false);
  if (handling) return;
  handling = true;
  const back = () => {
    try {
      m.m_browser.GoBack();
    } catch {}
  };
  call('links.open', { url })
    .then((r: any) => {
      if (r && r.store) return void m.LoadURL(r.store);
      back();
      if (r && r.library) navigate('/library');
    })
    .catch(() => back());
}

setInterval(() => {
  try {
    check();
  } catch {}
}, 400);
