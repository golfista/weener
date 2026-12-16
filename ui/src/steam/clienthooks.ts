// Hooks on SteamClient's native API, installed at document start, before Steam's UI registers.
//
// This is how Epic downloads and installs become Steam-native: Steam's own stores receive
// their data through `SteamClient.<ns>.RegisterFor…` callbacks, and act through
// `SteamClient.<ns>.<Action>(appid)`. weener wraps those so Steam's real Downloads page,
// footer bar and install dialog are fed Epic data merged with Steam's own, and Steam's own
// buttons (pause, resume, remove, install…) are routed to epicd when the app is an Epic game.
//
// Some Register… functions accept only one listener, so weener never registers extra native
// listeners: every wrapper forwards Steam's own registration and observes through it.

type Fn = (...a: any[]) => any;

export const trace: { t: number; ns: string; fn: string; data: any }[] = [];
function note(ns: string, fn: string, data: any) {
  try {
    trace.push({ t: Date.now(), ns, fn, data: JSON.parse(JSON.stringify(data)) });
  } catch {
    trace.push({ t: Date.now(), ns, fn, data: String(data) });
  }
  if (trace.length > 80) trace.shift();
}

function sc(): any {
  return (window as any).SteamClient;
}

/** Replaces SteamClient[ns][name] with make(original). Returns false if not available. */
function wrap(ns: string, name: string, make: (orig: Fn) => Fn): boolean {
  const obj = sc() && sc()[ns];
  if (!obj || typeof obj[name] !== 'function' || obj[name].__weener) return false;
  const orig = obj[name].bind(obj);
  const w: any = make(orig);
  w.__weener = true;
  obj[name] = w;
  return true;
}

// ---- Downloads -----------------------------------------------------------------------------

export interface EpicDownloads {
  /** DownloadItem-shaped entries for Epic jobs (appid = the game's Steam shortcut appid). */
  items: any[];
  /** DownloadOverview-shaped data for the active Epic job, or null. */
  overview: any | null;
  active: boolean;
}

let steamItems: any[] = [];
/** Steam's download lists by device, and whether its last call for that device said downloading. */
const steamGroups = new Map<string, any>();
const steamGroupBusy = new Map<string, boolean>();
let steamDownloading = false;
// Steam's overviews, one per device (remote_client_id "0" = this PC; other ids are the user's
// other computers, shown in "Managing downloads for"). Epic jobs only touch this PC's.
const steamOverviews = new Map<string, any>();
const localSteamOverview = () => steamOverviews.get('0');
let lastEpicOverview: any = null;
let epic: EpicDownloads = { items: [], overview: null, active: false };
const itemListeners = new Set<Fn>();
const overviewListeners = new Set<Fn>();

/** Epic downloads of the user's other weener PCs, by Steam device id (epic/lan.ts). */
const remoteEpic = new Map<string, EpicDownloads>();
/** The other devices Steam knows itself, and weener PCs it doesn't ({remote_client_id, remote_client_name}). */
let steamRemoteClients: any[] = [];
let extraRemoteClients: any[] = [];
const remoteClientListeners = new Set<Fn>();
function mergedRemoteClients() {
  return [...steamRemoteClients, ...extraRemoteClients.filter((x) => !steamRemoteClients.some((s) => String(s.remote_client_id) === String(x.remote_client_id)))];
}
/** The other devices Steam lists itself (Downloads → Change Device). */
export function steamRemoteDevices(): { id: string; name: string }[] {
  // Steam's connected devices (Downloads' list), and the devices Steam lists on its games
  // (per_client_data, looked up once a minute): the Downloads list can leave a PC out that Steam
  // still streams from (the second PC, 2026-12-16: weener gave it its own id, so Stream from it
  // started nothing).
  const connected = steamRemoteClients.map((c) => ({ id: String(c.remote_client_id), name: String(c.remote_client_name || '') }));
  if (Date.now() - devicesFromAppsAt > 60000) {
    devicesFromAppsAt = Date.now();
    const seen = new Map<string, string>();
    try {
      for (const o of (window as any).appStore.allApps || []) for (const c of o.per_client_data || []) if (String(c.clientid) !== '0' && c.client_name) seen.set(String(c.clientid), String(c.client_name));
    } catch {}
    devicesFromApps = [...seen].map(([id, name]) => ({ id, name }));
  }
  return [...connected, ...devicesFromApps.filter((d) => !connected.some((c) => c.id === d.id))];
}
let devicesFromApps: { id: string; name: string }[] = [];
let devicesFromAppsAt = 0;
/** weener PCs Steam doesn't list itself: added to Steam's device list. */
export function setExtraRemoteClients(list: { id: string; name: string }[]) {
  const next = list.map((d) => ({ remote_client_id: d.id, remote_client_name: d.name }));
  if (JSON.stringify(next) === JSON.stringify(extraRemoteClients)) return;
  const gone = extraRemoteClients.filter((x) => !next.some((n) => n.remote_client_id === x.remote_client_id));
  extraRemoteClients = next;
  for (const g of gone) remoteEpic.delete(String(g.remote_client_id));
  // Steam's store keeps a device only once it has both its overview and its item list.
  for (const d of next) pushRemote(d.remote_client_id);
  remoteClientListeners.forEach((cb) => cb(mergedRemoteClients()));
}
/** Another device's Epic downloads (its jobs in Steam's shape, under that device's id). */
export function setRemoteEpicDownloads(clientId: string, next: EpicDownloads | null) {
  if (next) remoteEpic.set(clientId, next);
  else remoteEpic.delete(clientId);
  pushRemote(clientId);
}
function pushRemote(clientId: string) {
  itemListeners.forEach((cb) => cb(steamDownloading || epic.active, mergedItems()));
  const ov = overviewFor(clientId);
  if (ov) overviewListeners.forEach((cb) => cb(ov));
}
const isWeenerOnlyDevice = (id: string) => extraRemoteClients.some((x) => String(x.remote_client_id) === id) && !steamRemoteClients.some((s) => String(s.remote_client_id) === id);

