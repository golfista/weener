// Epic cloud-save state for Steam's cloud status ("Cloud Status: Up to date" in the play bar).
// `epicd launch` syncs saves down before a game starts and up after it closes, recording each
// result; Steam's EAppCloudStatus is derived from the last one: 3 Synchronized, 8 Sync failed,
// 0 Unknown (never synced through weener yet).

import { call } from '../ipc';
import { emitCloudSyncFailure } from '../steam/clienthooks';
import { allEpicGames } from './state';

let records: Record<string, { ok: boolean; lastSync: number; direction: string; message?: string }> = {};

let seenFailure: Record<string, number> | null = null;
const cloudListeners = new Set<() => void>();
/** Called when a game's cloud result changes (Steam's "Cloud Error" row, the cloud status). */
export function onCloudChanged(cb: () => void): () => void {
  cloudListeners.add(cb);
  return () => void cloudListeners.delete(cb);
}

async function refresh() {
  const before = JSON.stringify(records);
  try {
    records = (await call('cloud.get')) || {};
  } catch {
    return;
  }
  if (JSON.stringify(records) !== before) cloudListeners.forEach((cb) => cb());
  // Saves that didn't go up after a session: Steam's own "Cloud Sync Failure" toast, once each
  // (failures already there when Steam's UI started aren't raised again).
  const first = seenFailure === null;
  seenFailure = seenFailure || {};
  for (const [app, r] of Object.entries(records)) {
    if (r.ok || r.direction !== 'up' || seenFailure[app] === r.lastSync) continue;
    seenFailure[app] = r.lastSync;
    const g = allEpicGames().find((x) => x.appName === app);
    if (!first && g && g.appId) emitCloudSyncFailure(g.appId);
  }
}

export function startCloudStatus() {
  void refresh();
  // Local file reads in epicd: cheap enough to keep the status current after a play session.
  setInterval(refresh, 20000);
}

export function epicCloudStatus(appName: string): number {
  const r = records[appName];
  if (!r) return 0;
  return r.ok ? 3 : 8;
}

/**
 * After an Epic game closes, its cloud status and achievements change: refresh them then.
 * Watches Steam's own list of running apps (no extra native listeners).
 */
export function watchGameSessions(isEpic: (appid: number) => boolean, onClosed: (appid: number) => void) {
  let running = new Set<number>();
  setInterval(() => {
    const store = (window as any).SteamUIStore;
    const now = new Set<number>(((store && store.RunningApps) || []).map((a: any) => Number(a.appid)).filter(isEpic));
    for (const id of running) {
      if (!now.has(id)) {
        void refresh();
        onClosed(id);
      }
    }
    running = now;
  }, 5000);
}
