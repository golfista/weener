// Steam Deck probe: where Big Picture's cloud status row (He, defined next to CloudStatusRow) is drawn.
(async () => {
  const u = performance.getEntriesByType('resource').map((e) => e.name).find((x) => /\/sp\.js/.test(x));
  const t = await (await fetch(u)).text();
  const i = t.indexOf('CloudStatusRow),onActivate');
  const area = t.slice(Math.max(0, i - 120000), i + 120000);
  const out = [];
  let j = area.indexOf('(He,{d');
  while (j >= 0 && out.length < 4) { out.push(area.slice(Math.max(0, j - 700), j + 200)); j = area.indexOf('(He,{d', j + 1); }
  return out;
})()
