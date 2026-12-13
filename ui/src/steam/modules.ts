// Access to Steam's own modules.
//
// Steam's beta UI (late 2026) is a Vite build: library.js plus ~60 `chunk~*.js` ES modules. There
// is no webpack registry there. ES modules are cached by URL, so `import()`ing the same
// chunk URLs returns the very module instances Steam is running. CommonJS libraries (React,
// ReactDOM, react/jsx-runtime) are wrapped by Vite in tiny zero-argument "require" functions
// that return the cached `module.exports`; calling them is side-effect free once loaded.
//
// Steam's stable client (CLSTAMP 11229305, 2026-12-12) is still a webpack build
// (`window.webpackChunksteamui`, libraries~*.js, library.js, sp.js, numbered chunks); 0.10.05/06
// found nothing there ("Steam modules not found … chunks loaded: 1" on a friend's PC). Its runtime
// keeps the module cache private (no `__webpack_require__.c`), so "modules Steam already ran" can't
// be read afterwards, and running a module early is what froze Steam's MobX on 2026-12-08. weener's
// bundle runs before Steam's scripts, so it wraps each module factory as its chunk is pushed and
// records the module when Steam itself runs it (webpackHook below); nothing is ever run by weener.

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

// ---- webpack (Steam's stable client) ----

const WEBPACK_GLOBAL = 'webpackChunksteamui';
/** Set once Steam's webpack chunk list exists: the stable client. */
let webpackList: any[] | null = null;
/** Steam's __webpack_require__, seen when Steam runs its first wrapped module. */
let webpackRequire: any = null;
/** true when weener only got there after Steam's runtime was running (modules run before are unseen). */
let webpackLate = false;
/** Modules Steam has run, in order: their webpack module objects (module.exports read later). */
const webpackRan: Array<{ id: string; module: any }> = [];
let webpackSeen = 0;

function wrapFactories(mods: any) {
  if (!mods || typeof mods !== 'object') return;
  for (const id of Object.keys(mods)) {
    const f = mods[id];
    if (typeof f !== 'function' || (f as any).__weenerOrig) continue;
    const wrapped = function (this: any, module: any, exports: any, req: any) {
      if (!webpackRequire && typeof req === 'function') {
        webpackRequire = req;
        // modules defined with Steam's runtime itself (not pushed as chunks): from now on too
        try {
          wrapFactories(req.m);
        } catch {}
      }
      const out = f.call(this, module, exports, req);
      webpackRan.push({ id, module });
      return out;
    };
    (wrapped as any).__weenerOrig = f;
    mods[id] = wrapped;
  }
}

function hookList(list: any) {
  if (!Array.isArray(list) || (list as any).__weenerHooked) return;
  (list as any).__weenerHooked = true;
  webpackList = list;
  for (const c of list) if (Array.isArray(c)) wrapFactories(c[1]);
  if (list.push !== Array.prototype.push) {
    // Steam's runtime already took over push: weener came late (not expected; it is injected first).
    webpackLate = true;
    try {
      list.push([[Symbol('weener')], {}, (r: any) => void (webpackRequire = webpackRequire || r)]);
      if (webpackRequire) wrapFactories(webpackRequire.m);
    } catch {}
    return;
  }
  // Every chunk pushed from now on gets its factories wrapped before Steam's runtime installs them.
  // The runtime replaces push with its own callback, which calls the previous push (this one) again:
  // that inner call is a plain Array push.
  let real: Function = Array.prototype.push;
  let depth = 0;
  const hookedPush = function (this: any, ...items: any[]) {
    for (const c of items) if (Array.isArray(c)) wrapFactories(c[1]);
    if (depth > 0) return Array.prototype.push.apply(this, items);
    depth++;
    try {
      return real.apply(this, items);
    } finally {
      depth--;
    }
  };
  Object.defineProperty(list, 'push', {
    configurable: true,
    get: () => hookedPush,
    set: (fn: Function) => void (real = fn),
  });
}

