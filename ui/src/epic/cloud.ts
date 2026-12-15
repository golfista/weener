// Epic cloud-save state for Steam's cloud status ("Steam Cloud: Up to date" in the play bar), like
// a Steam game's (user, 2026-12-11). epicd keeps one record per game (epicd/src/cloud.rs): written
// by each sync `epicd launch` runs (down before a session, up after it) and by a check that compares
// the local saves with Epic's newest cloud save without moving anything (at start, hourly, and when
// a game without a record is shown). Steam's EAppCloudStatus: 3 Up to date, 4 Checking, 5 Out of
// sync, 9 Conflict (both sides changed; Steam's Cloud Conflict dialog, cloudConflict.ts), 8 Sync failed, 2 Unknown (legendary can't work out the save folder), 0 not checked yet.
// Steam's Retry on Out of sync / Sync failed (SteamClient.Cloud.RetryAppSync) runs a real sync.

import { call, on } from '../ipc';
import { emitCloudSyncFailure } from '../steam/clienthooks';
import { startCloudConflict } from './cloudConflict';
import { allEpicGames, epicGame } from './state';

type CloudRecord = { ok: boolean; lastSync: number; direction: string; message?: string; state?: string };
let records: Record<string, CloudRecord> = {};
let checking = false;
/** Games a Retry is syncing right now (Steam's Checking until it's done). */
const syncing = new Set<string>();

let seenFailure: Record<string, number> | null = null;
const cloudListeners = new Set<() => void>();
/** Called when a game's cloud result changes (Steam's "Cloud Error" row, the cloud status). */
export function onCloudChanged(cb: () => void): () => void {
  cloudListeners.add(cb);
  return () => void cloudListeners.delete(cb);
}

async function refresh() {
  const before = JSON.stringify([records, checking, [...syncing]]);
  try {
    const r: any = (await call('cloud.get')) || {};
    // (epicd before 2026-12-11 answered the records alone)
    records = r.records && typeof r.records === 'object' ? r.records : r;
    checking = !!r.checking;
  } catch {
    return;
  }
  if (JSON.stringify([records, checking, [...syncing]]) !== before) cloudListeners.forEach((cb) => cb());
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

/** Games already asked about this session: each asks once (the library list never asks). */
const asked = new Set<string>();
function askForCheck(appName: string) {
  if (asked.has(appName)) return;
  asked.add(appName);
  call('cloud.check').then((c: any) => {
    if (c && !checking) {
      checking = true;
      cloudListeners.forEach((cb) => cb());
    }
  }).catch(() => {});
}

/** Steam's Retry (the dialog its Out of sync / Sync failed status opens): Epic games sync through epicd. */
function hookRetry() {
  const cloud = (window as any).SteamClient && (window as any).SteamClient.Cloud;
  if (!cloud || typeof cloud.RetryAppSync !== 'function' || cloud.RetryAppSync.__weener) return;
  const orig = cloud.RetryAppSync.bind(cloud);
  const w: any = (appid: number, ...rest: any[]) => {
    const g = epicGame(Number(appid));
    if (!g) return orig(appid, ...rest);
    syncing.add(g.appName);
    cloudListeners.forEach((cb) => cb());
    call('cloud.sync', { appName: g.appName }).catch(() => {
      syncing.delete(g.appName);
      void refresh();
    });
  };
  w.__weener = true;
  cloud.RetryAppSync = w;
}

export function startCloudStatus() {
  void refresh();
  hookRetry();
  startCloudConflict();
  on('cloud.changed', (e: any) => {
    if (e && e.appName && !e.checking) syncing.delete(e.appName);
    void refresh();
  });
  // Local file reads in epicd: cheap enough to keep the status current after a play session.
  setInterval(refresh, 20000);
}

/** `ask`: the game is installed with cloud saves and its status is on screen (the play bar): a game
 * without a record yet gets checked. */
export function epicCloudStatus(appName: string, ask = false): number {
  const r = records[appName];
  if (syncing.has(appName)) return 4;
  if (!r) {
    if (ask) askForCheck(appName);
    return checking ? 4 : 0;
  }
  if (!r.ok) return 8;
  // both the saves here and Epic's cloud save changed since the last sync: Steam's Conflict, whose dialog asks (cloudConflict.ts)
  if (r.state === 'conflict') return 9;
  if (r.state === 'outofsync') return 5;
  if (r.state === 'unknown') return 2;
  return 3;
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
