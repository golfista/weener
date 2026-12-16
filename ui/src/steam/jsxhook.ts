// Element-creation hook: the Steam-native way to change Steam's UI.
//
// Steam's compiled components call `(0, runtime.jsx)(type, props, key)` on the shared
// `react/jsx-runtime` exports object, so wrapping `jsx` / `jsxs` there lets a patch see every
// element Steam creates and return a different one, typically Steam's own component with
// Epic data, or the original plus a sibling built from Steam's components.
//
// Patches identify targets by stable things (props shape, localization tokens, route paths),
// never by hashed class names or minified component names. A patch that throws is disabled
// and Steam's original element is used, so Steam never breaks.

import type { JsxRuntime } from './modules';

export interface JsxPatch {
  id: string;
  /** Return a replacement element, or undefined to leave Steam's element untouched. */
  apply(type: any, props: any, key: any, create: (type: any, props: any, key?: any) => any): any;
  /**
   * Also called for plain HTML elements ('div', 'a'…). Most patches only look at Steam's
   * components, and skipping the far more numerous HTML elements keeps Steam's rendering fast.
   */
  hosts?: boolean;
}

const patches: JsxPatch[] = [];
const disabled = new Set<string>();
const hits: Record<string, number> = {};
const errors: Record<string, string> = {};
let installed = false;

export function registerPatch(p: JsxPatch) {
  patches.push(p);
  // Debugging: patches kept off from start-up (localStorage weener.patchesOff: ["id", …] or "all").
  try {
    const off = JSON.parse((window as any).localStorage.getItem('weener.patchesOff') || '[]');
    if (off === 'all' || (Array.isArray(off) && off.includes(p.id))) disabled.add(p.id);
  } catch {}
}

/** Time spent in each patch (ms) while profiling is on (__weener.profilePatches(true)); debugging only. */
const spent: Record<string, number> = {};
let profiling = false;
/** Time each patch on its own too (the timing itself then costs more than many patches do). */
let perPatch = true;
export function profilePatches(on: boolean) {
  profiling = on;
  if (on) for (const k of Object.keys(spent)) delete spent[k];
  return { ...spent };
}

/** What weener's patches cost in Steam's first 20 s, when localStorage weener.profileBoot is set (debugging). */
let bootSpent: Record<string, number> | null = null;
export function bootProfile() {
  return bootSpent;
}

export function patchStats() {
  return { installed, patches: patches.map((p) => p.id), disabled: [...disabled], hits: { ...hits }, errors: { ...errors } };
}

export function installJsxHook(rt: JsxRuntime) {
  if (installed || (rt as any).__weenerHooked) return;
  const origJsx = rt.jsx;
  const origJsxs = rt.jsxs;
  const make = (orig: Function) =>
    function weenerJsx(this: any, type: any, props: any, key: any) {
      const create = (t: any, p: any, k?: any) => orig.call(this, t, p, k);
      const host = typeof type === 'string';
      const all0 = profiling ? performance.now() : 0;
      try {
        for (const patch of patches) {
          if (host && !patch.hosts) continue;
          if (disabled.has(patch.id)) continue;
          try {
            const timed = profiling && perPatch;
            const t0 = timed ? performance.now() : 0;
            const out = patch.apply(type, props, key, create);
            if (timed) spent[patch.id] = (spent[patch.id] || 0) + performance.now() - t0;
            if (out !== undefined) {
              hits[patch.id] = (hits[patch.id] || 0) + 1;
              return out;
            }
          } catch (e) {
            disabled.add(patch.id);
            errors[patch.id] = String((e as any)?.stack || e).slice(0, 500);
            console.error(`[weener] patch ${patch.id} disabled after error`, e);
          }
        }
      } finally {
        if (profiling) {
          spent['(all patches)'] = (spent['(all patches)'] || 0) + performance.now() - all0;
          spent['(elements)'] = (spent['(elements)'] || 0) + 1;
        }
      }
      return orig.call(this, type, props, key);
    };
  rt.jsx = make(origJsx) as any;
  rt.jsxs = make(origJsxs) as any;
  (rt as any).__weenerHooked = { jsx: origJsx, jsxs: origJsxs };
  installed = true;
  // "patches": each patch timed too; anything else: only all patches together (the real cost).
  let boot = '';
  try {
    boot = (window as any).localStorage.getItem('weener.profileBoot') || '';
  } catch {}
  if (boot) {
    profiling = true;
    perPatch = boot === 'patches';
    setTimeout(() => {
      bootSpent = { ...spent };
      profiling = false;
      perPatch = true;
    }, 20000);
  }
}

/** Debugging: turns patches off or back on at runtime (__weener.setPatchesOff([...ids] | 'all', on)). */
export function setPatchesOff(ids: string[] | 'all', off: boolean) {
  for (const id of ids === 'all' ? patches.map((p) => p.id) : ids) {
    if (off) disabled.add(id);
    else (disabled.delete(id), delete errors[id]);
  }
  return [...disabled];
}

/** Turns a patch off after an error outside apply() (e.g. while Steam renders its result). */
export function disablePatch(id: string, err: unknown) {
  disabled.add(id);
  errors[id] = String((err as any)?.stack || err).slice(0, 500);
  console.error(`[weener] patch ${id} disabled after error`, err);
}
