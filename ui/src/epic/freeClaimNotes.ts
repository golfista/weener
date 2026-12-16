// A free game weener claimed shows in Steam's notification list (the bell), like Steam's own
// announcements (user, 2026-12-13: "make it show here when it claims a free game successfully"): the
// game's picture, "Free game claimed", its name and where it went; a click opens its store page in
// Steam's browser. Only claims weener made (state "claimed"), never games that were already owned.
//
// Source: the Free games results epicd keeps (free.status; `image` and `link` recorded with each claim),
// read at start and on each `free.changed`, so a claim made while Steam's UI was reloading still shows.
// Each claim shows once (steamNotifications keeps its id); claims older than a week aren't added.

import { call, on } from '../ipc';
import { t } from '../i18n';
import { pushSteamNotification } from '../steam/steamNotifications';
import type { JsxPatch } from '../steam/jsxhook';
import { EPIC_LOGO_PATH, PLATFORM_LOGO_PATHS } from './logo';

const WEEK = 7 * 86400;
/** The entries' label in Steam's language (read when drawing, not at load). */
const label = () => t('freegames.notes.label');
/** The English label: entries made before Steam's language changed (or by an older weener) carry it. */
const LABEL_EN = 'Free game claimed';

interface Result {
  title?: string;
  state?: string;
  at?: number;
  image?: string;
  link?: string;
}

function epicArt(url: string | undefined): string {
  if (!url || !/^https:\/\/cdn\d*\.epicgames\.com\//.test(url)) return url && /^https:\/\//.test(url) ? url : '';
  // Epic's CDN resizes on request (FreeGamesPage does the same)
  return url + (url.includes('?') ? '&' : '?') + 'resize=1&w=368&h=208&quality=medium';
}

async function notifyClaims(status: any) {
  if (!status || typeof status !== 'object') return;
  const since = Date.now() / 1000 - WEEK;
  const claims: Array<{ id: string; r: Result; body: string }> = [];
  for (const a of Array.isArray(status.accounts) ? status.accounts : []) {
    const results = a && a.results && typeof a.results === 'object' ? a.results : {};
    for (const [key, r] of Object.entries(results) as Array<[string, Result]>) {
      if (r && r.state === 'claimed' && (r.at || 0) > since) claims.push({ id: `free_epic_${a.id}_${key}`, r, body: a.name ? t('freegames.notes.epic', { account: a.name }) : t('freegames.notes.epicAnon') });
    }
  }
  const steam = status.steam && typeof status.steam === 'object' ? status.steam : {};
  for (const [key, r] of Object.entries(steam) as Array<[string, Result]>) {
    if (r && r.state === 'claimed' && (r.at || 0) > since) claims.push({ id: `free_steam_${key}`, r, body: t('freegames.notes.steam') });
  }
  claims.sort((x, y) => (x.r.at || 0) - (y.r.at || 0));
  for (const c of claims) {
    try {
      await pushSteamNotification({ id: c.id, label: label(), title: c.r.title || t('freegames.notes.untitled'), body: c.body, image: epicArt(c.r.image), link: c.r.link, timestamp: c.r.at || Date.now() / 1000 });
    } catch (e) {
      console.warn('[weener] claim notification', e);
    }
  }
}

let started = false;
export function startFreeClaimNotes() {
  if (started) return;
  started = true;
  on('free.changed', (s: any) => void notifyClaims(s));
  // after Steam has loaded its own notifications
  setTimeout(() => {
    call('free.status')
      .then((s) => notifyClaims(s))
      .catch(() => {});
  }, 20_000);
}

/**
 * Debugging: a sample entry, not kept (gone after Steam's UI reloads): 'epic' (default) uses the first
 * current Epic giveaway's name and picture, 'steam' a Steam game's.
 */
export async function testClaimNotification(store: 'epic' | 'steam' = 'epic') {
  const list: any = await call('free.list').catch(() => null);
  if (store === 'steam') {
    const g = (list && Array.isArray(list.steam) ? list.steam : [])[0] || { appid: 220, title: 'Half-Life 2' };
    return pushSteamNotification(
      { id: 'test_' + Date.now(), label: label(), title: g.title, body: t('freegames.notes.steam') + ' (test)', image: `https://cdn.akamai.steamstatic.com/steam/apps/${g.appid}/header.jpg`, link: `https://store.steampowered.com/app/${g.appid}/`, timestamp: Date.now() / 1000 },
      false,
    );
  }
  const g = (list && Array.isArray(list.epic) ? list.epic : []).find((x: any) => !x.upcoming) || {};
  return pushSteamNotification(
    { id: 'test_' + Date.now(), label: label(), title: g.title || 'Test Game', body: t('freegames.notes.epicAnon') + ' (test)', image: epicArt(g.image), link: g.slug ? `https://store.epicgames.com/en-US/${g.page || 'p'}/${g.slug}` : 'https://store.epicgames.com/en-US/free-games', timestamp: Date.now() / 1000 },
    false,
  );
}

/**
 * A claim's row shows its store's logo where Steam puts its own (user, 2026-12-13: "show the egs icon if it
 * is a egs game", "does it show a steam logo when its a claimed steam game? and egs respectively"): the
 * Epic logo for Epic claims, Steam's for Steam claims. Steam's general-notification row gets
 * `{ data, icon, fallbackLogo }`, data being the parsed entry; weener's claims are its label with an Epic
 * or Steam store link. Steam's icon
 * class keeps its size; its colour is the label's (inline currentColor: the class paints icons white;
 * user, 2026-12-13: "make the egs logo dark like the text").
 */
export const claimIconPatch: JsxPatch = {
  id: 'freeClaimIcon',
  apply(type, props, key, create) {
    if (!props || !props.icon || !('fallbackLogo' in props)) return undefined;
    const d = props.data;
    if (!d || (d.display_name !== label() && d.display_name !== LABEL_EN) || typeof d.link !== 'string') return undefined;
    const epic = d.link.startsWith('https://store.epicgames.com/');
    if (!epic && !d.link.startsWith('https://store.steampowered.com/')) return undefined;
    if (props.icon && props.icon.props && props.icon.props['data-weener-store']) return undefined;
    const icon = create('svg', { className: 'SVGIcon_Button', viewBox: '0 0 24 24', fill: 'currentColor', style: { fill: 'currentColor' }, 'data-weener-store': epic ? 'epic' : 'steam', 'aria-label': epic ? 'Epic Games' : 'Steam', role: 'img', children: create('path', { d: epic ? EPIC_LOGO_PATH : PLATFORM_LOGO_PATHS.steam }) });
    return create(type, { ...props, icon }, key);
  },
};
