// The public page, laid out like SteamDB's charts (user, 2026-12-10: "almost 1:1 but with egs games";
// colours, sizes and layout measured from steamdb.info/charts and a game's charts page). weener's own
// name, icon and code; nothing of SteamDB's is copied. Three views in one page:
//   #            home, like SteamDB's: a headline and four panels (most played, trending with 7-day
//                sparklines, new on weener, record peaks)
//   #charts      Epic charts: concurrent weener users (online / in-game) and the most played games
//   #game=<id>   one game: players right now, 24-hour and all-time peak, the chart with zoom
//                buttons, and a monthly breakdown
// Reads /api/now every 15 s and /api/game for a game. Titles are set as text, never as HTML.
// (No template literals in the script below: this whole page is one.)
export const PAGE = `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Epic Games Charts · Live Player Counts · weener</title>
<meta name="description" content="Live player counts for Epic Games Store games played through weener (Epic Games inside Steam), with history since day one.">
<style>
  :root {
    --bg: oklch(0.2135 0.0146 266.89); --text: #ddd; --white: #fff; --muted: #8f98a0;
    --lime: #a3cf06; --blue: #0277bd; --link: #00aff4; --slate: #455a64; --slate-text: #f6f3f7;
    --panel: #213145; --box: #1f2733; --line: #394960; --up: #84bc3c; --down: #ef7676; --love: #d283ff;
  }
  * { box-sizing: border-box; }
  html { background: var(--bg); }
  body { margin: 0; background: var(--bg); color: var(--text); font: 14px/20px Inter, system-ui, "Segoe UI", Roboto, sans-serif; }
  a { color: var(--link); text-decoration: none; }
  a:hover { text-decoration: underline; }
  .bar { background: #000; height: 48px; }
  .bar .in { width: 960px; max-width: 100%; margin: 0 auto; height: 48px; display: flex; align-items: center; gap: 18px; padding: 0 8px; }
  .logo { display: flex; align-items: center; gap: 7px; color: var(--white); font-weight: 700; font-size: 16px; }
  .logo:hover { text-decoration: none; }
  .logo svg { width: 20px; height: 20px; }
  .search { position: relative; }
  .search input { width: 170px; height: 26px; border: 0; border-radius: 4px; background: #2a2f3a; color: var(--text); padding: 0 26px 0 8px; font: inherit; font-size: 13px; }
  .search svg { position: absolute; right: 7px; top: 6px; width: 14px; height: 14px; color: #888; }
  .bar nav { display: flex; gap: 18px; }
  .bar nav a { color: var(--white); font-size: 14px; }
  .bar .love { margin-left: auto; color: var(--love); display: flex; align-items: center; gap: 4px; }
  .wrap { width: 960px; max-width: 100%; margin: 0 auto; padding: 14px 8px 40px; }
  h1 { font-size: 28px; font-weight: 400; color: var(--text); margin: 8px 0 18px; line-height: 34px; display: flex; align-items: center; gap: 10px; }
  h1 .by { color: var(--muted); }
  h1 img { width: 64px; height: 30px; object-fit: cover; border-radius: 3px; }
  .info { background: var(--panel); border-radius: 6px; padding: 10px; margin-bottom: 18px; }
  .sec { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; border-bottom: 1px solid #2c3442; padding-bottom: 6px; margin: 6px 0 8px; }
  .sec h2 { font-size: 24px; font-weight: 400; margin: 0; color: var(--text); }
  .sec h2.big { font-size: 30px; line-height: 36px; }
  .sec .nums b.on { color: var(--lime); } .sec .nums b.in { color: var(--blue); margin-left: 12px; }
  .chartbox { border-radius: 6px; padding: 10px; background: var(--box); }
  .chartbox.flat { background: none; padding: 0; }
  .zoom { display: flex; align-items: center; gap: 5px; margin: 0 0 8px; flex-wrap: wrap; }
  .zoom span { margin-right: 4px; }
  .zoom button { background: none; border: 1px solid var(--line); border-radius: 6px; color: var(--link); font: inherit; font-weight: 700; padding: 1px 8px; cursor: pointer; }
  .zoom button.on { background: var(--line); color: var(--white); }
  .plot { position: relative; height: 230px; }
  .plot svg { position: absolute; inset: 0; width: 100%; height: 100%; overflow: visible; }
  .plot text { fill: var(--text); font-size: 12.8px; }
  .tip { position: absolute; pointer-events: none; background: #0b0e13ee; border: 1px solid var(--line); border-radius: 4px; padding: 5px 8px; font-size: 12px; white-space: nowrap; display: none; z-index: 2; }
  .credit { text-align: right; color: var(--muted); font-size: 11px; font-style: italic; margin-top: 2px; }
  .legend { display: flex; justify-content: center; gap: 18px; margin-top: 6px; }
  .legend i { display: inline-block; width: 14px; height: 2px; vertical-align: middle; margin-right: 5px; }
  .mp { margin-top: 26px; }
  .mp .head { background: var(--slate); border-radius: 6px 6px 0 0; padding: 15px 30px 8px 20px; display: flex; align-items: center; justify-content: space-between; gap: 12px; }
  .mp .head h3 { margin: 0; font-size: 25px; font-weight: 400; color: var(--white); line-height: 32px; }
  .mp .head input { width: 150px; height: 26px; border: 0; border-radius: 4px; background: #5d717b; color: var(--white); padding: 0 8px; font: inherit; }
  .mp .head input::placeholder { color: #dde3e6; }
  table { width: 100%; border-collapse: collapse; font-variant-numeric: tabular-nums; }
  .mp thead th { background: var(--slate); color: var(--slate-text); font-weight: 700; text-align: left; padding: 0 0 6px 8px; white-space: nowrap; }
  .mp tbody tr { height: 45px; }
  .mp tbody tr:nth-child(even) { background: rgba(255,255,255,.025); }
  .mp tbody tr:hover { background: rgba(255,255,255,.06); }
  .mp td { padding: 0 0 0 8px; }
  .mp td.rank { width: 80px; }
  .mp td.cap { width: 128px; padding: 0; }
  .mp td.cap img, .mp td.cap .none { display: block; width: 120px; height: 45px; object-fit: cover; }
  .mp td.cap .none { background: linear-gradient(135deg, #2a3442, #1b222c); color: var(--muted); font-size: 11px; display: grid; place-items: center; }
  .mp td.name a { color: var(--text); font-weight: 700; }
  .mp td.now { color: var(--lime); width: 120px; }
  .mp td.num { width: 120px; }
  .mp .empty td { text-align: center; color: var(--muted); padding: 22px; }
  .stats { display: flex; align-items: center; gap: 10px; background: var(--box); border-radius: 6px; padding: 8px 10px; margin-bottom: 4px; }
  .stats img { width: 95px; height: 44px; object-fit: cover; border-radius: 3px; }
  .stats .s { flex: 1; text-align: center; }
  .stats .s b { display: block; color: var(--white); font-size: 30px; line-height: 34px; font-weight: 700; }
  .month { margin-top: 26px; }
  .month table { background: var(--box); border-radius: 6px; overflow: hidden; }
  .month th { text-align: right; padding: 6px 8px; border-bottom: 1px solid var(--line); font-weight: 700; }
  .month td { text-align: right; padding: 2px 8px; }
  .month .up { color: var(--up); } .month .down { color: var(--down); }
  .back { display: inline-block; margin: 4px 0 6px; }
  footer { color: var(--muted); font-size: 12px; line-height: 18px; margin-top: 30px; border-top: 1px solid #2c3442; padding-top: 12px; }
  /* home */
  .hero h1 { display: block; font-size: 40px; line-height: 46px; font-weight: 700; margin: 18px 0 8px; background: linear-gradient(-70deg, #a2facf, #64acff); -webkit-background-clip: text; background-clip: text; color: transparent; }
  .hero p { font-size: 16px; line-height: 22px; margin: 0 0 10px; max-width: 600px; }
  .pills { display: flex; gap: 8px; flex-wrap: wrap; margin-bottom: 26px; }
  .pills a { color: var(--link); border: 1px solid rgba(255,255,255,.2); border-radius: 6px; padding: 0 10px; font-size: 13px; font-weight: 700; line-height: 22px; }
  .pills a:hover { text-decoration: none; background: rgba(255,255,255,.06); }
  .grid { display: grid; grid-template-columns: 1fr 1fr; gap: 14px; }
  .card { background: #1d232e; border-radius: 6px; padding: 8px 10px 10px; }
  .card table td, .card table th { padding: 0 6px; }
  .card th { height: 32px; font-weight: 700; color: var(--white); font-size: 13px; text-align: center; width: 96px; white-space: nowrap; }
  .card th.t { text-align: left; width: auto; padding-left: 0; }
  .card th.t a { color: var(--white); font-size: 19px; font-weight: 400; }
  .card tr.r { height: 40px; border-top: 1px solid rgb(41,46,61); }
  .card tr.r:hover { background: rgba(255,255,255,.04); }
  .card td.i { width: 115px; padding: 0 8px 0 0; }
  .card td.i img, .card td.i .none { display: block; width: 107px; height: 40px; object-fit: cover; }
  .card td.i .none { background: linear-gradient(135deg, #2a3442, #1b222c); color: var(--muted); font-size: 11px; display: grid; place-items: center; }
  .card td.n a { color: var(--white); }
  .card td.v { text-align: center; width: 92px; }
  .card td.g { color: var(--lime); }
  .card td.note { color: var(--muted); font-style: italic; text-align: center; }
  .card td.sp { width: 92px; text-align: center; }
  .card td.sp svg { width: 84px; height: 26px; vertical-align: middle; }
  .card .empty { color: var(--muted); text-align: center; padding: 18px 0; }
  [hidden] { display: none !important; }
  @media (max-width: 720px) {
    .bar nav, .search { display: none; }
    .mp td.cap, .mp th.cap { display: none; }
    .mp td.rank { width: 40px; }
    .stats { flex-wrap: wrap; } .stats img { display: none; } .stats .s b { font-size: 22px; }
    .grid { grid-template-columns: 1fr; } .hero h1 { font-size: 30px; line-height: 36px; }
    .card td.i { width: 80px; } .card td.i img, .card td.i .none { width: 74px; height: 28px; }
  }
</style>
</head>
<body>
<div class="bar"><div class="in">
  <a class="logo" href="#"><svg viewBox="0 0 24 24" aria-hidden="true"><defs><mask id="wface"><g fill="#fff"><rect x="2.5" y="15" width="19" height="6.5" rx="3.25"/><rect x="4.75" y="10.25" width="14.5" height="6" rx="3"/><rect x="7.25" y="6" width="9.5" height="5.5" rx="2.75"/><path d="M10.6 6.6C10.4 4.6 11.7 3.2 13.9 2.4c-.5 1 0 1.9.8 2.5.9.7.8 1.6.3 2.1z"/></g><circle cx="9.7" cy="13.1" r="1.25" fill="#000"/><circle cx="14.3" cy="13.1" r="1.25" fill="#000"/><path d="M8.4 17.4h7.2c-.4 1.8-1.9 2.9-3.6 2.9s-3.2-1.1-3.6-2.9z" fill="#000"/></mask></defs><rect width="24" height="24" fill="currentColor" mask="url(#wface)"/></svg>weener</a>
  <label class="search"><input id="q" type="search" placeholder="Search..." autocomplete="off"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5"><circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/></svg></label>
  <nav><a href="#charts">Charts</a><a href="https://golfista.github.io/weener/">Download</a><a href="https://github.com/golfista/weener/blob/main/ROADMAP.md">Roadmap</a><a href="https://github.com/golfista/weener">GitHub</a></nav>
  <a class="love" href="https://github.com/sponsors/golfista"><svg viewBox="0 0 24 24" width="14" height="14" fill="currentColor"><path d="M12 21s-7.5-4.6-9.6-9.2C.9 8.4 3 4.5 6.7 4.5c2.1 0 3.6 1.2 4.3 2.4h2c.7-1.2 2.2-2.4 4.3-2.4 3.7 0 5.8 3.9 4.3 7.3C19.5 16.4 12 21 12 21z"/></svg>Support us</a>
</div></div>

<main class="wrap" id="homeView">
  <div class="hero">
    <h1>Every Epic game played through weener.</h1>
    <p>weener stats is a free, open tracker of the Epic Games Store games people play through weener, Epic Games inside Steam. Live player counts, trends and history since day one, kept current every 5 minutes.</p>
    <div class="pills"><a href="https://golfista.github.io/weener/">What is weener?</a><a href="#charts">Epic Games Charts</a><a href="https://github.com/golfista/weener/blob/main/ROADMAP.md">Roadmap</a><a href="https://github.com/golfista/weener">GitHub</a></div>
  </div>
  <div class="grid">
    <div class="card"><table><thead><tr><th class="t" colspan="2"><a href="#charts">Most Played Games →</a></th><th>Players Now</th><th>24h Peak</th></tr></thead><tbody id="hMost"></tbody></table></div>
    <div class="card"><table><thead><tr><th class="t" colspan="2"><a href="#charts">Trending Games →</a></th><th>Last 7 days</th><th>Players Now</th></tr></thead><tbody id="hTrend"></tbody></table></div>
    <div class="card"><table><thead><tr><th class="t" colspan="2"><a href="#charts">New on weener →</a></th><th>24h Peak</th><th>First seen</th></tr></thead><tbody id="hNew"></tbody></table></div>
    <div class="card"><table><thead><tr><th class="t" colspan="2"><a href="#charts">Record Peaks →</a></th><th>All-Time Peak</th><th>Set</th></tr></thead><tbody id="hRecord"></tbody></table></div>
  </div>
  <footer class="foot"></footer>
</main>

<main class="wrap" id="home" hidden>
  <h1>Epic Games Charts <span class="by">by weener</span></h1>
  <div class="info">Live player counts for every Epic Games Store game played through weener, including historic data since day one.<br>We update the numbers every 5 minutes. Only installs that share anonymous usage stats are counted.</div>
  <div class="sec"><h2>Concurrent weener Users</h2><div class="nums"><b class="on" id="online">–</b> Online <b class="in" id="playing">–</b> In-Game</div></div>
  <div class="chartbox flat">
    <div class="zoom" data-for="main"></div>
    <div class="plot" id="mainPlot"></div>
    <div class="credit">data by weener stats</div>
  </div>
  <div class="mp">
    <div class="head"><h3>Most played games</h3><input id="filter" type="search" placeholder="Search..." autocomplete="off"></div>
    <table>
      <thead><tr><th>Rank</th><th class="cap"></th><th>Name</th><th>Current</th><th>24h Peak</th><th>All-Time Peak</th></tr></thead>
      <tbody id="games"><tr class="empty"><td colspan="6">Loading…</td></tr></tbody>
    </table>
  </div>
  <footer class="foot"></footer>
</main>

<main class="wrap" id="gameView" hidden>
  <a class="back" href="#charts">← Epic Games Charts</a>
  <h1 id="gTitle"></h1>
  <div class="sec"><h2 class="big">Epic charts</h2></div>
  <div class="stats">
    <img id="gArt" alt="">
    <div class="s"><b id="gNow">–</b><span>players right now</span></div>
    <div class="s"><b id="g24">–</b><span>24-hour peak</span></div>
    <div class="s"><b id="gPeak">–</b><span id="gPeakWhen">all-time peak</span></div>
  </div>
  <div class="credit">weener stats</div>
  <div class="chartbox">
    <div class="zoom" data-for="game"></div>
    <div class="plot" id="gamePlot"></div>
    <div class="legend"><span><i style="background:#c8e018"></i>Players</span></div>
    <div class="credit">data by weener stats</div>
  </div>
  <div class="month">
    <div class="sec"><h2 class="big">Monthly players breakdown</h2></div>
    <table>
      <thead><tr><th style="text-align:left">Month</th><th>Peak</th><th>Gain</th><th>% Gain</th><th>Average daily peak</th></tr></thead>
      <tbody id="months"></tbody>
    </table>
  </div>
  <footer class="foot"></footer>
</main>

<div class="tip" id="tip"></div>
<script>
var DAY = 86400000;
var RANGES = [['48h', 2], ['1w', 7], ['1m', 30], ['3m', 91], ['6m', 182], ['1y', 365], ['max', 0]];
var range = { main: 'max', game: 'max' };
var last = null, gameData = null, picked = null;
var FOOT = 'Counted from weener installs that share anonymous usage stats (on by default, a switch in Steam Settings → weener). Each install sends a random id that changes every day, weener\\'s version and the Epic game it is running, every 5 minutes; active means a heartbeat in the last 11 minutes. No account names, ids or addresses are kept. A game is listed once two installs have played it. weener by golfista.zip. Not affiliated with Valve, Epic Games or SteamDB.';
document.querySelectorAll('.foot').forEach(function (f) { f.textContent = FOOT; });

function fmt(n) { return Number(n || 0).toLocaleString('en-US'); }
function dayLabel(t) { return new Date(t).toLocaleDateString('en-GB', { day: 'numeric', month: 'short' }); }
function fullDate(t) { return new Date(t).toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: 'numeric' }); }
function ago(t) {
  var d = (Date.now() - t) / DAY;
  if (d < 1) return 'today';
  if (d < 60) return Math.round(d) + ' days ago';
  if (d < 365) return (d / 30.4).toFixed(1) + ' months ago';
  return (d / 365).toFixed(1) + ' years ago';
}
function el(tag, cls, text) { var e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; }

function zoomBar(which) {
  var bar = document.querySelector('.zoom[data-for="' + which + '"]');
  bar.textContent = '';
  bar.appendChild(el('span', '', 'Zoom'));
  RANGES.forEach(function (r) {
    var b = el('button', range[which] === r[0] ? 'on' : '', r[0]);
    b.onclick = function () { range[which] = r[0]; zoomBar(which); draw(which); };
    bar.appendChild(b);
  });
}

// 5-minute points up to 48 hours (or while there are fewer than two days), daily peaks beyond
function series(d, which, col, nowValue) {
  var r = RANGES.filter(function (x) { return x[0] === range[which]; })[0];
  var pts;
  if (r[1] === 2 || d.daily.length < 2) pts = d.history.map(function (p) { return [p[0], p[col]]; });
  else pts = d.daily.filter(function (p) { return !r[1] || p[0] >= d.at - r[1] * DAY; }).map(function (p) { return [p[0], p[col]]; });
  if (nowValue != null) pts.push([d.at, nowValue]);
  return pts;
}
function niceMax(v) {
  if (v <= 5) return 5;
  var p = Math.pow(10, Math.floor(Math.log10(v))), m = v / p;
  return (m <= 1 ? 1 : m <= 2 ? 2 : m <= 5 ? 5 : 10) * p;
}
function short(n) { return n >= 1e6 ? (n / 1e6) + 'M' : n >= 1e3 ? (n / 1e3) + 'k' : String(n); }

// a line chart in SVG: gridlines with labels on the right, dates below, a hover tooltip
function plot(host, lines) {
  var ns = 'http://www.w3.org/2000/svg';
  host.textContent = '';
  var W = host.clientWidth || 940, H = host.clientHeight || 230, padB = 22, padR = 44, iw = W - padR, ih = H - padB;
  var svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 ' + W + ' ' + H);
  host.appendChild(svg);
  var all = [];
  lines.forEach(function (l) { all = all.concat(l.pts); });
  if (all.length < 2) { var t = document.createElementNS(ns, 'text'); t.setAttribute('x', iw / 2); t.setAttribute('y', ih / 2); t.setAttribute('text-anchor', 'middle'); t.textContent = 'Not enough data yet'; svg.appendChild(t); return; }
  var t0 = Math.min.apply(null, all.map(function (p) { return p[0]; })), t1 = Math.max.apply(null, all.map(function (p) { return p[0]; }));
  var max = niceMax(Math.max(1, Math.max.apply(null, all.map(function (p) { return p[1]; }))));
  var x = function (t) { return ((t - t0) / Math.max(1, t1 - t0)) * iw; }, y = function (v) { return ih - (v / max) * (ih - 8); };
  [0, .5, 1].forEach(function (f) {
    var g = document.createElementNS(ns, 'line');
    g.setAttribute('x1', 0); g.setAttribute('x2', iw); g.setAttribute('y1', y(max * f)); g.setAttribute('y2', y(max * f));
    g.setAttribute('stroke', f ? 'rgba(255,255,255,.12)' : 'rgba(255,255,255,.35)');
    svg.appendChild(g);
    var tl = document.createElementNS(ns, 'text');
    tl.setAttribute('x', W - 2); tl.setAttribute('y', y(max * f) + 4); tl.setAttribute('text-anchor', 'end'); tl.textContent = short(max * f);
    svg.appendChild(tl);
  });
  var span = t1 - t0, ticks = 7;
  for (var i = 0; i < ticks; i++) {
    var tt = t0 + (span * i) / (ticks - 1);
    var lab = document.createElementNS(ns, 'text');
    lab.setAttribute('x', Math.min(iw - 2, Math.max(2, x(tt)))); lab.setAttribute('y', H - 4);
    lab.setAttribute('text-anchor', i === 0 ? 'start' : i === ticks - 1 ? 'end' : 'middle');
    lab.textContent = span <= 2.5 * DAY ? new Date(tt).toLocaleString('en-GB', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }) : span > 400 * DAY ? new Date(tt).toLocaleDateString('en-GB', { month: 'short', year: 'numeric' }) : dayLabel(tt);
    svg.appendChild(lab);
  }
  lines.forEach(function (l) {
    if (l.pts.length < 2) return;
    var d = l.pts.map(function (p, i) { return (i ? 'L' : 'M') + x(p[0]).toFixed(1) + ' ' + y(p[1]).toFixed(1); }).join(' ');
    var gid = 'g' + Math.random().toString(36).slice(2);
    var defs = document.createElementNS(ns, 'defs');
    defs.innerHTML = '<linearGradient id="' + gid + '" x1="0" x2="0" y1="0" y2="1"><stop offset="0" stop-color="' + l.color + '" stop-opacity=".22"/><stop offset="1" stop-color="' + l.color + '" stop-opacity="0"/></linearGradient>';
    svg.appendChild(defs);
    var a = document.createElementNS(ns, 'path');
    a.setAttribute('d', d + ' L' + x(l.pts[l.pts.length - 1][0]).toFixed(1) + ' ' + ih + ' L' + x(l.pts[0][0]).toFixed(1) + ' ' + ih + ' Z');
    a.setAttribute('fill', 'url(#' + gid + ')');
    svg.appendChild(a);
    var p = document.createElementNS(ns, 'path');
    p.setAttribute('d', d); p.setAttribute('fill', 'none'); p.setAttribute('stroke', l.color); p.setAttribute('stroke-width', '2'); p.setAttribute('stroke-linejoin', 'round');
    svg.appendChild(p);
  });
  var cross = document.createElementNS(ns, 'line');
  cross.setAttribute('y1', 0); cross.setAttribute('y2', ih); cross.setAttribute('stroke', 'rgba(255,255,255,.3)'); cross.style.display = 'none';
  svg.appendChild(cross);
  var tip = document.getElementById('tip');
  host.onmouseleave = function () { cross.style.display = 'none'; tip.style.display = 'none'; };
  host.onmousemove = function (e) {
    var box = host.getBoundingClientRect(), mx = ((e.clientX - box.left) / box.width) * W;
    if (mx > iw) { host.onmouseleave(); return; }
    var at = t0 + (mx / iw) * span, rows = [];
    lines.forEach(function (l) {
      var best = null;
      l.pts.forEach(function (p) { if (!best || Math.abs(p[0] - at) < Math.abs(best[0] - at)) best = p; });
      if (best) rows.push([l, best]);
    });
    if (!rows.length) return;
    var when = rows[0][1][0];
    cross.setAttribute('x1', x(when)); cross.setAttribute('x2', x(when)); cross.style.display = '';
    tip.textContent = '';
    tip.appendChild(el('div', '', span <= 2.5 * DAY ? new Date(when).toLocaleString('en-GB', { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }) : fullDate(when)));
    rows.forEach(function (r) { var dv = el('div', ''); var b = el('b', '', fmt(r[1][1])); b.style.color = r[0].color; dv.appendChild(b); dv.appendChild(document.createTextNode(' ' + r[0].name)); tip.appendChild(dv); });
    tip.style.display = 'block';
    tip.style.left = Math.min(window.innerWidth - tip.offsetWidth - 8, e.clientX + 14) + 'px';
    tip.style.top = (e.clientY + window.scrollY - 10 - tip.offsetHeight) + 'px';
  };
}

function draw(which) {
  if (which === 'main' && last) {
    plot(document.getElementById('mainPlot'), [
      { name: 'Online', color: '#c8e018', pts: series(last, 'main', 1, last.online) },
      { name: 'In-Game', color: '#2196f3', pts: series(last, 'main', 2, last.playing) },
    ]);
  }
  if (which === 'game' && gameData) {
    plot(document.getElementById('gamePlot'), [{ name: 'Players', color: '#c8e018', pts: series(gameData, 'game', 1, nowOf(picked)) }]);
  }
}

function sized(src, w, h) { return src + (src.indexOf('?') < 0 ? '?h=' + h + '&resize=1&w=' + w : ''); }
function art(src) {
  if (!src) return el('div', 'none', 'EPIC');
  var i = el('img', ''); i.loading = 'lazy'; i.alt = ''; i.referrerPolicy = 'no-referrer';
  i.src = sized(src, 240, 90);
  return i;
}

function games() {
  var body = document.getElementById('games');
  var f = (document.getElementById('filter').value || '').toLowerCase();
  body.textContent = '';
  var list = (last ? last.games : []).filter(function (g) { return !f || g.title.toLowerCase().indexOf(f) >= 0; });
  if (!list.length) { var tr0 = el('tr', 'empty'); var td0 = el('td', '', last ? (f ? 'No games match.' : 'No games yet.') : 'Loading…'); td0.colSpan = 6; tr0.appendChild(td0); body.appendChild(tr0); return; }
  list.forEach(function (g, i) {
    var tr = document.createElement('tr');
    tr.appendChild(el('td', 'rank', (i + 1) + '.'));
    var c = el('td', 'cap'); var link = el('a'); link.href = '#game=' + encodeURIComponent(g.game); link.appendChild(art(g.art)); c.appendChild(link); tr.appendChild(c);
    var n = el('td', 'name'); var a = el('a', '', g.title); a.href = '#game=' + encodeURIComponent(g.game); n.appendChild(a); tr.appendChild(n);
    tr.appendChild(el('td', 'now', fmt(g.now)));
    tr.appendChild(el('td', 'num', fmt(g.peak24)));
    tr.appendChild(el('td', 'num', fmt(g.peak)));
    body.appendChild(tr);
  });
}

function spark(vals) {
  var ns = 'http://www.w3.org/2000/svg', svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 84 26');
  var v = vals.slice(-7), max = Math.max(1, Math.max.apply(null, v));
  var d = v.map(function (n, i) { return (i ? 'L' : 'M') + (i * 14).toFixed(1) + ' ' + (24 - (n / max) * 22).toFixed(1); }).join(' ');
  var a = document.createElementNS(ns, 'path'); a.setAttribute('d', d + ' L84 26 L0 26 Z'); a.setAttribute('fill', 'rgba(163,207,6,.15)'); svg.appendChild(a);
  var p = document.createElementNS(ns, 'path'); p.setAttribute('d', d); p.setAttribute('fill', 'none'); p.setAttribute('stroke', '#a3cf06'); p.setAttribute('stroke-width', '2'); p.setAttribute('stroke-linejoin', 'round'); svg.appendChild(p);
  return svg;
}
function homeRows(id, list, cells, empty) {
  var body = document.getElementById(id);
  body.textContent = '';
  if (!list.length) { var tr0 = el('tr'); var td0 = el('td', 'empty', empty); td0.colSpan = 4; tr0.appendChild(td0); body.appendChild(tr0); return; }
  list.slice(0, 15).forEach(function (g) {
    var tr = el('tr', 'r');
    var i = el('td', 'i'); var la = el('a'); la.href = '#game=' + encodeURIComponent(g.game); la.appendChild(art(g.art)); i.appendChild(la); tr.appendChild(i);
    var n = el('td', 'n'); var a = el('a', '', g.title); a.href = '#game=' + encodeURIComponent(g.game); n.appendChild(a); tr.appendChild(n);
    cells(g).forEach(function (c) { tr.appendChild(c); });
    body.appendChild(tr);
  });
}
function home() {
  if (!last) return;
  var gs = last.games.map(function (g) { var s = g.spark.slice(); s[s.length - 1] = Math.max(s[s.length - 1], g.now); return Object.assign({}, g, { spark: s }); });
  var td = function (cls, text) { return el('td', 'v ' + cls, text); };
  homeRows('hMost', gs.slice().sort(function (a, b) { return b.now - a.now || b.peak24 - a.peak24; }), function (g) { return [td('g', fmt(g.now)), td('', fmt(g.peak24))]; }, 'No games yet.');
  // trending: the last two days against the five before them
  var trend = gs.map(function (g) {
    var s = g.spark, recent = (s[12] + s[13]) / 2, before = s.slice(7, 12).reduce(function (x, y) { return x + y; }, 0) / 5;
    return { g: g, score: (recent - before) / (before + 2) };
  }).filter(function (x) { return x.score > 0; }).sort(function (a, b) { return b.score - a.score; }).map(function (x) { return x.g; });
  homeRows('hTrend', trend, function (g) { var c = el('td', 'sp'); c.appendChild(spark(g.spark)); return [c, td('g', fmt(g.now))]; }, 'Nothing trending yet.');
  homeRows('hNew', gs.filter(function (g) { return g.since; }).sort(function (a, b) { return b.since - a.since; }), function (g) { return [td('g', fmt(g.peak24)), td('', ago(g.since))]; }, 'No games yet.');
  homeRows('hRecord', gs.slice().sort(function (a, b) { return b.peak - a.peak; }), function (g) { return [td('g', fmt(g.peak)), td('', g.peakAt ? ago(g.peakAt) : '–')]; }, 'No games yet.');
}

function nowOf(id) { var g = last && last.games.filter(function (x) { return x.game === id; })[0]; return g ? g.now : 0; }

function months() {
  var body = document.getElementById('months');
  body.textContent = '';
  if (!gameData) return;
  var by = {}, order = [];
  gameData.daily.forEach(function (p) {
    var d = new Date(p[0]), k = d.getUTCFullYear() + '-' + d.getUTCMonth();
    if (!by[k]) { by[k] = { t: p[0], peak: 0, sum: 0, n: 0 }; order.push(k); }
    by[k].peak = Math.max(by[k].peak, p[1]); by[k].sum += p[1]; by[k].n++;
  });
  var rows = order.map(function (k) { return by[k]; });
  var last30 = gameData.daily.filter(function (p) { return p[0] >= gameData.at - 30 * DAY; });
  var out = [];
  if (last30.length) out.push({ label: 'Last 30 days', peak: Math.max.apply(null, last30.map(function (p) { return p[1]; })), avg: last30.reduce(function (s, p) { return s + p[1]; }, 0) / last30.length, prev: rows.length > 1 ? rows[rows.length - 2].peak : null });
  for (var i = rows.length - 1; i >= 0; i--) out.push({ label: new Date(rows[i].t).toLocaleDateString('en-US', { month: 'long', year: 'numeric', timeZone: 'UTC' }), peak: rows[i].peak, avg: rows[i].sum / rows[i].n, prev: i > 0 ? rows[i - 1].peak : null });
  if (!out.length) { var tr0 = el('tr', ''); var td0 = el('td', '', 'Not enough data yet'); td0.colSpan = 5; td0.style.textAlign = 'center'; tr0.appendChild(td0); body.appendChild(tr0); return; }
  out.forEach(function (r) {
    var tr = document.createElement('tr');
    tr.appendChild(el('td', '', r.label)).style.textAlign = 'left';
    tr.appendChild(el('td', '', fmt(r.peak)));
    if (r.prev == null) { tr.appendChild(el('td', '', '–')); tr.appendChild(el('td', '', '–')); }
    else {
      var g = r.peak - r.prev, pc = r.prev ? (g / r.prev) * 100 : 0, cls = g > 0 ? 'up' : g < 0 ? 'down' : '';
      tr.appendChild(el('td', cls, (g > 0 ? '+' : '') + fmt(g)));
      tr.appendChild(el('td', cls, (pc > 0 ? '+' : '') + pc.toFixed(1) + '%'));
    }
    tr.appendChild(el('td', '', fmt(Math.round(r.avg))));
    body.appendChild(tr);
  });
}

function showGame() {
  if (!gameData) return;
  var row = last && last.games.filter(function (x) { return x.game === picked; })[0];
  var h = document.getElementById('gTitle'); h.textContent = '';
  if (gameData.art) h.appendChild(art(gameData.art));
  h.appendChild(document.createTextNode(gameData.title));
  document.title = gameData.title + ' Epic Charts · weener';
  var a = document.getElementById('gArt');
  if (gameData.art) { a.src = sized(gameData.art, 200, 90); a.hidden = false; } else a.hidden = true;
  document.getElementById('gNow').textContent = fmt(nowOf(picked));
  document.getElementById('g24').textContent = fmt(row ? row.peak24 : 0);
  document.getElementById('gPeak').textContent = fmt(Math.max(gameData.peak, row ? row.peak : 0));
  document.getElementById('gPeakWhen').textContent = gameData.peakAt ? 'all-time peak ' + ago(gameData.peakAt) : 'all-time peak';
  zoomBar('game'); draw('game'); months();
}

async function route() {
  var m = location.hash.match(/^#game=(.+)$/), charts = location.hash === '#charts';
  document.getElementById('homeView').hidden = !!m || charts;
  document.getElementById('home').hidden = !charts;
  document.getElementById('gameView').hidden = !m;
  if (!m) {
    picked = null; gameData = null;
    if (charts) { document.title = 'Epic Games Charts · Live Player Counts · weener'; draw('main'); }
    else { document.title = 'weener stats · every Epic game played through weener'; home(); }
    return;
  }
  picked = decodeURIComponent(m[1]);
  window.scrollTo(0, 0);
  try {
    var r = await fetch('/api/game?id=' + encodeURIComponent(picked), { cache: 'no-store' });
    gameData = r.ok ? await r.json() : null;
  } catch (e) { gameData = null; }
  if (!gameData) { document.getElementById('gTitle').textContent = 'Game not found'; return; }
  showGame();
}

async function load() {
  try {
    last = await (await fetch('/api/now', { cache: 'no-store' })).json();
    document.getElementById('online').textContent = fmt(last.online);
    document.getElementById('playing').textContent = fmt(last.playing);
    games(); home();
    if (!picked) draw('main'); else showGame();
  } catch (e) {}
}

document.getElementById('filter').oninput = games;
document.getElementById('q').oninput = function () { if (location.hash !== '#charts') location.hash = '#charts'; document.getElementById('filter').value = this.value; games(); };
window.addEventListener('hashchange', route);
window.addEventListener('resize', function () { draw(picked ? 'game' : 'main'); });
zoomBar('main');
load().then(route);
setInterval(load, 15000);
</script>
</body>
</html>`;
