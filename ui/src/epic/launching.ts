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
import { loadLanguage, t } from '../i18n';
import { chooseLaunchAccount } from './installs';
import { openInSteamBrowser } from '../steam/router';
import { allEpicGames } from './state';
import { beforeAppOverviewChanges, emitGameActionEnd, emitGameActionShowError, emitGameActionStart, emitGameActionTaskFor, emitGameActionUserRequest, setEpicLaunchActions, setEulaProvider, setLaunchChoiceProvider } from '../steam/clienthooks';

// Steam's EDisplayStatus values (from Steam's own table).
const LAUNCHING = 1;
const RUNNING = 4;
const SYNCHRONIZING = 8;
const READY = 11;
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

/** Epic's launcher is there for this game: starting it, or running it. */
export function launchUnderWay(appId: number): boolean {
  return launches.has(appId);
}

export function onLaunchChanged(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

// ---- Epic agreements in Steam's license dialog ---------------------------------------------
// Steam's dialog loads each agreement's text itself (axios GET of the url LoadEula gave, with
// "?eulaLang=…&json=1" added, expecting { content: BBCode }). weener gives it an address on a
// reserved name that never reaches the network, and Steam's own request is answered from the
// text epicd gave (an XHR opened on that address reads a data: URL instead). Only that address.
const EULA_HOST = 'https://weener-eula.invalid/';
const eulaTexts = new Map<string, { content: string; title: string }>();
const eulaAccepts = new Map<string, Promise<any>[]>();
function eulaUrl(app: string, key: string): string {
  return EULA_HOST + encodeURIComponent(app) + '/' + encodeURIComponent(key);
}
function serveEulaTexts() {
  const proto = XMLHttpRequest.prototype as any;
  if (proto.__weenerEula) return;
  const open = proto.open;
  proto.open = function (this: XMLHttpRequest, method: string, url: string | URL, ...rest: any[]) {
    try {
      const u = String(url);
      if (u.startsWith(EULA_HOST)) {
        const t = eulaTexts.get(u.split(/[?#]/)[0]);
        const body = t ? { content: t.content, eulaLang: 'english' } : {};
        url = 'data:application/json;charset=utf-8,' + encodeURIComponent(JSON.stringify(body));
      }
    } catch {}
    return open.call(this, method, url, ...rest);
  };
  proto.__weenerEula = true;
}

/** The display status weener's launch gives this Epic game now, or 0 (Steam's own). */
export function launchDisplayStatus(appId: number): number {
  const l = launches.get(appId);
  if (!l) return closing.has(appId) ? TERMINATING : 0;
  if (l.phase === 'syncing' || l.phase === 'starting' || l.phase === 'cloudfailed' || l.phase === 'cloudconflict' || l.phase === 'chooseaccount' || l.phase === 'eula' || l.phase === 'launchoption' || PREREQ_PHASES.includes(l.phase)) return LAUNCHING;
  if (l.phase === 'stopping') return TERMINATING;
  if (l.phase === 'finishing') {
    const g = allEpicGames().find((x) => x.appId === appId);
    return g && g.lib && g.lib.cloudSaves ? SYNCHRONIZING : TERMINATING;
  }
  return 0;
}

function taskFor(phase: string): string {
  if (PREREQ_PHASES.includes(phase)) return 'RunningInstallScript';
  if (phase === 'eula') return 'ShowEula';
  return phase === 'syncing' || phase === 'cloudfailed' || phase === 'cloudconflict' ? 'SynchronizingCloud' : 'CreatingProcess';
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

/**
 * Big Picture: the game comes to the front once it's running, as Steam's own launch does (its launch
 * handling calls SetRunningApp, which focuses the app's window, gamescope's on the Steam Deck, and Big
 * Picture's game-running page follows). weener's own launch steps skipped it, so the game started behind
 * Steam's page and needed Resume (user, 2026-12-16: "when i hit play on a egs game it did not focus the
 * game, it went back to the game and i had to manually click resume", also on the Windows PC).
 */
function showRunningGame(appId: number) {
  try {
    const store = (window as any).SteamUIStore;
    const bp = store && store.WindowStore && store.WindowStore.GamepadUIMainWindowInstance;
    if (!bp || !bp.BrowserWindow || bp.BrowserWindow.document.visibilityState !== 'visible') return;
    if (typeof store.SetRunningApp === 'function') store.SetRunningApp(appId);
    if (typeof store.NavigateToRunningApp === 'function') store.NavigateToRunningApp();
    // The game's window comes a few seconds later (Proton, a launcher handing off): raised once it can be,
    // while Big Picture still shows the running game (not after the person went elsewhere).
    const gameid = gameIdFor(appId);
    for (const ms of [3000, 8000, 15000]) {
      setTimeout(() => {
        try {
          const path = String(bp.m_history && bp.m_history.location ? bp.m_history.location.pathname : '');
          if (path === '/apprunning' && runningInSteam(appId)) (window as any).SteamClient.Apps.RaiseWindowForGame(gameid);
        } catch {}
      }, ms);
    }
  } catch {}
}

function endAction(l: Launch, task: 'Completed' | 'Failed') {
  if (!l.actionId) return;
  const id = l.actionId;
  l.actionId = 0;
  emitGameActionTaskFor(id, l.gameid, 'LaunchApp', task, '');
  emitGameActionEnd(id);
}

/**
 * Steam signing in again while a game runs (its "Refresh Sign In", a lost connection) loads its non-Steam
 * shortcuts anew and forgets that one of them is running: PLAY instead of STOP on a running Epic game (user,
 * 2026-12-31: "when refreshing sign in it does not show that im playing fortnite anymore"). epicd still
 * follows the game, so its overview says Running again until epicd says it ended. Only when Steam says
 * "ready to play": anything else Steam says stays.
 */
const keptRunning = new Set<number>();
function keepRunning(o: any): boolean {
  const l = o && launches.get(Number(o.appid));
  const own = l && l.phase === 'running' && o.local_per_client_data;
  if (!own || Number(own.display_status) !== READY) return false;
  own.display_status = RUNNING;
  if (Number(own.display_status) !== RUNNING) return false;
  keptRunning.add(l!.appId);
  return true;
}
/** Steam's list of running games (its STOP, the overlay, Big Picture), made again from the overviews. */
function scopeRunning() {
  try {
    (window as any).SteamUIStore?.ScopeRunningApps?.();
  } catch {}
}
/** For an overview changed outside Steam's own updates: Steam's lists and pages hear of it. */
function tellSteam(o: any) {
  scopeRunning();
  try {
    (window as any).collectionStore?.OnAppOverviewChange?.([o], []);
  } catch {}
}
function overviewOf(appId: number): any {
  return (window as any).appStore?.GetAppOverviewByAppID?.(appId);
}
function letGoRunning(appId: number) {
  if (!keptRunning.delete(appId)) return;
  try {
    const o = overviewOf(appId);
    const own = o && o.local_per_client_data;
    if (!own || Number(own.display_status) !== RUNNING) return;
    own.display_status = READY;
    tellSteam(o);
  } catch {}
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
    // the same phase again: nothing to do, except a new prerequisite's name while installing them
    if (l.phase === s.phase && (l.phase !== 'prereqs' || l.detail === String(s.detail || ''))) continue;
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
    } else if (l.phase === 'eula') {
      // Epic agreements this account hasn't accepted yet (epicd eula.rs): Steam's own license
      // dialog, raised by its "ShowEula" request; Steam then asks LoadEula (answered below), I Agree
      // calls MarkEulaAccepted for each (recorded with Epic) and continues, Cancel stops the launch.
      if (!l.actionId) {
        l.actionId = nextAction++;
        emitGameActionStart(l.actionId, l.gameid, 'LaunchApp', 100);
      }
      emitGameActionTaskFor(l.actionId, l.gameid, 'LaunchApp', 'ShowEula', '');
      // the app id, not the 64-bit game id: Steam's dialog takes parseInt of it for the game's name
      emitGameActionUserRequest(l.actionId, String(l.appId), 'LaunchApp', 'ShowEula', '');
    } else if (l.phase === 'launchoption') {
      // The game's launch choices (Epic's catalog): Steam's own "choose how to launch" dialog via
      // its "ShowLaunchOption" request; Steam asks GetLaunchOptionsForApp (answered below) and
      // answers with the chosen index (ContinueGameAction), or Cancel.
      if (!l.actionId) {
        l.actionId = nextAction++;
        emitGameActionStart(l.actionId, l.gameid, 'LaunchApp', 100);
      }
      emitGameActionTaskFor(l.actionId, l.gameid, 'LaunchApp', 'CreatingProcess', '');
      emitGameActionUserRequest(l.actionId, String(l.appId), 'LaunchApp', 'ShowLaunchOption', '');
    } else if (l.phase === 'cloudfailed') {
      // Steam Cloud failed before the launch: Steam's own "Unable to sync" dialog (its user request
      // "SynchronizingCloud" / "syncfailed"); Play anyway continues, Cancel stops the launch.
      if (!l.actionId) {
        l.actionId = nextAction++;
        emitGameActionStart(l.actionId, l.gameid, 'LaunchApp', 100);
      }
      emitGameActionTaskFor(l.actionId, l.gameid, 'LaunchApp', 'SynchronizingCloud', '');
      emitGameActionUserRequest(l.actionId, l.gameid, 'LaunchApp', 'SynchronizingCloud', 'syncfailed');
    } else if (l.phase === 'cloudconflict') {
      // Both the saves here and Epic's cloud save changed since the last sync (epicd cloud.rs): Steam's own
      // Cloud Conflict dialog (its user request "SynchronizingCloud" / "cloudconflict"; Local save vs Cloud
      // save with their times from GetConflictingFileTimestamps, cloudConflict.ts). Continue answers
      // KeepLocal / KeepRemote, Cancel stops the launch.
      if (!l.actionId) {
        l.actionId = nextAction++;
        emitGameActionStart(l.actionId, l.gameid, 'LaunchApp', 100);
      }
      emitGameActionTaskFor(l.actionId, l.gameid, 'LaunchApp', 'SynchronizingCloud', '');
      emitGameActionUserRequest(l.actionId, l.gameid, 'LaunchApp', 'SynchronizingCloud', 'cloudconflict');    } else if (l.phase === 'prereqsfailed') {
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
      if (l.phase === 'running' && before !== 'running') {
        // (weener's page started anew, or Steam signed in again, before epicd said "running")
        const o = overviewOf(l.appId);
        try {
          if (keepRunning(o)) tellSteam(o);
        } catch {}
        showRunningGame(l.appId);
      }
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
    letGoRunning(appId);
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
 * Steam's STOP on an Epic game: epicd ends the game at once, as Steam does for its own games, and
 * still syncs saves up; Steam's own terminate only as a last resort, after 45 s and never while saves
 * sync.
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

/**
 * The launcher (`epicd launch`) shows a launch's known errors itself and has no translations: it gets their
 * texts in Steam's language (epicd launchtext.rs; `{game}` is filled in there).
 */
async function giveLaunchTexts() {
  await loadLanguage();
  const texts = {
    launchNotReady: t('errors.launchNotReady'),
    launchNotOwned: t('errors.launchNotOwned'),
    launchFromLauncher: t('errors.launchFromLauncher'),
    launchOtherAccount: t('errors.launchOtherAccount'),
    launchBeingAdded: t('errors.launchBeingAdded'),
    launchNotInstalled: t('errors.launchNotInstalled'),
    launchUnreachable: t('errors.launchUnreachable'),
  };
  await call('launch.texts', { texts });
}

export function startEpicLaunches() {
  giveLaunchTexts().catch(() => {});
  setEpicLaunchActions({
    stop: stopEpicGame,
    forApp(gameid) {
      for (const l of launches.values()) if (l.actionId && (l.gameid === gameid || String(l.appId) === gameid)) return l.actionId;
      return 0;
    },
    details(actionId) {
      for (const l of launches.values()) {
        if (l.actionId === actionId) {
          return { strActionName: 'LaunchApp', strTaskName: taskFor(l.phase), strTaskDetails: l.phase === 'cloudfailed' ? 'syncfailed' : l.phase === 'cloudconflict' ? 'cloudconflict' : PREREQ_PHASES.includes(l.phase) ? l.detail : '', strNumDone: '0', strNumTotal: '0', bWaitingForUI: l.phase === 'cloudfailed' || l.phase === 'cloudconflict' || l.phase === 'prereqsfailed' || l.phase === 'eula' || l.phase === 'launchoption', gameid: l.gameid, nGameActionID: actionId };
        }
      }
      return null;
    },
    choose(actionId, choice) {
      for (const l of launches.values()) {
        if (l.actionId === actionId) {
          // after the agreements: once Epic has recorded each I Agree (a refused one stops the launch)
          if (l.phase === 'eula') {
            const app = l.appName;
            Promise.all(eulaAccepts.get(app) || [])
              .then(() => call('launch.choice', { appName: app, choice: 'continue' }))
              .catch(() => call('launch.stop', { appName: app }))
              .catch(() => {})
              .finally(() => eulaAccepts.delete(app));
            return true;
          }
          if (l.phase === 'launchoption') {
            call('launch.choice', { appName: l.appName, choice: /^\d{1,2}$/.test(String(choice)) ? String(choice) : '0' }).catch(() => {});
            return true;
          }
          if (l.phase === 'cloudconflict') {
            // Steam's Cloud Conflict dialog: Local save / Cloud save (anything else plays on, unsynced)
            call('launch.choice', { appName: l.appName, choice: choice === 'KeepLocal' ? 'keeplocal' : choice === 'KeepRemote' ? 'keepremote' : 'continue' }).catch(() => {});
            return true;
          }          call('launch.choice', { appName: l.appName, choice: choice === 'Retry' ? 'retry' : 'continue' }).catch(() => {});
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
  setEulaProvider({
    load(appid) {
      const l = launches.get(appid);
      if (!l || l.phase !== 'eula') return null;
      const app = l.appName;
      return call('launch.eula', { appName: app })
        .then((items: any) => {
          const list = (Array.isArray(items) ? items : []).filter((i) => i && typeof i.key === 'string' && typeof i.text === 'string');
          for (const i of list) eulaTexts.set(eulaUrl(app, i.key), { content: i.text, title: String(i.title || '') });
          return list.map((i) => ({ id: i.key, version: Number(i.version) || 0, url: eulaUrl(app, i.key) }));
        })
        .catch(() => []);
    },
    accept(appid, id, version) {
      const l = launches.get(appid);
      if (!l || l.phase !== 'eula') return false;
      const list = eulaAccepts.get(l.appName) || [];
      list.push(call('launch.eulaAccept', { appName: l.appName, key: id, version }));
      eulaAccepts.set(l.appName, list);
      return true;
    },
  });
  serveEulaTexts();
  setLaunchChoiceProvider((appid) => {
    const l = launches.get(appid);
    if (!l || l.phase !== 'launchoption') return null;
    const g = allEpicGames().find((x) => x.appId === appid);
    return call('launch.options', { appName: l.appName })
      .then((list: any) =>
        (Array.isArray(list) ? list : []).map((o: any) => ({
          nIndex: Number(o.nIndex) || 0,
          strDescription: String(o.strDescription || ''),
          strGameName: g ? g.title : '',
          eType: 0,
          bIsDefault: Number(o.nIndex) === 0,
        })),
      )
      .catch(() => []);
  });
  on('launch.status', apply);
  beforeAppOverviewChanges((apps) => {
    if (!launches.size) return;
    let kept = false;
    for (const o of apps) kept = keepRunning(o) || kept;
    // Steam has just taken the game off its list, and dropped where its notifications go with it
    // (fortniteOverlay.ts listens; user, 2026-12-31: "it also like reset the placement for the overlay")
    if (kept)
      setTimeout(() => {
        scopeRunning();
        listeners.forEach((cb) => cb());
      }, 0);
  });
  // A store page from an Epic launcher link (epicd uri.rs): Steam's browser.
  on('open.url', (r: any) => r && r.url && openInSteamBrowser(String(r.url)));
  call('launch.list').then(apply).catch(() => {});
}
