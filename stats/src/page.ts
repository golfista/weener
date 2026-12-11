// The public page (SteamDB-style): live numbers, a chart over 48 hours, 30 days or all time (history
// is kept forever), and the games played through weener; click a game for its own chart. Reads
// /api/now every 15 s and /api/game for the chosen game. Game titles are set as text, never as HTML.
// (No template literals in the script below: this whole page is one.)
export const PAGE = `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>weener stats</title>
<meta name="description" content="How many people use weener (Epic Games inside Steam) right now, and what they play, since day one.">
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
  .head { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; margin: 26px 0 10px; }
  h2 { font-size: 15px; text-transform: uppercase; letter-spacing: 1.5px; color: #fff; font-weight: 500; margin: 0; }
  .ranges { display: flex; gap: 4px; }
  .ranges button { background: #22334a; color: var(--dim); border: 1px solid var(--line); padding: 4px 10px; font: inherit; font-size: 12px; cursor: pointer; }
  .ranges button.on { background: var(--accent); color: #0e1a26; border-color: var(--accent); }
  .chart { background: var(--panel); border: 1px solid var(--line); padding: 10px; }
  .chart svg { display: block; width: 100%; height: 200px; }
  .axis { display: flex; justify-content: space-between; color: var(--dim); font-size: 11px; margin-top: 4px; }
  table { width: 100%; border-collapse: collapse; background: var(--panel); border: 1px solid var(--line); }
  th, td { padding: 9px 12px; text-align: right; border-bottom: 1px solid #22334a; font-variant-numeric: tabular-nums; }
  th { color: var(--dim); font-weight: 400; text-transform: uppercase; font-size: 11px; letter-spacing: 1px; background: #1f2f44; }
  th:nth-child(-n+2), td:nth-child(-n+2) { text-align: left; }
  td:first-child { color: var(--dim); width: 40px; }
  td.name { color: var(--accent); }
  tbody tr { cursor: pointer; }
  tr:hover td, tr.on td { background: #22334a; }
  .empty { color: var(--dim); text-align: center; padding: 22px; }
  #game[hidden] { display: none; }
  footer { color: var(--dim); font-size: 12px; margin: 30px 0; line-height: 1.7; }
  footer a { color: var(--accent); }
</style>
</head>
<body>
<header><div class="wrap"><h1>weener stats</h1><span>Epic Games inside Steam</span><div class="live"><i></i>live</div></div></header>
<main class="wrap">
  <div class="cards">
    <div class="card"><small>Active in weener</small><b id="online">–</b></div>
    <div class="card"><small>Active players in games</small><b id="playing">–</b></div>
    <div class="card"><small>24-hour peak in weener</small><b id="peak24">–</b></div>
    <div class="card"><small>All-time peak in weener</small><b id="peak">–</b></div>
  </div>
  <div class="head">
    <h2 id="mainTitle">Active in weener</h2>
    <div class="ranges" id="ranges">
      <button data-r="48h">48 hours</button><button data-r="30d">30 days</button><button data-r="all" class="on">All time</button>
    </div>
  </div>
  <div class="chart"><svg id="chart" viewBox="0 0 1000 200" preserveAspectRatio="none"></svg><div class="axis"><span id="chartFrom"></span><span id="chartTo"></span></div></div>
  <div id="game" hidden>
    <div class="head"><h2 id="gameTitle"></h2></div>
    <div class="cards">
      <div class="card"><small>Active players now</small><b id="gNow">–</b></div>
      <div class="card"><small>24-hour peak</small><b id="g24">–</b></div>
      <div class="card"><small>All-time peak</small><b id="gPeak">–</b></div>
    </div>
    <div class="chart"><svg id="gameChart" viewBox="0 0 1000 200" preserveAspectRatio="none"></svg><div class="axis"><span id="gameChartFrom"></span><span id="gameChartTo"></span></div></div>
  </div>
  <div class="head"><h2>Most played through weener</h2></div>
  <table>
    <thead><tr><th>#</th><th>Game</th><th>Active players</th><th>24-hour peak</th><th>All-time peak</th></tr></thead>
    <tbody id="games"><tr><td class="empty" colspan="5">Loading…</td></tr></tbody>
  </table>
  <footer>
    Counted from weener installs that share anonymous usage stats (on by default, a switch in Steam Settings → weener).
    Each install sends a random id that changes every day, weener's version and the Epic game it is running, every 5 minutes.
    Active means weener (or the game) sent a heartbeat in the last 11 minutes. No account names, ids or addresses are kept. A game is listed once two installs have played it. History is kept since day one:
    a point every 5 minutes for the last two days, and each day's peak for all time. Click a game for its own chart.<br>
    weener by <a href="https://golfista.zip">golfista</a>. Not affiliated with Valve or Epic Games.
  </footer>
</main>
<script>
const DAY = 86400000;
const fmt = (n) => Number(n || 0).toLocaleString('en-US');
const when = (t, detail) => new Date(t).toLocaleString('en-US', detail ? { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' } : { year: 'numeric', month: 'short', day: 'numeric' });
let range = 'all', last = null, picked = null, pickedData = null;

// The points for the chosen range: 5-minute points for 48 hours, daily peaks otherwise (5-minute
// points while there are fewer than two days of history).
function points(d, nowValue) {
  const now = d.at;
  let pts, detail;
  if (range === '48h' || d.daily.length < 2) { pts = d.history.slice(); detail = true; }
  else { pts = d.daily.filter((p) => range === 'all' || p[0] >= now - 30 * DAY); detail = false; }
  if (nowValue != null) pts.push([now, nowValue]);
  return { pts: pts, detail: detail };
}
function chart(id, d, nowValue) {
  const svg = document.getElementById(id);
  const r = points(d, nowValue);
  const p = r.pts;
  svg.textContent = '';
  document.getElementById(id + 'From').textContent = p.length ? when(p[0][0], r.detail) : '';
  document.getElementById(id + 'To').textContent = p.length ? when(p[p.length - 1][0], r.detail) : '';
  if (p.length < 2) return;
  const t0 = p[0][0], t1 = p[p.length - 1][0];
  const max = Math.max(1, ...p.map((q) => q[1]));
  const x = (t) => ((t - t0) / Math.max(1, t1 - t0)) * 1000, y = (v) => 195 - (v / max) * 185;
  const line = p.map((q, i) => (i ? 'L' : 'M') + x(q[0]).toFixed(1) + ' ' + y(q[1]).toFixed(1)).join(' ');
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
    if (g.game === picked) tr.className = 'on';
    tr.onclick = () => pick(g.game);
    tr.insertCell().textContent = String(i + 1);
    const n = tr.insertCell(); n.className = 'name'; n.textContent = g.title;
    tr.insertCell().textContent = fmt(g.now);
    tr.insertCell().textContent = fmt(g.peak24);
    tr.insertCell().textContent = fmt(g.peak);
  });
}
function nowOf(game) {
  const g = last && last.games.find((x) => x.game === game);
  return g ? g.now : 0;
}
function drawGame() {
  if (!pickedData) return;
  document.getElementById('game').hidden = false;
  const row = last && last.games.find((x) => x.game === picked);
  document.getElementById('gameTitle').textContent = pickedData.title + ': active players through weener';
  document.getElementById('gNow').textContent = fmt(nowOf(picked));
  document.getElementById('g24').textContent = fmt(row ? row.peak24 : 0);
  document.getElementById('gPeak').textContent = fmt(Math.max(pickedData.peak, row ? row.peak : 0));
  document.getElementById('gPeak').title = pickedData.peakAt ? 'on ' + when(pickedData.peakAt, false) : '';
  chart('gameChart', pickedData, nowOf(picked));
}
async function pick(game) {
  picked = game;
  history.replaceState(null, '', '#game=' + encodeURIComponent(game));
  if (last) games(last.games);
  try {
    pickedData = await (await fetch('/api/game?id=' + encodeURIComponent(game), { cache: 'no-store' })).json();
    drawGame();
    document.getElementById('game').scrollIntoView({ behavior: 'smooth', block: 'nearest' });
  } catch (e) {}
}
document.getElementById('ranges').onclick = (e) => {
  const b = e.target.closest('button');
  if (!b) return;
  range = b.dataset.r;
  for (const x of document.querySelectorAll('#ranges button')) x.classList.toggle('on', x === b);
  if (last) chart('chart', last, last.online);
  drawGame();
};
async function load() {
  try {
    const r = await (await fetch('/api/now', { cache: 'no-store' })).json();
    last = r;
    document.getElementById('online').textContent = fmt(r.online);
    document.getElementById('playing').textContent = fmt(r.playing);
    document.getElementById('peak24').textContent = fmt(r.peak24);
    document.getElementById('peak').textContent = fmt(r.peakAllTime);
    chart('chart', r, r.online);
    games(r.games);
    drawGame();
  } catch (e) {}
}
load();
setInterval(load, 15000);
// a shared link to one game: #game=<AppName>
if (location.hash.indexOf('#game=') === 0) pick(decodeURIComponent(location.hash.slice(6)));
</script>
</body>
</html>`;
