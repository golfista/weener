// Epic installs through Steam's own install dialog and Downloads page.
//
// - Steam's INSTALL button calls SteamClient.Installs.OpenInstallWizard([appid]). For Epic games
//   weener answers it the way the Steam client would: it sends Steam's dialog the same
//   InstallMgrInfo payloads (state 5 WaitAppInfo, then 7 ShowConfig) with Epic sizes, so Steam
//   draws its real dialog with the user's library drives. The dialog's SetInstallFolder /
//   SetCreateShortcuts / ContinueInstall / CancelInstall calls come back here.
// - One Steam library only: no dialog, the install starts straight away.
// - epicd's download jobs are turned into Steam's DownloadItem / DownloadOverview data, so
//   Steam's Downloads page, footer and graph show Epic downloads; Steam's pause / resume /
//   remove / reorder buttons are routed to epicd.

import { call, on } from '../ipc';
import { epicdMessage } from '../epicdText';
import { openWeenerSettings } from '../patches/settingsPage';
import { setEpicActions, setEpicAppResolver, setEpicDownloads, showInstallWizard, emitDownloadComplete, setRunGameGuard, showConfirmUninstall } from '../steam/clienthooks';
import { allEpicGames, epicGame, epicGameByName, isEpicApp, setJobs, setLibrary } from './state';
import { dlcAppId, epicDlcById } from './dlc';
import { navigate } from '../steam/router';
import { autoUpdates, nextWindowStart, pendingUpdates, startEpicUpdates } from './updates';
import { showLaunchError } from './launching';
import { setThrottleSuspended, startDownloadPolicy, throttleSuspended } from './downloadPolicy';
import { formatSize } from '../patches/storageEpic';
import { epicFolder } from './paths';

declare const SteamClient: any;

const S = { WaitAppInfo: 5, ShowConfig: 7, Complete: 14, Failed: 15, None: 0 };

/** Linux: Epic shortcuts Steam itself has a compatibility tool set for (epicd proton.steamMapped), checked every minute. */
const steamMapped = new Set<number>();
if (/Linux/i.test(navigator.userAgent) && !/Windows/i.test(navigator.userAgent)) {
  const check = () =>
    void call('proton.steamMapped')
      .then((m: any) => {
        steamMapped.clear();
        for (const k of Object.keys(m || {})) if (epicGame(Number(k))) steamMapped.add(Number(k));
      })
      .catch(() => {});
  setTimeout(check, 20000);
  setInterval(check, 60000);
}
/** Steam's EAppUpdateError "Not enough free disk space" (k_EAppUpdateError_NotEnoughDiskSpace). */
const DISK_FULL = 12;

interface Session {
  appId: number;
  appName: string;
  folders: any[];
  index: number;
  /** What is shown as needed (`stillNeeded`). */
  size: number;
  /** The whole install, and what an earlier one finished per library folder. */
  full?: number;
  have?: Record<string, number>;
  available: number;
  desktop: boolean;
  menu: boolean;
}
let session: Session | null = null;

function wizardInfo(state: number, extra: Partial<any> = {}) {
  const s = session!;
  return {
    rgApps: [{ nAppID: s.appId, lDiskSpaceRequiredBytes: s.size }],
    eInstallState: state,
    nDiskSpaceRequired: s.size,
    nDiskSpaceAvailable: s.available,
    nCurrentDisk: 0,
    nTotalDisks: 0,
    bCanChangeInstallFolder: true,
    iInstallFolder: s.index,
    iUnmountedFolder: -1,
    currentAppID: s.appId,
    eAppError: 0,
    errorDetail: '',
    bSystemMenuShortcut: s.menu,
    bDesktopShortcut: s.desktop,
    bIsBackupInstall: false,
    strPeerContentServer: '',
    bPeerContentServerOnline: false,
    bPeerContentServerAvailable: false,
    ...extra,
  };
}

function folderPath(f: any) {
  return String(f.strFolderPath || '').replace(/[\\/]+$/, '');
}

/** What an install into this library still has to write: the game without the files an earlier install finished there. */
function stillNeeded(s: Session, folder: any): number {
  const have = folder && s.have ? Number(s.have[epicFolder(folderPath(folder))]) || 0 : 0;
  return Math.max(0, (s.full || 0) - have);
}

// Where the game really goes: on Linux `steamapps` can be another drive than the library folder it is in.
async function freeSpace(f: any): Promise<number> {
  try {
    return (await call('disk.free', { path: epicFolder(folderPath(f)) })).free || 0;
  } catch {
    return 0;
  }
}

async function startInstall(appId: number, appName: string, folder: any, s?: Session) {
  // The dialog's ticks: a Start menu shortcut (Windows search) and a desktop one (epicd winapps.rs).
  const ticks = s ? { startMenu: s.menu, desktop: s.desktop } : {};
  await call('downloads.install', { appName, appId, basePath: epicFolder(folderPath(folder)), ...ticks });
}

