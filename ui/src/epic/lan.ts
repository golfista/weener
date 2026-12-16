// Epic games across the user's PCs, Steam's way (epicd/src/lan.rs has the network side):
//
// - Steam's Settings → Downloads → "Game File Transfer over Local Network" and "Allow transfers from
//   this device to" (download_peer_content) are weener's setting too: passed to epicd as they change.
// - The user's own PCs: each weener PC's public key is kept in Steam's synced cloud storage
//   (namespace 1, where Steam syncs collections), under one key. Only PCs signed in to the same Steam
//   account see it, which is what Steam's "Only me" means.
// - Those PCs appear in Steam's Downloads → Change Device (the same device when Steam lists it
//   already, matched by name), with their Epic downloads; Steam's buttons there act on that PC.
// - "Install on <device>" on an Epic game's Play button (Steam's device menu), like a Steam game's.

import { call, on } from '../ipc';
import { setExtraRemoteClients, setLanHooks, setRemoteDevices, setRemoteEpicDownloads, steamRemoteDevices } from '../steam/clienthooks';
import { epicGame, epicGameByName } from './state';
import { askAccountOnLaunchEnabled, enableAllEpic, epicDownloadsOf, installHere, setUploads, stopEpicTransfer } from './installs';
import { chooseAccountForStream } from '../patches/epicAccount';

declare const SteamClient: any;

interface PeerGame {
  appName: string;
  installed: boolean;
  version?: string;
  /** The game's Steam shortcut id on that PC (Stream from <PC>). */
  appId?: number;
  /** The Epic accounts there that own it. */
  owners?: string[];
}
interface PeerState {
  name: string;
  jobs: any[];
  games: PeerGame[];
  uploads: any[];
  mode: number;
  /** The Epic accounts signed in there. */
  accounts?: { id: string; displayName: string; active?: boolean }[];
}
/** One of the user's other PCs as a Steam device. */
export interface Device {
  peerId: string;
  /** Steam's device id: Steam's own for a PC Steam lists, else weener's. */
  clientId: string;
  name: string;
  state: PeerState | null;
}

const CLOUD_KEY = 'weener-lan-devices';
let me: { id: string; pk: string; name: string } | null = null;
let devices: Device[] = [];
const listeners = new Set<() => void>();

/** Called when the user's other PCs or their Epic games change (Play button devices). */
export function onDevicesChanged(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}
export function lanDevices(): Device[] {
  return devices;
}

// ---- The user's PCs in Steam's cloud storage ----------------------------------------------------

/** Steam's cloud storage, namespace 1 (`cloudStorage(1)` is async: it waits for Steam's first sync). */
let cloudNs: any = null;
async function openCloud(): Promise<any> {
  if (cloudNs) return cloudNs;
  try {
    const f = (window as any).cloudStorage;
    cloudNs = typeof f === 'function' ? await f(1) : null;
  } catch {
    cloudNs = null;
  }
  return cloudNs;
}
function cloud(): any {
  return cloudNs;
}

/** The user's PCs as stored: { id: { pk, n: name, t: last seen (s) } }. */
function storedDevices(): Record<string, { pk: string; n: string; t: number }> {
  try {
    const c = cloud();
    const raw = c && c.Get(CLOUD_KEY);
    const v = raw ? JSON.parse(raw) : null;
    return v && typeof v.devices === 'object' && v.devices ? v.devices : {};
  } catch {
    return {};
  }
}

let registered = false;
let watching = false;
/**
 * Steam's cloud storage isn't ready early in Steam's start: retried until this PC is in the list
 * and its changes are watched.
 */
async function ensureCloud() {
  const c = await openCloud();
  if (!c) return;
  if (!watching && typeof c.RegisterForChangeNotifications === 'function') {
    watching = true;
    try {
      c.RegisterForChangeNotifications(() => {
        configure();
        void registerThisPc();
      });
    } catch {}
  }
  if (!registered) await registerThisPc();
  configure();
}

