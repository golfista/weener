// Loaded first: any error while weener's UI starts goes to epicd's log ("UI error: …"), so a UI that
// never starts on someone's Steam can be diagnosed from their epicd.log (0.10.05 on a friend's PC
// injected but never said hello, 2026-12-12). Sent straight through epicd's binding (ipc.ts isn't
// loaded yet); at most 20 reports.

let sent = 0;
export function reportUiError(stage: string, err: any) {
  if (sent >= 20) return;
  sent++;
  try {
    const send = (window as any).__weener_ipc;
    const message = String((err && (err.stack || err.message)) || err).slice(0, 1500);
    if (typeof send === 'function') send(JSON.stringify({ id: 0, method: 'uiError', params: { stage, message } }));
  } catch {}
}

try {
  window.addEventListener('error', (e: any) => {
    const src = String((e && e.filename) || '');
    // only weener's own errors (its bundle is injected without a file name, or as weener.js)
    if (src && !/weener/i.test(src)) return;
    reportUiError('error', (e && e.error) || (e && e.message));
  });
  window.addEventListener('unhandledrejection', (e: any) => {
    const r = e && e.reason;
    const stack = String((r && r.stack) || '');
    if (stack && !/weener|__weener/i.test(stack) && !stack.includes('<anonymous>')) return;
    reportUiError('promise', r);
  });
} catch {}
