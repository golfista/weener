// On the Steam Deck (weener-build distrobox): bun tools/deck-cdp.mjs <localPort> <targetTitle> eval <file|expr>  |  shot <out.png>
const [port, title, mode, arg] = process.argv.slice(2);
const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const t = list.find((x) => x.title === title);
if (!t) { console.log('no target', title, list.map((x) => x.title)); process.exit(1); }
const ws = new WebSocket(t.webSocketDebuggerUrl.replace(/127\.0\.0\.1:\d+/, `127.0.0.1:${port}`));
let id = 0; const wait = new Map();
ws.onmessage = (m) => { const v = JSON.parse(m.data); if (v.id && wait.has(v.id)) { wait.get(v.id)(v); wait.delete(v.id); } };
const call = (method, params = {}) => new Promise((r) => { const i = ++id; wait.set(i, r); ws.send(JSON.stringify({ id: i, method, params })); });
await new Promise((r) => (ws.onopen = r));
if (mode === 'shot') {
  const r = await call('Page.captureScreenshot', { format: 'png' });
  await Bun.write(arg, Buffer.from(r.result.data, 'base64')); console.log('saved', arg);
} else {
  let expr = arg; try { expr = await Bun.file(arg).text(); } catch {}
  const r = await call('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
  console.log(JSON.stringify(r.result?.result?.value ?? r.result ?? r, null, 1));
}
ws.close(); process.exit(0);
