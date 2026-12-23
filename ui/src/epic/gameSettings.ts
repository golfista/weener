// Per-game settings that Steam's Properties pages edit for Epic games (kept by epicd in
// data\gamesettings.json): the user's own launch options, the Steam Cloud toggle (Epic cloud
// saves), auto-update and background-download behaviour. Cached here so Steam's pages can
// read them synchronously.

import { call, on } from '../ipc';

export interface GameSettings {
  launchOptions?: string;
  cloudSync?: boolean;
  autoUpdate?: number;
  backgroundDownloads?: number;
  /** Linux: the Proton picked in Steam's Properties → Compatibility (Steam's internal name; '' = weener's default). */
  compatTool?: string;
  /** What Steam's menu showed for it ("Proton 10.0-3"), so epicd finds the folder if the name differs. */
  compatToolLabel?: string;
}

let all: Record<string, GameSettings> = {};

export async function loadGameSettings() {
  all = (await call('gameSettings.get')) || {};
}
// epicd changed them itself (launch options taken from the Epic Games Launcher)
on('gameSettings.changed', () => void loadGameSettings().catch(() => {}));

export function gameSettings(appName: string): GameSettings {
  return all[appName] || {};
}

export function setGameSetting<K extends keyof GameSettings>(appName: string, key: K, value: GameSettings[K]) {
  all[appName] = { ...(all[appName] || {}), [key]: value };
  call('gameSettings.set', { appName, key, value }).catch((e) => console.error('[weener] setting', e));
}