/**
 * Steam's item data is grouped per device: `[{ remote_client_id: "0", item_data: [...] }, …]`
 * ("0" = this PC). Epic items join their device's group.
 */
function mergedItems() {
  const extra: [string, any[]][] = [['0', epic.items]];
  for (const [id, d] of remoteEpic) extra.push([id, d.items]);
  for (const x of extraRemoteClients) if (!remoteEpic.has(String(x.remote_client_id))) extra.push([String(x.remote_client_id), []]);
  if (extra.every(([id, items]) => !items.length && !isWeenerOnlyDevice(id))) return steamItems;
  const groups = steamItems.map((g: any) => ({ ...g }));
  for (const [id, items] of extra) {
    if (!items.length && !isWeenerOnlyDevice(id)) continue;
    let group = groups.find((g: any) => String(g.remote_client_id) === id);
    if (!group) {
      group = { remote_client_id: id, item_data: [] };
      if (id === '0') groups.unshift(group);
      else groups.push(group);
    }
    group.item_data = [...(group.item_data || []), ...items];
  }
  return groups;
}
const IDLE = { update_state: 'None', update_appid: 0, update_is_install: false, update_is_upload: false, update_network_bytes_per_second: 0, update_disc_bytes_per_second: 0, overall_percent_complete: 0, overall_estimated_time_remaining_sec: 0, lan_peer_hostname: '' };
/** The overview Steam gets for a device: this PC's (mergedOverview) or another device's. */
function overviewFor(id: string) {
  if (id === '0') return mergedOverview();
  const steam = steamOverviews.get(id);
  const ep = remoteEpic.get(id);
  const steamBusy = steam && steam.update_state && steam.update_state !== 'None';
  const base = steam || { ...(localSteamOverview() || {}), ...IDLE, history: [] };
  if (ep && ep.overview && !steamBusy) return { ...base, ...ep.overview, remote_client_id: id };
  if (steam) return steam;
  return isWeenerOnlyDevice(id) ? { ...base, remote_client_id: id } : null;
}
/** This PC's overview: Steam's, with the running Epic job when Steam itself is idle. */
function mergedOverview() {
  const local = localSteamOverview();
  const steamBusy = local && local.update_state && local.update_state !== 'None';
  if (epic.overview && !steamBusy) {
    // Keep Steam's own settings (throttle, auto-update window); the graph history is Steam's
    // samples followed by Epic's.
    const history = [...((local && local.history) || []), ...(epic.overview.history || [])].slice(-130);
    lastEpicOverview = { ...(local || {}), ...epic.overview, history };
    return lastEpicOverview;
  }
  if (local) return local;
  // Steam hasn't reported this PC yet: after an Epic job, tell Steam this PC is idle again,
  // or its footer and Downloads page keep showing the finished job.
  return lastEpicOverview
    ? {
        ...lastEpicOverview,
        update_state: 'None',
        update_appid: 0,
        update_is_install: false,
        update_network_bytes_per_second: 0,
        update_disc_bytes_per_second: 0,
        overall_percent_complete: 0,
        overall_estimated_time_remaining_sec: 0,
        paused: false,
        throttling_suspended: false,
      }
    : null;
}

// Steam rebuilds its whole downloads store on each call (18-53 ms, performance review 2026-12-15):
// an unchanged list isn't sent again, and changes reach Steam at most about once a second (Steam's
// own downloads update its page once a second).
let lastDownloadsJson = '';
let lastDownloadsAt = 0;
let downloadsTimer: any = null;
function flushEpicDownloads() {
  downloadsTimer = null;
  lastDownloadsAt = Date.now();
  itemListeners.forEach((cb) => cb(steamDownloading || epic.active, mergedItems()));
  const ov = mergedOverview();
  if (ov) overviewListeners.forEach((cb) => cb(ov));
}
export function setEpicDownloads(next: EpicDownloads) {
  let json = '';
  try {
    json = JSON.stringify(next);
  } catch {}
  if (json && json === lastDownloadsJson) return;
  lastDownloadsJson = json;
  epic = next;
  const wait = 900 - (Date.now() - lastDownloadsAt);
  if (wait > 0) {
    if (!downloadsTimer) downloadsTimer = setTimeout(flushEpicDownloads, wait);
    return;
  }
  flushEpicDownloads();
}

// ---- Routing: which app ids are Epic games -----------------------------------------------

let isEpicApp: (appid: number) => boolean = () => false;
export function setEpicAppResolver(fn: (appid: number) => boolean) {
  isEpicApp = fn;
}

export interface EpicActions {
  pause(appid: number): void;
  resume(appid: number): void;
  remove(appid: number): void;
  moveUp(appid: number): void;
  moveDown(appid: number): void;
  setQueueIndex(appid: number, index: number): void;
  openInstallWizard(appids: number[]): void;
  setInstallFolder(index: number): void;
  setCreateShortcuts(desktop: boolean, startMenu: boolean): void;
  continueInstall(): void;
  cancelInstall(): void;
  /** Steam's uninstall dialog confirmed (OpenUninstallWizard) for these Epic games. */
  uninstall(appids: number[]): void;
  /** True while weener is running an install dialog session (Steam's dialog, Epic data). */
  inInstallSession(): boolean;
  /**
   * Downloads' "Launch when Complete" (`SetLaunchOnUpdateComplete(appid | 0)`): 0 clears; an app id
   * is taken (true) when a local Epic job of that game exists.
   */
  launchWhenComplete(appid: number): boolean;
  /** Downloads' "Suspend Download Limit" pressed (this PC): Epic downloads stop being paced. */
  setThrottleSuspended(suspend: boolean): void;
}
let actions: EpicActions | null = null;
export function setEpicActions(a: EpicActions) {
  actions = a;
}

/**
 * Steam's device id on its download and install calls ("0" = this PC; others are the user's other
 * PCs: Downloads → Change Device, "Install on <device>"). An Epic game has the same app id on every
 * weener PC (preset ids, §10), so a call for another device must never act here: it goes to that
 * device's weener over the local network (epic/lan.ts) or nowhere.
 */
