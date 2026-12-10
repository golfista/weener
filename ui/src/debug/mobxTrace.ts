// Debugging only (localStorage weener.traceMobx = 1): records where a MobX batch was opened that
// never closed. A stuck batch stops every MobX reaction, so Steam stops redrawing (pages don't
// switch, new windows never appear). Hooks MobX's global state the moment Steam creates it.
// Read it with __weener.mobxTrace().

let open: string | null = null;
let stuck: string | null = null;
let ticks = 0;

function watch(g: any) {
  if (!g || g.__weenerTraced) return;
  g.__weenerTraced = true;
  let v = g.inBatch;
  Object.defineProperty(g, 'inBatch', {
    configurable: true,
    get: () => v,
    set: (n: number) => {
      if (v === 0 && n === 1) open = new Error('MobX batch opened').stack || null;
      if (n === 0) open = null;
      v = n;
    },
  });
  setInterval(() => {
    if (v > 0 && open) {
      if (++ticks > 6 && !stuck) stuck = open;
    } else ticks = 0;
  }, 500);
}

try {
  if ((window as any).localStorage?.getItem('weener.traceMobx')) {
    const G: any = globalThis;
    if (G.__mobxGlobals) watch(G.__mobxGlobals);
    else {
      let held: any;
      Object.defineProperty(G, '__mobxGlobals', {
        configurable: true,
        get: () => held,
        set: (x: any) => {
          held = x;
          watch(x);
        },
      });
    }
  }
} catch {}

export function mobxTrace() {
  const g = (globalThis as any).__mobxGlobals;
  return { inBatch: g && g.inBatch, pending: g && g.pendingReactions && g.pendingReactions.length, stuck };
}
