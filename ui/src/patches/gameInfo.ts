// The game page's info panel for Epic games, as for a Steam game.
//
// Steam's game page shows an info panel (cover, description, developer, release date,
// features); for shortcuts it shows "Some detailed information … is unavailable because it is
// a non-Steam game or mod" instead. The panel is a class component recognised by its
// `OnCoverClicked` / `OnPortraitContextMenu` methods, rendered with `{ overview, details, … }`
// and deciding with `overview.BIsModOrShortcut()`. For Epic games only this panel gets a
// read-only view of the overview that isn't a shortcut and carries Epic's release date; its
// description and developer come from the details store (answered from Epic's metadata, see
// properties.ts). Steam's data is never changed; on error Steam's own panel is shown.

import type { JsxPatch } from '../steam/jsxhook';
import { epicGame, isEpicApp } from '../epic/state';
import { withBoundary } from './boundary';
import { ensureEpicOverview, onEpicPlaytimeChanged } from '../library/sync';
import { useEffect, useState } from '../h';
import { launchDisplayStatus, onLaunchChanged } from '../epic/launching';
import { onJobsChanged } from '../epic/state';
import { epicDlcById, epicVecDlc } from '../epic/dlc';
import { epicNewsCount, loadEpicNews } from '../epic/news';
import { displayStatusView } from './installButton';
import { openInSteamBrowser } from '../steam/router';

const PATCH_ID = 'epic-game-info';
const views = new WeakMap<object, Map<number, any>>();

function infoView(overview: any, version = 0): any {
  let byVersion = views.get(overview);
  if (!byVersion) views.set(overview, (byVersion = new Map()));
  let view = byVersion.get(version);
  if (!view) {
    view = new Proxy(overview, {
      get(target, prop, receiver) {
        if (prop === 'BIsModOrShortcut' || prop === 'BIsShortcut') return () => false;
        // Steam derives the game id from BIsModOrShortcut(): without this Play sent the bare
        // appid and Steam tried to launch it as a Steam app ("Game configuration unavailable").
        if (prop === 'GetGameID') return () => target.GetGameID();
        if (prop === 'GetCanonicalReleaseDate') {
          const g = epicGame(target.appid);
          const rt = g && g.lib && g.lib.releaseDate;
          // Epic gives a date at midnight UTC; noon keeps the same day in every timezone.
          return () => (rt ? Number(rt) + 12 * 3600 : 0);
        }
        return Reflect.get(target, prop, receiver);
      },
    });
    // The info panel uses version 0; the play bar a newer one after play time changes.
    for (const k of [...byVersion.keys()]) if (k !== 0 && k !== version) byVersion.delete(k);
    byVersion.set(version, view);
  }
  return view;
}

export const gameInfoPatch: JsxPatch = {
  id: PATCH_ID,
  apply(type, props, key, create) {
    if (!props || !props.overview || !('details' in props)) return;
    if (typeof type !== 'function' || !type.prototype || typeof type.prototype.OnCoverClicked !== 'function' || typeof type.prototype.OnPortraitContextMenu !== 'function') return;
    if (!isEpicApp(props.overview.appid)) return;
    return withBoundary(create, PATCH_ID, create(type, { ...props, overview: infoView(props.overview) }), () => create(type, props), key);
  },
};

/**
 * The game page's sections. Steam's page body (`{ parentComponent, setSections, overview,
 * details, … }`) renders the sections named in `setSections`; for shortcuts Steam picks
 * `nonsteam` (the "non-Steam game" box), notes and screenshots. Epic games get Steam's game
 * sections that work without Steam's servers: the info panel, achievements, notes and
 * screenshots, and the activity feed when the game has news (Steam-only ones — friends,
 * community, store spotlights — stay out),
 * keeping whatever Steam added for the device (offline mode, controller).
 */
export const gameSectionsPatch: JsxPatch = {
  id: 'epic-game-sections',
  apply(type, props, key, create) {
    if (!props || !(props.setSections instanceof Set) || !('parentComponent' in props) || !props.overview) return;
    if (!isEpicApp(props.overview.appid)) return;
    const s = new Set<string>(props.setSections);
    if (!s.has('nonsteam')) return;
    s.delete('nonsteam');
    for (const name of ['info', 'achievements']) s.add(name);
    // Steam's DLC section when the game has Epic DLC.
    if (epicVecDlc(Number(props.overview.appid)).length) s.add('dlc');
    // Steam's activity feed when the game has news (epicd/src/news.rs, ui/src/epic/news.ts).
    const appid = Number(props.overview.appid);
    loadEpicNews(appid);
    if (epicNewsCount(appid)) s.add('activity');
    // Steam's "Friends who play", fed with Epic friends (ui/src/epic/friendsPlay.ts).
    s.add('friends');
    return create(type, { ...props, setSections: s }, key);
  },
};

/**
 * The play bar's game-info (i) button. Steam's play bar (`{ overview, details, stickyheader,
 * onGameInfoToggle, bShowInfoExpanded, … }`) hides it for shortcuts (`BIsModOrShortcut()`);
 * Epic games get the same non-shortcut view as the info panel, so Steam shows its button.
 */
/**
 * Redraws the play bar when the game's Epic play time changes (after a session, Epic's total
 * comes in with the next library refresh): a fresh view makes Steam render the new hours.
 */