export interface RemoteDevices {
  /** True when this Steam device id is a weener PC weener can reach. */
  has(clientId: string): boolean;
  /** Runs a Steam action for an Epic game on that device. */
  act(clientId: string, action: string, appid: number, extra?: any): void;
}
let remote: RemoteDevices | null = null;
export function setRemoteDevices(r: RemoteDevices) {
  remote = r;
}
function isRemote(clientId: any): boolean {
  return clientId != null && clientId !== '' && String(clientId) !== '0';
}
/** This PC's Epic side of Steam's device-wide download calls. */
export interface LanHooks {
  /** Steam's pause / resume of all downloads (EnableAllDownloads). */
  enableAll(enable: boolean): void;
  /** Downloads' "Stop Transfer": true when an Epic local-network transfer was running. */
  stopTransfer(suspend: boolean): boolean;
}
let lanHooks: LanHooks | null = null;
export function setLanHooks(h: LanHooks) {
  lanHooks = h;
}
/** An Epic action Steam meant for another device: sent there when weener reaches it, else dropped. */
function toRemote(clientId: any, action: string, appid: number, extra?: any) {
  const id = String(clientId);
  if (remote && remote.has(id)) remote.act(id, action, appid, extra);
  else note('Remote', 'dropped', [id, action, appid]);
}

// ---- Properties pages: per-app settings and game actions (verify) ---------------------------

export interface EpicAppCalls {
  setLaunchOptions(appid: number, value: string): void;
  toggleCloud(appid: number): void;
  setAutoUpdate(appid: number, value: number): void;
  setBackgroundDownloads(appid: number, value: number): void;
  /** Starts "verify integrity" (epicd repair) and returns Steam's game-action handle. */
  verify(appid: number): Promise<{ nGameActionID: number }>;
  /** Details for a weener game action, or null if the id isn't weener's. */
  actionDetails(actionId: number): any | null;
  /** Steam's Storage "Move": move the Epic game to the library folder with this index. */
  move(appid: number, folderIndex: number): Promise<number>;
  /** True while an Epic move runs or waits. */
  moveActive(): boolean;
}
let appCalls: EpicAppCalls | null = null;
export function setEpicAppCalls(c: EpicAppCalls) {
  appCalls = c;
}

const moveListeners = new Set<Fn>();
/** A Steam game being moved right now (from Steam's own move progress; eError 20 = still moving). */
let steamMoving: { appid: number; at: number } | null = null;
/** True while Steam itself moves one of its games (a stale report counts for 30 s at most). */
export function steamMoveActive(): boolean {
  return !!steamMoving && Date.now() - steamMoving.at < 30_000;
}
/** Reports an Epic move to Steam's move dialog (eError 20 = moving, 0 = done, other = failed; flProgress 0-100 like Steam's). */
export function emitMoveProgress(p: { appid: number; eError: number; flProgress?: number; strBytesProcessed?: string; strBytesToProcess?: string; strTotalBytesWritten?: string }) {
  moveListeners.forEach((cb) => cb(p));
}

/** weener's launch actions for Epic games (epicd's launch steps shown as Steam's own). */
export interface EpicLaunchActions {
  /** The running weener launch action for this game id (appid or 64-bit gameid), or 0. */
  forApp(gameid: string): number;
  /** Game-action details for a weener launch action id, or null. */
  details(actionId: number): any | null;
  /** Cancels a weener launch action; false if the id isn't weener's. */
  cancel(actionId: number): boolean;
  /** Steam's answer to a user request on a weener launch action (e.g. 'IgnoreCloud'); false if not weener's. */
  choose(actionId: number, choice: string): boolean;
  /** Steam's STOP for a running Epic game: true if weener handles it (`terminate` = Steam's). */
  stop(gameid: string, terminate: () => void): boolean;
}
/**
 * Sees Steam's RunGame(gameid, …) first: returns true when it took the launch over (e.g. an
 * Epic game that must update first); `run` launches it the normal way later.
 */
const overviewChangeListeners = new Set<() => void>();
/**
 * Runs after each of Steam's app overview updates. Steam's app store registers for them at boot
 * (before weener's hooks), then tells the collection store (OnAppOverviewChange(apps, removed),
 * called by name), so that call on Steam's collection store instance is where weener hears it.
 */
export function onAppOverviewChanges(fn: () => void) {
  overviewChangeListeners.add(fn);
  installOverviewChangeHook();
}
const overviewBeforeListeners = new Set<(apps: any[]) => void>();
/** Sees the overviews of each update before Steam's collections do (same call, synchronously). */
export function beforeAppOverviewChanges(fn: (apps: any[]) => void) {
  overviewBeforeListeners.add(fn);
  installOverviewChangeHook();
}
function installOverviewChangeHook() {
  const cs = (window as any).collectionStore;
  if (!cs || typeof cs.OnAppOverviewChange !== 'function') {
    setTimeout(installOverviewChangeHook, 1000);
    return;
  }
  if (cs.__weenerOverviewHook) return;
  cs.__weenerOverviewHook = true;
  const orig = cs.OnAppOverviewChange;
  // Steam sends many app updates in a row (hundreds at start-up): weener's listeners run once per
  // burst, not once per update.
  let pending = false;
  cs.OnAppOverviewChange = function (this: any, ...a: any[]) {
    if (Array.isArray(a[0]))
      for (const l of overviewBeforeListeners) {
        try {
          l(a[0]);
        } catch {}
      }
    const r = orig.apply(this, a);
    if (!pending) {
      pending = true;
      setTimeout(() => {
        pending = false;
        for (const l of overviewChangeListeners) {
          try {
            l();
          } catch {}
        }
      }, 100);
    }
    return r;
  };
}

let runGameGuard: ((args: any[], run: () => any) => boolean) | null = null;
export function setRunGameGuard(fn: (args: any[], run: () => any) => boolean) {
  runGameGuard = fn;
}

