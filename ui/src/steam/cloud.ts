// Steam's synced cloud storage, namespace 1 (collections, Favorites, Hidden, Home shelves).
//
// NEVER call `window.cloudStorage(1)` before Steam has set its own storage up. Steam reads its saved
// entries from disk after the sign-in; a call that comes earlier subscribes to a new, empty namespace,
// and when that call finishes writing it puts its empty list over the entries Steam has just read. Steam's
// collections then find no "set up" mark, make blank Favorites and Hidden lists, and upload them over
// the real ones. That emptied the user's Favorites on 2026-12-26 (Deck, weener 0.12.5; user,
// 2026-12-29: "what happened to the games i had in favorites?!").
//
// So: only once Steam's collections are there (they are made from this storage, after Steam's own
// call), and then the very object Steam uses.

let ns: any = null;

/** Steam's cloud storage, or null while Steam hasn't set it up yet (ask again later). */
export async function steamCloud(): Promise<any> {
  if (ns) return ns;
  try {
    const cs = (window as any).collectionStore;
    const map = cs && cs.collectionsFromStorage;
    if (!map || !map.size) return null;
    const own = cs.m_cloudStorage;
    if (own && typeof own.Get === 'function' && typeof own.StoreObject === 'function') return (ns = own);
    // (a Steam that names it differently: its namespace exists by now, so this only looks it up)
    const f = (window as any).cloudStorage;
    ns = typeof f === 'function' ? await f(1) : null;
  } catch {
    ns = null;
  }
  return ns;
}

/** The same without waiting: null until steamCloud() has found it. */
export function steamCloudNow(): any {
  return ns;
}