async function openInstallWizard(appids: number[]) {
  const appId = appids[0];
  const game = epicGame(appId);
  if (!game) return;
  const folders: any[] = (await SteamClient.InstallFolder.GetInstallFolders()).filter((f: any) => f.bIsMounted !== false);
  const def = folders.find((f) => f.bIsDefaultFolder) || folders[0];
  session = { appId, appName: game.appName, folders, index: def ? def.nFolderIndex : 0, size: 0, available: 0, desktop: false, menu: true };
  showInstallWizard(wizardInfo(S.WaitAppInfo));
  try {
    const info = await call('games.installInfo', { appName: game.appName, folders: folders.map((f) => epicFolder(folderPath(f))) }, 120000);
    session.full = info.installSize || info.downloadSize || 0;
    session.size = session.full || 0;
    session.have = info.have && typeof info.have === 'object' ? info.have : {};
  } catch (e: any) {
    const msg = String(e.message || e);
    // epicd's code says what failed (its English, `e.english`, for errors without one); the text shown is translated
    const english = String((e && e.english) || msg);
    if (e?.code === 'noOwner' || e?.code === 'noAccount' || e?.code === 'noActiveAccount' || (!e?.code && /sign in/i.test(english))) {
      // Not signed in to an Epic account that owns it: go straight to sign-in.
      cancelInstall();
      openWeenerSettings();
      return;
    }
    // Steam words the failure from EAppUpdateError: 6 NoConnection, 1 Unspecified.
    const code = e?.code === 'epicUnreachable' || /connect|network|timed? ?out|resolve/i.test(english) ? 6 : 1;
    showInstallWizard(wizardInfo(S.Failed, { eAppError: code, errorDetail: msg }));
    return;
  }
  // Steam's behaviour asked for by the user: one library, no dialog, unless the game doesn't fit:
  // Steam then shows its dialog anyway (its install manager skips it only while required <
  // available), with "Not enough space" and Manage Storage instead of Install.
  // (of a game an earlier install began, only the rest: epicd's `have`)
  session.size = stillNeeded(session, folders.find((f) => f.nFolderIndex === session!.index) || folders[0]);
  if (folders.length === 1 && session.size > 0) {
    session.available = await freeSpace(folders[0]);
    if (session.size >= session.available) {
      showInstallWizard(wizardInfo(S.ShowConfig));
      return;
    }
  }
  if (folders.length === 1) {
    const s = session;
    session = null;
    showInstallWizard({ ...wizardInfoFor(s, S.None) });
    await startInstall(s.appId, s.appName, folders[0], s);
    return;
  }
  const folder = folders.find((f) => f.nFolderIndex === session!.index) || folders[0];
  session.available = await freeSpace(folder);
  showInstallWizard(wizardInfo(S.ShowConfig));
}

function wizardInfoFor(s: Session, state: number) {
  const prev = session;
  session = s;
  const out = wizardInfo(state);
  session = prev;
  return out;
}

async function setInstallFolder(index: number) {
  if (!session) return;
  session.index = index;
  const folder = session.folders.find((f) => f.nFolderIndex === index);
  session.size = stillNeeded(session, folder);
  session.available = folder ? await freeSpace(folder) : 0;
  showInstallWizard(wizardInfo(S.ShowConfig));
}

async function continueInstall() {
  if (!session) return;
  const s = session;
  const folder = s.folders.find((f) => f.nFolderIndex === s.index) || s.folders[0];
  showInstallWizard(wizardInfo(S.Complete));
  session = null;
  showInstallWizard(wizardInfoFor(s, S.None));
  await startInstall(s.appId, s.appName, folder, s);
}

function cancelInstall() {
  if (!session) return;
  const s = session;
  session = null;
  showInstallWizard(wizardInfoFor(s, S.None));
}

// ---- Downloads: epicd jobs -> Steam's download data -------------------------------------------

// Steam's download data (captured from the real client, late 2026):
//  item:     { appid, active, paused, completed, deferred_time, queue_index, update_result,
//              update_error, completed_time, buildid, target_buildid, launch_on_completion,
//              update_type_info: [ { has_update, completed, progress: Stage[7],
//              overall_percent_complete, overall_estimated_time_remaining_sec } ×3 ] }
//  overview: { remote_client_id, update_state, update_state_flags, update_appid, …bytes/s,
//              progress: Stage[7], overall_percent_complete, overall_estimated_time_remaining_sec,
//              update_start_time, update_is_install, …, history: Sample[] (graph) }
//  Stage = { bytes_in_progress, bytes_total, estimated_time_remaining_sec }; Steam puts the
//  download bytes in stage 2.
const DOWNLOAD_STAGE = 2;
const history: any[] = [];
/** Another PC copying a game from this one (Steam's "Hosting Network Transfer", lan.rs). */
let uploads: any[] = [];

function stages(done: number, total: number, eta: number) {
  return Array.from({ length: 7 }, (_, i) =>
    i === DOWNLOAD_STAGE ? { bytes_in_progress: done, bytes_total: total, estimated_time_remaining_sec: eta || -1 } : { bytes_in_progress: 0, bytes_total: 0, estimated_time_remaining_sec: -1 },
  );
}

