// Steam Deck probe: a Big Picture game page's play bar (window.__appid): its text and the elements
// whose class names mention cloud.
(async () => {
  const w = SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
  w.Navigate('/library/app/' + window.__appid);
  await new Promise((r) => setTimeout(r, 2500));
  const d = w.BrowserWindow.document;
  const cloud = [...d.querySelectorAll('[class*=loud], [class*=Cloud]')].slice(0, 12).map((e) => [String(e.className).slice(0, 90), (e.textContent || '').trim().slice(0, 60)]);
  const t = d.body.innerText;
  const i = t.search(/PLAY|INSTALL|Play/);
  return { cloud, bar: t.slice(Math.max(0, i - 40), i + 260) };
})()