let launchActions: EpicLaunchActions | null = null;
export function setEpicLaunchActions(a: EpicLaunchActions) {
  launchActions = a;
}
// Steam's client notifications (toasts): (notificationId, eType, protobuf bytes).
const notificationListeners = new Set<Fn>();
let nextNotification = 0x70000000;
function varint(n: number): number[] {
  const out: number[] = [];
  let v = n >>> 0;
  while (v > 0x7f) {
    out.push((v & 0x7f) | 0x80);
    v >>>= 7;
  }
  out.push(v);
  return out;
}
/**
 * Steam's "Download Complete" toast for an app (Steam's own notification: type 1,
 * CClientNotificationDownloadCompleted { appid = 1, dlc_appid = 2 }, as its TestDownloadComplete
 * sends it).
 */
export function emitDownloadComplete(appid: number, dlcAppid = 0) {
  const bytes = new Uint8Array([0x08, ...varint(appid), 0x10, ...varint(dlcAppid)]);
  notificationListeners.forEach((cb) => {
    try {
      cb(nextNotification++, 1, bytes);
    } catch (e) {
      console.warn('[weener] download-complete toast', e);
    }
  });
}
let dlcToggle: ((appid: number, dlcAppid: number, enabled: boolean) => boolean) | null = null;
/** Handles Steam's DLC checkbox for Epic DLC; returns false for Steam's own DLC. */
export function setEpicDlcToggle(fn: (appid: number, dlcAppid: number, enabled: boolean) => boolean) {
  dlcToggle = fn;
}
/**
 * Steam's "Friend Message" toast (notification type 8, CClientNotificationFriendMessage
 * { tag = 1, steamid = 2, title = 3, body = 4, icon = 5 }), for an Epic friend's message.
 */
export function emitFriendMessage(title: string, body: string, icon = '', tag = '', steamid = '') {
  const enc = new TextEncoder();
  const field = (n: number, v: string) => {
    const b = enc.encode(v);
    return [(n << 3) | 2, ...varint(b.length), ...b];
  };
  const bytes = new Uint8Array([...field(1, tag || 'weener-epic'), ...field(2, steamid), ...field(3, title), ...field(4, body), ...(icon ? field(5, icon) : [])]);
  notificationListeners.forEach((cb) => {
    try {
      cb(nextNotification++, 8, bytes);
    } catch (e) {
      console.warn('[weener] friend-message toast', e);
    }
  });
}
/** Steam's own "Cloud Sync Failure" notification (type 15, { appid }). */
export function emitCloudSyncFailure(appid: number) {
  const bytes = new Uint8Array([0x08, ...varint(appid >>> 0)]);
  notificationListeners.forEach((cb) => {
    try {
      cb(nextNotification++, 15, bytes);
    } catch (e) {
      console.warn('[weener] cloud-failure toast', e);
    }
  });
}
/** Steam's own "Friend Invite Rollup" notification (type 10, { new_invite_count = 1 }). */
export function emitFriendInviteRollup(count: number) {
  const bytes = new Uint8Array([0x08, ...varint(Math.max(1, count))]);
  notificationListeners.forEach((cb) => {
    try {
      cb(nextNotification++, 10, bytes);
    } catch (e) {
      console.warn('[weener] friend-invite toast', e);
    }
  });
}
const actionStartListeners = new Set<Fn>();
/** Starts a weener game action in Steam's listeners, as the client does. */
export function emitGameActionStart(actionId: number, gameid: string, actionName: string, launchSource = 100) {
  actionStartListeners.forEach((cb) => cb(actionId, gameid, actionName, launchSource));
}
/** A task change with Steam's full arguments (action id, game id, action name, task, details). */
export function emitGameActionTaskFor(actionId: number, gameid: string, actionName: string, task: string, details = '') {
  actionTaskListeners.forEach((cb) => cb(actionId, gameid, actionName, task, details));
}
const actionTaskListeners = new Set<Fn>();
const actionUserRequestListeners = new Set<Fn>();
/** Raises Steam's user request for a weener launch action (Steam shows its own dialog). */
export function emitGameActionUserRequest(actionId: number, gameid: string, actionName: string, request: string, details: string) {
  actionUserRequestListeners.forEach((cb) => cb(actionId, gameid, actionName, request, details));
}
const actionShowErrorListeners = new Set<Fn>();
/**
 * Raises Steam's launch error for a weener game action, as the client does: `error` "AppError_<n>"
 * (Steam's EAppUpdateError) opens Steam's own launch error dialog with `details` (e.g. 12 "Not
 * enough disk space available to update this game (%1$s required)").
 */
export function emitGameActionShowError(actionId: number, gameid: string, actionName: string, error: string, details: string) {
  actionShowErrorListeners.forEach((cb) => cb(actionId, gameid, actionName, error, details));
}
const actionEndListeners = new Set<Fn>();
/** Reports a weener game action's task to Steam, as the client does (`Completed`, `Failed`…). */
export function emitGameActionTask(actionId: number, appid: number, task: string, files = '0') {
  actionTaskListeners.forEach((cb) => cb(actionId, String(appid), String(appid), task, files));
}
/**
 * Epic agreements for Steam's license dialog during an Epic launch (epic/launching.ts): `load`
 * answers Steam's LoadEula for an Epic launch waiting on agreements (else null: Steam's own),
 * `accept` takes Steam's MarkEulaAccepted for one of them (true = handled).
 */
let eulaProvider: { load(appid: number): Promise<any[]> | null; accept(appid: number, id: string, version: number): boolean } | null = null;
export function setEulaProvider(p: typeof eulaProvider) {
  eulaProvider = p;
}
/** A weener launch's choices for Steam's "choose how to launch" dialog (else null: Steam's own). */
let launchChoiceProvider: ((appid: number) => Promise<any[]> | null) | null = null;
export function setLaunchChoiceProvider(p: typeof launchChoiceProvider) {
  launchChoiceProvider = p;
}
/** Epic play time in minutes for an Epic game's app id (library/sync.ts), for GetPlaytime. */
let playtimeProvider: (appId: number) => number | undefined = () => undefined;
export function setPlaytimeProvider(fn: (appId: number) => number | undefined) {
  playtimeProvider = fn;
}

