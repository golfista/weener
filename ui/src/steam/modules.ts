// Access to Steam's own modules.
//
// Steam's UI (late 2026) is a Vite build: library.js plus ~60 `chunk~*.js` ES modules. There
// is no webpack registry any more. ES modules are cached by URL, so `import()`ing the same
// chunk URLs returns the very module instances Steam is running. CommonJS libraries (React,
// ReactDOM, react/jsx-runtime) are wrapped by Vite in tiny zero-argument "require" functions
// that return the cached `module.exports`; calling them is side-effect free once loaded.

export type JsxRuntime = { jsx: (...a: any[]) => any; jsxs: (...a: any[]) => any; Fragment: any };

export interface SteamModules {
  React: any;
  ReactDOM: any;
  jsxRuntime: JsxRuntime;
  chunks: Map<string, Record<string, any>>;
}

const CHUNK_RE = /\/(chunk~[^/?]+\.js|library\.js)(\?|$)/;
const CJS_WRAPPER_RE = /exports/;

const scanned = new Set<string>();
const chunks = new Map<string, Record<string, any>>();
let React: any, ReactDOM: any, jsxRuntime: JsxRuntime | undefined;

function inspectCjs(fn: Function) {
  let x: any;
  try {
    x = fn();
  } catch {
    return;
  }
  if (!x || (typeof x !== 'object' && typeof x !== 'function')) return;
  if (!React && x.createElement && x.useState && x.version) React = x;
  else if (!ReactDOM && x.createPortal && x.flushSync) ReactDOM = x;
  else if (!jsxRuntime && typeof x.jsx === 'function' && typeof x.jsxs === 'function') jsxRuntime = x;
}

/** Imports any chunk not seen yet and looks for React, ReactDOM and the JSX runtime. */
export async function scanChunks(): Promise<void> {
  // Only chunks Steam has already run (loaded as scripts). A chunk Steam merely preloaded
  // (<link rel=modulepreload>, initiator "link") or that weener fetched as text ("fetch") hasn't run
  // yet: importing it runs it early, out of Steam's own order, which broke Steam's windows and page
  // switching in Steam UI 11319541 (2026-12-08).
  const urls = (performance.getEntriesByType('resource') as PerformanceResourceTiming[])
    .filter((e) => e.initiatorType !== 'link' && e.initiatorType !== 'fetch')
    .map((e) => e.name)
    .filter((u) => CHUNK_RE.test(u) && !scanned.has(u));
  for (const url of urls) {
    scanned.add(url);
    let mod: Record<string, any>;
    try {
      mod = await import(/* @vite-ignore */ url);
    } catch {
      continue;
    }
    chunks.set(url, mod);
    for (const key of Object.keys(mod)) {
      const v = mod[key];
      if (typeof v === 'function' && v.length === 0) {
        const src = Function.prototype.toString.call(v);
        if (src.length < 160 && CJS_WRAPPER_RE.test(src)) inspectCjs(v);
      } else if (v && typeof v === 'object') {
        if (!React && v.createElement && v.useState && v.version) React = v;
      }
    }
  }
}

/** The exports of the Steam chunks weener has loaded (only ones Steam had already run). */
export function steamChunkExports(): Array<Record<string, any>> {
  return [...chunks.values()];
}

/** Resolves once React, ReactDOM and the JSX runtime are available. */
export async function waitForSteamModules(timeoutMs = 60000): Promise<SteamModules> {
  const start = Date.now();
  for (;;) {
    await scanChunks();
    if (React && ReactDOM && jsxRuntime) return { React, ReactDOM, jsxRuntime, chunks };
    if (Date.now() - start > timeoutMs) throw new Error('Steam modules not found (React/ReactDOM/jsx-runtime)');
    await new Promise((r) => setTimeout(r, 25));
  }
}

export function steamReact(): any {
  if (!React) throw new Error('Steam React not resolved yet');
  return React;
}

/** Steam's React, ReactDOM and JSX runtime, once resolved. */
export function steamModules(): { React: any; ReactDOM: any; jsxRuntime: JsxRuntime } | null {
  return React && ReactDOM && jsxRuntime ? { React, ReactDOM, jsxRuntime } : null;
}