/** Adds this PC to the list (or refreshes it once a week); keeps the 16 most recent PCs. */
async function registerThisPc() {
  const c = await openCloud();
  if (!me || !c) return false;
  const list = storedDevices();
  const now = Math.floor(Date.now() / 1000);
  const mine = list[me.id];
  if (mine && mine.pk === me.pk && mine.n === me.name && now - mine.t < 7 * 86400) return (registered = true);
  list[me.id] = { pk: me.pk, n: me.name, t: now };
  const keep = Object.entries(list)
    .sort((a, b) => b[1].t - a[1].t)
    .slice(0, 16);
  try {
    await c.StoreObject(CLOUD_KEY, { v: 1, devices: Object.fromEntries(keep) });
    registered = true;
    console.log('[weener] this PC is now one of your PCs for local transfers');
  } catch (e) {
    console.warn('[weener] local network: couldn\'t save this PC in Steam\'s cloud storage', e);
  }
  return true;
}

// ---- Steam's setting and the Steam account -> epicd ---------------------------------------------

let lastConfig = '';
let lastSent = 0;
function configure() {
  const w = window as any;
  // (Steam's settings and signed-in user not loaded yet: left out like the lists below; a 0 and an
  // empty id sent at start turned the local network off for its first seconds)
  let mode: number | undefined;
  try {
    const cs = w.settingsStore && w.settingsStore.clientSettings;
    if (cs && 'download_peer_content' in cs) mode = Number(cs.download_peer_content) || 0;
  } catch {}
  const steamId = String((w.App && w.App.m_CurrentUser && w.App.m_CurrentUser.strSteamID) || '') || undefined;
  let friends: string[] | undefined = [];
  try {
    // (not loaded yet: left out, epicd keeps the list it has)
    if (!(w.friendStore && Array.isArray(w.friendStore.allFriends) && w.friendStore.allFriends.length)) friends = undefined;
    for (const f of (friends && w.friendStore.allFriends) || []) {
      const acc = Number(f.accountid ?? f.m_unAccountID);
      if (acc > 0 && acc < 3_900_000_000) friends!.push((76561197960265728n + BigInt(acc)).toString());
    }
  } catch {}
  // The user's PCs only once Steam's cloud storage is open: before, the list read as empty and wiped
  // epicd's for a few seconds after each start, refusing the user's other PC (second PC, 2026-12-15:
  // "<PC>'s state: not allowed" right after every UI reload). Left out, epicd keeps the list it has.
  const devicesCfg = cloud() ? Object.entries(storedDevices()).map(([id, d]) => ({ id, pk: d.pk })) : undefined;
  const cfg = JSON.stringify({ mode, steamId, friends: friends && friends.sort(), devices: devicesCfg });
  // Unchanged settings are sent again every 30 s too: a restarted epicd gets them back.
  if (cfg === lastConfig && Date.now() - lastSent < 30000) return;
  lastConfig = cfg;
  lastSent = Date.now();
  void call('lan.configure', JSON.parse(cfg)).catch(() => (lastConfig = ''));
}

// ---- Other PCs as Steam devices ------------------------------------------------------------------

/** weener's own device id for a PC Steam doesn't list (a stable uint64 string from its key). */
function weenerClientId(peerId: string): string {
  return BigInt('0x' + peerId.slice(0, 15)).toString();
}

let lastPeers: any = null;
function applyPeers(p: any) {
  if (!p || p.available === false) return;
  lastPeers = p;
  if (!me && p.id) {
    me = { id: p.id, pk: p.pk, name: p.name };
    void ensureCloud().catch(() => {});
  }
  const steamDevs = steamRemoteDevices();
  const next: Device[] = (p.peers || [])
    .filter((x: any) => x.me)
    .map((x: any) => {
      const steam = steamDevs.find((d) => d.name.toLowerCase() === String(x.name || '').toLowerCase());
      return { peerId: x.id, clientId: steam ? steam.id : weenerClientId(x.id), name: x.name, state: x.state || null };
    });
  const gone = devices.filter((d) => !next.some((n) => n.clientId === d.clientId));
  devices = next;
  for (const d of gone) setRemoteEpicDownloads(d.clientId, null);
  // PCs Steam doesn't list itself join Steam's device list.
  setExtraRemoteClients(next.filter((d) => !steamDevs.some((s) => s.id === d.clientId)).map((d) => ({ id: d.clientId, name: d.name })));
  for (const d of next) setRemoteEpicDownloads(d.clientId, d.state ? epicDownloadsOf(d.clientId, d.state.jobs || [], d.state.uploads || []) : null);
  listeners.forEach((cb) => cb());
}

