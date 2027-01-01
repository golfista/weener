// Epic account pictures: the Fortnite outfit each account last wore (see epicd/src/avatar.rs),
// or the account's initial on a colored tile when there's none.

import { h, useEffect, useState } from '../h';
import { call, on } from '../ipc';

interface Pic {
  name: string;
  dataUrl: string;
  outfit?: string;
  /** Fortnite's background colours for the item (inner, outer): series or rarity. */
  colors?: [string, string];
}

let pics: Record<string, Pic> = {};
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((cb) => cb());
let loaded = false;

function load() {
  loaded = true;
  call('avatars.get')
    .then((r: any) => ((pics = r || {}), notify()))
    .catch(() => {});
}
on('avatars.changed', (r: any) => ((pics = r || {}), notify()));

/**
 * An Epic account's picture as one finished image (data URL), drawn like EpicAvatar: the outfit
 * on its rarity gradient, zoomed toward the face, so Steam's views show the same picture as the
 * Epic pill. Undefined until it's ready (loads the pictures on first use).
 */
const composed = new Map<string, string>();
export function epicPictureUrl(accountId: string): string | undefined {
  if (!loaded) load();
  const pic = pics[accountId];
  if (!pic) return undefined;
  const key = accountId + '|' + pic.outfit + '|' + pic.dataUrl.length + '|' + (pic.colors || []).join();
  const done = composed.get(key);
  if (done) return done;
  if (!composed.has(key + ':busy')) {
    composed.set(key + ':busy', '');
    const img = new Image();
    img.onload = () => {
      const size = 184;
      const c = document.createElement('canvas');
      c.width = c.height = size;
      const g = c.getContext('2d')!;
      const [inner, outer] = pic.colors && pic.colors.length === 2 ? pic.colors : ['#3d4450', '#1b2838'];
      const grad = g.createRadialGradient(size * 0.5, size * 0.4, 0, size * 0.5, size * 0.4, size * 0.75);
      grad.addColorStop(0, inner);
      grad.addColorStop(1, outer);
      g.fillStyle = grad;
      g.fillRect(0, 0, size, size);
      // scale(1.25) around (50%, 18%), like EpicAvatar.
      const s = 1.25, ox = size * 0.5, oy = size * 0.18;
      g.drawImage(img, ox - ox * s, oy - oy * s, size * s, size * s);
      composed.set(key, c.toDataURL('image/png'));
      notify();
    };
    img.src = pic.dataUrl;
  }
  return undefined;
}

/**
 * Draws these accounts' pictures if they aren't yet (for a view that reads them once, like Steam's
 * account tiles); resolves when they're ready, or after `maxMs`.
 */
export function prepareEpicPictures(ids: string[], maxMs = 600): Promise<void> {
  const pending = () => ids.filter((id) => pics[id] && !epicPictureUrl(id));
  if (!loaded) load();
  if (!pending().length && loaded && Object.keys(pics).length) return Promise.resolve();
  return new Promise((resolve) => {
    const t0 = Date.now();
    const tick = () => (pending().length && Date.now() - t0 < maxMs ? setTimeout(tick, 40) : resolve());
    tick();
  });
}

/**
 * The finished pictures for a PC's own program that shows the Epic accounts (epicd outside.rs; user, 2027-01-01:
 * "can you make it show the pfps of the epic accounts?"). epicd names the missing ones; on other PCs none.
 */
let sharing = false;
async function shareFaces() {
  if (sharing) return;
  sharing = true;
  try {
    const wanted: Array<{ id: string; outfit: string }> = (await call('avatars.wanted')) || [];
    if (!wanted.length) return;
    pics = (await call('avatars.get')) || {};
    loaded = true;
    notify();
    await prepareEpicPictures(wanted.map((w) => w.id), 10000);
    for (const w of wanted) {
      const url = pics[w.id] && pics[w.id].outfit === w.outfit ? epicPictureUrl(w.id) : undefined;
      if (url) await call('avatars.face', { id: w.id, outfit: w.outfit, dataUrl: url });
    }
  } catch (e) {
    console.warn('[weener] account pictures', e);
  } finally {
    sharing = false;
  }
}
export function startSharingFaces() {
  setTimeout(shareFaces, 10000);
  on('avatars.changed', () => void shareFaces());
}

/**
 * Any outfit picture drawn on its background colours (friends' pictures): calls back with the
 * finished image once drawn; cached by URL + colours.
 */
