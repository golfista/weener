// The links row under an Epic game's play bar, with Epic's equivalents of Steam's links.
//
// Steam builds the row from a list (`{ label, url }` or `{ label, link, appid }`) and renders it
// with a component that takes `{ links, overview, details, workshopVisible, … }`. Shortcuts get an
// empty list. Epic games get: Store Page (the game's Epic store page), DLC (its add-ons; for
// Fortnite "Item Shop", user 2026-12-08) and Support (the publisher's support page). Community
// Hub, Points Shop, Discussions, Guides and Workshop have no Epic equivalent and stay out.
// epicd works the links out (games.links, links.rs); Steam's own link component opens them.

import { h, useEffect, useState } from '../h';
import type { JsxPatch } from '../steam/jsxhook';
import { epicGame, isEpicApp } from '../epic/state';
import { call } from '../ipc';
import { withBoundary } from './boundary';
import { currentPath, openInSteamBrowser } from '../steam/router';
import { propertiesScope } from './properties';
import { epicDlcById } from '../epic/dlc';
import { onSteamTwins, steamTwinOf } from '../epic/news';
import { steamTooltip } from '../steam/restart';
import { PLATFORM_LOGO_PATHS } from '../epic/logo';
import { t } from '../i18n';

/** The Steam store page of an Epic game's Steam version (its "twin"), in Steam's own store. */
export function steamStoreUrl(steamAppId: number): string {
  return `https://store.steampowered.com/app/${steamAppId}/`;
}

interface EpicLinks {
  dlcPages?: Record<string, string>;
  store: string | null;
  dlc: string | null;
  dlcLabel: string | null;
  support: string | null;
}

const answers = new Map<string, Promise<EpicLinks | null>>();
function linksFor(appName: string): Promise<EpicLinks | null> {
  let p = answers.get(appName);
  if (!p) {
    // a failed answer isn't kept: the next visit asks again (review 2026-12-15)
    p = call('games.links', { appName }, 30000).catch(() => (answers.delete(appName), null));
    answers.set(appName, p);
  }
  return p;
}
const known = new Map<string, EpicLinks | null>();

/** Steam's own wording for its link labels (the user's language), with English fallbacks. */
function loc(token: string, fallback: string): string {
  try {
    const L = (window as any).LocalizationManager;
    const s = L && typeof L.LocalizeString === 'function' ? L.LocalizeString(token) : null;
    if (typeof s === 'string' && s && s !== token) return s;
  } catch {}
  return fallback;
}

function steamLinks(l: EpicLinks | null | undefined, twin: number): any[] {
  if (!l) return [];
  const out: any[] = [];
  if (l.store) out.push({ label: loc('#AppDetails_Links_Store', 'Store Page'), url: l.store });
  // The same game on Steam (user, 2026-12-15: "add a steam store page button")
  if (twin) out.push({ label: t('gamepage.links.steam_store_page'), url: steamStoreUrl(twin) });
  if (l.dlc) out.push({ label: (l.dlcLabel === 'Item Shop' ? t('gamepage.links.item_shop') : l.dlcLabel) || loc('#AppDetails_Links_DLC', 'DLC'), url: l.dlc });
  // Like Steam's Support link, always there: the publisher's page, else Epic's help site.
  out.push({ label: loc('#AppDetails_Link_Support', 'Support'), url: l.support || 'https://www.epicgames.com/help/' });
  return out;
}

function EpicLinkRow(props: { type: any; steamProps: any; appName: string; appId: number }) {
  const [, bump] = useState(0);
  useEffect(() => onSteamTwins(() => bump((n: number) => n + 1)), []);
  useEffect(() => {
    if (known.has(props.appName)) return;
    let live = true;
    linksFor(props.appName).then((l) => {
      if (l) known.set(props.appName, l);
      if (live) bump((n: number) => n + 1);
    });
    return () => {
      live = false;
    };
  }, [props.appName]);
  return h(props.type, { ...props.steamProps, links: steamLinks(known.get(props.appName), steamTwinOf(props.appId)) });
}

