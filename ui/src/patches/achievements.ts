// Epic achievements in Steam's own achievements UI (game page section, achievements page).
//
// Steam's achievements views get their data through a provider component whose props include
// `fnFetchLocalGameAchievements` (schema), `fnFetchLocalUserAchievements` (the user's unlocks),
// `fnGetAchievementIconURL` and `AppArtwork`; Steam merges what those return over its own
// service data. For Epic games they return the game's Epic achievements (via epicd/legendary)
// in Steam's shapes, and icon URLs are Epic's own; every other app goes to Steam's functions.

import type { JsxPatch } from '../steam/jsxhook';
import { epicGame, epicGameByName, isEpicApp } from '../epic/state';
import { epicAchievementData, onAchievementsChanged, steamSchema, steamUserAchievements } from '../epic/achievements';
import { steamQueryClient } from '../steam/queryClient';

/** Epic's rarity as Steam's global percentages (keyed by internal_key), so rarity shows too. */
function setRarity(appid: number, schema: any, d: any) {
  const qc = steamQueryClient();
  if (!qc) return;
  const byName = new Map<string, number>();
  for (const list of [d.completed, d.in_progress, d.uninitiated, d.hidden]) for (const a of list || []) if (a.rarity && typeof a.rarity.percent === 'number') byName.set(String(a.name), a.rarity.percent);
  const percentages: Record<number, number> = {};
  for (const a of schema.groups[0].achievements) if (byName.has(a.api_name)) percentages[a.internal_key] = byName.get(a.api_name)!;
  rarity.set(appid, percentages);
  watchRarity(qc);
  qc.setQueryData(['achievements', appid, 'globalpercentages'], { percentages });
}

// Steam also asks its own service for the percentages; for an Epic app that answer is empty and
// can arrive after weener's. Put Epic's back whenever that happens.
const rarity = new Map<number, Record<number, number>>();
let watching = false;
function watchRarity(qc: any) {
  if (watching) return;
  watching = true;
  qc.getQueryCache().subscribe((e: any) => {
    const q = e && e.query;
    const key = q && q.queryKey;
    if (!Array.isArray(key) || key[0] !== 'achievements' || key[2] !== 'globalpercentages') return;
    const want = rarity.get(Number(key[1]));
    const have = q.state && q.state.data && q.state.data.percentages;
    if (want && Object.keys(want).length && (!have || !Object.keys(have).length)) setTimeout(() => qc.setQueryData(key, { percentages: want }), 0);
  });
}

// When a game's Epic achievements change (after a play session), Steam asks again.
onAchievementsChanged((appName) => {
  const qc = steamQueryClient();
  const g = epicGameByName(appName);
  if (qc && g) qc.invalidateQueries({ queryKey: ['achievements', g.appId] });
});

const wrapped = new WeakMap<Function, Function>();
function wrapOnce(fn: Function | undefined, make: (orig: Function) => Function): Function | undefined {
  if (!fn) return fn;
  let w = wrapped.get(fn);
  if (!w) {
    w = make(fn);
    wrapped.set(fn, w);
  }
  return w;
}

export const achievementsPatch: JsxPatch = {
  id: 'epic-achievements',
  apply(type, props, key, create) {
    if (!props || typeof props.fnFetchLocalGameAchievements !== 'function' || !('fnFetchLocalUserAchievements' in props) || !('AppArtwork' in props)) return;
    const next = {
      ...props,
      fnFetchLocalGameAchievements: wrapOnce(props.fnFetchLocalGameAchievements, (orig) => async (appid: number, ...rest: any[]) => {
        const g = isEpicApp(Number(appid)) ? epicGame(Number(appid)) : null;
        if (!g) return orig(appid, ...rest);
        const d = await epicAchievementData(g.appName);
        if (!d) return { appid: Number(appid), language: 'english', groups: [], schema_hash: 0, schema_version: 0 };
        const schema = steamSchema(Number(appid), d, 'english');
        setTimeout(() => setRarity(Number(appid), schema, d), 0);
        return schema;
      }),
      fnFetchLocalUserAchievements: wrapOnce(props.fnFetchLocalUserAchievements, (orig) => async (appid: number, steamid: string, ...rest: any[]) => {
        const g = isEpicApp(Number(appid)) ? epicGame(Number(appid)) : null;
        if (!g) return orig(appid, steamid, ...rest);
        const d = await epicAchievementData(g.appName);
        return d ? steamUserAchievements(Number(appid), steamid, d) : undefined;
      }),
      fnGetAchievementIconURL: wrapOnce(props.fnGetAchievementIconURL, (orig) => (appid: number, icon: string, ...rest: any[]) => {
        if (isEpicApp(Number(appid)) && /^https?:\/\//.test(String(icon))) return icon;
        return orig(appid, icon, ...rest);
      }),
    };
    return create(type, next, key);
  },
};
