// Safety net: Steam's UI redraws through MobX. A MobX batch is always synchronous, so one still open
// when a timer runs was left open (something threw or exited inside it), and while it stays open no
// MobX reaction runs: Steam stops redrawing (pages don't switch, Settings/Properties never appear).
// Seen 2026-12-08 at Steam start with weener. If that state lasts across two checks with redraws
// waiting, the batch is closed so Steam's pending redraws run, and the event is kept for debugging
// (__weener.mobxRecoveries; the stack where it opened when localStorage weener.traceMobx is on).

import { mobxTrace } from '../debug/mobxTrace';

export const mobxRecoveries: Array<{ at: number; pending: number; stuck: string | null }> = [];

export function startMobxGuard() {
  let seen = 0;
  setInterval(() => {
    const g = (globalThis as any).__mobxGlobals;
    if (!g) return;
    const stuck = g.inBatch > 0 && !g.isRunningReactions && g.pendingReactions && g.pendingReactions.length > 0;
    if (!stuck) return void (seen = 0);
    if (++seen < 2) return;
    seen = 0;
    const event = { at: Date.now(), pending: g.pendingReactions.length, stuck: mobxTrace().stuck };
    mobxRecoveries.push(event);
    console.warn('[weener] Steam\'s MobX was stuck mid-batch; closing it so Steam redraws', event);
    g.inBatch = 0;
  }, 1000);
}