export const gameLinksPatch: JsxPatch = {
  id: 'epic-game-links',
  apply(type, props, key, create) {
    if (!props || !Array.isArray(props.links) || !props.overview || !('details' in props)) return;
    const appId = Number(props.overview.appid);
    if (!isEpicApp(appId)) return;
    const g = epicGame(appId);
    if (!g) return;
    return withBoundary(create, 'epic-game-links', create(EpicLinkRow, { type, steamProps: props, appName: g.appName, appId }), () => create(type, props), key);
  },
};

/** The Epic store's DLC page for an Epic game (all-dlc/<slug>), in Steam's browser. */
export function openEpicDlcStore(appId: number) {
  const g = epicGame(appId);
  if (!g) return;
  linksFor(g.appName).then((l) => {
    const slug = l && l.store ? /\/p\/([^/?#]+)/.exec(l.store) : null;
    openInSteamBrowser(slug ? `https://store.epicgames.com/all-dlc/${slug[1]}?sortBy=relevancy&sortDir=DESC&count=40` : (l && l.store) || `https://store.epicgames.com/en-US/browse?q=${encodeURIComponent(g.title)}`);
  });
}

/**
 * Steam's "View DLC In Store" (game page DLC section, its secondary action) and "View more in
 * Store" (Properties → DLC button) go to Steam's store; for Epic games they open the Epic
 * store's DLC page. Found by their localized labels; the app is the open game page's, or the
 * Properties dialog's.
 */
export const dlcStorePatch: JsxPatch = {
  id: 'epic-dlc-store',
  apply(type, props, key, create) {
    if (!props || !props.secondaryAction || !props.primaryAction) return;
    const sectionLabel = loc('#AppDetails_SectionTitle_DLC', 'DLC');
    if (props.label === sectionLabel) {
      const m = /^\/library\/app\/(\d+)/.exec(currentPath());
      const appId = m ? Number(m[1]) : 0;
      if (!appId || !isEpicApp(appId)) return;
      return create(type, { ...props, secondaryAction: { ...props.secondaryAction, action: () => openEpicDlcStore(appId) } }, key);
    }
    if (typeof props.onClick === 'function' && props.children === loc('#AppProperties_Dlc_ViewInStore', 'View more in Store')) {
      const appId = propertiesScope();
      if (appId === null || !isEpicApp(appId)) return;
      return create(type, { ...props, onClick: () => openEpicDlcStore(appId) }, key);
    }
  },
};

/**
 * Properties → DLC: a DLC's name/picture link (`href` = Steam's store page for its id) opens the
 * DLC's own Epic store page instead (by title from Epic's catalog; else the game's all-DLC page),
 * through steam://openurl like Steam's own web links.
 */
/** A DLC's page from Epic's catalog by title; catalog titles can be shorter ("… Content"). */
function dlcPage(l: EpicLinks | null | undefined, title: string): string | undefined {
  const pages = l && l.dlcPages;
  if (!pages) return undefined;
  const t = title.toLowerCase();
  if (pages[t]) return pages[t];
  let best: string | undefined;
  for (const k of Object.keys(pages)) if ((t.startsWith(k) || k.startsWith(t)) && (!best || k.length > best.length)) best = k;
  return best ? pages[best] : undefined;
}

export const dlcLinkPatch: JsxPatch = {
  id: 'epic-dlc-link',
  hosts: true,
  apply(type, props, key, create) {
    if (!props || typeof props.href !== 'string' || !props.href.startsWith('steam://')) return;
    const m = /(\d{9,10})/.exec(props.href);
    const d = m ? epicDlcById(Number(m[1])) : undefined;
    if (!d) return;
    const g = epicGame(d.baseAppId);
    if (!g) return;
    const l = known.get(g.appName);
    if (l === undefined) void linksFor(g.appName).then((x) => known.set(g.appName, x));
    const page = dlcPage(l, d.dlc.title) || (l && l.store && l.store.replace(/\/en-US\/p\/([^/?#]+).*/,'/all-dlc/$1?sortBy=relevancy&sortDir=DESC&count=40')) || `https://store.epicgames.com/en-US/browse?q=${encodeURIComponent(d.dlc.title)}`;
    // Opened in Steam's own browser (steam://openurl follows the default-browser setting).
    const open = (e: any) => {
      e.preventDefault();
      e.stopPropagation();
      openInSteamBrowser(page);
    };
    return create('span', { style: { display: 'contents' }, onClickCapture: open, children: create(type, { ...props, href: page }) }, key);
  },
};

/**
 * Steam's Developer and Publisher lines on an Epic game's page (`{ association, data, label }`): a
 * small Steam logo after the names, "View on Steam", opening that company on Steam's store, as
 * Steam's own game pages link them (user, 2026-12-15: "a view on steam button next to the developer
 * name, it can be a steam icon", "also for the publisher", "center the icon and style the button like
 * a steam hover"): Steam's own tooltip, and Steam's icon-button hover. Only for games that are also on
 * Steam. The component has no app id: the open game page's is used.
 */
const ASSOCIATION_KEY: Record<string, string> = { developer: 'rgDevelopers', publisher: 'rgPublishers' };
export const steamTwinDeveloperPatch: JsxPatch = {
  id: 'epic-steam-twin-developer',
  apply(type, props, key, create) {
    if (!props || !ASSOCIATION_KEY[props.association] || !('data' in props) || ours.has(props)) return;
    const m = /^\/library\/app\/(\d+)/.exec(currentPath());
    const appId = m ? Number(m[1]) : 0;
    if (!appId || !isEpicApp(appId) || !steamTwinOf(appId)) return;
    const names: string[] = ((props.data && props.data[ASSOCIATION_KEY[props.association]]) || []).map((x: any) => x && x.strName).filter((n: any) => typeof n === 'string' && n);
    if (!names.length) return;
    const url = `https://store.steampowered.com/search/?${props.association}=${encodeURIComponent(names[0])}`;
    const copy = { ...props };
    ours.add(copy);
    const button = create(
      'button',
      {
        type: 'button',
        'aria-label': t('gamepage.links.view_on_steam'),
        className: 'weener-view-on-steam',
        onClick: (e: any) => {
          e.preventDefault();
          e.stopPropagation();
          openInSteamBrowser(url);
        },
        onMouseEnter: (e: any) => {
          e.currentTarget.style.background = 'rgba(103, 112, 123, 0.5)';
          e.currentTarget.style.color = '#ffffff';
        },
        onMouseLeave: (e: any) => {
          e.currentTarget.style.background = 'transparent';
          e.currentTarget.style.color = '#8b929a';
        },
        style: { display: 'flex', alignItems: 'center', justifyContent: 'center', margin: '-4px 0 -4px 6px', padding: 0, width: 22, height: 22, border: 0, borderRadius: 2, background: 'transparent', color: '#8b929a', cursor: 'pointer', flex: '0 0 auto', transition: 'background 0.15s, color 0.15s' },
        children: create('svg', { viewBox: '0 0 24 24', width: 14, height: 14, 'aria-hidden': true, style: { display: 'block' }, children: create('path', { d: PLATFORM_LOGO_PATHS.steam, fill: 'currentColor' }) }),
      },
      'b',
    );
    const Tip = steamTooltip();
    const icon = Tip ? create(Tip, { toolTipContent: t('gamepage.links.view_on_steam'), direction: 'top', children: button }, 'steam') : create('span', { title: t('gamepage.links.view_on_steam'), style: { display: 'flex' }, children: button }, 'steam');
    // the row and the icon side by side, the icon centred on the text: Steam's row has an 8 px gap
    // under it, which moves to the pair (centred with it, the icon sat 4 px low)
    const css = create('style', { children: '.weener-association-row > :first-child { margin-bottom: 0 !important; }' }, 'css');
    return create('div', { className: 'weener-association-row', style: { display: 'flex', alignItems: 'center', marginBottom: 8 }, children: [create(type, copy, 'row'), icon, css] }, key);
  },
};
const ours = new WeakSet<object>();
