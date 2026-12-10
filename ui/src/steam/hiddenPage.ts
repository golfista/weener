// Web pages nobody needs to see (SteamGridDB's key, renewing fortnite.com's sign-in), loaded with
// Steam's browser cookies and never shown (user, 2026-12-09: "no opening weird chromium windows, do
// everything headless in the background"). Steam's own web views (SteamClient.BrowserView, what its
// Store tab and Big Picture use) stay invisible until shown; weener never shows these. epicd drives
// them over CDP (they are ordinary pages there) and closes them.

declare const SteamClient: any;

const views = new Map<string, any>();

function parentBrowserId(): number | null {
  try {
    const w = (window as any).SteamUIStore.WindowStore.MainWindowInstance.BrowserWindow;
    return w.SteamClient.Browser.GetBrowserID();
  } catch {
    return null;
  }
}

export const hiddenPage = {
  /** Opens `url` in an invisible web view called `name` (replacing one of that name). */
  open(name: string, url: string): boolean {
    hiddenPage.close(name);
    const parent = parentBrowserId();
    if (parent == null || !SteamClient.BrowserView) return false;
    const v = SteamClient.BrowserView.Create({ parentPopupBrowserID: parent, strUserAgentIdentifier: 'Valve Steam Client', strInitialURL: url, strName: `weener-${name}`, bOnlyAllowTrustedPopups: true, bSuppressLoadErrorPage: true });
    try {
      v.SetVisible(false);
    } catch {}
    views.set(name, v);
    return true;
  },
  close(name: string) {
    const v = views.get(name);
    if (!v) return;
    views.delete(name);
    try {
      v.SetVisible(false);
      SteamClient.BrowserView.Destroy(v);
    } catch {}
  },
};
