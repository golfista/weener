// Bridge to epicd.
// UI → epicd: the `__weener_ipc` CDP binding (Runtime.addBinding) with a JSON request.
// epicd → UI: epicd evaluates `__weener.ipc.reply(id, ok, payload)` or `__weener.ipc.emit(event, payload)`.

type Pending = { resolve: (v: any) => void; reject: (e: any) => void; timer: number };

declare global {
  interface Window {
    __weener_ipc?: (payload: string) => void;
  }
}

let nextId = 1;
const pending = new Map<number, Pending>();
const listeners = new Map<string, Set<(payload: any) => void>>();

export function call<T = any>(method: string, params: any = {}, timeoutMs = 30000): Promise<T> {
  const send = window.__weener_ipc;
  if (typeof send !== 'function') return Promise.reject(new Error('weener bridge not connected'));
  const id = nextId++;
  return new Promise<T>((resolve, reject) => {
    const timer = window.setTimeout(() => {
      pending.delete(id);
      reject(new Error(`epicd did not answer ${method}`));
    }, timeoutMs);
    pending.set(id, { resolve, reject, timer });
    try {
      send(JSON.stringify({ id, method, params }));
    } catch (e) {
      clearTimeout(timer);
      pending.delete(id);
      reject(e);
    }
  });
}

export function on(event: string, fn: (payload: any) => void): () => void {
  if (!listeners.has(event)) listeners.set(event, new Set());
  listeners.get(event)!.add(fn);
  return () => listeners.get(event)!.delete(fn);
}

export const ipcEndpoint = {
  reply(id: number, ok: boolean, payload: any) {
    const p = pending.get(id);
    if (!p) return;
    pending.delete(id);
    clearTimeout(p.timer);
    ok ? p.resolve(payload) : p.reject(new Error(String(payload)));
  },
  emit(event: string, payload: any) {
    listeners.get(event)?.forEach((fn) => {
      try {
        fn(payload);
      } catch (e) {
        console.error('[weener] listener error', e);
      }
    });
  },
};
