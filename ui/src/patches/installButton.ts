// Steam's own INSTALL button for Epic games that aren't installed.
//
// The game page's action button is Steam's component rendered with
// `{ overview, bFakeActions, bShowStreamingSelector, … }`; it picks Play / Install /
// Downloading from the overview's install state (per_client_data[0].display_status). Steam
// thinks every shortcut is installed, so for Epic games that aren't, *only this component*
// gets a read-only view of the overview that says "ready to install" (or downloading /
// paused / queued while an Epic job runs). Steam's real data is never changed: other parts
// of the page expect Steam-only install details for uninstalled apps.

import type { JsxPatch } from '../steam/jsxhook';
import { epicGame, epicJob, isEpicApp, showsAsInstalled } from '../epic/state';
import { call, on } from '../ipc';
import { JobAware } from './jobAware';
import { launchDisplayStatus } from '../epic/launching';
import { ownership } from '../epic/ownership';
import { openEpicStorePage, openSwitchForGame } from './epicAccount';
import { pendingUpdates } from '../epic/updates';
import { lanDevices, remoteStatus, selectedDevice } from '../epic/lan';
import { t } from '../i18n';

const AVAIL_TO_BORROW = 29;
const PURCHASE = 31;

/**
 * Steam's action-button class for Epic games: in the Borrow state its label says "Switch"
 * (user, 2026-12-08; Steam's own label token, swapped only while this button renders) and a
 * click asks which owning account to switch to; in the Purchase state a click opens the Epic
 * store page. Anything else is Steam's own click.
 */
const actionClasses = new WeakMap<any, any>();
function epicActionClass(Base: any): any {
  if (typeof Base !== 'function' || !Base.prototype || typeof Base.prototype.OnClick !== 'function' || typeof Base.prototype.render !== 'function') return Base;
  let C = actionClasses.get(Base);
  if (!C) {
    C = class extends Base {
      render() {
        const appId = Number(this.props.overview && this.props.overview.appid);
        if (ownership(appId) !== 'switch') return super.render();
        const L = (window as any).LocalizationManager;
        const map: Map<string, string> | undefined = L && L.m_mapTokens instanceof Map ? L.m_mapTokens : undefined;
        const key = map && (map.has('GameAction_BorrowApp') ? 'GameAction_BorrowApp' : map.has('#GameAction_BorrowApp') ? '#GameAction_BorrowApp' : undefined);
        const old = key ? map!.get(key) : undefined;
        try {
          if (key) map!.set(key, t('downloads.button.switch'));
          return super.render();
        } finally {
          if (key && old !== undefined) map!.set(key, old);
        }
      }
      OnClick(e: any, t: any) {
        const appId = Number(this.props.overview && this.props.overview.appid);
        const own = isEpicApp(appId) ? ownership(appId) : 'own';
        if (own === 'switch') return void openSwitchForGame(appId);
        if (own === 'purchase') return void openEpicStorePage(appId);
        // Steam's PAUSE while downloading/updating pauses all of Steam's downloads
        // (EnableAllDownloads(false)), which doesn't reach an Epic job: pause that job instead.
        const pcd = isEpicApp(appId) && selectedDevice(appId) === '0' && this.props.overview && this.props.overview.per_client_data && this.props.overview.per_client_data[0];
        if (pcd && (pcd.display_status === UPDATING || pcd.display_status === DOWNLOADING)) {
          if (t) t.stopPropagation(), t.preventDefault();
          return void call('downloads.pause', { appId }).catch(() => {});
        }
        return super.OnClick(e, t);
      }
    };
    actionClasses.set(Base, C);
  }
  return C;
}

// Steam's EDisplayStatus values.
const READY_TO_INSTALL = 9;
const DOWNLOADING = 7;
const DOWNLOAD_PAUSED = 22;
const DOWNLOAD_QUEUED = 23;
const UNINSTALLING = 2;
const UPDATING = 6;
const UPDATE_PAUSED = 18;
const UPDATE_QUEUED = 19;
const UPDATE_REQUIRED = 20;
/** Steam's "Pre-Purchased" state (EDisplayStatus 13, PresaleOnly): owned, not released yet. */
const PRESALE_ONLY = 13;

