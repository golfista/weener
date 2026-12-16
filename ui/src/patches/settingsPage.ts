// weener's settings as a page of Steam's own Settings, right below Security (user, 2026-12-09:
// "remove the weener tab … inside of settings, below security, and also in big picture").
//
// Steam's Settings (the desktop window and Big Picture alike) is one component fed
// `{ title, pages, fnSetNavigateToPage? }`, where `pages` is a list of `{ visible, title, icon,
// route, content }` (and "separator" entries). The page shown is the one whose route matches the
// window's address; switching pages replaces the address. weener adds its page after Security
// (Big Picture on Windows has no Security page: after Accessibility, where Security would be),
// and keeps Steam's page-switch function so "weener Settings" can open Settings on its page.

import type { JsxPatch } from '../steam/jsxhook';
import { WeenerPage } from '../pages/WeenerPage';
import { FreeGamesPage } from '../pages/FreeGamesPage';
import { withBoundary } from './boundary';
import { steamText, t } from '../i18n';

/** weener's own page: a throw shows a line instead of blanking Steam's Settings window (review 2026-12-15). */
function pageBoundary(create: (t: any, p: any, k?: any) => any, id: string, page: any) {
  return withBoundary(create, id, page, () => create('div', { style: { padding: '24px 0', color: '#8b929a' }, children: t('settings.page.load_error') }));
}

let settingsRoot = '/settings';
/** The weener page's route in Steam's Settings. */
export function weenerSettingsRoute(): string {
  return settingsRoot + '/weener';
}

// Steam's page-switch function of the desktop Settings window (set when it draws).
let desktopNavigate: ((route: string) => void) | null = null;
const wrapped = new WeakMap<Function, Function>();

/**
 * weener's page icon (user, 2026-12-09: "a shit icon svg in white like the shit emoji"): three
 * rounded tiers and a curled tip, the face cut out with a mask, in the colour Steam gives its page
 * icons (currentColor), like Steam's other settings icons.
 */
function icon(create: any) {
  const mask = 'weener-poop-face';
  const shape = (fill: string, key: string) =>
    create(
      'g',
      {
        fill,
        children: [
          create('rect', { x: 2.5, y: 15, width: 19, height: 6.5, rx: 3.25 }, 'b'),
          create('rect', { x: 4.75, y: 10.25, width: 14.5, height: 6, rx: 3 }, 'm'),
          create('rect', { x: 7.25, y: 6, width: 9.5, height: 5.5, rx: 2.75 }, 't'),
          create('path', { d: 'M10.6 6.6C10.4 4.6 11.7 3.2 13.9 2.4c-.5 1 0 1.9.8 2.5.9.7.8 1.6.3 2.1z' }, 'tip'),
        ],
      },
      key,
    );
  return create('svg', {
    viewBox: '0 0 24 24',
    'aria-hidden': true,
    children: [
      create(
        'defs',
        {
          children: create(
            'mask',
            {
              id: mask,
              children: [
                shape('#ffffff', 'white'),
                create('circle', { cx: 9.7, cy: 13.1, r: 1.25, fill: '#000000' }, 'le'),
                create('circle', { cx: 14.3, cy: 13.1, r: 1.25, fill: '#000000' }, 're'),
                create('path', { d: 'M8.4 17.4h7.2c-.4 1.8-1.9 2.9-3.6 2.9s-3.2-1.1-3.6-2.9z', fill: '#000000' }, 'mouth'),
              ],
            },
            'm',
          ),
        },
        'd',
      ),
      create('rect', { x: 0, y: 0, width: 24, height: 24, fill: 'currentColor', mask: `url(#${mask})` }, 'fill'),
    ],
  });
}

/** The Free games page's icon: a gift box, in Steam's icon colour (currentColor). */
function giftIcon(create: any) {
  return create('svg', {
    viewBox: '0 0 24 24',
    'aria-hidden': true,
    fill: 'currentColor',
    children: [
      create('rect', { x: 3, y: 8, width: 18, height: 4, rx: 1 }, 'lid'),
      create('rect', { x: 4.5, y: 12.5, width: 15, height: 8.5, rx: 1 }, 'box'),
      create('rect', { x: 11, y: 8, width: 2, height: 13, fill: '#000000', opacity: 0.35 }, 'ribbon'),
      create('path', { d: 'M12 7.6C10.6 4.2 7.4 3.4 6.6 5.1c-.8 1.6 1.4 2.9 5.4 2.5zm0 0c1.4-3.4 4.6-4.2 5.4-2.5.8 1.6-1.4 2.9-5.4 2.5z' }, 'bow'),
    ],
  });
}

