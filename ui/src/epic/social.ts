// Epic friends and the account's own Epic presence (epicd social.rs): whether weener is
// connected to Epic's chat service, for the Epic account pill's colour (Steam's own persona
// state classes: online / ingame / offline).

import { call, on } from '../ipc';
import { isEpicApp } from './state';

let connected = false;
const listeners = new Set<() => void>();

export function epicOnline(): boolean {
  return connected;
}

export function onEpicPresenceChanged(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

function set(v: boolean) {
  if (v === connected) return;
  connected = v;
  listeners.forEach((cb) => cb());
}

setTimeout(() => call('social.state').then((s: any) => set(!!(s && s.connected))).catch(() => {}), 0);
on('social.changed', (v: any) => set(!!v));

// Steam's offline mode takes Epic offline too (user, 2026-12-08): epicd drops its Epic chat and
// presence connections while Steam is offline and reconnects when Steam is back online.
let steamOffline: boolean | null = null;
setInterval(() => {
  let off = false;
  try {
    const app = (window as any).App;
    off = !!(app && typeof app.BIsOfflineMode === 'function' && app.BIsOfflineMode());
  } catch {}
  // (told again every minute too: a restarted epicd starts online)
  if (off !== steamOffline || Date.now() - offlineSentAt > 60_000) {
    steamOffline = off;
    offlineSentAt = Date.now();
    call('social.offline', { offline: off }).catch(() => {});
  }
}, 3000);
let offlineSentAt = 0;

// Steam's state as Steam shows it (Away, Snooze, including Steam's own automatic idle-away; user,
// 2026-12-09: "it will show idle when steam auto idles") shows as "Away - In Steam" on Epic. epicd
// is told again every minute, so an epicd restart can't leave a stale state.
let steamAway: boolean | null = null;
let awaySentAt = 0;
setInterval(() => {
  let away = false;
  try {
    const fs = (window as any).friendStore || ((window as any).g_FriendsUIApp && (window as any).g_FriendsUIApp.FriendStore);
    const st = fs && fs.m_FriendsUIFriendStore && fs.m_FriendsUIFriendStore.self && fs.m_FriendsUIFriendStore.self.persona && fs.m_FriendsUIFriendStore.self.persona.m_ePersonaState;
    away = st === 3 || st === 4;
  } catch {}
  const changed = away !== steamAway;
  if (changed) {
    steamAway = away;
    listeners.forEach((cb) => cb());
  }
  if (changed || Date.now() - awaySentAt > 60_000) {
    awaySentAt = Date.now();
    call('social.away', { away }).catch(() => {});
  }
}, 5000);

// Your account playing elsewhere is re-read every 30 s (an epicd restart doesn't send the change).
setInterval(() => {
  readElsewhere()
    .then((s: any) => {
      const v = (s && s.meElsewhere) || null;
      if (JSON.stringify(v) !== JSON.stringify(elsewhere)) {
        elsewhere = v;
        listeners.forEach((cb) => cb());
      }
    })
    .catch(() => {});
}, 30_000);

/** Steam shows you away (so Epic does too): the pill uses Steam's away look. */
export function epicAway(): boolean {
  return !!steamAway;
}

// The Steam game you're playing (Steam's own persona), for "Playing <game> on Steam" on Epic when
// that setting is on. Epic games launched by weener keep their own status (epicd steps aside).
let steamGame: string | null = null;
setInterval(() => {
  let name = '';
  try {
    // A game running on this PC (Steam's running apps), never an Epic game: Steam's own status is
    // account-wide, so another PC signed in to the same Steam account showed this PC's Fortnite as
    // "Playing Fortnite on Steam" for its Epic account (2026-12-09).
    const running: any[] = ((window as any).SteamUIStore && (window as any).SteamUIStore.RunningApps) || [];
    // 480 is Spacewar, weener's own stand-in while an Epic game runs (steamas.rs), never a game to report
    const steamGame = running.find((a) => a && Number(a.appid) && Number(a.appid) !== 480 && !isEpicApp(Number(a.appid)));
    if (steamGame) name = String(steamGame.display_name || '');
  } catch {}
  // Told again every minute too: a restarted epicd (an update, a crash) forgot the game and
  // published only "In Steam" until the game changed (user, 2026-12-11).
  if (name !== steamGame || Date.now() - steamGameSentAt > 60_000) {
    steamGame = name;
    steamGameSentAt = Date.now();
    call('social.steamGame', { name }).catch(() => {});
  }
}, 5000);
let steamGameSentAt = 0;

// Our own account playing on another device (Fortnite on a console, phone, another PC): the Epic
// pill goes green like for an Epic game here.
let elsewhere: any = null;
export function epicPlayingElsewhere(): any {
  return elsewhere;
}
// `social.me` is a few bytes; `social.state` (every friend) was 163 KB and 25 ms of epicd each time (performance
// review 2026-12-15 #6). An epicd without it (an older one still running after an update) answers "unknown method":
// the full state is read instead, from then on.
let meUnknown = false;
function readElsewhere(): Promise<any> {
  if (meUnknown) return call('social.state');
  return call('social.me').catch((e: any) => {
    if (!/unknown method/i.test(String((e && e.message) || e))) throw e;
    meUnknown = true;
    return call('social.state');
  });
}
setTimeout(() => readElsewhere().then((s: any) => ((elsewhere = (s && s.meElsewhere) || null), listeners.forEach((cb) => cb()))).catch(() => {}), 0);
on('social.me', (v: any) => {
  elsewhere = v || null;
  listeners.forEach((cb) => cb());
});