/**
 * An installed Epic game's update state as Steam shows it on the game's button (Steam's
 * action for 19/20 is UPDATE → Downloads.ResumeAppUpdate, which weener routes to the Epic
 * update; 18 is RESUME; 6 is PAUSE). 0 when there's nothing to update.
 */
export function updateStatus(appId: number): { status: number; percent: number } | null {
  const job = epicJob(appId);
  if (job && job.kind === 'update') {
    if (job.state === 'running') return { status: UPDATING, percent: Math.floor(job.percent) };
    if (job.state === 'paused') return { status: UPDATE_PAUSED, percent: Math.floor(job.percent) };
    if (job.state === 'queued' || job.state === 'scheduled') return { status: UPDATE_QUEUED, percent: Math.floor(job.percent) };
  }
  if (pendingUpdates().some((g) => g.appId === appId)) return { status: UPDATE_REQUIRED, percent: 0 };
  return null;
}

/** True while epicd is uninstalling this Epic game (Steam shows "Uninstalling"). */
export function epicUninstalling(appId: number): boolean {
  const job = epicJob(appId);
  return !!job && job.kind === 'uninstall' && (job.state === 'running' || job.state === 'queued');
}

const views = new WeakMap<object, { key: string; view: any }>();

function statusFor(appId: number): { status: number; percent: number } {
  // A pre-order: Steam's pre-purchase state instead of Install (no build to download yet).
  const g = epicGame(appId);
  if (g && g.lib && g.lib.preorder) return { status: PRESALE_ONLY, percent: 0 };
  const job = epicJob(appId);
  if (job && job.kind === 'install') {
    if (job.state === 'running') return { status: DOWNLOADING, percent: Math.floor(job.percent) };
    if (job.state === 'paused') return { status: DOWNLOAD_PAUSED, percent: Math.floor(job.percent) };
    if (job.state === 'queued') return { status: DOWNLOAD_QUEUED, percent: Math.floor(job.percent) };
  }
  return { status: READY_TO_INSTALL, percent: 0 };
}

/** The overview as Steam would show it now: uninstalling, or not installed (see statusFor). */
export function uninstalledView(overview: any): any {
  const uninstalling = epicUninstalling(overview.appid);
  const job = uninstalling ? epicJob(overview.appid) : null;
  const { status, percent } = uninstalling ? { status: UNINSTALLING, percent: Math.floor((job && job.percent) || 0) } : statusFor(overview.appid);
  const installed = uninstalling;
  const key = `${status}:${percent}`;
  const cached = views.get(overview);
  if (cached && cached.key === key) return cached.view;
  const pcd = (overview.per_client_data || []).map((c: any, i: number) => (i === 0 ? { ...c, installed, display_status: status, status_percentage: percent } : c));
  const view = new Proxy(overview, {
    get(target, prop, receiver) {
      if (prop === 'per_client_data') return pcd;
      if (prop === 'installed') return installed;
      if (prop === 'display_status') return status;
      return Reflect.get(target, prop, receiver);
    },
  });
  views.set(overview, { key, view });
  return view;
}

/** Install sizes epicd has worked out (bytes, by AppName), for Steam's "Space required". */
const installSizes = new Map<string, number>();
const loadSizes = (sizes: any) => {
  for (const [app, size] of Object.entries(sizes || {})) if (Number(size) > 0) installSizes.set(app, Number(size));
};
setTimeout(() => call('games.installSizes').then(loadSizes).catch(() => {}), 0);
on('installinfo.changed', loadSizes);
/** A cached install size by AppName (games and DLC). */
export function installSizeByName(appName: string): number {
  return installSizes.get(appName) || 0;
}
export function epicInstallSize(appId: number): number {
  const g = epicGame(appId);
  return (g && installSizes.get(g.appName)) || 0;
}

/** The overview with another display status for this component only (Launching, Stopping…). */
const statusViews = new WeakMap<object, Map<number, any>>();
/**
 * "Switch" on Steam's action button (user, 2026-12-08). Steam's button is a MobX observer: from its
 * second render on, React calls the reactive render MobX fixed on the instance, never weener's class
 * override, and Steam's newer builds take the label from a string compiled into its code, so the
 * LocalizationManager swap in that override reached only the first render (seen 2026-12-13: BORROW).
 * Instead: Steam's render first reads `selected_per_client_data` of the overview it got; when that is
 * weener's Switch view, the label element (Steam's `{ text, remoteText, showThrobber }` component)
 * that same render creates says "Switch".
 */
