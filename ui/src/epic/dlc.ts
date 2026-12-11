// An Epic game's DLC in Steam's own DLC views (user, 2026-12-08): the game page's DLC section
// and Properties → DLC (install checkboxes). Steam reads them from the app details' `vecDLC`
// (`{ unAppID, strName, strState, bEnabled, lDiskUsageBytes, rtPurchaseDate, strHeaderFilename,
// rtStoreAssetModifyTime, bAvailableOnStore }`). Epic DLC have no Steam app id, so each gets a
// stable made-up id (0x7E000000 + a hash of its AppName, far from Steam's ids and from shortcut
// ids, which have the top bit set). Their pictures come from Epic (see gameDlcPatch), and the
// checkboxes install / remove them with epicd (SetDLCEnabled).

import { epicGame } from './state';
import { call } from '../ipc';
import { nextWindowStart } from './updates';
import { installSizeByName } from '../patches/installButton';
import { setEpicDlcToggle } from '../steam/clienthooks';

setEpicDlcToggle((appid, dlcAppid, enabled) => {
  const d = byId.get(dlcAppid);
  const g = epicGame(appid);
  if (!d || !g) return false;
  if (d.dlc.installable) {
    // Like Steam: the box keeps the new state at once while the download/removal runs.
    pending.set(dlcAppid, enabled);
    // Like Steam (user, 2026-12-11): it starts at once inside Steam's auto-update hours, otherwise
    // it waits as UPDATE QUEUED with Steam's UPDATE button.
    const start = nextWindowStart() <= Math.floor(Date.now() / 1000) + 1;
    call('dlc.set', { appName: g.appName, appId: appid, dlc: d.dlc.appName, enable: enabled, start }).catch((e: any) => {
      pending.delete(dlcAppid);
      console.warn('[weener] dlc', e);
    });
  }
  return true;
});

const BASE = 0x7e000000;

export interface EpicDlc {
  appName: string;
  title: string;
  image?: string;
  installable: boolean;
  installed: boolean;
  size?: number;
  acquired?: number;
}

const byId = new Map<number, { baseAppId: number; dlc: EpicDlc }>();
/** Checkbox states asked for and not yet reflected in the library (cleared when they are). */
const pending = new Map<number, boolean>();

function hash24(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0) & 0xffffff;
}

export function dlcAppId(appName: string): number {
  return BASE + hash24(appName);
}

/** Steam's vecDLC for an Epic game (empty when it has none). */
export function epicVecDlc(baseAppId: number): any[] {
  const g = epicGame(baseAppId);
  const list: EpicDlc[] = (g && g.lib && Array.isArray(g.lib.dlcs) && g.lib.dlcs) || [];
  return list.map((d) => {
    const unAppID = dlcAppId(d.appName);
    byId.set(unAppID, { baseAppId, dlc: d });
    // DLC without content (items, passes) are simply owned: shown installed, can't be removed.
    const installed = d.installed || !d.installable;
    if (pending.has(unAppID) && pending.get(unAppID) === installed) pending.delete(unAppID);
    const enabled = pending.has(unAppID) ? pending.get(unAppID)! : installed;
    return {
      unAppID,
      strName: d.title,
      strState: installed ? 'installed' : 'notinstalled',
      bEnabled: enabled,
      // Installed: its size on disk; not installed: what it would take (Steam's Size column).
      lDiskUsageBytes: Number(d.size || 0) || (d.installable ? installSizeByName(d.appName) : 0),
      rtPurchaseDate: Number(d.acquired || 0),
      rtStoreAssetModifyTime: 0,
      strHeaderFilename: '',
      bAvailableOnStore: false,
    };
  });
}

export function epicDlcById(unAppID: number): { baseAppId: number; dlc: EpicDlc } | undefined {
  return byId.get(Number(unAppID));
}

export function isEpicDlcId(unAppID: number): boolean {
  return byId.has(Number(unAppID));
}
