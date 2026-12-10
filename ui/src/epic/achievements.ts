// Epic achievements in Steam's own achievements section.
//
// epicd runs `legendary achievements --json` (definitions + the player's unlocks, cached);
// here they're turned into Steam's `details.achievements` shape, which the game page's
// achievements section reads: { vecHighlight, vecUnachieved, vecAchievedHidden, nTotal,
// nAchieved }, each achievement { strID, strName, strDescription, bAchieved, rtUnlocked,
// strImage, bHidden, flAchieved (rarity %), flMinProgress, flCurrentProgress, flMaxProgress }.

import { call, on } from '../ipc';

const cache = new Map<string, any>(); // appName -> Steam shape (or null: no achievements)
const raw = new Map<string, any>(); // appName -> legendary's output
const pending = new Set<string>();
const listeners = new Set<(appName: string) => void>();

function unix(s: any): number {
  if (!s) return 0;
  const t = Date.parse(String(s).replace(' ', 'T'));
  return Number.isFinite(t) ? Math.floor(t / 1000) : 0;
}

function toSteam(a: any) {
  const progress = Number(a.progress || 0);
  const partial = progress > 0 && progress < 1;
  return {
    strID: String(a.name),
    strName: a.display_name || String(a.name),
    strDescription: a.description || '',
    bAchieved: !!a.unlocked,
    rtUnlocked: a.unlocked ? unix(a.unlock_date) : 0,
    strImage: a.icon_link || '',
    bHidden: !!a.hidden,
    flAchieved: a.rarity && typeof a.rarity.percent === 'number' ? a.rarity.percent : 0,
    flMinProgress: 0,
    flCurrentProgress: partial ? Math.round(progress * 100) : 0,
    flMaxProgress: partial ? 100 : 0,
  };
}

/** legendary's output -> Steam's `details.achievements`, or null when the game has none. */
export function steamAchievements(epic: any): any | null {
  if (!epic || !Number(epic.total_achievements)) return null;
  const done = [...(epic.completed || [])].map(toSteam).sort((a, b) => b.rtUnlocked - a.rtUnlocked);
  const open = [...(epic.in_progress || []), ...(epic.uninitiated || [])].map(toSteam).sort((a, b) => b.flAchieved - a.flAchieved);
  return {
    vecHighlight: done.filter((x) => !x.bHidden),
    vecUnachieved: open.filter((x) => !x.bHidden),
    vecAchievedHidden: done.filter((x) => x.bHidden),
    nTotal: Number(epic.total_achievements),
    nAchieved: Number(epic.user_unlocked ?? done.length),
  };
}

/** Steam-shaped achievements for a game if known; otherwise starts loading them. */
export function epicAchievements(appName: string): any | null | undefined {
  if (cache.has(appName)) return cache.get(appName);
  void loadAchievements(appName);
  return undefined;
}

export async function loadAchievements(appName: string, refresh = false) {
  if (pending.has(appName)) return;
  pending.add(appName);
  try {
    const data = await call('achievements.get', { appName, refresh }, 60000);
    raw.set(appName, data);
    cache.set(appName, steamAchievements(data));
    listeners.forEach((cb) => cb(appName));
  } catch {
    // Not owned by a signed-in account, or offline: no achievements shown.
  } finally {
    pending.delete(appName);
  }
}

export function onAchievementsChanged(cb: (appName: string) => void) {
  listeners.add(cb);
}

on('achievements.changed', (e: any) => {
  if (!e || !e.appName) return;
  raw.set(e.appName, e.data);
  cache.set(e.appName, steamAchievements(e.data));
  listeners.forEach((cb) => cb(e.appName));
});

/** legendary's output for a game, loading it if needed (null: none / not available). */
export async function epicAchievementData(appName: string): Promise<any | null> {
  if (!raw.has(appName)) await loadAchievements(appName);
  const d = raw.get(appName);
  return d && Number(d.total_achievements) ? d : null;
}

function allOf(d: any): any[] {
  const seen = new Set<string>();
  const out: any[] = [];
  for (const list of [d.completed, d.in_progress, d.uninitiated, d.hidden]) {
    for (const a of list || []) {
      if (seen.has(String(a.name))) continue;
      seen.add(String(a.name));
      out.push(a);
    }
  }
  return out;
}
const keyOf = (a: any, i: number) => (/^\d+$/.test(String(a.name)) ? Number(a.name) : 100000 + i);

/** Steam's achievement schema ("local game achievements") for an Epic game. */
export function steamSchema(appid: number, d: any, language: string) {
  const achievements = allOf(d).map((a, i) => {
    const partial = Number(a.progress || 0) > 0 && Number(a.progress) < 1;
    return {
      internal_key: keyOf(a, i),
      api_name: String(a.name),
      name: a.display_name || String(a.name),
      description: a.description || '',
      hidden: !!a.hidden,
      archived: false,
      icon_achieved: a.icon_link || undefined,
      icon_unachieved: a.icon_link || undefined,
      groupid: 0,
      min_progress: partial ? 0 : undefined,
      max_progress: partial ? 100 : undefined,
    };
  });
  return {
    appid,
    language,
    groups: [{ id: 0, name: undefined, archived: false, ispublic: true, developeronly: false, dlcappid: 0, order: -1, achievements }],
    schema_hash: 0,
    schema_version: 0,
  };
}

/** Steam's per-user achievement record for an Epic game. */
export function steamUserAchievements(appid: number, steamid: string, d: any) {
  const achievements: Record<number, any> = {};
  let done = 0;
  allOf(d).forEach((a, i) => {
    const k = keyOf(a, i);
    const partial = Number(a.progress || 0) > 0 && Number(a.progress) < 1;
    if (a.unlocked) done++;
    achievements[k] = { internal_key: k, unlocked: !!a.unlocked, unlock_time: a.unlocked ? unix(a.unlock_date) : 0, progress: partial ? Math.round(Number(a.progress) * 100) : undefined };
  });
  const total = Number(d.total_achievements) || 0;
  return {
    appid,
    steamid,
    achievements,
    groups: { 0: { groupid: 0, is_achievable: true, completed_achievements: done, is_completed: total > 0 && done >= total, time_completed: undefined } },
    schema_hash: 0,
  };
}
