// Runs JavaScript in Steam's UI over a dev install's pipe (like tools\cdp.ps1, but opens no console
// window, so it can be used while someone plays).
//   node tools/cdp.mjs <file.js> [title]      evaluates the file in SharedJSContext (or the page
//                                             whose title contains [title]); prints the result
import net from 'node:net';
import fs from 'node:fs';

// node tools/cdp.mjs --shot <out.png> <page title>     saves a screenshot of that page
if (process.argv[2] === '--shot') {
  const [, , , out, want] = process.argv;
  const ts = (await callShot({ method: 'Target.getTargets', params: {} })).result.targetInfos;
  const pages = ts.filter((x) => x.type === 'page');
  const tt = pages.find((x) => x.title === (want || 'Steam')) || pages.find((x) => x.title.includes(want || 'Steam'));
  if (!tt) {
    console.error('page not found');
    process.exit(1);
  }
  const s = (await callShot({ method: 'Target.attachToTarget', params: { targetId: tt.targetId, flatten: true } })).result.sessionId;
  // WEENER_SHOT_SCALE=2: twice the page's CSS pixels (crisp text for docs).
  const scale = Number(process.env.WEENER_SHOT_SCALE || 0);
  let params = { format: 'png' };
  if (scale) {
    const m = await callShot({ method: 'Page.getLayoutMetrics', params: {}, sessionId: s });
    const v = m.result.cssVisualViewport || m.result.layoutViewport;
    params = { format: 'png', clip: { x: 0, y: 0, width: v.clientWidth, height: v.clientHeight, scale } };
  }
  const r = await callShot({ method: 'Page.captureScreenshot', params, sessionId: s });
  await callShot({ method: 'Target.detachFromTarget', params: { sessionId: s } });
  fs.writeFileSync(out, Buffer.from(r.result.data, 'base64'));
  console.log('saved ' + out);
  process.exit(0);
}
function callShot(msg) {
  return new Promise((resolve, reject) => {
    const sock = net.connect('\\\\.\\pipe\\weener-dev');
    let buf = '';
    sock.on('connect', () => sock.write(JSON.stringify(msg) + '\n'));
    sock.on('data', (d) => {
      buf += d.toString('utf8');
      const i = buf.indexOf('\n');
      if (i >= 0) {
        sock.end();
        resolve(JSON.parse(buf.slice(0, i)));
      }
    });
    sock.on('error', reject);
  });
}

const [file, title] = process.argv.slice(2);
if (!file) {
  console.error('usage: node tools/cdp.mjs <file.js> [page title]');
  process.exit(2);
}

function call(msg) {
  return new Promise((resolve, reject) => {
    const sock = net.connect('\\\\.\\pipe\\weener-dev');
    let buf = '';
    sock.on('connect', () => sock.write(JSON.stringify(msg) + '\n'));
    sock.on('data', (d) => {
      buf += d.toString('utf8');
      const i = buf.indexOf('\n');
      if (i >= 0) {
        sock.end();
        resolve(JSON.parse(buf.slice(0, i)));
      }
    });
    sock.on('error', reject);
  });
}

const targets = (await call({ method: 'Target.getTargets', params: {} })).result.targetInfos;
const t = title ? targets.find((x) => x.type === 'page' && x.title.includes(title)) : targets.find((x) => x.title === 'SharedJSContext');
if (!t) {
  console.error('page not found');
  process.exit(1);
}
const sid = (await call({ method: 'Target.attachToTarget', params: { targetId: t.targetId, flatten: true } })).result.sessionId;
const r = await call({ method: 'Runtime.evaluate', params: { expression: fs.readFileSync(file, 'utf8'), returnByValue: true, awaitPromise: true }, sessionId: sid });
await call({ method: 'Target.detachFromTarget', params: { sessionId: sid } });
const v = r.result && r.result.result;
console.log(v && 'value' in v ? (typeof v.value === 'string' ? v.value : JSON.stringify(v.value)) : JSON.stringify(r));
