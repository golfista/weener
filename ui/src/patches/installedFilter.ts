// Steam's library filters ("Installed locally", "Ready to play", and dynamic collections that use
// them) read a shortcut's own installed flag, which Steam sets on every shortcut: every Epic game
// counted as installed (parity review 2026-12-15: 213 of 213 listed with 9 installed). The filter
// class's matching sees an uninstalled Epic game as not installed, the way Steam sees an uninstalled
// Steam game; Steam's own data is never changed (steam-client.md §3.5). Found through Steam's live
// filter object (uiStore.m_currentAppFilter); turns itself off if it isn't there.

import { showsAsInstalled } from '../epic/state';

type Cached = { lpcd: any; pcd: any; view: any };
const views = new WeakMap<object, Cached>();

function notInstalledView(o: any): any {
  const lpcd = o.local_per_client_data;
  const pcd = o.per_client_data;
  const cached = views.get(o);
  if (cached && cached.lpcd === lpcd && cached.pcd === pcd) return cached.view;
  const hasIds = Array.isArray(pcd) && pcd.some((c: any) => c && c.clientid != null);
  const local = lpcd && typeof lpcd === 'object' ? { ...lpcd, installed: false } : lpcd;
  const clients = Array.isArray(pcd) ? pcd.map((c: any, i: number) => (c && (hasIds ? String(c.clientid) === '0' : i === 0) ? { ...c, installed: false } : c)) : pcd;
  const view = new Proxy(o, {
    get(target, prop, receiver) {
      if (prop === 'installed') return false;
      if (prop === 'local_per_client_data') return local;
      if (prop === 'per_client_data') return clients;
      return Reflect.get(target, prop, receiver);
    },
  });
  views.set(o, { lpcd, pcd, view });
  return view;
}

function wrap(proto: any, name: string) {
  const orig = proto[name];
  if (typeof orig !== 'function' || orig.__weener) return;
  const f: any = function (this: any, e: any, ...rest: any[]) {
    let arg = e;
    try {
      if (e && typeof e.appid === 'number' && !showsAsInstalled(e.appid)) arg = notInstalledView(e);
    } catch {
      arg = e;
    }
    return orig.call(this, arg, ...rest);
  };
  f.__weener = true;
  f.__orig = orig;
  proto[name] = f;
}

/** Wraps the filter's matching once Steam's library store exists (tries for a minute). */
export function installInstalledFilter(tries = 0) {
  try {
    const filter = (window as any).uiStore && (window as any).uiStore.m_currentAppFilter;
    const proto = filter && Object.getPrototypeOf(filter);
    if (proto && typeof proto.MatchesImpl === 'function') {
      wrap(proto, 'MatchesImpl');
      wrap(proto, 'MatchesScoredImpl');
      return;
    }
  } catch (e) {
    console.warn('[weener] installed filter', e);
    return;
  }
  if (tries < 30) setTimeout(() => installInstalledFilter(tries + 1), 2000);
}
