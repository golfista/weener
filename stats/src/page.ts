// The public page (SteamDB-style): live numbers, a 30-day chart, and the games played through
// weener. Reads /api/now every 15 s. Game titles are set as text, never as HTML.
export const PAGE = `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>weener stats</title>
<meta name="description" content="How many people use weener (Epic Games inside Steam) right now, and what they play.">
<style>
  :root { --bg: #16202d; --panel: #1b2838; --line: #2a3f5a; --text: #c7d5e0; --dim: #8f98a0; --accent: #67c1f5; --green: #a1cd44; }
  * { box-sizing: border-box; }
  body { margin: 0; background: var(--bg); color: var(--text); font: 14px/1.5 "Motiva Sans", Arial, Helvetica, sans-serif; }
  header { background: #171a21; border-bottom: 1px solid #000; }
  .wrap { max-width: 1080px; margin: 0 auto; padding: 0 16px; }
  header .wrap { display: flex; align-items: baseline; gap: 14px; padding: 14px 16px; }
  header h1 { margin: 0; font-size: 22px; color: #fff; letter-spacing: .5px; }
  header span { color: var(--dim); }
  .live { display: inline-flex; align-items: center; gap: 6px; color: var(--green); font-size: 12px; text-transform: uppercase; letter-spacing: 1px; margin-left: auto; }
  .live i { width: 8px; height: 8px; border-radius: 50%; background: var(--green); box-shadow: 0 0 6px var(--green); animation: pulse 2s infinite; }
  @keyframes pulse { 50% { opacity: .35; } }
  .cards { display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: 12px; margin: 20px 0; }
  .card { background: var(--panel); border: 1px solid var(--line); padding: 14px 16px; }
  .card b { display: block; font-size: 30px; color: #fff; font-weight: 600; font-variant-numeric: tabular-nums; }
  .card small { color: var(--dim); text-transform: uppercase; letter-spacing: 1px; font-size: 11px; }
  h2 { font-size: 15px; text-transform: uppercase; letter-spacing: 1.5px; color: #fff; font-weight: 500; margin: 26px 0 10px; }
  .chart { background: var(--panel); border: 1px solid var(--line); padding: 10px; }
  svg { display: block; width: 100%; height: 200px; }
  table { width: 100%; border-collapse: collapse; background: var(--panel); border: 1px solid var(--line); }
  th, td { padding: 9px 12px; text-align: right; border-bottom: 1px solid #22334a; font-variant-numeric: tabular-nums; }
  th { color: var(--dim); font-weight: 400; text-transform: uppercase; font-size: 11px; letter-spacing: 1px; background: #1f2f44; }
  th:nth-child(-n+2), td:nth-child(-n+2) { text-align: left; }
  td:first-child { color: var(--dim); width: 40px; }
  td.name { color: var(--accent); }
  tr:hover td { background: #22334a; }
  .empty { color: var(--dim); text-align: center; padding: 22px; }
  footer { color: var(--dim); font-size: 12px; margin: 30px 0; line-height: 1.7; }
  footer a { color: var(--accent); }
</style>
</head>
<body>
<header><div class="wrap"><h1>weener stats</h1><span>Epic Games inside Steam</span><div class="live"><i></i>live</div></div></header>
<main class="wrap">
  <div class="cards">
    <div class="card"><small>Online now</small><b id="online">–</b></div>
    <div class="card"><small>Playing through weener</small><b id="playing">–</b></div>
    <div class="card"><small>24-hour peak</small><b id="peak24">–</b></div>
    <div class="card"><small>All-time peak</small><b id="peak">–</b></div>
  </div>
  <h2>Users online, last 30 days</h2>
  <div class="chart"><svg id="chart" viewBox="0 0 1000 200" preserveAspectRatio="none"></svg></div>
  <h2>Most played through weener</h2>
  <table>
    <thead><tr><th>#</th><th>Game</th><th>Players now</th><th>24-hour peak</th><th>All-time peak</th></tr></thead>
    <tbody id="games"><tr><td class="empty" colspan="5">Loading…</td></tr></tbody>
  </table>
  <footer>
    Counted from weener installs that share anonymous usage stats (on by default, a switch in Steam Settings → weener).
    Each install sends a random id that changes every day, weener's version and the Epic game it is running, every 5 minutes.
    No account names, ids or addresses are kept. A game is listed once two installs have played it.<br>
    weener by <a href="https://golfista.zip">golfista</a>. Not affiliated with Valve or Epic Games.
  </footer>
</main>
<script>
const fmt = (n) => Number(n || 0).toLocaleString('en-US');
function chart(points) {
  const svg = document.getElementById('chart');
  svg.textContent = '';
  if (points.length < 2) return;
  const t0 = points[0][0], t1 = points[points.length - 1][0];
  const max = Math.max(1, ...points.map((p) => p[1]));
  const x = (t) => ((t - t0) / Math.max(1, t1 - t0)) * 1000, y = (v) => 195 - (v / max) * 185;
  const line = points.map((p, i) => (i ? 'L' : 'M') + x(p[0]).toFixed(1) + ' ' + y(p[1]).toFixed(1)).join(' ');
  const ns = 'http://www.w3.org/2000/svg';
  const area = document.createElementNS(ns, 'path');
  area.setAttribute('d', line + ' L1000 200 L0 200 Z');
  area.setAttribute('fill', 'rgba(103,193,245,.15)');
  const path = document.createElementNS(ns, 'path');
  path.setAttribute('d', line);
  path.setAttribute('fill', 'none');
  path.setAttribute('stroke', '#67c1f5');
  path.setAttribute('stroke-width', '2');
  path.setAttribute('vector-effect', 'non-scaling-stroke');
  svg.append(area, path);
}
function games(list) {
  const body = document.getElementById('games');
  body.textContent = '';
  if (!list.length) {
    const tr = body.insertRow(), td = tr.insertCell();
    td.colSpan = 5; td.className = 'empty'; td.textContent = 'No games yet.';
    return;
  }
  list.forEach((g, i) => {
    const tr = body.insertRow();
    tr.insertCell().textContent = String(i + 1);
    const n = tr.insertCell(); n.className = 'name'; n.textContent = g.title;
    tr.insertCell().textContent = fmt(g.now);
    tr.insertCell().textContent = fmt(g.peak24);
    tr.insertCell().textContent = fmt(g.peak);
  });
}
async function load() {
  try {
    const r = await (await fetch('/api/now', { cache: 'no-store' })).json();
    document.getElementById('online').textContent = fmt(r.online);
    document.getElementById('playing').textContent = fmt(r.playing);
    document.getElementById('peak24').textContent = fmt(r.peak24);
    document.getElementById('peak').textContent = fmt(r.peakAllTime);
    chart(r.history.concat([[r.at, r.online]]));
    games(r.games);
  } catch (e) {}
}
load();
setInterval(load, 15000);
</script>
</body>
</html>`;
