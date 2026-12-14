// Epic launches shown the way Steam shows its own (user, 2026-12-08: "it did not say launching
// like other games", "no stopping"):
// - Before the game starts (cloud saves down, legendary preparing the launch), Steam's
//   LAUNCHING state with CANCEL and its task line ("Synchronizing cloud"): a weener game action
//   delivered to Steam's own game-action listeners (start, task change, end) plus the overview's
//   display status Launching for the play button.
// - STOP closes the game the normal way (epicd asks its windows to close), shown as Steam's
//   Stopping; if the game hasn't closed after a while, Steam's own terminate runs.
// - After the game closes, saves going up show as Steam's Synchronizing.
// epicd's launch process reports its steps (launch.status); see epicd launch.rs `Steps`.

import { call, on } from '../ipc';
import { chooseLaunchAccount } from './installs';
import { openInSteamBrowser } from '../steam/router';
import { allEpicGames } from './state';
import { emitGameActionEnd, emitGameActionShowError, emitGameActionStart, emitGameActionTaskFor, emitGameActionUserRequest, setEpicLaunchActions } from '../steam/clienthooks';

// Steam's EDisplayStatus values (from Steam's own table).
const LAUNCHING = 1;
const SYNCHRONIZING = 8;
const TERMINATING = 36;

interface Launch {
  appName: string;
  appId: number;
  gameid: string;
  phase: string;
  /** The step's detail (the prerequisite being installed). */
  detail: string;
  actionId: number;
}

// A game's prerequisites before its first launch (epicd prereqs.rs): Steam's "Running install
// script" step, and its "Install script failed" dialog (Continue / Cancel) when one fails.
const PREREQ_PHASES = ['prereqs', 'prereqsfailed'];

const launches = new Map<number, Launch>();
const listeners = new Set<() => void>();
let nextAction = 0x70000000; // far above Steam's own small action ids

/** An Epic game is running (or starting / closing) right now. */
export function anyEpicGameRunning(): boolean {
  return launches.size > 0;
}

/** The Steam app id of an Epic game running through weener, if any. */
export function runningEpicAppId(): number | undefined {
  for (const [id, l] of launches) if (l) return id;
  return undefined;
}

