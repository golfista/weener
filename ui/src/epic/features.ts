// An Epic game's features on its page, as Steam shows a Steam game's (user, 2026-12-09):
// Steam's info panel lists Single-Player, Multi-Player, Co-op, Achievements, Cloud Saves,
// controller support… each through one row component ({ overview, feature, minimode }) that shows
// when the game has the matching Steam store category (overview.BHasStoreCategory). For an Epic
// game the row gets a read-only view of the game whose categories come from its Epic store tags
// (links.rs `info.tags`) and legendary's cloud-save data. One more row, "EGS game", comes first:
// Steam's own row drawn with the Epic logo (white like Steam's icons, so the row's style greys it).
//
// Also: Steam opens that info panel from the start for every non-Steam shortcut
// (`bShowGameInfo: BIsModOrShortcut() || …`); an Epic game starts closed like a Steam game and
// stays open once opened (Steam's own per-session set).

import type { JsxPatch } from '../steam/jsxhook';
import { call } from '../ipc';
import { epicGame, isEpicApp } from './state';
import { EPIC_LOGO_PATH } from './logo';
import { useEffect, useState } from '../h';
import { steamReact } from '../steam/modules';
import { t } from '../i18n';

/** Epic store tag id -> Steam store categories. */
const TAG_CATEGORIES: Record<string, number[]> = {
  '1370': [2], // Single Player -> Single-player
  '1203': [1], // Multiplayer -> Multi-player
  '29088': [1, 36], // Online Multiplayer -> Multi-player, Online PvP
  '1183': [1, 24], // Local Multiplayer -> Multi-player, Shared/Split Screen
  '22775': [1, 20], // MMO
  '1264': [9], // Co-op
  '1270': [9, 38], // Online Co-op
  '19847': [22], // Achievements
  '21894': [23], // Cloud Saves -> Steam Cloud
  '9549': [28], // Controller Support -> Full controller support
  '1179': [31], // VR
};

const STEAM_CLOUD = 23;
const cats = new Map<string, Set<number>>(); // appName -> categories
const loading = new Set<string>();
const listeners = new Set<() => void>();

function categoriesFrom(links: any, cloudSaves: boolean): Set<number> {
  const out = new Set<number>();
  const tags: string[] = (links && links.info && Array.isArray(links.info.tags) && links.info.tags) || [];
  for (const t of tags) for (const c of TAG_CATEGORIES[String(t)] || []) out.add(c);
  if (cloudSaves) out.add(STEAM_CLOUD);
  return out;
}

/** Steam's controller categories (Xbox 18/28, PS4 55/56, PS5 57/58, …). */
const CONTROLLER_CATEGORIES = [18, 28, 55, 56, 57, 58, 59, 60, 61, 62, 63];
let twins: Promise<Record<string, number>> | null = null;
/**
 * The Steam version's own controller categories, for an Epic game that is also on Steam (the twin
 * the art pipeline finds): Steam's store says which controllers the game supports (user,
 * 2026-12-09, comparing a Steam game's controller screen). null when it has no Steam version.
 */
async function twinControllerCategories(appName: string): Promise<number[] | null> {
  if (appName === 'Fortnite') return null;
  if (!twins) twins = call('games.steamApps').then((m: any) => m || {}).catch(() => ((twins = null), {}));
  const id = Number((await twins)[appName]) || 0;
  if (!id) return null;
  const r: any = await call('steam.categories', { appids: [id] }, 30000).catch(() => null);
  const c = r && r[String(id)];
  return c && Array.isArray(c.controller) ? c.controller.map(Number) : null;
}

function load(appName: string, cloudSaves: boolean) {
  if (cats.has(appName) || loading.has(appName)) return;
  loading.add(appName);
  Promise.all([call('games.links', { appName }, 30000).catch(() => null), twinControllerCategories(appName).catch(() => null)])
    .then(([l, twin]) => {
      const set = categoriesFrom(l, cloudSaves);
      if (twin) {
        for (const c of CONTROLLER_CATEGORIES) set.delete(c);
        for (const c of twin) set.add(c);
      }
      cats.set(appName, set);
    })
    .finally(() => {
      loading.delete(appName);
      for (const f of listeners) f();
    });
}

const views = new WeakMap<object, { set: Set<number>; view: any }>();
function viewWith(overview: any, set: Set<number>): any {
  const c = views.get(overview);
  if (c && c.set === set) return c.view;
  const view = new Proxy(overview, {
    get(target, prop, receiver) {
      if (prop === 'BHasStoreCategory') return (n: number) => set.has(Number(n)) || target.BHasStoreCategory(n);
      return Reflect.get(target, prop, receiver);
    },
  });
  views.set(overview, { set, view });
  return view;
}
// Every row answers yes: used to draw Steam's Single-Player row as the "EGS game" row.
const allYes = new WeakMap<object, any>();
function yesView(overview: any): any {
  let v = allYes.get(overview);
  if (!v) {
    v = new Proxy(overview, {
      get(target, prop, receiver) {
        if (prop === 'BHasStoreCategory') return () => true;
        return Reflect.get(target, prop, receiver);
      },
    });
    allYes.set(overview, v);
  }
  return v;
}