/** The device's state of an Epic game, as Steam's per-device data (EDisplayStatus). */
export function remoteStatus(d: Device, appName: string): number | null {
  const s = d.state;
  if (!s) return null;
  const g = (s.games || []).find((x) => x.appName === appName);
  if (!g) return null; // not owned there
  const job = (s.jobs || []).find((j) => j.appName === appName && j.state !== 'done' && j.state !== 'error');
  if (job && job.kind === 'install') return job.state === 'running' ? 7 : job.state === 'paused' ? 22 : 23;
  if (job && job.kind === 'update') return job.state === 'running' ? 6 : job.state === 'paused' ? 18 : 19;
  if (job && job.kind === 'uninstall') return 2;
  // Installed there: Steam's "Stream from <PC>" (Remote Play; user, 2026-12-09), when that PC told
  // its shortcut id for the game.
  if (g.installed) return g.appId ? 11 : null;
  return 9;
}

/** Steam's Play-button device chosen per Epic game ("Install on <device>"). */
const selected = new Map<number, string>();
export function selectedDevice(appId: number): string;
export function selectedDevice(appId: number, orNull: true): string | null;
export function selectedDevice(appId: number, orNull?: boolean): string | null {
  const id = selected.get(appId);
  if (id === undefined) return orNull ? null : '0';
  return id === '0' || devices.some((d) => d.clientId === id) ? id : '0';
}

