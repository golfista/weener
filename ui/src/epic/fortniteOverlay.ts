// Fortnite's Steam overlay notifications at the bottom left (user, 2026-12-09: "for fortnite only").
// Steam keeps a notification position per game: a Steam game sets it through the Steamworks API
// (SetOverlayNotificationPosition), which reaches Steam's window store as
// OnOverlayNotificationPositionChanged(appid, position, hInset, vInset); Steam stores it in its
// per-app map and every overlay window for that app uses it (new ones when they're created). weener
// makes the same call for Fortnite's shortcut, so Steam's global setting and other games are untouched.

import { allEpicGames } from './state';
import { onLaunchChanged } from './launching';

const BOTTOM_LEFT = 2; // Steam's ENotificationPosition: 0 top left, 1 top right, 2 bottom left, 3 bottom right

function apply() {
  try {
    const ws = (window as any).SteamUIStore && (window as any).SteamUIStore.WindowStore;
    const fortnite = allEpicGames().find((g) => g.appName === 'Fortnite');
    if (!ws || !fortnite || typeof ws.OnOverlayNotificationPositionChanged !== 'function') return;
    const now = ws.m_mapAppOverlayPosition && ws.m_mapAppOverlayPosition.get(fortnite.appId);
    if (now && now.position === BOTTOM_LEFT) return;
    ws.OnOverlayNotificationPositionChanged(fortnite.appId, BOTTOM_LEFT, -1, -1);
  } catch {}
}

export function startFortniteOverlayPosition() {
  setTimeout(apply, 15000);
  onLaunchChanged(apply);
}