const drawn = new Map<string, string>();
const drawing = new Map<string, Array<(u: string) => void>>();
// Drawing a picture (canvas + encoding) is done in small slices of idle time, so 400+ friends'
// pictures never hold up Steam while it draws its own views.
const drawQueue: Array<() => void> = [];
let drawScheduled = false;
const whenIdle = (f: () => void) => ((window as any).requestIdleCallback ? (window as any).requestIdleCallback(f, { timeout: 3000 }) : setTimeout(f, 16));
function scheduleDraw(job: () => void) {
  drawQueue.push(job);
  if (drawScheduled) return;
  drawScheduled = true;
  const run = () => {
    const end = performance.now() + 8;
    while (drawQueue.length && performance.now() < end) {
      try {
        drawQueue.shift()!();
      } catch {}
    }
    if (drawQueue.length) whenIdle(run);
    else drawScheduled = false;
  };
  whenIdle(run);
}

export function composeOutfit(src: string, colors: [string, string] | null | undefined, cb: (url: string) => void) {
  const [inner, outer] = colors && colors.length === 2 ? colors : ['#3d4450', '#1b2838'];
  const key = src + '|' + inner + '|' + outer;
  const done = drawn.get(key);
  if (done) return cb(done);
  const waiting = drawing.get(key);
  if (waiting) return void waiting.push(cb);
  drawing.set(key, [cb]);
  const img = new Image();
  img.crossOrigin = 'anonymous';
  img.onload = () => scheduleDraw(() => {
    const size = 184;
    const c = document.createElement('canvas');
    c.width = c.height = size;
    const g = c.getContext('2d')!;
    const grad = g.createRadialGradient(size * 0.5, size * 0.4, 0, size * 0.5, size * 0.4, size * 0.75);
    grad.addColorStop(0, inner);
    grad.addColorStop(1, outer);
    g.fillStyle = grad;
    g.fillRect(0, 0, size, size);
    const k = 1.25, ox = size * 0.5, oy = size * 0.18;
    g.drawImage(img, ox - ox * k, oy - oy * k, size * k, size * k);
    let url = src;
    try {
      url = c.toDataURL('image/webp', 0.9);
    } catch {}
    drawn.set(key, url);
    (drawing.get(key) || []).forEach((f) => f(url));
    drawing.delete(key);
  });
  img.onerror = () => {
    (drawing.get(key) || []).forEach((f) => f(src));
    drawing.delete(key);
  };
  img.src = src;
}

/** Called when Epic pictures change or finish drawing. */
export function onEpicPicturesChanged(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

function usePics() {
  const [, bump] = useState(0);
  useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    listeners.add(cb);
    if (!loaded) load();
    return () => listeners.delete(cb);
  }, []);
  return pics;
}

const tileColor = (id: string) => ['#3d6bb3', '#7a4bb3', '#2f8f6b', '#b35d3d', '#9a3d77', '#3d8fb3'][parseInt(id.slice(-2), 16) % 6];

export function EpicAvatar(props: { account?: { id: string; displayName: string }; size: number; dim?: boolean; fill?: boolean }) {
  const all = usePics();
  const a = props.account;
  const pic = a ? all[a.id] : undefined;
  // dim: shown like an offline friend's picture (signed out).
  // fill: as wide as its container (Steam's account switcher sizes its tiles), square.
  const size = props.fill ? { width: '100%', height: 'auto', aspectRatio: '1' } : { width: props.size, height: props.size };
  const box = { ...size, flexShrink: 0, ...(props.dim ? { filter: 'grayscale(1)', opacity: 0.6 } : {}) };
  if (pic) {
    // As in Fortnite's locker: the item on its rarity/series gradient, slightly zoomed toward the face.
    const [inner, outer] = pic.colors && pic.colors.length === 2 ? pic.colors : ['#3d4450', '#1b2838'];
    return h(
      'div',
      { title: pic.name, style: { ...box, overflow: 'hidden', background: `radial-gradient(circle at 50% 40%, ${inner} 0%, ${outer} 100%)` } },
      h('img', { src: pic.dataUrl, style: { width: '100%', height: '100%', objectFit: 'cover', display: 'block', transform: 'scale(1.25)', transformOrigin: '50% 18%' } }),
    );
  }
  return h(
    'div',
    { style: { ...box, background: a ? tileColor(a.id) : '#2a2a2a', color: '#fff', display: 'flex', alignItems: 'center', justifyContent: 'center', fontWeight: 700, fontSize: Math.round(props.size * 0.5) } },
    a ? (Array.from(a.displayName.trim())[0] || 'E').toUpperCase() : 'E',
  );
}