function emptyTypeInfo() {
  return { has_update: false, completed: false, progress: stages(0, 0, -1), overall_percent_complete: 0, overall_estimated_time_remaining_sec: -1 };
}

/**
 * The app Steam's Downloads page shows a job under: an add-on's job under its game (as Steam lists
 * its own DLC downloads), and 0 for an app Steam doesn't know (e.g. a job saved under a game's id
 * from before its fixed id): Steam's Downloads page reads every listed app and fails on a missing one.
 */
function steamAppFor(j: any): number {
  const dlc = epicDlcById(j.appId);
  const id = dlc ? dlc.baseAppId : Number(j.appId) || 0;
  try {
    return id && (window as any).appStore.GetAppOverviewByAppID(id) ? id : 0;
  } catch {
    return 0;
  }
}

/**
 * epicd jobs in Steam's download shape. `remote`: another PC's jobs (Downloads → Change Device):
 * their games are matched to this PC's shortcuts by Epic AppName, and its uploads are its
 * "Hosting Network Transfer".
 */
function toSteam(jobs: any[], remote?: { history: any[]; uploads: any[] }, hold = false) {
  const hist = remote ? remote.history : history;
  const ups = remote ? remote.uploads : uploads;
  const seen = new Set<number>();
  const visible = jobs
    .filter((j) => j.kind === 'install' || j.kind === 'update' || j.kind === 'repair')
    // A failed update that is still needed is shown as that pending update (Scheduled, or Up Next
    // once moved there), not as a queued download with the failed job's old bytes.
    .filter((j) => remote || !(j.kind === 'update' && j.state === 'error' && pendingUpdates().some((p) => p.appName === j.appName)))
    // ...and a failed update from before the installed build last changed is history, not a download.
    .filter((j) => remote || !(j.kind === 'update' && j.state === 'error' && !failedOnCurrentBuild(j)))
    // Unfinished jobs first, so a game with a running job and an old finished one shows the running one.
    .sort((a, b) => Number(a.state === 'done') - Number(b.state === 'done'))
    .map((j) => ({ ...j, appId: remote ? appIdOnThisPc(j) : steamAppFor(j) }))
    .filter((j) => j.appId && !seen.has(j.appId) && (seen.add(j.appId), true));
  // Steam's queue: the download running now is 0 (the top of Downloads), the rest follow in
  // order, one waiting for disk space included (Steam's Retry in Up Next).
  const queued = visible.filter((j) => j.state !== 'done' && j.state !== 'scheduled').sort((a, b) => Number(b.state === 'running') - Number(a.state === 'running'));
  const items = visible.map((j) => {
    const done = j.state === 'done';
    const eta = j.state === 'running' ? j.etaSecs : -1;
    // a DLC change waiting for the update hours sits in Scheduled, like Steam's
    const waiting = j.state === 'scheduled';
    return {
      appid: j.appId,
      active: j.state === 'running',
      paused: j.state === 'paused',
      completed: done,
      deferred_time: waiting ? nextWindowStart() : 0,
      queue_index: done || waiting ? -1 : queued.indexOf(j),
      // Steam's EAppUpdateError: Steam labels the row with it (#Steam_AppUpdateError_<n>, epicd's
      // message as its tooltip) unless it is 0, 2 or 4; epicd names 12 "Not enough free disk space"
      // (space.rs). Other failures keep 2, as before.
      update_result: j.errorCode || (j.state === 'error' ? 2 : 0),
      update_error: epicdMessage(j) || '',
      completed_time: j.finishedAt || 0,
      buildid: 0,
      target_buildid: 1,
      // Downloads' "Launch when Complete" shows its tick from this (epicd keeps it on the job)
      launch_on_completion: !!j.launchWhenComplete && !done,
      // Steam's slot reads an item's own percent when the overview isn't for it (SA(item))
      overall_percent_complete: done ? 100 : j.totalBytes > 0 && (j.state === 'paused' || !j.percent) ? Math.min(99, Math.floor((j.downloadedBytes * 100) / j.totalBytes)) : Math.floor(j.percent || 0),
      update_type_info: [
        {
          has_update: true,
          completed: done,
          progress: stages(done ? j.totalBytes : j.downloadedBytes, j.totalBytes, eta),
          // a paused job's percent is 0 while its bytes say how far it got (Downloads' slot reads this)
          overall_percent_complete: done ? 100 : j.state === 'paused' && j.totalBytes > 0 ? Math.min(99, Math.floor((j.downloadedBytes * 100) / j.totalBytes)) : Math.floor(j.percent),
          overall_estimated_time_remaining_sec: eta,
        },
        emptyTypeInfo(),
        emptyTypeInfo(),
      ],
    };
  });
  // Pending Epic updates without a job: Steam's Scheduled list (when the update window opens;
  // "update on launch" games have no time, like Steam's).
  const active = new Set(jobs.filter((j) => j.state !== 'done' && j.state !== 'error').map((j) => j.appName));
  const at = nextWindowStart();
  for (const g of remote ? [] : pendingUpdates()) {
    if (active.has(g.appName)) continue;
    items.push({
      appid: g.appId,
      active: false,
      paused: false,
      completed: false,
      deferred_time: autoUpdates(g) ? at : 0,
      queue_index: -1,
      update_result: 0,
      update_error: '',
      completed_time: 0,
      buildid: 0,
      target_buildid: 1,
      launch_on_completion: false,
      update_type_info: [{ has_update: true, completed: false, progress: stages(0, 0, -1), overall_percent_complete: 0, overall_estimated_time_remaining_sec: -1 }, emptyTypeInfo(), emptyTypeInfo()],
    } as any);
  }
  const run = visible.find((j) => j.state === 'running');
  // Sending a game to another PC while nothing downloads here: Steam's "Hosting Network Transfer".
  const up = !run && ups.length ? ups[0] : null;
  const upApp = up ? appIdForName(up.appName) : 0;
  if (up && upApp) {
    hist.push({ appid: upApp, rt_sample_time: Math.floor(Date.now() / 1000), disc_bytes_per_second: up.bps, network_bytes_per_second: up.bps, is_upload: true });
    if (hist.length > 130) hist.splice(0, hist.length - 130);
    return {
      items,
      active: true,
      overview: {
        remote_client_id: '0',
        update_state: 'Hosting',
        update_state_flags: 0,
        update_appid: upApp,
        update_is_upload: true,
        update_network_bytes_per_second: up.bps,
        update_peak_network_bytes_per_second: up.bps,
        update_disc_bytes_per_second: up.bps,
        progress: stages(up.bytes, up.bytes, -1),
        overall_percent_complete: 0,
        overall_estimated_time_remaining_sec: -1,
        update_start_time: Math.floor(Date.now() / 1000),
        update_is_install: false,
        update_is_workshop: false,
        update_is_shader: false,
        update_is_prefetch_estimate: false,
        paused: false,
        throttling_suspended: false,
        lan_peer_hostname: up.to || '',
        history: [...hist],
      },
    };
  }
  if (run) {
    hist.push({ appid: run.appId, rt_sample_time: Math.floor(Date.now() / 1000), disc_bytes_per_second: run.diskBps, network_bytes_per_second: run.netBps, is_upload: false });
    if (hist.length > 130) hist.splice(0, hist.length - 130);
  }
  // Downloads held back while a game runs (Steam's "Allow downloads during gameplay", downloadPolicy.ts): Steam has
  // no state of its own for it, so the queue shows Steam's device-level Paused (the head of the queue says "Paused"
  // and Steam's Resume lifts it), not a pause of the item as if the person had paused it.
  const held = !remote && hold && !run && !up && queued.some((j) => j.state === 'queued');
  const heldOverview = held
    ? {
        remote_client_id: '0',
        update_state: 'None',
        update_state_flags: 0,
        update_appid: 0,
        update_is_upload: false,
        update_network_bytes_per_second: 0,
        update_peak_network_bytes_per_second: 0,
        update_disc_bytes_per_second: 0,
        progress: stages(0, 0, -1),
        overall_percent_complete: 0,
        overall_estimated_time_remaining_sec: -1,
        update_start_time: 0,
        update_is_install: false,
        update_is_workshop: false,
        update_is_shader: false,
        update_is_prefetch_estimate: false,
        paused: true,
        throttling_suspended: throttleSuspended(),
        lan_peer_hostname: '',
        history: [...hist],
      }
    : null;
  // The top of the queue paused by the person: Steam's own paused download (the top slot says Paused with
  // Resume). Without it Steam's idle overview (paused false) made the slot read "0% complete" with a Pause
  // button for a paused Epic item (PC2, 2026-12-15).
  const head = !remote && !run && !up && !held ? queued[0] : null;
  const pausedOverview =
    head && head.state === 'paused'
      ? {
          remote_client_id: '0',
          // Steam's "Paused" (#Downloads_State_Paused) under the game's name
          update_state: 'Paused',
          update_state_flags: 0,
          update_appid: head.appId,
          update_is_upload: false,
          update_network_bytes_per_second: 0,
          update_peak_network_bytes_per_second: 0,
          update_disc_bytes_per_second: 0,
          progress: stages(head.downloadedBytes, head.totalBytes, -1),
          // Steam's slot prints this as "n% complete"; a paused job's percent can be 0 while its bytes
          // say otherwise (PC2: slot "0% complete", footer 6%), so the bytes decide when there are any
          overall_percent_complete: head.totalBytes > 0 ? Math.min(99, Math.floor((head.downloadedBytes * 100) / head.totalBytes)) : Math.floor(head.percent || 0),
          overall_estimated_time_remaining_sec: -1,
          update_start_time: head.startedAt || 0,
          update_is_install: freshInstall(head),
          update_is_workshop: false,
          update_is_shader: false,
          update_is_prefetch_estimate: false,
          paused: true,
          throttling_suspended: throttleSuspended(),
          lan_peer_hostname: '',
          history: [...hist],
        }
      : null;
  const overview = run
    ? {
        remote_client_id: '0',
        // Steam's own states: a new install downloads ('Downloading' → "Downloading" /
        // "Installing" on disk, footer "Downloading x of y"); an update is 'Updating'.
        update_state: phaseOf(run),
        update_state_flags: 0,
        update_appid: run.appId,
        update_is_upload: false,
        update_network_bytes_per_second: run.netBps,
        update_peak_network_bytes_per_second: run.peakNetBps,
        update_disc_bytes_per_second: run.diskBps,
        progress: stages(run.downloadedBytes, run.totalBytes, run.etaSecs),
        overall_percent_complete: Math.floor(run.percent),
        overall_estimated_time_remaining_sec: run.etaSecs,
        update_start_time: run.startedAt,
        update_is_install: freshInstall(run),
        update_is_workshop: false,
        update_is_shader: false,
        update_is_prefetch_estimate: false,
        paused: false,
        // Downloads' "Suspend Download Limit" (Steam's own flag is replaced by this overview while an Epic job runs)
        throttling_suspended: throttleSuspended(),
        // Copying the build from another PC first: Steam's "Transferring game files on local
        // network from device" line, with Stop Transfer (lan.rs).
        lan_peer_hostname: run.lanPeer || '',
        history: [...hist],
      }
    : heldOverview || pausedOverview;
  return { items, overview, active: !!run };
}
/** A failed update job that started from the build installed now (so it still applies). */
export function failedOnCurrentBuild(j: any): boolean {
  const g = epicGameByName(j.appName);
  const now = g && g.lib && g.lib.installed && g.lib.installed.version;
  return !!j.fromVersion && !!now && String(now) === String(j.fromVersion);
}