let switchRenderAt = 0;
export const switchLabelPatch: JsxPatch = {
  id: 'epic-switch-label',
  apply(type, props, key, create) {
    if (!switchRenderAt || typeof type !== 'function' || !props || typeof props.text !== 'string' || !props.text || !('showThrobber' in props)) return;
    const fresh = performance.now() - switchRenderAt < 50;
    switchRenderAt = 0;
    if (!fresh) return;
    return create(type, { ...props, text: t('downloads.button.switch') }, key);
  },
};

export function displayStatusView(overview: any, status: number): any {
  let m = statusViews.get(overview);
  if (!m) statusViews.set(overview, (m = new Map()));
  let view = m.get(status);
  if (!view) {
    const pcd = (overview.per_client_data || []).map((c: any, i: number) => (i === 0 ? { ...c, display_status: status } : c));
    view = new Proxy(overview, {
      get(target, prop, receiver) {
        if (prop === 'per_client_data') return pcd;
        if (prop === 'display_status') return status;
        if (prop === 'selected_per_client_data' && status === AVAIL_TO_BORROW) switchRenderAt = performance.now();
        return Reflect.get(target, prop, receiver);
      },
    });
    m.set(status, view);
  }
  return view;
}

/** An installed game's view with an update state and its percent (this component only). */
const updateViews = new WeakMap<object, { key: string; view: any }>();
export function updateView(overview: any, status: number, percent: number): any {
  const key = `${status}:${percent}`;
  const cached = updateViews.get(overview);
  if (cached && cached.key === key) return cached.view;
  const pcd = (overview.per_client_data || []).map((c: any, i: number) => (i === 0 ? { ...c, display_status: status, status_percentage: percent } : c));
  const view = new Proxy(overview, {
    get(target, prop, receiver) {
      if (prop === 'per_client_data') return pcd;
      if (prop === 'display_status') return status;
      return Reflect.get(target, prop, receiver);
    },
  });
  updateViews.set(overview, { key, view });
  return view;
}

/** Warms epicd's size cache while the page is open, so INSTALL opens the dialog instantly. */
const prefetched = new Set<number>();
function prefetchInstallInfo(appId: number) {
  const g = epicGame(appId);
  if (!g || prefetched.has(appId)) return;
  prefetched.add(appId);
  const keep = (info: any) => {
    const size = Number((info && (info.installSize || info.downloadSize)) || 0);
    if (size > 0) installSizes.set(g.appName, size);
    return size;
  };
  call('games.installInfo', { appName: g.appName, prefetch: true })
    .then((info: any) => {
      // Not cached yet: epicd is asking Epic now; the answer is cached in a few seconds.
      if (!keep(info) && info && info.prefetching) setTimeout(() => call('games.installInfo', { appName: g.appName, prefetch: true }).then(keep).catch(() => {}), 8000);
    })
    .catch(() => {});
}

/**
 * The user's other weener PCs on the button's device menu, as Steam lists its own devices for a
 * Steam game: "Install on <device>" where the game isn't installed there, its download state while
 * it downloads there (lan.ts). The device picked in Steam's menu is this view's selected_clientid.
 */
const deviceViews = new WeakMap<object, { key: string; view: any }>();
function withDevices(overview: any, appId: number): any {
  const g = epicGame(appId);
  if (!g) return overview;
  // Steam announces the other PCs' non-Steam games itself ("Stream from <PC>" on the same app once
  // both PCs have the same shortcut id, §10; user, 2026-12-09): Steam's own entry for a device is kept,
  // weener's fills in only where Steam has none.
  const steamHas = new Set((overview.per_client_data || []).map((c: any) => String(c.clientid)));
  const extra = lanDevices()
    .filter((d) => !steamHas.has(d.clientId))
    .map((d) => ({ d, st: remoteStatus(d, g.appName) }))
    .filter((x) => x.st != null)
    .map(({ d, st }) => {
      const job = d.state && (d.state.jobs || []).find((j: any) => j.appName === g.appName && j.state !== 'done' && j.state !== 'error');
      return { clientid: d.clientId, client_name: d.name, display_status: st, status_percentage: job ? Math.floor(job.percent || 0) : 0, installed: st === 11, is_available_on_current_platform: true };
    });
  if (!extra.length) return overview;
  const pcd = [...(overview.per_client_data || []), ...extra];
  // Like Steam: a game installed only on another PC defaults to Stream from that PC (Install for
  // this PC is in the menu); installed here, it's Play, with Stream from <PC> in the menu. A device
  // picked in the menu wins either way.
  const picked = selectedDevice(appId, true);
  const streamable = pcd.find((e: any) => String(e.clientid) !== '0' && e.display_status === 11);
  const sel = picked !== null ? picked : !showsAsInstalled(appId) && streamable ? streamable.clientid : '0';
  const key = JSON.stringify([extra, sel]);
  const cached = deviceViews.get(overview);
  if (cached && cached.key === key) return cached.view;
  const view = new Proxy(overview, {
    get(target, prop, receiver) {
      if (prop === 'per_client_data') return pcd;
      if (prop === 'selected_clientid') return sel;
      return Reflect.get(target, prop, receiver);
    },
  });
  deviceViews.set(overview, { key, view });
  return view;
}

