// Steam Deck probe: on a Big Picture game page (window.__appid), the React components above the
// "Steam Cloud" text: each one's props keys and a bit of its code (what decides the row is drawn).
(async () => {
  const w = SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
  w.Navigate('/library/app/' + window.__appid);
  await new Promise((r) => setTimeout(r, 2500));
  const d = w.BrowserWindow.document;
  const el = [...d.querySelectorAll('span')].find((e) => /^Steam Cloud/i.test((e.textContent || '').trim()));
  if (!el) return 'no Steam Cloud text';
  const key = Object.keys(el).find((k) => k.startsWith('__reactFiber'));
  let f = el[key];
  const out = [];
  for (let i = 0; f && out.length < 9 && i < 60; i++, f = f.return) {
    if (typeof f.type === 'string') continue;
    const fn = f.type && (f.type.type || f.type.render || f.type);
    out.push({ keys: Object.keys(f.memoizedProps || {}).slice(0, 8), src: typeof fn === 'function' ? String(fn).slice(0, 220) : String(typeof f.type) });
  }
  return out;
})()
