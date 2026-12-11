// Epic game updates, scheduled like Steam's.
//
// epicd records each game's latest build (`latestVersion`); an installed game on another
// version has an update. Steam's Downloads page lists pending Epic updates under Scheduled
// (with the time Steam's auto-update window opens), and weener starts them inside that window
// — or right away when Steam doesn't restrict updates — unless the game's Properties say
// "Wait until I launch the game". Steam's own "download now" button starts one at once.

import { call } from '../ipc';
import { allEpicGames, epicJob, type EpicGame } from './state';
import { gameSettings } from './gameSettings';
import { steamUpdateWindow } from '../steam/clienthooks';

/** Steam's EAppAutoUpdateBehavior: 1 = only update when the game is launched. */
const UPDATE_ON_LAUNCH = 1;

export function pendingUpdates(): EpicGame[] {
  return allEpicGames().filter((g) => {
    const inst = g.installed && !g.launcherOnly && g.lib && g.lib.installed;
    return inst && g.lib.latestVersion && String(g.lib.installed.version) !== String(g.lib.latestVersion);
  });
}

function inWindow(d: Date, w: { restrict: boolean; start: number; end: number }) {
  if (!w.restrict) return true;
  const h = d.getHours();
  return w.start <= w.end ? h >= w.start && h < w.end : h >= w.start || h < w.end;
}

/** When the update window next opens (Unix seconds); now if it's open. */
export function nextWindowStart(now = new Date()): number {
  const w = steamUpdateWindow();
  if (inWindow(now, w)) return Math.floor(now.getTime() / 1000);
  const next = new Date(now);
  next.setMinutes(0, 0, 0);
  next.setHours(w.start);
  if (next <= now) next.setDate(next.getDate() + 1);
  return Math.floor(next.getTime() / 1000);
}

export function autoUpdates(g: EpicGame): boolean {
  return gameSettings(g.appName).autoUpdate !== UPDATE_ON_LAUNCH;
}

export function startEpicUpdates(hasJob: (appName: string) => boolean) {
  const started = new Set<string>();
  const tick = () => {
    if (!inWindow(new Date(), steamUpdateWindow())) return;
    // DLC changes waiting for the update hours start now (like Steam's).
    for (const g of allEpicGames()) {
      const j = epicJob(g.appId);
      if (j && j.state === 'scheduled') call('downloads.resume', { appId: g.appId }).catch(() => {});
    }
    for (const g of pendingUpdates()) {
      const key = `${g.appName}@${g.lib.latestVersion}`;
      if (started.has(key) || hasJob(g.appName) || !autoUpdates(g)) continue;
      started.add(key);
      call('games.update', { appName: g.appName, appId: g.appId }).catch((e) => console.error('[weener] update', e));
    }
  };
  setInterval(tick, 60000);
  setTimeout(tick, 15000);
}