/** This PC's shortcut for a game named by Epic AppName (another PC's job or upload), else 0. */
function appIdForName(appName: string): number {
  const g = appName ? epicGameByName(appName) : undefined;
  return g ? g.appId : 0;
}
function appIdOnThisPc(j: any): number {
  const id = appIdForName(j.appName);
  try {
    return id && (window as any).appStore.GetAppOverviewByAppID(id) ? id : 0;
  } catch {
    return 0;
  }
}
/** Another PC's downloads in Steam's shape, for that device in Steam's Downloads. */
const remoteHistories = new Map<string, any[]>();
export function epicDownloadsOf(device: string, jobs: any[], ups: any[]) {
  let h = remoteHistories.get(device);
  if (!h) remoteHistories.set(device, (h = []));
  return toSteam(jobs, { history: h, uploads: ups || [] });
}
/** Uploads to other PCs (epicd "lan.uploads"): Steam's Hosting line here. */
export function setUploads(list: any[]) {
  uploads = list || [];
  applyJobs(lastJobs);
}
/**
 * Install requested from another of the user's PCs ("Install on <this PC>"): into Steam's default
 * library, without a dialog, as a remote install in Steam does.
 */
export async function installHere(appName: string) {
  const g = epicGameByName(appName);
  if (!g || g.installed) return;
  const folders: any[] = (await SteamClient.InstallFolder.GetInstallFolders()).filter((f: any) => f.bIsMounted !== false);
  const def = folders.find((f) => f.bIsDefaultFolder) || folders[0];
  if (def) await startInstall(g.appId, g.appName, def);
}
/** Steam's pause / resume of all downloads, for this PC's Epic jobs. */
export function enableAllEpic(enable: boolean) {
  // Resume All also lifts a hold for a running game (Steam shows the held queue as Paused)
  if (enable && lastHold) void call('downloads.release').catch(() => {});
  for (const j of lastJobs) {
    if (!enable && (j.state === 'running' || j.state === 'queued')) void call('downloads.pause', { appId: j.appId }).catch(() => {});
    if (enable && j.state === 'paused') void call('downloads.resume', { appId: j.appId }).catch(() => {});
  }
}
/** Downloads' Stop Transfer: true when an Epic download is copying from another PC now. */
export function stopEpicTransfer(): boolean {
  if (!lastJobs.some((j) => j.state === 'running' && j.lanPeer)) return false;
  void call('lan.stopTransfer').catch(() => {});
  return true;
}