export const installButtonPatch: JsxPatch = {
  id: 'epic-install-button',
  apply(type, props, key, create) {
    // The desktop's button passes both; Big Picture's may pass only one (it kept Steam's Play while
    // an Epic update ran; user, 2026-12-11).
    if (!props || !props.overview || !('bFakeActions' in props || 'bShowStreamingSelector' in props) || typeof props.overview.GetPerClientData !== 'function') return;
    const appId = props.overview.appid;
    if (!isEpicApp(appId)) return;
    if (!showsAsInstalled(appId)) prefetchInstallInfo(appId);
    // Re-rendered when a job starts or ends (e.g. "Uninstalling" while epicd uninstalls).
    const T = epicActionClass(type);
    return create(JobAware, { render: () => create(T, { ...props, overview: epicPlayView(props.overview, appId) }) }, key);
  },
};

/**
 * An Epic game as Steam's play section should see it now (the button and the status beside it):
 * Switch / Purchase, not installed, Uninstalling, Launching / Stopping, Update Queued / Updating /
 * Update Required, and the user's other PCs on the device menu.
 */
export function epicPlayView(overview: any, appId: number): any {
  // Not the active account's game: Steam's Borrow state (labelled "Switch") or Purchase.
  const own = ownership(appId);
  if (own !== 'own' && !epicUninstalling(appId)) return displayStatusView(overview, own === 'switch' ? AVAIL_TO_BORROW : PURCHASE);
  if (!showsAsInstalled(appId) || epicUninstalling(appId)) return withDevices(uninstalledView(overview), appId);
  // weener's launch steps: Launching (CANCEL), Stopping, Synchronizing.
  const launch = launchDisplayStatus(appId);
  if (launch) return withDevices(displayStatusView(overview, launch), appId);
  // An update waiting or running: Steam's UPDATE / Updating / RESUME states.
  // Steam's Verify under way: VALIDATING (then Updating while damaged files download).
  const vjob = epicJob(appId);
  if (vjob && (vjob.kind === 'repair' || vjob.kind === 'verify') && (vjob.state === 'running' || vjob.state === 'queued'))
    return withDevices(updateView(overview, vjob.phase === 'validating' || !vjob.totalBytes ? 5 : 6, Math.floor(vjob.percent || 0)), appId);
  const up = updateStatus(appId);
  if (up) return withDevices(updateView(overview, up.status, up.percent), appId);
  return withDevices(overview, appId);
}

/**
 * The status beside the button (Steam's "UPDATE QUEUED 0% Complete", "STARTING DOWNLOAD",
 * "UPDATING 1% Complete", "PATCHING 12% Complete"…; user, 2026-12-09): a separate Steam
 * component (`{ overview, details, statusPanelType }`) that reads the game's state and, while
 * it downloads, the phase of Steam's download data. It gets the same view as the button.
 */
export const epicPlayStatusPatch: JsxPatch = {
  id: 'epic-play-status',
  apply(type, props, key, create) {
    if (!props || !props.overview || !props.details || !('statusPanelType' in props)) return;
    const appId = Number(props.overview.appid);
    if (!isEpicApp(appId)) return;
    return create(JobAware, { render: () => create(type, { ...props, overview: epicPlayView(props.overview, appId) }) }, key);
  },
};
