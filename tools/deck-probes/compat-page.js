// Steam Deck probe (tools/deck-cdp.mjs … eval <this file>): Steam's Properties → Compatibility page code.
(async () => {
  const files = performance.getEntriesByType('resource').map((e) => e.name).filter((u) => /\.js/.test(u) && u.includes('steamloopback'));
  const loc = files.filter((u) => /english/i.test(u));
  const tokens = [];
  for (const f of loc) {
    const lt = await (await fetch(f)).text();
    const re = /"([A-Za-z0-9_]+)":"([^"]*[Cc]ompatibility tool[^"]*)"/g;
    let m;
    while ((m = re.exec(lt))) tokens.push([m[1], m[2].slice(0, 80)]);
  }
  const sp = await (await fetch(files.find((u) => /\/sp\.js/.test(u)))).text();
  const out = { files: loc.map((u) => u.split('/').pop().slice(0, 30)), tokens: tokens.slice(0, 20), code: [] };
  const want = tokens.map((t) => t[0]).filter((t) => /Force|Compat/i.test(t)).slice(0, 3);
  for (const tok of want) {
    const i = sp.indexOf('#' + tok);
    if (i >= 0) out.code.push(tok + ' :: ' + sp.slice(Math.max(0, i - 2600), i + 1200));
  }
  return out;
})()