/** A job for one of the game's DLC (its AppName isn't the game's). */
function isDlcJob(j: any): boolean {
  const g = epicGame(j.appId);
  return !!g && j.appName !== g.appName;
}
/**
 * Steam's download phase for a running job (user, 2026-12-09: "like a steam native game"): Starting
 * Download until legendary knows the size; Downloading (a new install) or Updating while data comes
 * in; then Installing / Patching while legendary writes the files (Steam's "Downloading complete"
 * with "Installing files" / "Patching files"). The game page, Downloads and the footer all read it.
 */
function phaseOf(run: any): string {
  // Steam's Verify (a repair) reading the files first: Steam's "Validating".
  if (run.phase === 'validating' || ((run.kind === 'repair' || run.kind === 'verify') && !run.totalBytes)) return 'Validating';
  const fresh = freshInstall(run);
  if (!run.totalBytes && !run.lanPeer) return 'Starting';
  if (run.totalBytes && run.downloadedBytes >= run.totalBytes && !run.lanPeer) return fresh ? 'Installing' : 'Patching';
  return fresh ? 'Downloading' : 'Updating';
}

/** A new game install (Steam: "Downloading"); a DLC or an update is Steam's "Updating". */
function freshInstall(j: any): boolean {
  return j.kind === 'install' && !isDlcJob(j);
}
let lastJobs: any[] = [];
/** WEENER → Settings "Choose the Epic account when launching" (loaded from epicd's settings). */
// on by default (user, 2026-12-12: "also this on by default"); off only when turned off
let askAccountOnLaunch = true;
let skipAskFor = 0;
type ChooserOpen = (appId: number, launch: () => void, cancel?: () => void) => void;
let accountChooser: { applies: (appId: number) => boolean; open: ChooserOpen; openWindow: ChooserOpen } | null = null;
export function setAskAccountOnLaunch(v: boolean) {
  askAccountOnLaunch = v;
}
/** What the launch account choice depends on (debugging: __weener.launchGuard). */
export function launchGuardState(appId: number) {
  return { ask: askAccountOnLaunch, chooser: !!accountChooser, applies: !!accountChooser && accountChooser.applies(appId), skipAskFor };
}
export function askAccountOnLaunchEnabled(): boolean {
  return askAccountOnLaunch;
}
export function setLaunchAccountChooser(applies: (appId: number) => boolean, open: ChooserOpen, openWindow?: ChooserOpen) {
  accountChooser = { applies, open, openWindow: openWindow || open };
}
/** The launcher's own account step (a desktop shortcut or steam://rungameid link started the game,
 *  so Steam's Play didn't ask): Steam's Change account window; false when it doesn't apply here. */