export function onLaunchChanged(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/** The display status weener's launch gives this Epic game now, or 0 (Steam's own). */
export function launchDisplayStatus(appId: number): number {
  const l = launches.get(appId);
  if (!l) return closing.has(appId) ? TERMINATING : 0;
  if (l.phase === 'syncing' || l.phase === 'starting' || l.phase === 'cloudfailed' || l.phase === 'chooseaccount' || PREREQ_PHASES.includes(l.phase)) return LAUNCHING;
  if (l.phase === 'stopping') return TERMINATING;
  if (l.phase === 'finishing') {
    const g = allEpicGames().find((x) => x.appId === appId);
    return g && g.lib && g.lib.cloudSaves ? SYNCHRONIZING : TERMINATING;
  }
  return 0;
}

function taskFor(phase: string): string {
  if (PREREQ_PHASES.includes(phase)) return 'RunningInstallScript';
  return phase === 'syncing' || phase === 'cloudfailed' ? 'SynchronizingCloud' : 'CreatingProcess';
}

function gameIdFor(appId: number): string {
  try {
    const o = (window as any).appStore?.GetAppOverviewByAppID(appId);
    if (o && typeof o.GetGameID === 'function') return String(o.GetGameID());
  } catch {}
  return String(appId);
}

/**
 * Steam's launch error for an Epic game, the way Steam shows one of its own: a LaunchApp action
 * that fails with "AppError_<code>" (Steam's EAppUpdateError) and Steam's dialog, e.g. 12 "Not
 * enough disk space available to update this game (<size> required)".
 */
export function showLaunchError(appId: number, code: number, details: string) {
  const id = nextAction++;
  const gameid = gameIdFor(appId);
  emitGameActionStart(id, gameid, 'LaunchApp', 100);
  emitGameActionShowError(id, gameid, 'LaunchApp', `AppError_${code}`, details);
  setTimeout(() => {
    emitGameActionTaskFor(id, gameid, 'LaunchApp', 'Failed', '');
    emitGameActionEnd(id);
  }, 500);
}

function endAction(l: Launch, task: 'Completed' | 'Failed') {
  if (!l.actionId) return;
  const id = l.actionId;
  l.actionId = 0;
  emitGameActionTaskFor(id, l.gameid, 'LaunchApp', task, '');
  emitGameActionEnd(id);
}

let latest: any[] = [];
let retry: any = 0;
function apply(list: any[]) {
  latest = Array.isArray(list) ? list : [];
  const seen = new Set<number>();
  for (const s of latest) {
    const g = allEpicGames().find((x) => x.appName === s.appName);
    if (!g) {
      // weener's library isn't loaded yet (UI just started): try again shortly.
      clearTimeout(retry);
      retry = setTimeout(() => apply(latest), 2000);
      continue;
    }
    seen.add(g.appId);
    let l = launches.get(g.appId);
    if (!l) {
      l = { appName: g.appName, appId: g.appId, gameid: gameIdFor(g.appId), phase: '', detail: '', actionId: 0 };
      launches.set(g.appId, l);
    }
    if (l.phase === s.phase) continue;
    l.detail = String(s.detail || '');
    const before = l.phase;
    l.phase = String(s.phase);
    if (l.phase === 'chooseaccount') {
      // A shortcut or link started the game with "Choose the Epic account when launching" on
      // (user, 2026-12-12: "while clicking a shortcut and this option is enabled … it will still show
      // the pop up right?"): Steam's Change account window; closing it cancels the launch.
      if (!l.actionId) {
        l.actionId = nextAction++;
        emitGameActionStart(l.actionId, l.gameid, 'LaunchApp', 100);
      }
      emitGameActionTaskFor(l.actionId, l.gameid, 'LaunchApp', 'CreatingProcess', '');
      const app = l.appName;
      const shown = chooseLaunchAccount(
        l.appId,
        () => void call('launch.choice', { appName: app, choice: 'continue' }).catch(() => {}),
        () => void call('launch.stop', { appName: app }).catch(() => {}),
      );
      if (!shown) void call('launch.choice', { appName: app, choice: 'continue' }).catch(() => {});
    } else if (l.phase === 'cloudfailed') {
      // Steam Cloud failed before the launch: Steam's own "Unable to sync" dialog (its user request
      // "SynchronizingCloud" / "syncfailed"); Play anyway continues, Cancel stops the launch.
      if (!l.actionId) {
        l.actionId = nextAction++;
        emitGameActionStart(l.actionId, l.gameid, 'LaunchApp', 100);
      }
      emitGameActionTaskFor(l.actionId, l.gameid, 'LaunchApp', 'SynchronizingCloud', '');
      emitGameActionUserRequest(l.actionId, l.gameid, 'LaunchApp', 'SynchronizingCloud', 'syncfailed');
    } else if (l.phase === 'prereqsfailed') {
      if (!l.actionId) {
        l.actionId = nextAction++;
        emitGameActionStart(l.actionId, l.gameid, 'LaunchApp', 100);
      }
      emitGameActionTaskFor(l.actionId, l.gameid, 'LaunchApp', 'RunningInstallScript', l.detail);
      emitGameActionUserRequest(l.actionId, l.gameid, 'LaunchApp', 'RunningInstallScript', '');
    } else if (l.phase === 'syncing' || l.phase === 'starting' || l.phase === 'prereqs') {
      if (!l.actionId) {
        l.actionId = nextAction++;
        emitGameActionStart(l.actionId, l.gameid, 'LaunchApp', 100);
      }
      emitGameActionTaskFor(l.actionId, l.gameid, 'LaunchApp', taskFor(l.phase), l.phase === 'prereqs' ? l.detail : '');
    } else {
      // Running (or past it): the launch action is done; Steam shows the game as running.
      endAction(l, 'Completed');
    }
    if (before !== l.phase) listeners.forEach((cb) => cb());
  }
  for (const [appId, l] of [...launches]) {
    if (seen.has(appId)) continue;
    // weener's launcher reports play time after the game closed: Steam still lists it as running
    // for that moment. Still "Stopping" until Steam lets it go, not "Running" again.
    if ((l.phase === 'finishing' || l.phase === 'stopping') && runningInSteam(appId)) watchClosing(appId);
    endAction(l, l.phase === 'running' || l.phase === 'stopping' || l.phase === 'finishing' ? 'Completed' : 'Failed');
    launches.delete(appId);
    listeners.forEach((cb) => cb());
  }
}

const closing = new Set<number>();
function runningInSteam(appId: number): boolean {
  const store = (window as any).SteamUIStore;
  return ((store && store.RunningApps) || []).some((a: any) => Number(a.appid) === appId);
}
function watchClosing(appId: number) {
  closing.add(appId);
  const t0 = Date.now();
  const tick = () => {
    if (runningInSteam(appId) && Date.now() - t0 < 10000) return void setTimeout(tick, 250);
    closing.delete(appId);
    listeners.forEach((cb) => cb());
  };
  setTimeout(tick, 250);
}

/**
 * Steam's STOP on an Epic game: close it the normal way (epicd ends it itself after 20 s and still
 * syncs saves up); Steam's own terminate only as a last resort, after 45 s and never while saves sync.
 */
function stopEpicGame(gameid: string, steamTerminate: () => void): boolean {
  const l = [...launches.values()].find((x) => x.gameid === gameid || String(x.appId) === gameid);
  if (!l) return false;
  const appId = l.appId;
  call('launch.stop', { appName: l.appName })
    .then((r: any) => {
      if (!r || !r.running) return steamTerminate();
      setTimeout(() => {
        const now = launches.get(appId);
        if (now && (now.phase === 'running' || now.phase === 'stopping')) steamTerminate();
      }, 45000);
    })
    .catch(() => steamTerminate());
  return true;
}

export function startEpicLaunches() {
  setEpicLaunchActions({
    stop: stopEpicGame,
    forApp(gameid) {
      for (const l of launches.values()) if (l.actionId && (l.gameid === gameid || String(l.appId) === gameid)) return l.actionId;
      return 0;
    },
    details(actionId) {
      for (const l of launches.values()) {
        if (l.actionId === actionId) {
          return { strActionName: 'LaunchApp', strTaskName: taskFor(l.phase), strTaskDetails: l.phase === 'cloudfailed' ? 'syncfailed' : PREREQ_PHASES.includes(l.phase) ? l.detail : '', strNumDone: '0', strNumTotal: '0', bWaitingForUI: l.phase === 'cloudfailed' || l.phase === 'prereqsfailed', gameid: l.gameid, nGameActionID: actionId };
        }
      }
      return null;
    },
    choose(actionId, choice) {
      for (const l of launches.values()) {
        if (l.actionId === actionId) {
          call('launch.choice', { appName: l.appName, choice: choice === 'Retry' ? 'retry' : 'continue' }).catch(() => {});
          return true;
        }
      }
      return false;
    },
    cancel(actionId) {
      for (const l of launches.values()) {
        if (l.actionId === actionId) {
          call('launch.stop', { appName: l.appName }).catch(() => {});
          return true;
        }
      }
      return false;
    },
  });
  on('launch.status', apply);
  // A store page from an Epic launcher link (epicd uri.rs): Steam's browser.
  on('open.url', (r: any) => r && r.url && openInSteamBrowser(String(r.url)));
  call('launch.list').then(apply).catch(() => {});
}