export function emitGameActionEnd(actionId: number) {
  actionEndListeners.forEach((cb) => cb(actionId));
}

// ---- Storage: Epic games on Steam's library drives ------------------------------------------

export interface EpicStorageApp {
  appId: number;
  title: string;
  path: string;
  size: number;
  lastPlayed: number;
}
let storageApps: () => EpicStorageApp[] = () => [];
export function setEpicStorageApps(fn: () => EpicStorageApp[]) {
  storageApps = fn;
}

/** The library folder holding `path`, or else the one on the same drive. */
export function folderForPath(folders: any[], path: string): any | undefined {
  const norm = (s: string) => String(s || '').toLowerCase().replace(/\//g, '\\').replace(/\\+$/, '');
  const p = norm(path);
  return folders.find((f) => p.startsWith(norm(f.strFolderPath) + '\\')) || folders.find((f) => norm(f.strFolderPath).slice(0, 2) === p.slice(0, 2));
}

const folderListeners = new Set<Fn>();
/** Tells Steam's folder views (Settings → Storage) to reload, e.g. when an Epic uninstall starts. */
export function notifyFoldersChanged() {
  folderListeners.forEach((cb) => cb());
}

/**
 * Steam's folder list with installed Epic games added to the drive they're on. Steam's Storage
 * page and install dialog read this: it never throws (§3.5); on any problem Steam's own list is
 * returned unchanged (a game without a title made it reject, second-PC tester 2026-12-09).
 */
function withEpicApps(folders: any): any {
  if (!Array.isArray(folders)) return folders;
  try {
    const out = folders.map((f: any) => ({ ...f, vecApps: [...(f.vecApps || [])] }));
    for (const a of storageApps()) {
      if (!a || typeof a.appId !== 'number' || !a.path) continue;
      const f = folderForPath(out, a.path);
      if (!f || f.vecApps.some((x: any) => x.nAppID === a.appId)) continue;
      const title = String(a.title || '');
      const size = Number(a.size) || 0;
      f.vecApps.push({ nAppID: a.appId, strAppName: title, strSortAs: title.toLowerCase(), rtLastPlayed: a.lastPlayed || 0, nUsedSize: size, nAppSize: size, nDLCSize: 0, nWorkshopSize: 0, nStagedSize: 0, nShaderSize: 0 });
      f.nAppSize = (f.nAppSize || 0) + size;
      f.nUsedSize = (f.nUsedSize || 0) + size;
    }
    return out;
  } catch (e) {
    console.warn('[weener] storage list', e);
    return folders;
  }
}

// ---- Install wizard ------------------------------------------------------------------------

const wizardListeners = new Set<Fn>();
/** Sends an InstallMgrInfo to Steam's install dialog (as the Steam client would). */
export function showInstallWizard(info: any) {
  wizardListeners.forEach((cb) => cb(info));
}

const confirmUninstallListeners = new Set<Fn>();
/**
 * Steam's own uninstall confirm for apps, as the Steam client raises it for steam://uninstall/<id>
 * (`RegisterForShowConfirmUninstall(appids, bConfirmPassword)`; it ignores that link for a shortcut).
 * Its OK calls Installs.OpenUninstallWizard, which weener routes to epicd for Epic games.
 */
export function showConfirmUninstall(appIds: number[]): boolean {
  confirmUninstallListeners.forEach((cb) => cb(appIds, false));
  return confirmUninstallListeners.size > 0;
}

export function installClientHooks(): string[] {
  const done: string[] = [];
  const ok = (n: string, r: boolean) => r && done.push(n);

  ok('Downloads.RegisterForDownloadItems', wrap('Downloads', 'RegisterForDownloadItems', (orig) => (cb: Fn) => {
    itemListeners.add(cb);
    note('Downloads', 'RegisterForDownloadItems', itemListeners.size);
    const reg = orig((isDownloading: boolean, items: any[]) => {
      if (!(window as any).__weenerQuiet) note('Downloads', 'DownloadItems', { isDownloading, n: (items || []).length, sample: (items || [])[0] });
      // Steam reports each device in its own call (this PC, then another of the user's devices):
      // keep every device's list, replacing only the ones in this call. Replacing the whole list
      // dropped this PC's own download, and Steam's Downloads page then drew no "Downloading data"
      // or bars for a Steam game (second-PC tester, 2026-12-11).
      const list: any[] = items || [];
      if (!list.length) steamGroups.clear();
      for (const g of list) {
        const id = String(g && g.remote_client_id != null ? g.remote_client_id : '0');
        steamGroups.set(id, g);
        steamGroupBusy.set(id, isDownloading);
      }
      steamItems = [...steamGroups.values()];
      // this PC's own flag (another device downloading doesn't make this PC busy)
      steamDownloading = steamGroupBusy.get('0') === true;
      cb(isDownloading || epic.active, mergedItems());
    });
    return { unregister: () => (itemListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));
  ok('Downloads.RegisterForDownloadOverview', wrap('Downloads', 'RegisterForDownloadOverview', (orig) => (cb: Fn) => {
    overviewListeners.add(cb);
    note('Downloads', 'RegisterForDownloadOverview', overviewListeners.size);
    const reg = orig((overview: any) => {
      if (!(window as any).__weenerQuiet) note('Downloads', 'DownloadOverview', overview);
      const id = String(overview && overview.remote_client_id != null ? overview.remote_client_id : '0');
      steamOverviews.set(id, overview);
      // Another device's overview carries that device's Epic download when Steam is idle there.
      cb(overviewFor(id) || overview);
    });
    return { unregister: () => (overviewListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));

  const routed: [string, keyof EpicActions][] = [
    ['PauseAppUpdate', 'pause'],
    ['ResumeAppUpdate', 'resume'],
    ['RemoveFromDownloadList', 'remove'],
    ['MoveAppUpdateUp', 'moveUp'],
    ['MoveAppUpdateDown', 'moveDown'],
  ];
  // Steam passes the device it is showing as the last argument (Downloads → Change Device).
  for (const [fn, act] of routed) {
    ok(`Downloads.${fn}`, wrap('Downloads', fn, (orig) => (appid: number, ...rest: any[]) => {
      if (isEpicApp(appid) && isRemote(rest[0])) return toRemote(rest[0], act, appid);
      if (actions && isEpicApp(appid)) return (actions[act] as Fn)(appid);
      return orig(appid, ...rest);
    }));
  }
  ok('Downloads.SetQueueIndex', wrap('Downloads', 'SetQueueIndex', (orig) => (appid: number, index: number, ...rest: any[]) => {
    if (isEpicApp(appid) && isRemote(rest[0])) return toRemote(rest[0], 'setQueueIndex', appid, index);
    if (actions && isEpicApp(appid)) return actions.setQueueIndex(appid, index);
    return orig(appid, index, ...rest);
  }));
  // "Download now" on a scheduled item of another device.
  ok('Downloads.QueueAppUpdate', wrap('Downloads', 'QueueAppUpdate', (orig) => (appid: number, ...rest: any[]) => {
    if (isEpicApp(appid) && isRemote(rest[0])) return toRemote(rest[0], 'resume', appid);
    if (actions && isEpicApp(appid)) return actions.resume(appid);
    return orig(appid, ...rest);
  }));
  // Pause / resume all downloads of a device: Steam's own call, plus that device's Epic downloads.
  ok('Downloads.EnableAllDownloads', wrap('Downloads', 'EnableAllDownloads', (orig) => (enable: boolean, ...rest: any[]) => {
    if (isRemote(rest[0]) && remote && remote.has(String(rest[0]))) remote.act(String(rest[0]), 'enableAll', 0, !!enable);
    else if (!isRemote(rest[0]) && lanHooks) lanHooks.enableAll(!!enable);
    return orig(enable, ...rest);
  }));
  // Downloads → an item's "Launch when Complete" calls SetLaunchOnUpdateComplete(flag ? 0 : appid): 0 clears
  // (read from Steam's Downloads chunk, 2026-12-15). Steam keeps one such game at a time (inferred from the
  // single argument), so the Epic side keeps one too: an Epic game's job takes it and clears Steam's, a Steam
  // game's call clears Epic's. The call carries no device id, so Epic acts only for a job on this PC.
  ok('Downloads.SetLaunchOnUpdateComplete', wrap('Downloads', 'SetLaunchOnUpdateComplete', (orig) => (appid: number, ...rest: any[]) => {
    try {
      if (actions) {
        const id = Number(appid) || 0;
        if (id && isEpicApp(id) && actions.launchWhenComplete(id)) return orig(0, ...rest);
        if (!id || !isEpicApp(id)) actions.launchWhenComplete(0);
      }
    } catch (e) {
      console.warn('[weener] launch when complete', e);
    }
    return orig(appid, ...rest);
  }));
  // Downloads → "Suspend Download Limit" (SuspendDownloadThrottling(suspend, device)): Steam does its own part;
  // this PC's Epic downloads stop being paced while it is on.
  ok('Downloads.SuspendDownloadThrottling', wrap('Downloads', 'SuspendDownloadThrottling', (orig) => (suspend: boolean, ...rest: any[]) => {
    try {
      if (!isRemote(rest[0]) && actions) actions.setThrottleSuspended(!!suspend);
    } catch (e) {
      console.warn('[weener] suspend download limit', e);
    }
    return orig(suspend, ...rest);
  }));
  // Downloads' "Stop Transfer": the rest of the download comes from the Internet.
  ok('Downloads.SuspendLanPeerContent', wrap('Downloads', 'SuspendLanPeerContent', (orig) => (suspend: boolean, ...rest: any[]) => {
    if (isRemote(rest[0]) && remote && remote.has(String(rest[0]))) remote.act(String(rest[0]), 'stopTransfer', 0, !!suspend);
    else if (!isRemote(rest[0]) && lanHooks && lanHooks.stopTransfer(!!suspend)) return;
    return orig(suspend, ...rest);
  }));
  // The other devices Steam knows (Downloads → Change Device): weener's PCs that Steam doesn't
  // list itself are added, so their Epic downloads can be managed from here.
  ok('Downloads.RegisterForRemoteClientsConnected', wrap('Downloads', 'RegisterForRemoteClientsConnected', (orig) => (cb: Fn) => {
    remoteClientListeners.add(cb);
    const reg = orig((clients: any[]) => {
      steamRemoteClients = clients || [];
      cb(mergedRemoteClients());
    });
    if (extraRemoteClients.length) cb(mergedRemoteClients());
    return { unregister: () => (remoteClientListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));

  ok('Installs.RegisterForShowInstallWizard', wrap('Installs', 'RegisterForShowInstallWizard', (orig) => (cb: Fn) => {
    wizardListeners.add(cb);
    const reg = orig((info: any) => {
      note('Installs', 'ShowInstallWizard', info);
      if (actions && actions.inInstallSession()) return; // Epic session owns the dialog
      cb(info);
    });
    return { unregister: () => (wizardListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));
  ok('Installs.RegisterForShowConfirmUninstall', wrap('Installs', 'RegisterForShowConfirmUninstall', (orig) => (cb: Fn) => {
    confirmUninstallListeners.add(cb);
    const reg = orig(cb);
    return { unregister: () => (confirmUninstallListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));
  ok('Installs.OpenInstallWizard', wrap('Installs', 'OpenInstallWizard', (orig) => (appids: number[], ...rest: any[]) => {
    // Steam passes more than the app list (a second argument since late 2026): always pass
    // every argument through, or Steam's own installs fail ("requires 2 arguments").
    note('Installs', 'OpenInstallWizard', [appids, ...rest]);
    // "Install on <device>": the install runs on that device.
    if (appids && appids.length && appids.every((a) => isEpicApp(a)) && isRemote(rest[0])) return void appids.forEach((a) => toRemote(rest[0], 'install', a));
    if (actions && appids && appids.length && appids.every((a) => isEpicApp(a))) return actions.openInstallWizard(appids);
    return orig(appids, ...rest);
  }));
  // Properties pages for Epic games: settings go to epicd, never to the shortcut (whose launch
  // options are weener's `launch <AppName>`), and "verify integrity" is an epicd repair.
  const perApp: [string, (c: EpicAppCalls, appid: number, ...a: any[]) => any][] = [
    ['SetAppLaunchOptions', (c, id, v) => c.setLaunchOptions(id, String(v ?? ''))],
    ['ToggleAppSteamCloudEnabled', (c, id) => c.toggleCloud(id)],
    ['SetAppAutoUpdateBehavior', (c, id, v) => c.setAutoUpdate(id, Number(v))],
    ['SetAppBackgroundDownloadsBehavior', (c, id, v) => c.setBackgroundDownloads(id, Number(v))],
    ['VerifyApp', (c, id) => c.verify(id)],
  ];
  for (const [fn, route] of perApp) {
    ok(`Apps.${fn}`, wrap('Apps', fn, (orig) => (appid: number, ...rest: any[]) => {
      if (appCalls && isEpicApp(Number(appid))) return route(appCalls, Number(appid), ...rest);
      return orig(appid, ...rest);
    }));
  }
  ok('Notifications.RegisterForNotifications', wrap('Notifications', 'RegisterForNotifications', (orig) => (cb: Fn, ...rest: any[]) => {
    notificationListeners.add(cb);
    const reg = orig(cb, ...rest);
    return { unregister: () => (notificationListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));
  // Launches are traced (__weener.clientTrace()) so a Play that does nothing can be followed.
  ok('Apps.RunGame', wrap('Apps', 'RunGame', (orig) => (...a: any[]) => {
    note('Apps', 'RunGame', a.map(String));
    try {
      if (runGameGuard && runGameGuard(a, () => orig(...a))) return;
    } catch (e) {
      console.warn('[weener] launch hook', e);
    }
    return orig(...a);
  }));
  ok('Apps.RegisterForGameActionStart', wrap('Apps', 'RegisterForGameActionStart', (orig) => (cb: Fn) => {
    actionStartListeners.add(cb);
    const reg = orig((...a: any[]) => (note('Apps', 'GameActionStart', a.map(String)), cb(...a)));
    return { unregister: () => (actionStartListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));
  // Properties → DLC checkboxes for Epic DLC (made-up ids, see epic/dlc.ts): epicd installs/removes.
  ok('Apps.SetDLCEnabled', wrap('Apps', 'SetDLCEnabled', (orig) => (appid: number, dlcAppid: number, enabled: boolean, ...rest: any[]) => {
    note('Apps', 'SetDLCEnabled', [appid, dlcAppid, enabled]);
    if (dlcToggle && dlcToggle(Number(appid), Number(dlcAppid), !!enabled)) return;
    return orig(appid, dlcAppid, enabled, ...rest);
  }));
  ok('Apps.TerminateApp', wrap('Apps', 'TerminateApp', (orig) => (gameid: any, ...rest: any[]) => {
    note('Apps', 'TerminateApp', [String(gameid), ...rest.map(String)]);
    if (launchActions && launchActions.stop(String(gameid), () => orig(gameid, ...rest))) return;
    return orig(gameid, ...rest);
  }));
  ok('Apps.GetGameActionForApp', wrap('Apps', 'GetGameActionForApp', (orig) => (gameid: any, cb: Fn, ...rest: any[]) => {
    const id = launchActions ? launchActions.forApp(String(gameid)) : 0;
    if (id) return void cb(id, String(gameid), 'LaunchApp');
    return orig(gameid, cb, ...rest);
  }));
  // Steam's CANCEL while launching calls CancelLaunch(gameid).
  ok('Apps.CancelLaunch', wrap('Apps', 'CancelLaunch', (orig) => (gameid: any, ...rest: any[]) => {
    note('Apps', 'CancelLaunch', [String(gameid)]);
    const id = launchActions ? launchActions.forApp(String(gameid)) : 0;
    if (id && launchActions!.cancel(id)) return;
    return orig(gameid, ...rest);
  }));
  ok('Apps.CancelGameAction', wrap('Apps', 'CancelGameAction', (orig) => (id: number, ...rest: any[]) => {
    if (launchActions && launchActions.cancel(Number(id))) return;
    return orig(id, ...rest);
  }));
  // The overlay's Game Overview reads play time here (not from the app's overview): an Epic game's
  // total is Epic's (or Steam's own if larger), as on its game page; Last 2 Weeks stays Steam's.
  ok('Apps.GetPlaytime', wrap('Apps', 'GetPlaytime', (orig) => async (appid: number, ...rest: any[]) => {
    const r = await orig(appid, ...rest);
    try {
      const epic = playtimeProvider(Number(appid));
      if (r && typeof epic === 'number') return { ...r, nPlaytimeForever: Math.max(Number(r.nPlaytimeForever) || 0, epic) };
    } catch {}
    return r;
  }));
  ok('Apps.GetGameActionDetails', wrap('Apps', 'GetGameActionDetails', (orig) => (id: number, cb: Fn, ...rest: any[]) => {
    const ld = launchActions && launchActions.details(Number(id));
    if (ld) return void cb(ld);
    const d = appCalls && appCalls.actionDetails(id);
    if (d) return void cb(d);
    return orig(id, cb, ...rest);
  }));
  // A request to the user during a launch (Steam's cloud dialog, …): weener raises Steam's own for
  // Epic launches; Steam answers with ContinueGameAction.
  ok('Apps.RegisterForGameActionUserRequest', wrap('Apps', 'RegisterForGameActionUserRequest', (orig) => (cb: Fn) => {
    actionUserRequestListeners.add(cb);
    const reg = orig(cb);
    return { unregister: () => (actionUserRequestListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));
  ok('Apps.ContinueGameAction', wrap('Apps', 'ContinueGameAction', (orig) => (actionId: number, choice: string, ...rest: any[]) => {
    note('Apps', 'ContinueGameAction', [actionId, choice]);
    if (launchActions && launchActions.choose(Number(actionId), String(choice || ''))) return;
    return orig(actionId, choice, ...rest);
  }));
  ok('Apps.GetLaunchOptionsForApp', wrap('Apps', 'GetLaunchOptionsForApp', (orig) => (appid: number, ...rest: any[]) => {
    const r = launchChoiceProvider && launchChoiceProvider(Number(appid));
    return r || orig(appid, ...rest);
  }));
  ok('Apps.LoadEula', wrap('Apps', 'LoadEula', (orig) => (appid: number, ...rest: any[]) => {
    const r = eulaProvider && eulaProvider.load(Number(appid));
    return r || orig(appid, ...rest);
  }));
  ok('Apps.MarkEulaAccepted', wrap('Apps', 'MarkEulaAccepted', (orig) => (appid: number, id: string, version: number, ...rest: any[]) => {
    if (eulaProvider && eulaProvider.accept(Number(appid), String(id), Number(version))) return;
    return orig(appid, id, version, ...rest);
  }));
  ok('Apps.RegisterForGameActionTaskChange', wrap('Apps', 'RegisterForGameActionTaskChange', (orig) => (cb: Fn) => {
    actionTaskListeners.add(cb);
    const reg = orig((...a: any[]) => (note('Apps', 'GameActionTask', a.map(String)), cb(...a)));
    return { unregister: () => (actionTaskListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));
  ok('Apps.RegisterForGameActionShowError', wrap('Apps', 'RegisterForGameActionShowError', (orig) => (cb: Fn) => {
    actionShowErrorListeners.add(cb);
    const reg = orig(cb);
    return { unregister: () => (actionShowErrorListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));
  ok('Apps.RegisterForGameActionEnd', wrap('Apps', 'RegisterForGameActionEnd', (orig) => (cb: Fn) => {
    actionEndListeners.add(cb);
    const reg = orig(cb);
    return { unregister: () => (actionEndListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));

  ok('InstallFolder.MoveInstallFolderForApp', wrap('InstallFolder', 'MoveInstallFolderForApp', (orig) => (appid: number, folder: number, ...rest: any[]) => {
    // one move at a time, Steam's and Epic's together (user, 2026-12-10). Steam's Move Content dialog
    // ignores the value a move call resolves with and shows a failure only when the call is refused,
    // with the error: 20 is Steam's "Busy" ("Failed to move the following: … : Busy").
    if (appCalls && isEpicApp(Number(appid))) return steamMoveActive() ? Promise.reject(20) : appCalls.move(Number(appid), Number(folder)).then((r) => (r === 0 ? r : Promise.reject(r)));
    if (appCalls && appCalls.moveActive()) return Promise.reject(20);
    return orig(appid, folder, ...rest);
  }));
  ok('InstallFolder.RegisterForMoveContentProgress', wrap('InstallFolder', 'RegisterForMoveContentProgress', (orig) => (cb: Fn) => {
    moveListeners.add(cb);
    const reg = orig((p: any, ...more: any[]) => {
      try {
        if (p && !isEpicApp(Number(p.appid))) steamMoving = p.eError === 20 ? { appid: Number(p.appid), at: Date.now() } : null;
      } catch {}
      return cb(p, ...more);
    });
    return { unregister: () => (moveListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));
  // Settings → Storage (and every other folder view) lists Epic games on their drive.
  ok('InstallFolder.GetInstallFolders', wrap('InstallFolder', 'GetInstallFolders', (orig) => async (...args: any[]) => withEpicApps(await orig(...args))));
  ok('InstallFolder.RegisterForInstallFolderChanges', wrap('InstallFolder', 'RegisterForInstallFolderChanges', (orig) => (cb: Fn) => {
    folderListeners.add(cb);
    const reg = orig((...a: any[]) => cb(...a.map((x) => withEpicApps(x))));
    return { unregister: () => (folderListeners.delete(cb), reg && reg.unregister && reg.unregister()) };
  }));

  // Steam's uninstall confirmation dialog ends in OpenUninstallWizard(appids, remoteClientId, …).
  // For Epic games the uninstall is epicd's; Steam itself must never act on the shortcut.
  ok('Installs.OpenUninstallWizard', wrap('Installs', 'OpenUninstallWizard', (orig) => (appids: number[], ...rest: any[]) => {
    note('Installs', 'OpenUninstallWizard', appids);
    const list = appids || [];
    const epicIds = list.filter((a) => isEpicApp(a));
    // "Uninstall from <device>": only that device's copy.
    if (epicIds.length && isRemote(rest[0])) epicIds.forEach((a) => toRemote(rest[0], 'uninstall', a));
    else if (actions && epicIds.length) actions.uninstall(epicIds);
    const others = list.filter((a) => !isEpicApp(a));
    if (others.length) return orig(others, ...rest);
  }));
  for (const fn of ['SetInstallFolder', 'SetCreateShortcuts', 'ContinueInstall', 'CancelInstall', 'SetAppList']) {
    ok(`Installs.${fn}`, wrap('Installs', fn, (orig) => (...args: any[]) => {
      note('Installs', fn, args);
      if (actions && actions.inInstallSession()) {
        if (fn === 'SetInstallFolder') return actions.setInstallFolder(args[0]);
        if (fn === 'SetCreateShortcuts') return actions.setCreateShortcuts(args[0], args[1]);
        if (fn === 'ContinueInstall') return actions.continueInstall();
        if (fn === 'CancelInstall') return actions.cancelInstall();
        return;
      }
      return orig(...args);
    }));
  }
  return done;
}

/** Debugging: Steam's latest raw download data and the merged data Steam receives. */
export function downloadDebug() {
  return { steamDownloading, steamItems, steamOverviews: Object.fromEntries(steamOverviews), epic, merged: mergedItems(), mergedOverview: mergedOverview() };
}

/** Steam's auto-update schedule (Settings → Downloads), from its own download overview. */
export function steamUpdateWindow(): { restrict: boolean; start: number; end: number } {
  const o = localSteamOverview() || steamOverviews.values().next().value || {};
  return { restrict: !!o.restrict_auto_updates, start: Number(o.restrict_auto_updates_start ?? 0), end: Number(o.restrict_auto_updates_end ?? 0) };
}