export function chooseLaunchAccount(appId: number, chosen: () => void, cancelled: () => void): boolean {
  if (!accountChooser || !accountChooser.applies(appId)) return false;
  // its own window: the launch didn't start from Steam's window (user, 2026-12-12)
  accountChooser.openWindow(appId, chosen, cancelled);
  return true;
}
function loadLaunchSettings() {
  call('settings.get')
    .then((s: any) => (askAccountOnLaunch = !(s && s.askAccountOnLaunch === false)))
    .catch(() => setTimeout(loadLaunchSettings, 3000));
}

/** Games waiting for Steam's install dialog (several bought at once: one dialog each). */
const installQueue: number[] = [];
/** Launches waiting for an update to finish (app id -> Steam's own RunGame call). */
const launchAfter = new Map<number, () => any>();
/** A shortcut's Steam game id -> its app id ((appid << 32) | 0x02000000). */
function appIdOfGameId(gameid: any): number {
  try {
    const n = BigInt(String(gameid));
    return (n & 0xffffffffn) === 0x02000000n ? Number(n >> 32n) : 0;
  } catch {
    return 0;
  }
}
let lastHold = false;
/** Starts a game through Steam the way its Play button does (Steam's own call, so the shortcut, overlay and play time work). */
function launchThroughSteam(appId: number) {
  const run = () => {
    try {
      const w = window as any;
      const overview = w.appStore.GetAppOverviewByAppID(appId);
      if (!overview) return;
      if (w.appDetailsStore && w.appDetailsStore.BHasRecentlyLaunched && w.appDetailsStore.BHasRecentlyLaunched(appId)) return;
      if (w.appDetailsStore && w.appDetailsStore.MarkAppAsRecentlyLaunched) w.appDetailsStore.MarkAppAsRecentlyLaunched(appId);
      SteamClient.Apps.RunGame(overview.GetGameID(), '', -1, 100);
      if (w.SteamUIStore && w.SteamUIStore.SetRunningApp) w.SteamUIStore.SetRunningApp(appId);
    } catch (e) {
      console.warn('[weener] launch when complete', e);
    }
  };
  // The job just ended: the library still lists the old build until epicd's refresh arrives, and the run
  // guard would start another update for it. Wait for the library (20 s at most).
  const until = Date.now() + 20_000;
  const wait = () => {
    if (pendingUpdates().some((p) => p.appId === appId) && Date.now() < until) return void setTimeout(wait, 500);
    run();
  };
  setTimeout(wait, 1500);
}