const isSettingsList = (pages: any[]) =>
  pages.some((p) => p && typeof p === 'object' && typeof p.route === 'string' && /\/(security|accessibility|account|system)$/.test(p.route));

export const settingsPagePatch: JsxPatch = {
  id: 'weener-settings-page',
  apply(type, props, key, create) {
    if (!props || props.__weener || !Array.isArray(props.pages) || !('title' in props)) return;
    const pages: any[] = props.pages;
    if (!isSettingsList(pages) || pages.some((p) => p && typeof p.route === 'string' && p.route.endsWith('/weener'))) return;
    const first = pages.find((p) => p && typeof p.route === 'string');
    settingsRoot = String(first.route).replace(/\/[^/]+$/, '') || '/settings';
    const at = (end: string) => pages.findIndex((p) => p && typeof p.route === 'string' && p.route.endsWith(end) && p.visible !== false);
    let i = at('/security');
    if (i < 0) i = at('/accessibility');
    const page = { visible: true, title: 'weener', icon: icon(create), route: weenerSettingsRoute(), content: pageBoundary(create, 'weener-settings-page', create(WeenerPage, { inSettings: true })) };
    // its own page right under weener's (user, 2026-12-13: "this will be a tab under weener settings")
    const free = { visible: true, title: t('settings.page.free_games'), icon: giftIcon(create), route: settingsRoot + '/weener-free', content: pageBoundary(create, 'weener-free-games-page', create(FreeGamesPage, {})) };
    const next = [...pages];
    next.splice(i >= 0 ? i + 1 : next.length, 0, page, free);
    // Desktop Settings hands Steam's setter in; Big Picture passes none (then nothing is kept:
    // "weener Settings" opens the desktop window).
    const orig = props.fnSetNavigateToPage;
    let fn: any = undefined;
    if (typeof orig === 'function') {
      fn = wrapped.get(orig);
      if (!fn) {
        fn = (d: (route: string) => void) => ((desktopNavigate = d), orig(d));
        wrapped.set(orig, fn);
      }
    }
    return create(type, { ...props, pages: next, ...(fn ? { fnSetNavigateToPage: fn } : {}), __weener: true }, key);
  },
};

/** The title of Steam's Settings window in Steam's language ("Steam Settings"; Steam's own token, so it matches in every language). */
function settingsWindowTitle(): string {
  const s = steamText('#Settings_Title');
  return s.startsWith('#') ? 'Steam Settings' : s;
}

/**
 * Opens Steam's Settings window on one of its pages by the route's ending (e.g. '/storage'), and
 * resolves with that window once it shows (null if it didn't within 8 s).
 */
export function openSteamSettingsPage(ending: string): Promise<Window | null> {
  try {
    (window as any).SteamClient.URL.ExecuteSteamURL('steam://settings');
  } catch {}
  const start = Date.now();
  return new Promise((resolve) => {
    const go = () => {
      const pm = (window as any).g_PopupManager;
      const w: Window | undefined = pm && [...pm.m_mapPopups.values()].map((p: any) => p && p.m_popup && p.m_popup.window).find((x: any) => x && x.document && x.document.title === settingsWindowTitle());
      if (desktopNavigate && w) {
        try {
          desktopNavigate(settingsRoot + ending);
        } catch (e) {
          console.warn('[weener] open settings page', e);
        }
        return resolve(w);
      }
      if (Date.now() - start < 8000) setTimeout(go, 150);
      else resolve(null);
    };
    setTimeout(go, 150);
  });
}

/** Opens Steam's Settings window on weener's page (the menus' "weener Settings"). */
export function openWeenerSettings() {
  try {
    (window as any).SteamClient.URL.ExecuteSteamURL('steam://settings');
  } catch {}
  const start = Date.now();
  const go = () => {
    if (desktopNavigate) {
      try {
        desktopNavigate(weenerSettingsRoute());
      } catch (e) {
        console.warn('[weener] open settings page', e);
      }
      return;
    }
    if (Date.now() - start < 8000) setTimeout(go, 150);
  };
  setTimeout(go, 150);
}
