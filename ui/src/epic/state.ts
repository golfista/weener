// What weener knows about Epic games, keyed by their Steam shortcut appid.
// Fed by epicd (library + shortcut mapping + download jobs); read by patches and hooks.

export interface EpicGame {
  appName: string;
  title: string;
  appId: number;
  installed: boolean;
  /** Installed by the Epic Games Launcher but not imported yet. */
  launcherOnly: boolean;
  /** The game's entry in epicd's library (install path, size, cloud saves, developer…). */
  lib: any;
}

export interface EpicJob {
  appId: number;
  appName: string;
  kind: string;
  /** scheduled: a DLC change waiting for Steam's update hours (Steam's UPDATE starts it) */
  state: 'queued' | 'scheduled' | 'running' | 'paused' | 'done' | 'error';
  percent: number;
  /** An update: the installed build it started from. */
  fromVersion?: string;
  /** "validating" while a repair (Steam's Verify) reads the files. */
  phase?: string;
  totalBytes?: number;
}

const games = new Map<number, EpicGame>();
const jobs = new Map<number, EpicJob>();
/** Dev/testing: appids shown as not installed regardless of the library. */
export const forceUninstalled = new Set<number>();

export function setLibrary(lib: any, shortcuts: Record<string, { appId: number }>) {
  const shape = () => [...games.values()].filter((g) => g.installed).map((g) => `${g.appId}:${g.lib && g.lib.installed ? g.lib.installed.version : ''}:${g.lib ? g.lib.latestVersion : ''}`).sort().join(',');
  const before = shape();
  setLibraryInner(lib, shortcuts);
  const after = shape();
  // Installed / not installed or an update appeared or ended: redraw Steam's views.
  if (before !== after) jobListeners.forEach((cb) => cb());
}

function setLibraryInner(lib: any, shortcuts: Record<string, { appId: number }>) {
  games.clear();
  for (const g of lib.games || []) {
    const sc = shortcuts[g.appName];
    // Only games with Steam's shortcut id: entries without one all landed on one key (second-PC
    // tester, 2026-12-09).
    if (!sc || typeof sc.appId !== 'number' || !sc.appId) continue;
    const inst = g.installed;
    games.set(sc.appId, {
      appName: g.appName,
      title: g.title,
      appId: sc.appId,
      installed: !!inst,
      launcherOnly: !!(inst && inst.source === 'launcher'),
      lib: g,
    });
  }
  const shape = JSON.stringify([...games.values()].filter((g) => g.lib && g.lib.installed).map((g) => [g.appId, g.lib.installed.path, g.lib.installed.size || g.lib.installed.install_size || 0]));
  if (shape !== installedShape) {
    installedShape = shape;
    installedListeners.forEach((cb) => {
      try {
        cb();
      } catch {}
    });
  }
}

/** Where installed Epic games are, as a string: changes when one is installed, moved or removed. */
let installedShape = '';
const installedListeners = new Set<() => void>();
/** Called when an Epic game is installed, uninstalled, moved or changes size (Storage views). */
export function onInstalledChanged(cb: () => void): () => void {
  installedListeners.add(cb);
  return () => installedListeners.delete(cb);
}

const jobListeners = new Set<() => void>();
/** Called whenever epicd's job states change (for views that show install/uninstall state). */
export function onJobsChanged(cb: () => void): () => void {
  jobListeners.add(cb);
  return () => jobListeners.delete(cb);
}

export function setJobs(list: EpicJob[]) {
  // Whole percents too, so rows show "Updating 45%" / Steam's bars move (at most once a percent).
  const shape = (l: EpicJob[]) => JSON.stringify(l.map((j) => [j.appId, j.kind, j.state, Math.floor(j.percent || 0)]));
  const before = shape([...jobs.values()]);
  jobs.clear();
  for (const j of list) jobs.set(j.appId, j);
  const after = shape(list);
  if (before !== after) jobListeners.forEach((cb) => cb());
}

export function epicGame(appId: number): EpicGame | undefined {
  return games.get(appId);
}

export function allEpicGames(): EpicGame[] {
  return [...games.values()];
}

export function epicGameByName(appName: string): EpicGame | undefined {
  for (const g of games.values()) if (g.appName === appName) return g;
  return undefined;
}

export function isEpicApp(appId: number): boolean {
  return games.has(appId);
}

export function epicJob(appId: number): EpicJob | undefined {
  return jobs.get(appId);
}

export function showsAsInstalled(appId: number): boolean {
  if (forceUninstalled.has(appId)) return false;
  const g = games.get(appId);
  return !g || g.installed;
}

/** The signed-in Steam account's name (Steam's friends store), '' if not known yet. */
export function steamPersonaName(): string {
  try {
    return String((window as any).g_FriendsUIApp.FriendStore.m_self.m_persona.m_strPlayerName || '');
  } catch {
    return '';
  }
}

/** A username to offer for a new SteamGridDB account: the Steam name with letters, digits and _ only. */
export function suggestedSgdbUsername(): string {
  return steamPersonaName().normalize('NFKD').replace(/[^A-Za-z0-9_]/g, '').slice(0, 25);
}