function applyJobs(raw: any[], hold: boolean = lastHold) {
  // A job started without the Steam app id (any caller but Steam's own buttons) still belongs to
  // the game's shortcut: without it Steam's toast read "unknown is ready to play" (2026-12-09).
  const jobs = raw.map((j) => {
    if (j && !j.appId && j.appName) {
      const g = epicGameByName(j.appName);
      if (g) return { ...j, appId: g.appId };
    }
    return j;
  });
  // A download that just finished: Steam's own "Download Complete" toast.
  for (const j of jobs) {
    const was = lastJobs.find((x) => x.id === j.id);
    // Like Steam: only a new install (or a DLC) toasts; an update finishing doesn't (user, 2026-12-09).
    if (j.state === 'done' && was && was.state !== 'done' && j.kind === 'install') {
      // A DLC: Steam's toast names it (dlc_appid), like a Steam DLC download.
      const dlc = isDlcJob(j) ? dlcAppId(j.appName) : 0;
      setTimeout(() => emitDownloadComplete(j.appId, dlc), 500);
    }
  }
  // Downloads' "Launch when Complete": the job finished, so start the game through Steam, once.
  for (const j of jobs) {
    const was = lastJobs.find((x) => x.id === j.id);
    if (j.state !== 'done' || !was || was.state === 'done' || !j.launchWhenComplete || isDlcJob(j) || launchAfter.has(j.appId)) continue;
    if (j.kind === 'install' || j.kind === 'update') {
      void call('downloads.launchWhenComplete', { appId: 0 }).catch(() => {});
      launchThroughSteam(j.appId);
    }
  }
  // Play pressed while the game had to update first: launch it now, like Steam's
  // "launch on completion".
  for (const j of jobs) {
    const was = lastJobs.find((x) => x.id === j.id);
    const run = launchAfter.get(j.appId);
    if (!run || !was || was.state === j.state) continue;
    if (j.state === 'done' && j.kind === 'update') launchAfter.delete(j.appId), setTimeout(run, 1500);
    else if (j.state === 'error') launchAfter.delete(j.appId);
    // the update can't fit (epicd space.rs): Steam's own launch error, "Not enough disk space
    // available to update this game (<size> required)"
    else if (j.state === 'paused' && j.errorCode === DISK_FULL) launchAfter.delete(j.appId), showLaunchError(j.appId, DISK_FULL, formatSize(j.spaceNeeded || j.totalBytes || 0));
  }
  lastJobs = jobs;
  lastHold = hold;
  // "Suspend Download Limit" lasts for the download it was pressed on
  if (throttleSuspended() && !jobs.some((j) => j.state === 'running')) setThrottleSuspended(false);
  setJobs(jobs.map((j) => ({ appId: j.appId, appName: j.appName, kind: j.kind, state: j.state, percent: j.percent, fromVersion: j.fromVersion })));
  setEpicDownloads(toSteam(jobs, undefined, hold));
}

async function loadLibrary() {
  const [lib, shortcuts] = await Promise.all([call('library.list'), call('shortcuts.get')]);
  setLibrary(lib, shortcuts);
  // Pending updates come from the library: Steam's Scheduled list is built again with it (after a UI
  // reload the downloads arrived first and Fortnite's update showed nowhere; 2026-12-09).
  applyJobs(lastJobs);
}

