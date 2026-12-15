// Steam's Cloud Conflict dialog for Epic games (user, 2026-12-15: "the cloud save conflict dialog").
//
// Steam shows the dialog (Local save vs Cloud save, each with its time) in two places:
// - at launch: the game-action user request "SynchronizingCloud" / "cloudconflict" (launching.ts raises
//   it from epicd's launch step "cloudconflict"; Steam answers ContinueGameAction "KeepLocal" /
//   "KeepRemote", Cancel = CancelGameAction);
// - from the cloud status when it says Conflict (status 9, epicCloudStatus; after a session whose upload
//   found the cloud save changed too, nothing is uploaded and Steam shows no dialog until the person
//   clicks the status or plays): the same dialog, answered with SteamClient.Cloud.ResolveAppSyncConflict.
// Both read their two times from SteamClient.Apps.GetConflictingFileTimestamps(appid) ->
// { rtLocalTime, rtRemoteTime } (Unix seconds, 0 = "Unknown"). For an Epic game these come from epicd's
// cloud record (`cloud.conflict`); the answer goes to epicd (`cloud.resolve`), which moves the side the
// person kept. Other apps are Steam's own calls, untouched. Nothing here throws into Steam's code.

import { call } from '../ipc';
import { epicGame } from './state';

const NONE = { rtLocalTime: 0, rtRemoteTime: 0 };

function wrapOne(ns: string, name: string, make: (orig: (...a: any[]) => any) => (...a: any[]) => any): boolean {
  try {
    const obj = (window as any).SteamClient && (window as any).SteamClient[ns];
    if (!obj || typeof obj[name] !== 'function' || obj[name].__weenerConflict) return false;
    const orig = obj[name].bind(obj);
    const w: any = make(orig);
    w.__weenerConflict = true;
    obj[name] = w;
    return true;
  } catch {
    return false;
  }
}

export function startCloudConflict() {
  // the times the dialog shows: always an answer (a promise that never settles would leave Steam's spinner)
  wrapOne('Apps', 'GetConflictingFileTimestamps', (orig) => (appid: number, ...rest: any[]) => {
    const g = epicGame(Number(appid));
    if (!g) return orig(appid, ...rest);
    return Promise.race([
      call('cloud.conflict', { appName: g.appName }, 8000).then((r: any) => ({
        rtLocalTime: Math.max(0, Number(r && r.local) || 0),
        rtRemoteTime: Math.max(0, Number(r && r.cloud) || 0),
      })),
      new Promise((res) => setTimeout(() => res(NONE), 8500)),
    ]).catch(() => NONE);
  });
  // Steam's answer outside a launch: Local save (true) / Cloud save (false) goes to epicd
  wrapOne('Cloud', 'ResolveAppSyncConflict', (orig) => (appid: number, keepLocal: boolean, ...rest: any[]) => {
    const g = epicGame(Number(appid));
    if (!g) return orig(appid, keepLocal, ...rest);
    call('cloud.resolve', { appName: g.appName, keepLocal: !!keepLocal }).catch(() => {});
  });
}
