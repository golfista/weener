// Steam's Properties dialog for Epic games shows the pages of a Steam game, not of a shortcut.
//
// Steam's properties component (`{ appId }`, recognised by the `#AppProperties_ShortcutPage`
// token in its code) reads the app's overview from the app store and its details from the
// details store, and builds a shortcut page list when `app_type` is "shortcut". For Epic games
// it is called inside a small wrapper: while it runs (synchronously), the two stores answer for
// that app with read-only views, so Steam builds its game pages (General, Updates, Installed
// Files, Controller, Game Recording, Customization) fed with Epic data. Pages that need Steam
// content (betas, DLC, workshop, privacy, feedback, compatibility, performance) are left out.
// The pages' native calls (launch options, cloud toggle, update behaviour, verify) are routed
// to epicd in clienthooks.ts. Steam's real data is never changed; if anything throws, Steam's
// own shortcut pages are shown and the patch turns itself off.

import type { JsxPatch } from '../steam/jsxhook';
import { epicGame, isEpicApp } from '../epic/state';
import { gameSettings } from '../epic/gameSettings';
import { epicAchievements } from '../epic/achievements';
import { epicCloudStatus } from '../epic/cloud';
import { gameView } from './contextMenu';
import { epicVecDlc } from '../epic/dlc';
import { withBoundary } from './boundary';
import { ensureEpicOverview, epicPlaytimeMinutes } from '../library/sync';
import { epicDeckResults } from '../library/storeFields';
import { epicInstallSize, epicUninstalling, uninstalledView } from './installButton';
import { steamReact } from '../steam/modules';
import { openInSteamBrowser } from '../steam/router';
import { call } from '../ipc';
import { JobAware } from './jobAware';
import { t } from '../i18n';

declare const appStore: any;
declare const appDetailsStore: any;
declare const SteamClient: any;
declare const LocalizationManager: any;

