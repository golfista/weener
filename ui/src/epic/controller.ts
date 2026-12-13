// Controller support for Epic games (user, 2026-12-09: "Yes, build it"), Steam's own setting:
// Properties → Controller → "Override for <game>" (SteamClient.Apps.SetThirdPartyControllerConfiguration:
// 0 Disable Steam Input, 1 Use default settings, 2 Enable Steam Input).
//
// A non-Steam shortcut gets Steam Input for every controller by default, so a game that reads
// controllers itself sees them twice. For an installed Epic game whose Epic store page has the
// "Controller Support" tag (epicd links.rs), weener used to set Disable Steam Input (no longer, see
// apply() below), which is what Steam does
// for games that support controllers: the game reads Xbox / PlayStation / Switch controllers itself;
// a Steam Controller still goes through Steam Input (Steam keeps that one). Games without controller
// support keep Steam's default (Steam Input translates for them).
// Only when the setting is still "Use default settings", and only once per game: a choice made in
// Properties is never changed afterwards.

import { call } from '../ipc';
import { allEpicGames, onInstalledChanged } from './state';
import { setEpicControllerSupport } from '../library/sync';

const DONE_KEY = 'weener.controllerSet';

function done(): Set<number> {
  try {
    return new Set(JSON.parse(localStorage.getItem(DONE_KEY) || '[]'));
  } catch {
    return new Set();
  }
}
function markDone(id: number) {
  const s = done();
  s.add(id);
  try {
    localStorage.setItem(DONE_KEY, JSON.stringify([...s]));
  } catch {}
}

/** Steam's current Steam Input override for an app (from its app details), or null. */
function currentSetting(appId: number): Promise<number | null> {
  return new Promise((resolve) => {
    const apps = (window as any).SteamClient?.Apps;
    if (!apps || typeof apps.RegisterForAppDetails !== 'function') return resolve(null);
    let reg: any = null;
    const timer = setTimeout(() => (reg && reg.unregister && reg.unregister(), resolve(null)), 5000);
    try {
      reg = apps.RegisterForAppDetails(appId, (d: any) => {
        clearTimeout(timer);
        try {
          reg && reg.unregister && reg.unregister();
        } catch {}
        const v = d && d.eEnableThirdPartyControllerConfiguration;
        resolve(typeof v === 'number' ? v : null);
      });
    } catch {
      clearTimeout(timer);
      resolve(null);
    }
  });
}

/**
 * Every Epic game (installed or not): Steam's controller badge and filter from the tag. Cached
 * answers come at once; games epicd hasn't asked Epic about yet are asked one at a time.
 */
let badgesRunning = false;
async function badges() {
  if (badgesRunning) return;
  badgesRunning = true;
  try {
    for (const g of allEpicGames()) {
      const t = Date.now();
      const links: any = await call('games.links', { appName: g.appName }).catch(() => null);
      if (links && links.controller === true) setEpicControllerSupport(g.appId, 2);
      // An answer that took a while came from Epic: space the next ones out.
      if (Date.now() - t > 300) await new Promise((r) => setTimeout(r, 1500));
    }
  } finally {
    badgesRunning = false;
  }
}

// Steam Input (user, 2026-12-12: "fn needs steaminput for switch and generic controllers", then "if
// its easier just enable steam input"): weener no longer turns Steam Input off. Fortnite gets Enable
// Steam Input (Switch and generic controllers need it; Steam's per-game setting is one switch for every
// controller type), other games keep Steam's default. Where weener itself had set Disable Steam Input
// (the games in DONE_KEY), it goes back once; a choice made in Properties since is never touched.
const DONE2_KEY = 'weener.steamInput2';
function done2(): Set<number> {
  try {
    return new Set(JSON.parse(localStorage.getItem(DONE2_KEY) || '[]'));
  } catch {
    return new Set();
  }
}
function markDone2(id: number) {
  const s = done2();
  s.add(id);
  try {
    localStorage.setItem(DONE2_KEY, JSON.stringify([...s]));
  } catch {}
}

let running = false;
async function apply() {
  if (running) return;
  running = true;
  try {
    const weenerSet = done();
    const skip = done2();
    for (const g of allEpicGames()) {
      if (!g.installed || !g.appId || skip.has(g.appId)) continue;
      const now = await currentSetting(g.appId);
      if (now === null) continue; // Steam didn't say: ask again later
      const apps = (window as any).SteamClient.Apps;
      if (g.appName === 'Fortnite') {
        // default, or the Disable weener set itself: Enable
        if (now === 1 || (now === 0 && weenerSet.has(g.appId))) {
          apps.SetThirdPartyControllerConfiguration(g.appId, 2);
          console.log('[weener] controller: Fortnite: Steam Input on (Switch and generic controllers)');
        }
      } else if (now === 0 && weenerSet.has(g.appId)) {
        apps.SetThirdPartyControllerConfiguration(g.appId, 1);
        console.log(`[weener] controller: ${g.title}: back to Steam's default Steam Input`);
      }
      markDone2(g.appId);
    }
  } finally {
    running = false;
  }
}

/** Once Epic games are known, and again when one is installed. */
export function startControllerSupport() {
  setTimeout(() => void apply().then(() => badges()), 20000);
  onInstalledChanged(() => void setTimeout(() => void apply(), 5000));
}
