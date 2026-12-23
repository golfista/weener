// What Steam's Properties pages do for an Epic game (see patches/properties.ts):
// settings are stored by epicd (launch options are the user's own, appended at launch; the
// shortcut keeps weener's `launch <AppName>`), and "Verify integrity of game files" is an epicd
// repair (verify + re-download what's broken, like Steam's), reported to Steam's page as a
// game action with progress, then "Completed" or "Failed".

import { call, on } from '../ipc';
import { emitGameActionEnd, emitGameActionTask, emitMoveProgress, setEpicAppCalls, setEpicStorageApps } from '../steam/clienthooks';
import { allEpicGames, onInstalledChanged, onJobsChanged } from './state';
import { notifyFoldersChanged } from '../steam/clienthooks';
import { epicGame } from './state';
import { gameSettings, loadGameSettings, setGameSetting } from './gameSettings';
import { wrapStores } from '../patches/properties';
import { startCloudStatus, watchGameSessions } from './cloud';
import { loadAchievements } from './achievements';
import { isEpicApp } from './state';
import { epicFolder } from './paths';

interface Action {
  id: number;
  appId: number;
  appName: string;
  percent: number;
  started: boolean;
}
let nextAction = 0x7e000001;
const actions = new Map<number, Action>();

/** Epic moves reported to Steam's move channel: app id → when it was started (ms). */
const moving = new Map<number, number>();
/** Reports this Epic game's move to Steam's move channel (Steam's Move Content dialog listens there). */
export function trackEpicMove(appId: number) {
  if (!moving.has(appId)) moving.set(appId, Date.now());
}
/**
 * True while an Epic move runs or waits in epicd's queue (one move at a time, like Steam's: others
 * answer "Busy"). Only epicd's live job list counts, so a move that was cancelled or removed can
 * never leave Steam's moves blocked.
 */
export function epicMoveActive(): boolean {
  return lastJobs.some((j) => j.kind === 'move' && (j.state === 'running' || j.state === 'queued'));
}
let lastJobs: any[] = [];
function onMoveJobs(jobs: any[]) {
  lastJobs = jobs;
  for (const [appId, since] of [...moving]) {
    const job = jobs.filter((j) => j.appId === appId && j.kind === 'move').pop();
    if (!job || !['running', 'queued', 'done', 'error'].includes(job.state)) {
      // gone from the queue (cancelled, removed) or paused: tell Steam it stopped, stop tracking
      if (!job && Date.now() - since < 10_000) continue; // not queued yet
      moving.delete(appId);
      emitMoveProgress({ appid: appId, eError: 3 });
      continue;
    }
    const total = String(job.totalBytes || 0);
    const done = String(job.writtenBytes || 0);
    if (job.state === 'done') {
      moving.delete(appId);
      emitMoveProgress({ appid: appId, eError: 0, flProgress: 100, strBytesProcessed: total, strBytesToProcess: total, strTotalBytesWritten: total });
    } else if (job.state === 'error') {
      moving.delete(appId);
      emitMoveProgress({ appid: appId, eError: 1, strBytesProcessed: done, strBytesToProcess: total, strTotalBytesWritten: done });
    } else {
      emitMoveProgress({ appid: appId, eError: 20, flProgress: job.percent || 0, strBytesProcessed: done, strBytesToProcess: total, strTotalBytesWritten: done });
    }
  }
}

function onJobs(jobs: any[]) {
  onMoveJobs(jobs);
  for (const a of [...actions.values()]) {
    const job = jobs.filter((j) => j.appName === a.appName && j.kind === 'repair').pop();
    if (!job) continue;
    a.started = true;
    a.percent = Math.floor(job.percent || 0);
    if (job.state === 'done' || job.state === 'error') {
      actions.delete(a.id);
      emitGameActionTask(a.id, a.appId, job.state === 'done' ? 'Completed' : 'Failed');
      emitGameActionEnd(a.id);
    }
  }
}

export function startEpicAppCalls() {
  void loadGameSettings();
  wrapStores();
  onJobsChanged(notifyFoldersChanged);
  // Also once the library knows the result (new path after a move, gone after an uninstall).
  onInstalledChanged(notifyFoldersChanged);
  // Installed Epic games for Steam's Storage page (on the drive they're installed on).
  setEpicStorageApps(() =>
    allEpicGames()
      // a game's mode (Fortnite Festival…) is its base game's files, listed once under that game
      .filter((g) => g.installed && g.lib && g.lib.installed && g.lib.installed.path && !g.lib.launchVia)
      .map((g) => {
        const o = (window as any).appStore?.GetAppOverviewByAppID(g.appId);
        return { appId: g.appId, title: g.title, path: String(g.lib.installed.path), size: Number(g.lib.installed.size || 0), lastPlayed: (o && o.rt_last_time_played) || 0 };
      }),
  );
  startCloudStatus();
  // Cloud saves were synced and achievements may have unlocked: refresh when a game closes.
  watchGameSessions(isEpicApp, (appId) => {
    const g = epicGame(appId);
    if (g) setTimeout(() => void loadAchievements(g.appName, true), 3000);
    // epicd launch reports the session to Epic right after the game closes: pick up the new total.
    setTimeout(() => void call('library.refresh').catch(() => {}), 10000);
  });
  on('downloads.state', (s) => onJobs(s.jobs || []));
  setEpicAppCalls({
    setLaunchOptions(appId, value) {
      const g = epicGame(appId);
      if (g) setGameSetting(g.appName, 'launchOptions', value);
    },
    toggleCloud(appId) {
      const g = epicGame(appId);
      if (g) setGameSetting(g.appName, 'cloudSync', gameSettings(g.appName).cloudSync === false);
    },
    setAutoUpdate(appId, value) {
      const g = epicGame(appId);
      if (g) setGameSetting(g.appName, 'autoUpdate', value);
    },
    setBackgroundDownloads(appId, value) {
      const g = epicGame(appId);
      if (g) setGameSetting(g.appName, 'backgroundDownloads', value);
    },
    async verify(appId) {
      const g = epicGame(appId);
      const id = nextAction++;
      if (!g || !g.installed || g.launcherOnly) {
        setTimeout(() => (emitGameActionTask(id, appId, 'Failed'), emitGameActionEnd(id)), 0);
        return { nGameActionID: id };
      }
      actions.set(id, { id, appId, appName: g.appName, percent: 0, started: false });
      await call('games.repair', { appName: g.appName, appId });
      return { nGameActionID: id };
    },
    async move(appId, folderIndex) {
      // one move at a time, like Steam (user, 2026-12-10: "it will not let you move any other game
      // behaving exactly like steam"): EAppUpdateError 20 is Steam's "Busy"
      if (epicMoveActive()) return 20;
      const g = epicGame(appId);
      const folders: any[] = await (window as any).SteamClient.InstallFolder.GetInstallFolders();
      const f = folders.find((x) => x.nFolderIndex === folderIndex);
      if (!g || !f) return 1;
      trackEpicMove(appId);
      await call('games.move', { appName: g.appName, appId, basePath: epicFolder(String(f.strFolderPath)) });
      return 0;
    },
    moveActive: () => epicMoveActive(),
    actionDetails(id) {
      const a = actions.get(id);
      if (!a) return null;
      // Steam's Installed Files reads the task: "Verifying integrity of files… N%" (VerifyingFiles).
      return { strNumDone: String(a.percent), strNumTotal: '100', strTaskName: a.started ? 'VerifyingFiles' : 'UpdatingAppInfo', bWaitingForUI: false, gameid: String(a.appId) };
    },
  });
}