export function startLan() {
  setRemoteDevices({
    has: (clientId) => devices.some((d) => d.clientId === clientId),
    act: (clientId, action, appid, extra) => {
      const d = devices.find((x) => x.clientId === clientId);
      const g = epicGame(appid);
      if (!d || (!g && appid)) return;
      void call('lan.act', { device: d.peerId, action, appName: g ? g.appName : '', extra }).catch((e) => console.warn('[weener] local network', e));
      // After an install there, Steam's button goes back to this PC (as Steam's does).
      if (action === 'install') setTimeout(() => (selected.delete(appid), listeners.forEach((cb) => cb())), 500);
    },
  });
  setLanHooks({ enableAll: enableAllEpic, stopTransfer: stopEpicTransfer });
  // "Stream from <PC>": Steam's Remote Play starts the game's shortcut on that PC, which runs
  // weener's Epic launch there. Steam is given that PC's own shortcut id for the game (the ids are
  // equal on both PCs only once preset ids are applied there, §10).
  try {
    const apps = SteamClient.Apps;
    const origStream = apps.StreamGame;
    if (typeof origStream === 'function' && !origStream.__weener) {
      const w: any = (appid: number, clientId: string, ...rest: any[]) => {
        const g = epicGame(Number(appid));
        const d = g && devices.find((x) => x.clientId === String(clientId));
        const theirs = d && d.state ? (d.state.games || []).find((x) => x.appName === g!.appName) : undefined;
        const id = theirs && theirs.appId ? Number(theirs.appId) : Number(appid);
        if (g) console.log('[weener] stream', g.appName, 'from', d ? d.name : clientId, 'as', id);
        // (each step kept in __weenerStreamTrace: a pick that started nothing, 2026-12-15)
        const trace = (step: string, extra?: any) => {
          const w = window as any;
          (w.__weenerStreamTrace = w.__weenerStreamTrace || []).push({ t: Date.now(), step, extra });
          if (w.__weenerStreamTrace.length > 50) w.__weenerStreamTrace.shift();
        };
        trace('asked', { id, clientId: String(clientId), rest });
        const go = () => {
          try {
            const r = origStream.call(apps, id, clientId, ...rest);
            trace('streamGame', { result: String(r) });
            if (r && typeof r.then === 'function') r.then((v: any) => trace('streamGame done', String(JSON.stringify(v))), (e: any) => trace('streamGame failed', String(e)));
            return r;
          } catch (e) {
            trace('streamGame threw', String(e));
          }
        };
        // "Choose the Epic account when launching": asked here, before the stream starts; that PC
        // makes the pick active and its launcher doesn't ask on its own screen.
        const owners = (theirs && theirs.owners) || [];
        const accounts = d && d.state && d.state.accounts ? d.state.accounts.filter((a) => owners.includes(a.id)) : [];
        if (g && d && accounts.length >= 2) {
          // (account '': that PC keeps its own choice of account and just doesn't ask)
          const send = (account: string) => {
            let done = false;
            trace('picked', { hasAccount: !!account });
            const finish = () => {
              trace('finish', { done });
              if (done) return;
              done = true;
              off();
              go();
            };
            // That PC's answer starts the stream. A failed switch there still streams (with the account
            // it has, as Steam would) but is noted; the wait allows for that PC's account switch, which
            // can take a while (review 2026-12-16: 8 s could start before it finished).
            const off = on('lan.streamAccount', (r: any) => {
              if (!r || r.appName !== g.appName) return;
              if (r.ok === false) {
                trace('account not switched there');
                console.warn(`[weener] stream: ${d.name} didn't switch to the chosen Epic account; it plays with its own`);
              }
              finish();
            });
            setTimeout(finish, 20000);
            void call('lan.streamAccount', { device: d.peerId, appName: g.appName, account }).catch(finish);
          };
          // This PC's setting decides: off, that PC plays with its active account and doesn't ask on
          // its own screen either.
          if (!askAccountOnLaunchEnabled()) send('');
          else chooseAccountForStream(g.appId, d.name, accounts, (id) => (id ? send(id) : go()));
          return;
        }
        return go();
      };
      w.__weener = true;
      apps.StreamGame = w;
    }
  } catch {}
  // Steam's device menu on the Play button (SetStreamingClientForApp) for Epic games.
  try {
    const apps = SteamClient.Apps;
    const orig = apps.SetStreamingClientForApp;
    if (typeof orig === 'function' && !orig.__weener) {
      const w: any = (appid: number, clientId: string, ...rest: any[]) => {
        if (epicGame(Number(appid))) {
          selected.set(Number(appid), String(clientId));
          listeners.forEach((cb) => cb());
          return;
        }
        return orig.call(apps, appid, clientId, ...rest);
      };
      w.__weener = true;
      apps.SetStreamingClientForApp = w;
    }
  } catch {}
  on('lan.peers', applyPeers);
  // Steam's device ids can come after the first peer list (Steam still loading its games): matched
  // again every 30 s, so a PC Steam streams from gets Steam's id, not weener's.
  setInterval(() => lastPeers && applyPeers(lastPeers), 30000);
  on('lan.uploads', (u) => setUploads(u || []));
  // Steam's actions from another of the user's PCs that run through this PC's own flow.
  on('lan.request', (r: any) => {
    if (!r) return;
    if (r.action === 'install') void installHere(r.appName).catch((e) => console.warn('[weener] remote install', e));
    const game = epicGameByName(String(r.appName || ''));
    if (r.action === 'uninstall' && game && game.installed) void call('games.uninstall', { appName: game.appName, appId: game.appId }).catch(() => {});
    if (r.action === 'update' && game && game.installed) void call('games.update', { appName: game.appName, appId: game.appId }).catch(() => {});
  });
  // Steam's setting, friends and the cloud list can change at any time: checked every few seconds.
  setInterval(() => {
    if (!registered || !watching) void ensureCloud().catch(() => {});
    configure();
  }, 5000);
  const first = () =>
    call('lan.peers')
      .then((p) => {
        if (p && p.available === false) return;
        applyPeers(p);
        configure();
      })
      .catch(() => setTimeout(first, 5000));
  first();
}