function PlaytimeAware(props: { appId: number; render: (version: number) => any }) {
  const [n, bump] = useState(0);
  useEffect(() => onEpicPlaytimeChanged((id) => id === props.appId && bump((x: number) => x + 1)), [props.appId]);
  // ...and while an Epic launch changes step (the play bar's "Launching" / "Stopping" heading).
  useEffect(() => onLaunchChanged(() => bump((x: number) => x + 1)), []);
  // ...and when the game is installed or uninstalled (Space required / Cloud status).
  useEffect(() => onJobsChanged(() => bump((x: number) => x + 1)), []);
  return props.render(n);
}

/**
 * Pictures for Epic DLC in Steam's DLC tiles: the tile component (`{ item, appidParent, … }`)
 * uses `strStoreHeaderURL` when the item has no Steam header file; Epic's art goes there.
 */
export const dlcImagePatch: JsxPatch = {
  id: 'epic-dlc-image',
  apply(type, props, key, create) {
    if (!props || !props.item || !('appidParent' in props) || 'strStoreHeaderURL' in props) return;
    const d = epicDlcById(props.item.unAppID);
    if (!d || !d.dlc.image) return;
    return create(type, { ...props, strStoreHeaderURL: d.dlc.image }, key);
  },
};

const PRESALE_ONLY = 13;
export const playBarPatch: JsxPatch = {
  id: 'epic-play-bar',
  apply(type, props, key, create) {
    if (!props || !props.overview || !('onGameInfoToggle' in props) || !('stickyheader' in props) || !('bShowInfoExpanded' in props)) return;
    if (!isEpicApp(props.overview.appid)) return;
    ensureEpicOverview(props.overview);
    const bar = create(PlaytimeAware, { appId: Number(props.overview.appid), render: (version: number) => {
        const launch = launchDisplayStatus(Number(props.overview.appid));
        const view = infoView(props.overview, version);
        // A pre-order: Steam's pre-purchase state (EDisplayStatus 13), whose text is the release date.
        const g = epicGame(Number(props.overview.appid));
        const status = launch || (g && g.lib && g.lib.preorder ? PRESALE_ONLY : 0);
        return create(type, { ...props, overview: status ? displayStatusView(view, status) : view });
      } });
    return withBoundary(create, 'epic-play-bar', bar, () => create(type, props), key);
  },
};

/**
 * Big Picture's game page tabs (Activity / Your Stuff / Community / Game Info) come as a list of
 * `{ id, title: '#AppDetails_Tab_…', content }`. Community (Steam's community hub) has no Epic
 * counterpart and is left out. Activity stays (user, 2026-12-08): friends who play and the news
 * feed come through Steam's own stores, which weener answers for Epic games as on the desktop.
 */
const STEAM_ONLY_TABS = ['Community'];
function tabAppId(tabs: any[]): number | undefined {
  for (const t of tabs) {
    const p = t && t.content && t.content.props;
    const inner = p && p.children && p.children.props;
    const o = (inner && inner.overview) || (p && p.overview);
    if (o && o.appid) return Number(o.appid);
  }
  return undefined;
}
export const bigPictureTabsPatch: JsxPatch = {
  id: 'epic-bp-tabs',
  apply(type, props, key, create) {
    if (!props) return;
    for (const k of Object.keys(props)) {
      const v = props[k];
      if (!Array.isArray(v) || !v.some((t: any) => t && t.id === 'GameInfo' && typeof t.title === 'string' && t.title.startsWith('#AppDetails_Tab_'))) continue;
      const appId = tabAppId(v);
      if (appId === undefined || !isEpicApp(appId)) return;
      return create(type, { ...props, [k]: v.filter((t: any) => !STEAM_ONLY_TABS.includes(t && t.id)) }, key);
    }
  },
};

// Steam's Developer / Publisher links (`steam://openurl/<url>`) open the person's default browser
// for any site that isn't Steam's (seen 2026-12-09 on an Epic game's developer). A click on a Steam
// link to the Epic store opens it in Steam's own browser instead, like every other Epic page weener
// opens. Caught on the window (capture phase), before Steam's own handling: replacing the link
// component's render didn't hold (Steam's observer wrapper rebinds it per instance).
const EPIC_OPENURL = 'steam://openurl/https://store.epicgames.com/';
const watchedDocs = new WeakSet<Document>();
export function watchEpicStoreLinks(doc: Document | null | undefined) {
  if (!doc || watchedDocs.has(doc)) return;
  watchedDocs.add(doc);
  doc.addEventListener(
    'click',
    (e: MouseEvent) => {
      try {
        const t = e.target as Element | null;
        const a = t && t.closest ? (t.closest('a[href]') as HTMLAnchorElement | null) : null;
        const href = a ? a.getAttribute('href') || '' : '';
        if (!href.startsWith(EPIC_OPENURL)) return;
        e.preventDefault();
        e.stopPropagation();
        openInSteamBrowser(href.slice('steam://openurl/'.length));
      } catch (err) {
        console.warn('[weener] epic store link', err);
      }
    },
    true,
  );
}

/** Seeing Steam's Developer/Publisher row: make sure its window catches Epic store links. */
export const epicAssociationLinksPatch: JsxPatch = {
  id: 'epic-association-links',
  apply(type, props) {
    if (!props || !('association' in props) || !('data' in props)) return;
    if (typeof type !== 'function' || !type.prototype || typeof type.prototype.GetURL !== 'function') return;
    try {
      const pm = (window as any).g_PopupManager;
      const main = pm && pm.GetExistingPopup && pm.GetExistingPopup('SP Desktop_uid0');
      watchEpicStoreLinks(main && main.m_popup && main.m_popup.document);
    } catch {}
  },
};