// The Epic logo as a white image the size of Steam's feature icons (52×32, drawn centred).
const LOGO_URL =
  'data:image/svg+xml;charset=utf-8,' +
  encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="52" height="32" viewBox="-10 -1.5 44 27.08"><path fill="#ffffff" d="${EPIC_LOGO_PATH}"/></svg>`);

/** Steam's Single-Player row with the Epic logo and "EGS game". */
function asEpicRow(el: any, steamLabel: string, label: string, depth = 0): any {
  if (!el || typeof el !== 'object' || depth > 5) return el;
  if (Array.isArray(el)) return el.map((c) => asEpicRow(c, steamLabel, label, depth + 1));
  const p = el.props;
  if (!p) return el;
  const React = steamReact();
  const next: any = {};
  if (el.type === 'img') {
    next.src = LOGO_URL;
    next.alt = label;
  }
  if (p.toolTipContent === steamLabel) next.toolTipContent = label;
  let kids = p.children;
  if (kids === steamLabel) kids = label;
  else if (kids !== undefined) kids = asEpicRow(kids, steamLabel, label, depth + 1);
  if (kids !== p.children) next.children = kids;
  return Object.keys(next).length ? React.cloneElement(el, next) : el;
}

const EPIC_ROW = -9549; // weener's own feature id
const SINGLE_PLAYER_FEATURE = 7; // the first row of Steam's list

function EpicFeature(pp: { __type: any; __props: any; __create: any }) {
  const { __type: type, __props: props, __create: create } = pp;
  const g = epicGame(Number(props.overview.appid));
  const appName = g ? g.appName : '';
  const [, redraw] = useState(0);
  useEffect(() => {
    const f = () => redraw((n: number) => n + 1);
    listeners.add(f);
    return () => {
      listeners.delete(f);
    };
  }, []);
  if (props.feature === EPIC_ROW) {
    // Steam's own row component, rendered as its Single-Player row, then relabelled.
    try {
      const steamProps = { ...props, feature: SINGLE_PLAYER_FEATURE, overview: yesView(props.overview) };
      const out = type.prototype.render.call({ props: steamProps, state: {}, context: {} });
      const lm = (window as any).LocalizationManager;
      // Steam's row is found by its own (localized) Single-Player text, then named in weener's text
      const steamLabel = String((lm && lm.LocalizeString && lm.LocalizeString('#AppDetails_Feature_SinglePlayer')) || '');
      return asEpicRow(out, steamLabel, t('gamepage.egs_game'));
    } catch (e) {
      console.warn('[weener] EGS game row', e);
      return null;
    }
  }
  if (!appName) return create(type, props);
  const set = cats.get(appName);
  if (!set) {
    load(appName, !!(g && g.lib && g.lib.cloudSaves));
    return create(type, props);
  }
  return create(type, { ...props, overview: viewWith(props.overview, set) });
}
const featureWrapper = (pp: any) => EpicFeature(pp);

// ---- Steam's controller screen (Controller Settings → "Controller Support Info") ----------------
// Steam words it from the app: a shortcut gets "This shortcut does not have controller support
// information available"; a game gets its support level and one tick per supported controller
// model, from its store categories. An Epic game's screen gets a read-only view of the game: not a
// shortcut, with its categories (the Steam version's when it has one, else Epic's tag).
const controllerViews = new WeakMap<object, { set: Set<number>; view: any }>();
function controllerView(app: any, set: Set<number>): any {
  const c = controllerViews.get(app);
  if (c && c.set === set) return c.view;
  const xbox = set.has(28) ? 2 : set.has(18) ? 1 : undefined;
  const view = new Proxy(app, {
    get(target, prop, receiver) {
      if (prop === 'BIsShortcut' || prop === 'BIsModOrShortcut') return () => false;
      if (prop === 'BHasStoreCategory') return (n: number) => set.has(Number(n)) || target.BHasStoreCategory(n);
      if (prop === 'xbox_controller_support' && xbox !== undefined) return xbox;
      return Reflect.get(target, prop, receiver);
    },
  });
  controllerViews.set(app, { set, view });
  return view;
}
function EpicControllerInfo(pp: { __type: any; __props: any; __create: any; appName: string; cloud: boolean }) {
  const [, bump] = useState(0);
  useEffect(() => {
    const f = () => bump((n: number) => n + 1);
    listeners.add(f);
    load(pp.appName, pp.cloud);
    return () => void listeners.delete(f);
  }, [pp.appName]);
  const set = cats.get(pp.appName) || new Set<number>();
  return pp.__create(pp.__type, { ...pp.__props, app: controllerView(pp.__props.app, set) });
}
export const epicControllerInfoPatch: JsxPatch = {
  id: 'epic-controller-info',
  apply(type, props, key, create) {
    if (!props || !props.app || !('controllerIndex' in props) || typeof props.app.BIsShortcut !== 'function') return;
    const appId = Number(props.appid ?? props.app.appid);
    if (!isEpicApp(appId)) return;
    const g = epicGame(appId);
    if (!g) return;
    return create(EpicControllerInfo, { __type: type, __props: props, __create: create, appName: g.appName, cloud: !!(g.lib && g.lib.cloudSaves) }, key);
  },
};

export const epicFeaturesPatch: JsxPatch = {
  id: 'epic-features',
  apply(type, props, key, create) {
    if (!props || props.__weenerFeature || !props.overview || !('feature' in props) || !('minimode' in props)) return;
    if (typeof type !== 'function' || !type.prototype || typeof type.prototype.render !== 'function') return;
    if (!isEpicApp(Number(props.overview.appid))) return;
    const row = (feature: number, k: any) => create(featureWrapper, { __type: type, __props: { ...props, feature, __weenerFeature: true }, __create: create }, k);
    // "EGS game" first, in the info panel's full list (it starts with Single-Player).
    if (props.feature === SINGLE_PLAYER_FEATURE && !props.minimode) {
      return create(steamReact().Fragment, { children: [row(EPIC_ROW, 'weener-egs'), row(props.feature, 'f')] }, key);
    }
    return row(props.feature, key);
  },
};

/** The game page (and its play bar) with Steam's per-session "info shown" set: Epic games start closed. */
const closedClasses = new WeakSet<any>();
export const epicInfoClosedPatch: JsxPatch = {
  id: 'epic-info-closed',
  apply(type, props) {
    if (typeof type !== 'function' || !(type as any).s_setGameInfoVisible || !((type as any).s_setGameInfoVisible instanceof Set)) return;
    if (closedClasses.has(type) || !type.prototype || typeof type.prototype.render !== 'function') return;
    closedClasses.add(type);
    const render = type.prototype.render;
    type.prototype.render = function (this: any, ...args: any[]) {
      if (!this.__weenerInfoInit) {
        this.__weenerInfoInit = true;
        try {
          const o = this.props && this.props.overview;
          const set: Set<number> = (type as any).s_setGameInfoVisible;
          // Steam's first state, before anything is drawn: open only if opened earlier this session.
          if (o && isEpicApp(Number(o.appid)) && this.state && this.state.bShowGameInfo && !set.has(o.appid)) this.state.bShowGameInfo = false;
        } catch {}
      }
      return render.apply(this, args);
    };
    void props;
  },
};

// ---- Pre-orders: Steam's pre-purchase line with the release date (user, 2026-12-09) ------------
//
// For a pre-purchased game (EDisplayStatus 13) Steam writes "Pre-Purchased" / "Available <date>" /
// "Coming soon" from the store item's release info, a react-query entry
// ["StoreItem", "app_<appid>", "include_release"] whose `release` is { is_coming_soon,
// coming_soon_display, steam_release_date, custom_release_date_message }. For an Epic shortcut
// Steam's store has nothing, so weener answers with the release date from Epic's store
// (links.rs info.released), and puts it back if Steam's own (empty) answer replaces it.
import { steamQueryClient } from '../steam/queryClient';
import { allEpicGames } from './state';

const releases = new Map<string, any>(); // query key part "app_<id>" -> StoreItem-shaped answer
let watchingStore = false;
function releaseKey(appId: number) {
  return ['StoreItem', 'app_' + appId, 'include_release'];
}
function watchStoreItems(qc: any) {
  if (watchingStore) return;
  watchingStore = true;
  qc.getQueryCache().subscribe((e: any) => {
    const q = e && e.query;
    const key = q && q.queryKey;
    if (!Array.isArray(key) || key[0] !== 'StoreItem' || key[2] !== 'include_release') return;
    const want = releases.get(String(key[1]));
    const have = q.state && q.state.data;
    if (want && (!have || !have.release)) setTimeout(() => qc.setQueryData(key, want), 0);
  });
}

export async function applyPreorderDates() {
  const qc = steamQueryClient();
  if (!qc) return;
  for (const g of allEpicGames()) {
    if (!g.lib || !g.lib.preorder) continue;
    try {
      const l: any = await call('games.links', { appName: g.appName }, 30000);
      const iso = l && l.info && l.info.released;
      const t = iso ? Math.floor(Date.parse(iso) / 1000) : 0;
      const future = t > Date.now() / 1000;
      const release = future
        ? { is_coming_soon: true, coming_soon_display: 'date_full', steam_release_date: t }
        : { is_coming_soon: !t, coming_soon_display: t ? undefined : 'text_comingsoon', steam_release_date: t || undefined };
      const answer = { appid: g.appId, id: g.appId, item_type: 0, release };
      releases.set('app_' + g.appId, answer);
      watchStoreItems(qc);
      qc.setQueryData(releaseKey(g.appId), answer);
    } catch (e) {
      console.warn('[weener] pre-order date', g.appName, e);
    }
  }
}
