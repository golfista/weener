// Steam's Downloads settings for Epic downloads (user, 2026-12-15: "Steam's download speed limit and
// 'Allow downloads during gameplay' for Epic downloads"). Steam's own values are read here and told
// to epicd (`downloads.policy`), which paces and holds the downloads (epicd/src/dlproxy.rs, jobs.rs).
//
// What Steam's UI chunk says (read 2026-12-15, Steam UI 11.. beta; the setting keys are the same on the
// regular client):
//  - Settings → Downloads keeps `download_throttle_rate` (kbit/s: its banner prints rate * 1e3 / 8
//    bytes/s; 0 = no limit), `download_throttle_while_streaming`, `download_while_app_running`
//    ("Allow downloads during gameplay") in `settingsStore.clientSettings`.
//  - Properties → Updates → Background Downloads is about the game being PLAYED: "While playing <game>,
//    should Steam be allowed to download other updates?" with 0 = follow the global setting, 1 = always
//    allow, 2 = never allow (`eBackgroundDownloads`). So: while any game runs, downloads are held back
//    if one running game says no (its own choice wins, 0 falls back to the global setting).
//  - Steam's Downloads page has no state for "paused by gameplay" (no token, `update_state_flags` is
//    never read). The device-level Paused (`overview.paused`) is what a held queue shows (installs.ts).
//  - Not done: "Throttle downloads while streaming": Steam's UI doesn't carry the rate it uses.

import { call } from '../ipc';
import { epicGame } from './state';
import { gameSettings } from './gameSettings';

/** weener's Spacewar stand-in while an Epic game runs (steamas.rs): never a game of its own here. */
const SPACEWAR = 480;

let suspended = false;
/** Downloads' "Suspend Download Limit" is on (for the Epic download running now). */
export function throttleSuspended(): boolean {
  return suspended;
}
export function setThrottleSuspended(v: boolean) {
  if (suspended === v) return;
  suspended = v;
  evaluate();
}

function clientSetting(key: string): any {
  try {
    return (window as any).settingsStore.clientSettings[key];
  } catch {
    return undefined;
  }
}

function runningAppIds(): number[] {
  try {
    const list = (window as any).SteamUIStore.RunningApps || [];
    return [...list].map((a: any) => Number(a && a.appid)).filter((id) => id > 0 && id !== SPACEWAR);
  } catch {
    return [];
  }
}

/** Steam's Background Downloads choice of a running game: 0 global, 1 always allow, 2 never allow. */
function backgroundChoice(appid: number): number {
  const g = epicGame(appid);
  if (g) return Number(gameSettings(g.appName).backgroundDownloads) || 0;
  try {
    // Steam's details of a game it knows; undefined while it hasn't loaded them (then: the global setting)
    const d = (window as any).appDetailsStore.GetAppDetails(appid);
    return Number(d && d.eBackgroundDownloads) || 0;
  } catch {
    return 0;
  }
}

/** True when a running game doesn't allow downloads (Steam's precedence: its own choice, else global). */
export function downloadsBlocked(running: number[]): boolean {
  if (!running.length) return false;
  const v = clientSetting('download_while_app_running');
  const globalAllows = v === undefined || v === null ? true : !!v;
  return running.some((id) => {
    const c = backgroundChoice(id);
    return c === 2 || (c !== 1 && !globalAllows);
  });
}

let last = '';
let lastAt = 0;
function evaluate() {
  const running = runningAppIds();
  const payload = {
    blocked: downloadsBlocked(running),
    key: running.slice().sort((a, b) => a - b).join(','),
    rateKbps: Math.max(0, Number(clientSetting('download_throttle_rate')) || 0),
    suspended,
  };
  const json = JSON.stringify(payload);
  // Told again every 30 s too: a restarted epicd starts with no hold and no limit.
  if (json === last && Date.now() - lastAt < 30_000) return;
  last = json;
  lastAt = Date.now();
  call('downloads.policy', payload).catch(() => (last = ''));
}

/** Reads Steam's download settings and the running games every few seconds (only changes are sent). */
export function startDownloadPolicy() {
  setInterval(evaluate, 3000);
  setTimeout(evaluate, 2000);
}
