// Who can play an Epic game right now (user, 2026-12-08):
// - the active Epic account owns it: Play / Install as usual;
// - only another signed-in account owns it: Steam's "Borrow" state, labelled "Switch", which
//   asks which owning account to switch to;
// - no signed-in account owns it (e.g. a launcher install from an account not signed in):
//   Steam's "Purchase", which opens the game's Epic store page.

import { call, on } from '../ipc';
import { epicGame } from './state';

export type Ownership = 'own' | 'switch' | 'purchase';

let active: string | null = null;
let signedIn = new Set<string>();
let loaded = false;
const listeners = new Set<() => void>();

function load(r: any) {
  const list: any[] = (r && r.accounts) || [];
  active = (list.find((a) => a.active) || {}).id || null;
  signedIn = new Set(list.map((a) => a.id));
  loaded = true;
  listeners.forEach((cb) => cb());
}
setTimeout(() => call('accounts.list').then(load).catch(() => {}), 0);
on('accounts.changed', load);

export function onOwnershipChanged(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/** Owners of the game among the signed-in Epic accounts. */
export function epicOwners(appId: number): string[] {
  const g = epicGame(appId);
  const owners: string[] = (g && g.lib && g.lib.owners) || [];
  return owners.filter((o) => signedIn.has(o));
}

export function ownership(appId: number): Ownership {
  // Accounts not known yet: leave Steam's state alone. With no Epic account signed in at all, the
  // games still in the library (installs of a removed account, launcher installs) are nobody's.
  if (!active) return loaded && signedIn.size === 0 && epicGame(appId) ? 'purchase' : 'own';
  const owners = epicOwners(appId);
  if (owners.includes(active)) return 'own';
  return owners.length ? 'switch' : 'purchase';
}