/** Steam's library folders, for the "… on <drive>" line (loaded when a dialog opens). */
let folders: any[] = [];
function loadFolders() {
  SteamClient.InstallFolder.GetInstallFolders().then((f: any[]) => (folders = f || [])).catch(() => {});
}
/** The Steam library folder on the same drive as `path` (Epic installs may be outside one). */
function folderIndexFor(path: string): number {
  const norm = (s: string) => s.toLowerCase().replace(/\//g, '\\').replace(/\\+$/, '');
  const p = norm(path);
  const byPrefix = folders.find((f) => p.startsWith(norm(String(f.strFolderPath || '')) + '\\'));
  const byDrive = folders.find((f) => String(f.strFolderPath || '').slice(0, 2).toLowerCase() === p.slice(0, 2));
  const f = byPrefix || byDrive;
  return f ? f.nFolderIndex : -1;
}

const PATCH_ID = 'epic-properties';
const KEEP = ['/general', '/updates', '/localfiles', '/dlc', '/controller', '/gamerecording', '/customization'];
// Linux and the Steam Deck: Compatibility too, where the game's Proton is picked (weener keeps the pick;
// compatTool.ts; user, 2026-12-16: "keep Steam's own Compatibility page, but for Epic games weener takes
// over what it does")
if (/Linux/i.test(navigator.userAgent) && !/Windows/i.test(navigator.userAgent)) KEEP.push('/compatibility');

/** The app whose properties are being built right now (only during Steam's render call). */
let scope: number | null = null;
/** The Epic app whose Properties pages are rendering right now (null otherwise). */
export function propertiesScope(): number | null {
  return scope;
}

const DETAILS = Symbol('weener.details');
const detailViews = new WeakMap<object, any>();
/** Steam's app details for an Epic game, with the Epic values its game pages show. */
export function epicDetails(details: any): any {
  if (!details || details[DETAILS]) return details;
  const g0 = epicGame(details.unAppID);
  if (!g0) return details;
  let view = detailViews.get(details);
  if (!view) {
    view = new Proxy(details, {
      get(target, prop, receiver) {
        if (prop === DETAILS) return true;
        // The game's current entry (the library is replaced on every refresh: install state,
        // sizes and DLC change while Steam keeps this details object).
        const g = epicGame(details.unAppID) || g0;
        const lib = g.lib || {};
        const inst = g.installed ? lib.installed || {} : null;
        const s = gameSettings(g.appName);
        switch (prop) {
          case 'strLaunchOptions':
            return s.launchOptions ?? '';
          case 'strInstallFolder':
            return inst ? String(inst.path || '') : '';
          case 'strShortcutStartDir':
            // Steam's "Browse local files" opens a shortcut's start folder (weener's): the game's.
            return inst ? String(inst.path || '') : '';
          case 'lDiskUsageBytes':
            return inst ? Number(inst.size || 0) : 0;
          case 'nBuildID': {
            // Epic versions carry a changelist ("…-CL-61084164-…"): Steam's Build ID.
            const cl = inst && /CL-(\d+)/.exec(String(inst.version || ''));
            return cl ? Number(cl[1]) : 0;
          }
          case 'iInstallFolder':
            return inst ? folderIndexFor(String(inst.path || '')) : -1;
          case 'vecDLC':
            return epicVecDlc(Number(details.unAppID));
          case 'lDlcUsageBytes':
            return epicVecDlc(Number(details.unAppID)).reduce((n: number, d: any) => n + (d.strState === 'installed' ? d.lDiskUsageBytes : 0), 0);
          case 'bHasAnyLocalContent':
            return !!inst;
          case 'lDiskSpaceRequiredBytes':
            // Steam's play bar shows "Space required" for games that aren't installed.
            return inst ? Reflect.get(target, prop, receiver) : epicInstallSize(Number(details.unAppID)) || Reflect.get(target, prop, receiver);
          case 'bCanMoveInstallFolder':
            // Steam's Move install folder (its Move dialog, as from Storage).
            return !!inst;
          case 'bCloudAvailable':
            // Like Steam: Cloud Status shows for installed games only.
            return !!lib.cloudSaves && !!inst;
          case 'bCloudEnabledForApp':
            return !!lib.cloudSaves && s.cloudSync !== false;
          case 'eCloudStatus':
            return lib.cloudSaves && inst ? (s.cloudSync === false ? 1 : epicCloudStatus(g.appName, true)) : Reflect.get(target, prop, receiver);
          case 'nCloudProgressPercent':
            return undefined;
          case 'eAutoUpdateValue':
            // Steam's values: 0 = use the default (Settings → Downloads), 1 = update on launch,
            // 2 = high priority. Like a Steam game, an Epic game follows the default until set.
            return s.autoUpdate ?? 0;
          case 'eBackgroundDownloads':
            return s.backgroundDownloads ?? Reflect.get(target, prop, receiver);
          case 'strDeveloperName':
            return lib.developer || '';
          case 'strDisplayName':
            return g.title;
          case 'nPlaytimeForever': {
            // The play bar's PLAY TIME: Epic's total (sessions from Steam are reported to Epic).
            const m = epicPlaytimeMinutes(g.appId);
            return m !== undefined ? m : Reflect.get(target, prop, receiver);
          }
          case 'vecDeckCompatTestResults': {
            // The Steam Deck Compatibility block's Details: where the rating comes from (Valve's, for the Steam
            // version, or ProtonDB's); see library/storeFields.ts.
            const r = epicDeckResults(g.appId);
            return r || Reflect.get(target, prop, receiver);
          }
          case 'achievements': {
            // Epic achievements in Steam's shape, once loaded (see epic/achievements.ts).
            const a = epicAchievements(g.appName);
            return a || Reflect.get(target, prop, receiver);
          }
        }
        return Reflect.get(target, prop, receiver);
      },
    });
    detailViews.set(details, view);
  }
  return view;
}

let storesWrapped = false;
/**
 * Installs the store views. The details store answers for Epic games with the Epic view
 * everywhere (display fields only: folder, size, build, cloud, launch options; launching is
 * native and doesn't read them); the overview is game-typed only inside the Properties scope.
 */
export function wrapStores() {
  if (storesWrapped) return;
  const w: any = window;
  if (!w.appStore || !w.appDetailsStore) {
    // Steam creates its stores a little after weener starts.
    setTimeout(wrapStores, 250);
    return;
  }
  storesWrapped = true;
  const getOverview = appStore.GetAppOverviewByAppID.bind(appStore);
  appStore.GetAppOverviewByAppID = (id: number) => {
    const o = getOverview(id);
    try {
      return overviewFor(o, Number(id));
    } catch (e) {
      console.warn('[weener] overview view', e);
      return o;
    }
  };
  const overviewFor = (o: any, id: number) => {
    if (o && isEpicApp(Number(id))) ensureEpicOverview(o);
    if (o && scope !== null && Number(id) === scope) return gameView(o);
    // While epicd uninstalls an Epic game, every Steam view (Storage included) sees "Uninstalling".
    if (o && epicUninstalling(Number(id))) return uninstalledView(o);
    return o;
  };
  const getDetails = appDetailsStore.GetAppDetails.bind(appDetailsStore);
  appDetailsStore.GetAppDetails = (id: number) => {
    const d = getDetails(id);
    return d && isEpicApp(Number(id)) ? epicDetails(d) : d;
  };
  // Developer and description for Steam's game info panel, from Epic's metadata.
  const getAssociations = appDetailsStore.GetAssociations.bind(appDetailsStore);
  // Steam links the name to `steam://openurl/<strURL>`, or to a Steam store search when strURL is
  // empty (which sent Epic games' developer to the Steam store, 2026-12-07): Epic games link to
  // the same search on the Epic Games Store, opened the way Steam opens its own developer links.
  const epicSearch = (name: string) => `https://store.epicgames.com/en-US/browse?q=${encodeURIComponent(name)}&sortBy=relevancy&sortDir=DESC&count=40`;
  appDetailsStore.GetAssociations = (id: number) => {
    try {
      const g = isEpicApp(Number(id)) ? epicGame(Number(id)) : null;
      if (g) {
        const dev = g.lib && g.lib.developer;
        const pub = g.lib && g.lib.publisher;
        return { rgDevelopers: dev ? [{ strName: dev, strURL: epicSearch(dev) }] : [], rgPublishers: pub && pub !== dev ? [{ strName: pub, strURL: epicSearch(pub) }] : [], rgFranchises: [] };
      }
    } catch (e) {
      console.warn('[weener] associations', e);
    }
    return getAssociations(id);
  };
  const getDescriptions = appDetailsStore.GetDescriptions.bind(appDetailsStore);
  appDetailsStore.GetDescriptions = (id: number) => {
    const g = isEpicApp(Number(id)) ? epicGame(Number(id)) : null;
    if (!g) return getDescriptions(id);
    const s = (g.lib && g.lib.description) || '';
    return { strSnippet: s, strFullDescription: s };
  };
}

const isPropertiesComponent = new WeakMap<Function, boolean>();
function propertiesComponent(type: any): boolean {
  if (typeof type !== 'function') return false;
  let v = isPropertiesComponent.get(type);
  if (v === undefined) {
    v = String(type).includes('#AppProperties_ShortcutPage');
    isPropertiesComponent.set(type, v);
  }
  return v;
}

const wrappers = new WeakMap<Function, Function>();
function wrapperFor(steamComponent: any): Function {
  let W = wrappers.get(steamComponent);
  if (!W) {
    // Calls Steam's component as a function, so its hooks belong to this wrapper (same order
    // on every render) and the scope covers exactly its render.
    W = function EpicAppProperties(props: any) {
      wrapStores();
      if (!folders.length) loadFolders();
      if (!accounts) loadAccounts();
      const prev = scope;
      scope = Number(props.appId);
      try {
        return steamComponent(props);
      } finally {
        scope = prev;
      }
    };
    wrappers.set(steamComponent, W);
  }
  return W;
}

/** Renders one of Steam's page components inside the scope (they read the stores again). */
const scoped = new WeakMap<Function, Function>();
function scopedComponent(steamComponent: any): Function {
  let W = scoped.get(steamComponent);
  if (!W) {
    W = function EpicPropertiesPage(props: any) {
      const prev = scope;
      scope = Number(props.details.unAppID);
      try {
        return steamComponent(props);
      } finally {
        scope = prev;
      }
    };
    scoped.set(steamComponent, W);
  }
  return W;
}
const plainFunction = (t: any) => typeof t === 'function' && !(t.prototype && t.prototype.isReactComponent);

/** A component's own function: a plain one, or the one inside Steam's observer/memo wrapper. */
function innerFunction(type: any): Function | null {
  if (plainFunction(type)) return type;
  if (type && typeof type === 'object' && plainFunction(type.type)) return type.type;
  return null;
}

/**
 * Steam's play-bar cloud status hides itself for shortcuts (reads the store): render it scoped. The
 * desktop's ("Cloud Status") and Big Picture's ("Steam Cloud: Up to date" with its icon under the game's
 * name; user, 2026-12-16: "in big picture it does not show cloud status with icons like an actual steam game").
 */
const isCloudStat = new WeakMap<object, boolean>();
function cloudStatComponent(type: any): boolean {
  const f = innerFunction(type);
  if (!f) return false;
  let v = isCloudStat.get(type);
  if (v === undefined) {
    const src = String(f);
    v = src.includes('BIsModOrShortcut') && (src.includes('#AppDetails_SectionTitle_CloudStatus') || (src.includes('#AppProperties_SteamCloudSection') && src.includes('CloudStatusRow')));
    isCloudStat.set(type, v);
  }
  return v;
}

/** Big Picture's app header, which draws the "Steam Cloud: Up to date" row itself and leaves it out when
 *  `GetAppOverviewByAppID(id).BIsModOrShortcut()` (read on the Steam Deck, 2026-12-16): the MobX observer
 *  with { parentComponent, setSections, overview, details, … }, in Big Picture's window. Drawn scoped, a
 *  lookup of the game gets the game view; its own `overview` prop stays the shortcut's. */
function bigPictureCloudRow(type: any, props: any): boolean {
  if (!type || typeof type !== 'object' || !plainFunction(type.type)) return false;
  if (!('setSections' in props && 'parentComponent' in props && 'overview' in props && 'details' in props)) return false;
  try {
    const bp = (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
    return !!bp && bp.BrowserWindow && bp.BrowserWindow.document.visibilityState === 'visible';
  } catch {
    return false;
  }
}

/** The first text inside an element (for recognising Steam's rows by their localized label). */
function firstText(el: any, depth = 0): string | null {
  if (el == null || depth > 4) return null;
  if (typeof el === 'string') return el;
  if (Array.isArray(el)) {
    for (const c of el) {
      const s = firstText(c, depth + 1);
      if (s) return s;
    }
    return null;
  }
  return el.props ? firstText(el.props.children, depth + 1) : null;
}
let accounts: any[] | null = null;
function loadAccounts() {
  accounts = [];
  call('accounts.list').then((r: any) => (accounts = r.accounts || [])).catch(() => {});
}

/**
 * The one place Properties says it's an Epic game: a row on Installed Files, made from the
 * Verify row Steam renders right below it (same component, same classes), naming the store and
 * the Epic account that owns the game, with a button to its Epic store page (in Steam's browser).
 */
function epicRow(create: any, type: any, verifyProps: any, appId: number) {
  const g = epicGame(appId);
  if (!g) return null;
  const owner = (accounts || []).find((a) => a.id === (g.lib.installed && g.lib.installed.accountId)) || (accounts || [])[0];
  const url = `https://store.epicgames.com/browse?q=${encodeURIComponent(g.title)}`;
  // Steam's row: `label`, `description`, and a button whose text is `children`.
  return create(
    type,
    {
      className: verifyProps.className,
      bottomSeparator: verifyProps.bottomSeparator,
      label: t('gamepage.epic_store'),
      description: owner ? t('gamepage.epic_row.owned_by', { name: owner.displayName }) : undefined,
      onClick: () => openInSteamBrowser(url),
      children: t('gamepage.epic_row.store_page'),
    },
    'weener-epic-row',
  );
}
let verifyLabel: string | null = null;
function isVerifyRow(props: any): boolean {
  if (!props.label) return false;
  verifyLabel = verifyLabel || LocalizationManager.LocalizeString('#AppProperties_LocalFilesVerifyLabel_game');
  return firstText(props.label) === verifyLabel;
}

let backupLabel: string | null = null;
function isBackupRow(props: any): boolean {
  if (!props.label) return false;
  backupLabel = backupLabel || LocalizationManager.LocalizeString('#AppProperties_LocalFilesBackupLabel_game');
  return firstText(props.label) === backupLabel;
}

export const propertiesPatch: JsxPatch = {
  id: PATCH_ID,
  hosts: true,
  apply(type, props, key, create) {
    if (!props) return;
    // Steam's page list for the app being built: keep the pages that work for Epic games.
    if (scope !== null && Array.isArray(props.pages) && 'showTitle' in props) {
      const pages = props.pages.filter((pg: any) => pg && typeof pg.route === 'string' && KEEP.some((k) => pg.route.endsWith(k)));
      return create(type, { ...props, pages }, key);
    }
    // Inside the dialog: Steam's backups are for Steam content only.
    if (scope !== null && isBackupRow(props)) return null;
    if (scope !== null && isVerifyRow(props)) {
      const row = epicRow(create, type, props, scope);
      return create(steamReact().Fragment, { children: [row, create(type, props, 'verify')] }, key);
    }
    // Page components: Epic details, and (inside the dialog) rendered in the scope too.
    if (props.details && typeof props.details === 'object' && isEpicApp(props.details.unAppID)) {
      const bpRow = bigPictureCloudRow(type, props);
      const inDialog = (scope !== null && plainFunction(type)) || cloudStatComponent(type) || bpRow;
      if (props.details[DETAILS] && !inDialog) return;
      const next = { ...props, details: epicDetails(props.details) };
      // The play bar's cloud status redraws when a check or sync ends (Out of sync → Up to date).
      // (a fresh props object each time: with the same one React skips the redraw)
      if (cloudStatComponent(type)) return create(JobAware, { render: () => create(scopedComponent(innerFunction(type)), { ...next }) }, key);
      // Big Picture's "Steam Cloud: Up to date" row is a MobX observer (its code isn't readable through
      // the wrapper): known by its props, { details, onFocus } only, and drawn scoped like the desktop's.
      if (bpRow) return create(JobAware, { render: () => create(scopedComponent(type.type), { ...next }) }, key);
      return create(inDialog ? scopedComponent(type) : type, next, key);
    }
    if ('appId' in props && isEpicApp(Number(props.appId)) && propertiesComponent(type)) {
      return withBoundary(create, PATCH_ID, create(wrapperFor(type), props), () => create(type, props), key);
    }
  },
};
