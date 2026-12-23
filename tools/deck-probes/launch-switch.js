// Steam Deck probe: the Resume action and how Steam orders gamescope's base layer, across all of Steam's scripts.
(async () => {
  const files = [...new Set(performance.getEntriesByType('resource').map((e) => e.name).filter((u) => /\.js/.test(u) && u.includes('steamloopback') && !/json/.test(u)))];
  const out = [];
  for (const f of files) {
    const t = await (await fetch(f)).text();
    for (const pat of ['GameAction_Resume', 'aselayer', 'aseLayer']) {
      let i = t.indexOf(pat), n = 0;
      while (i >= 0 && n < 3) { out.push(f.split('/').pop().slice(0, 16) + ' ' + pat + ' :: ' + t.slice(Math.max(0, i - 600), i + 300)); i = t.indexOf(pat, i + 1); n++; }
    }
  }
  return out;
})()
