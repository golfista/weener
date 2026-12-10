// Uninstalled Epic games look uninstalled in Steam's library list (Steam's own gray rows).
//
// Each list row is Steam's component `{ index, item, strCollectionId, bIsLastInCollection, … }`
// where `item` is the app overview, and Steam draws the row from the overview's install state.
// Steam thinks every shortcut is installed, so for Epic games that aren't, the row gets the
// same read-only "not installed" view of the overview as the INSTALL button (Steam's real data
// is never changed).

import type { JsxPatch } from '../steam/jsxhook';
import { epicGame, epicJob, isEpicApp, showsAsInstalled } from '../epic/state';
import { epicUninstalling, uninstalledView, updateStatus, updateView } from './installButton';
import { autoUpdates } from '../epic/updates';
import { launchDisplayStatus } from '../epic/launching';
import { epicCloudStatus } from '../epic/cloud';
import { JobAware } from './jobAware';
import { failedOnCurrentBuild } from '../epic/installs';
import { ensureEpicOverview } from '../library/sync';

export const libraryListPatch: JsxPatch = {
  id: 'epic-list-row',
  apply(type, props, key, create) {
    if (!props || !props.item || !('strCollectionId' in props) || !('bIsLastInCollection' in props)) return;
    const appId = props.item.appid;
    if (!isEpicApp(appId)) return;
    ensureEpicOverview(props.item);
    const render = () => {
      if (!showsAsInstalled(appId) || epicUninstalling(appId)) return create(type, { ...props, item: uninstalledView(props.item) });
      const row = rowStatus(appId);
      if (!row) return create(type, props);
      // (No percentage: none at all, so Steam names the state instead of showing the app's old one.)
      return create(type, { ...props, item: updateView(props.item, row.status, row.percent >= 0 ? row.percent : (undefined as any)) });
    };
    return create(JobAware, { render }, key);
  },
};

// Steam's EDisplayStatus values its list rows name ("Fortnite - Launching").
const VALIDATING = 5;
const CLOUD_ERROR = 34;
const UPDATE_REQUIRED = 20;
const UPDATE_QUEUED = 19;
const UPDATE_FAILED = 39;

/**
 * What Steam's row says for an installed Epic game, as for its own games: Launching /
 * Synchronizing / Stopping while weener launches or closes it, Validating while files are checked,
 * Update Queued / Updating / Update Required / Update Failed, Cloud Error after saves failed to
 * sync. percent < 0: no percentage.
 */
function rowStatus(appId: number): { status: number; percent: number } | null {
  const launch = launchDisplayStatus(appId);
  if (launch) return { status: launch, percent: -1 };
  const job = epicJob(appId);
  if (job && (job.kind === 'verify' || job.kind === 'repair') && job.state === 'running') return { status: VALIDATING, percent: Math.floor(job.percent) };
  const up = updateStatus(appId);
  // Like Steam: "Update Failed" only while the update is still needed; a failed job whose game is
  // current after all (Fortnite's add-on error, 2026-12-09) shows nothing.
  if (up && up.status === UPDATE_REQUIRED && job && job.kind === 'update' && job.state === 'error' && failedOnCurrentBuild(job)) return { status: UPDATE_FAILED, percent: -1 };
  if (up) {
    const g = epicGame(appId);
    return { status: up.status === UPDATE_REQUIRED && g && autoUpdates(g) ? UPDATE_QUEUED : up.status, percent: up.percent };
  }
  const g = epicGame(appId);
  if (g && epicCloudStatus(g.appName) === 8) return { status: CLOUD_ERROR, percent: -1 };
  return null;
}