export function startEpicInstalls() {
  loadLaunchSettings();
  setEpicAppResolver(isEpicApp);
  setEpicActions({
    pause: (appId) => call('downloads.pause', { appId }),
    // Steam's resume / "download now": a paused job continues; a scheduled update starts now.
    resume: (appId) => {
      const g = epicGame(appId);
      const job = lastJobs.find((j) => j.appId === appId && j.state !== 'done' && j.state !== 'error');
      if (!job && g && pendingUpdates().some((p) => p.appId === appId)) return call('games.update', { appName: g.appName, appId });
      return call('downloads.resume', { appId, user: true });
    },
    remove: (appId) => call('downloads.remove', { appId }),
    moveUp: (appId) => call('downloads.move', { appId, delta: -1 }),
    moveDown: (appId) => call('downloads.move', { appId, delta: 1 }),
    // Steam's drag and drop in Downloads: a scheduled update moved into Up Next is queued (and, first
    // in line with nothing downloading, starts at once, like a Steam game; user, 2026-12-09); a queued
    // download moves to its new place.
    setQueueIndex: (appId, index) => {
      const queued = lastJobs.filter((j) => j.state === 'queued' || j.state === 'running' || j.state === 'paused');
      const job = queued.find((j) => j.appId === appId);
      if (job) {
        const from = queued.indexOf(job);
        if (index !== from && index >= 0) return void call('downloads.move', { appId, delta: index - from }).catch(() => {});
        return;
      }
      const g = epicGame(appId);
      if (g && index >= 0 && pendingUpdates().some((p) => p.appId === appId)) return void call('games.update', { appName: g.appName, appId }).catch((e) => console.error('[weener] update', e));
    },
    openInstallWizard: (appids) => void openInstallWizard(appids).catch((e) => console.error('[weener] install', e)),
    setInstallFolder: (i) => void setInstallFolder(i),
    setCreateShortcuts: (desktop, menu) => {
      if (session) (session.desktop = desktop), (session.menu = menu);
    },
    continueInstall: () => void continueInstall(),
    cancelInstall,
    inInstallSession: () => !!session,
    // Downloads → "Launch when Complete": epicd keeps the flag on the game's job; the UI starts the game
    // when the job is done (applyJobs). Only a job on this PC takes it.
    launchWhenComplete: (appId) => {
      if (!appId) {
        void call('downloads.launchWhenComplete', { appId: 0 }).catch(() => {});
        return true;
      }
      if (!lastJobs.some((j) => j.appId === appId && (j.kind === 'install' || j.kind === 'update') && j.state !== 'done' && j.state !== 'error')) return false;
      void call('downloads.launchWhenComplete', { appId }).catch((e) => console.error('[weener] launch when complete', e));
      return true;
    },
    setThrottleSuspended: (suspend) => setThrottleSuspended(suspend),
    uninstall: (appids) => {
      for (const appId of appids) {
        const g = epicGame(appId);
        if (g && g.installed && !g.launcherOnly) call('games.uninstall', { appName: g.appName, appId }).catch((e) => console.error('[weener] uninstall', e));
      }
    },
  });
  // Play on an Epic game with an update waiting: Epic refuses to start an out-of-date game, so,
  // as Steam does for its own games, the update runs first and the game starts when it's done.
  setRunGameGuard((args, run) => {
    const appId = appIdOfGameId(args[0]);
    const g = appId ? epicGame(appId) : undefined;
    if (!g) return false;
    // Linux: Steam itself has a Proton set for this shortcut, so it would run weener's launcher through
    // Proton and fail. Properties → Compatibility opens instead: weener's page takes that Proton over and
    // sets Steam back to Default (compatTool.ts); Play works from then on.
    if (steamMapped.has(appId)) {
      steamMapped.delete(appId);
      console.warn(`[weener] ${g.title}: Steam had its own compatibility tool set; opening Properties → Compatibility to take it over`);
      try {
        SteamClient.Apps.OpenAppSettingsDialog(appId, 'compatibility');
      } catch {}
      return true;
    }
    // "Choose the Epic account when launching": ask first, then this launch again (with the
    // update check below) once the chosen account is active.
    if (askAccountOnLaunch && accountChooser && skipAskFor !== appId && accountChooser.applies(appId)) {
      accountChooser.open(appId, () => {
        skipAskFor = appId;
        // the launcher doesn't ask again (its own step is for shortcuts and links)
        void call('launch.asked', { appName: g.appName }).catch(() => {});
        try {
          (window as any).SteamClient.Apps.RunGame(...args);
        } finally {
          skipAskFor = 0;
        }
      });
      return true;
    }
    if (!pendingUpdates().some((p) => p.appId === appId)) return false;
    launchAfter.set(appId, run);
    // Play is the person's own request: downloads held for another running game go on
    if (lastHold) void call('downloads.release').catch(() => {});
    const job = lastJobs.find((j) => j.appId === appId && j.kind === 'update' && j.state !== 'done' && j.state !== 'error');
    if (job) {
      if (job.state === 'paused') void call('downloads.resume', { appId }).catch(() => {});
    } else void call('games.update', { appName: g.appName, appId }).catch((e) => (launchAfter.delete(appId), console.error('[weener] update', e)));
    return true;
  });
  // After a purchase or claim on Epic's store in Steam's browser (storepage.rs): Steam's install
  // dialog for each new game, one after another, once Steam's library has its shortcut.
  on('store.installPurchased', (e: any) => {
    const names: string[] = (e && e.appNames) || [];
    const until = Date.now() + 120000;
    const wait = setInterval(() => {
      const ready = names.map((n) => allEpicGames().find((g) => g.appName === n)).filter((g): g is NonNullable<typeof g> => !!g && !!g.appId && !g.installed);
      if (ready.length < names.length && Date.now() < until) return;
      clearInterval(wait);
      for (const g of ready) if (!installQueue.includes(g.appId)) installQueue.push(g.appId);
    }, 1000);
  });
  setInterval(() => {
    if (session || !installQueue.length) return;
    const appId = installQueue.shift()!;
    void openInstallWizard([appId]).catch((err) => console.error('[weener] install', err));
  }, 1000);
  on('downloads.state', (s) => applyJobs(s.jobs || [], !!s.hold));
  // Uninstall from Windows' Installed apps (epicd winapps.rs): Steam's own confirm, as Steam's
  // steam://uninstall/<id> shows it for its games.
  on('games.confirmUninstall', (e: any) => {
    const appId = Number(e && e.appId);
    if (appId && isEpicApp(appId) && !showConfirmUninstall([appId])) console.warn('[weener] no uninstall confirm to show');
  });
  // Library changes can add pending updates: show them in Steam's Scheduled list.
  on('library.changed', () => setTimeout(() => applyJobs(lastJobs), 1500));
  startEpicUpdates((appName) => lastJobs.some((j) => j.appName === appName && j.state !== 'done' && j.state !== 'error'));
  on('library.changed', () => void loadLibrary());
  on('shortcuts.changed', () => void loadLibrary());
  void loadLibrary();
  void call('downloads.state').then((s) => applyJobs(s.jobs || [], !!s.hold));
  startDownloadPolicy();
}

export { loadLibrary };