(function webpackHook() {
  try {
    const w = window as any;
    if (w[WEBPACK_GLOBAL]) return hookList(w[WEBPACK_GLOBAL]);
    // Before Steam's scripts: catch the moment its runtime creates the list (`self.webpackChunksteamui
    // = self.webpackChunksteamui || []`). The beta (Vite) never sets it.
    let value: any;
    Object.defineProperty(w, WEBPACK_GLOBAL, {
      configurable: true,
      enumerable: true,
      get: () => value,
      set: (v: any) => {
        value = v;
        try {
          hookList(v);
        } catch {}
      },
    });
  } catch {}
})();

/** A module's exports as plain values (webpack defines ES module exports as getters). */
const snapshots = new WeakMap<object, Record<string, any>>();
function snapshot(x: any): Record<string, any> | null {
  if (!x || (typeof x !== 'object' && typeof x !== 'function')) return null;
  let s = snapshots.get(x);
  if (s) return s;
  s = {};
  for (const k of Object.keys(x)) {
    try {
      const d = Object.getOwnPropertyDescriptor(x, k);
      if (!d) continue;
      s[k] = 'value' in d ? d.value : d.get ? d.get.call(x) : undefined;
    } catch {}
  }
  if (typeof x === 'function' && !('default' in s)) s.default = x;
  snapshots.set(x, s);
  return s;
}

function inspectExports(x: any) {
  if (!x || (typeof x !== 'object' && typeof x !== 'function')) return;
  try {
    if (!React && x.createElement && x.useState && x.version) React = x;
    else if (!ReactDOM && x.createPortal && x.flushSync) ReactDOM = x;
    else if (!jsxRuntime && typeof x.jsx === 'function' && typeof x.jsxs === 'function') jsxRuntime = x;
  } catch {}
}

/** New modules Steam ran since the last look: added to `chunks` (as webpack:<id>) and checked for React. */
function scanWebpack() {
  for (; webpackSeen < webpackRan.length; webpackSeen++) {
    const { id, module } = webpackRan[webpackSeen];
    const x = module && module.exports;
    inspectExports(x);
    const s = snapshot(x);
    if (s) chunks.set('webpack:' + id, s);
  }
  // Came late: React, ReactDOM and the JSX runtime certainly ran already (Steam is drawn); found by
  // their factory's code and read from Steam's cache (requiring a module that ran only returns it).
  if (webpackLate && webpackRequire && !(React && ReactDOM && jsxRuntime)) {
    const m = webpackRequire.m || {};
    for (const id of Object.keys(m)) {
      let src = '';
      try {
        src = Function.prototype.toString.call(m[id].__weenerOrig || m[id]);
      } catch {
        continue;
      }
      const isReact = !React && /\.useState\s*=\s*function/.test(src) && /\.version\s*=\s*"/.test(src) && src.includes('createElement');
      const isDom = !ReactDOM && src.includes('createPortal') && src.includes('flushSync') && /\.version\s*=\s*"/.test(src);
      const isJsx = !jsxRuntime && /\.jsxs\s*=/.test(src) && /\.jsx\s*=/.test(src) && src.length < 2000;
      if (isReact || isDom || isJsx) {
        try {
          inspectExports(webpackRequire(id));
        } catch {}
      }
    }
  }
}

/** How weener reached Steam's modules (for stats and error reports). */
export function steamModuleSource(): string {
  if (!webpackList) return 'vite';
  return `webpack${webpackLate ? ' (late)' : ''}, ${webpackRan.length} modules ran`;
}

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
  if (webpackList) return scanWebpack();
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
  if (webpackList) scanWebpack();
  return [...chunks.values()];
}

/** Resolves once React, ReactDOM and the JSX runtime are available. */
export async function waitForSteamModules(timeoutMs = 60000): Promise<SteamModules> {
  const start = Date.now();
  for (;;) {
    await scanChunks();
    if (React && ReactDOM && jsxRuntime) return { React, ReactDOM, jsxRuntime, chunks };
    if (Date.now() - start > timeoutMs) throw new Error(`Steam modules not found (React/ReactDOM/jsx-runtime) (${steamModuleSource()})`);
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
