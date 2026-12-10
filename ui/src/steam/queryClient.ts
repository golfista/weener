// Steam's react-query client (from its QueryClientProvider in the main window's React tree).
// Used only to refresh or fill the cache entries of Epic apps' queries.

import { mainWindow } from './router';

let client: any = null;

export function steamQueryClient(): any {
  if (client) return client;
  try {
    const d = mainWindow()?.document;
    if (!d) return null;
    const el = Array.from(d.querySelectorAll('*')).find((e: any) => Object.keys(e).some((k) => k.startsWith('__reactFiber'))) as any;
    if (!el) return null;
    let f = el[Object.keys(el).find((k) => k.startsWith('__reactFiber'))!];
    for (; f; f = f.return) {
      const p = f.memoizedProps;
      if (p && p.client && typeof p.client.invalidateQueries === 'function') {
        client = p.client;
        break;
      }
    }
  } catch {}
  return client;
}
