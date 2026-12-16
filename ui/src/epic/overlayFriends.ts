// Epic friends in the in-game overlay (user, 2026-12-08: "both egs and steam friends in the overlay").
//
// The overlay's toolbar draws one Steam button per window kind (`{ app, details, window }` →
// `{ windowType, onToggle, bToggled, className, … }` → Steam's button and tooltip). Right after its
// Friends button weener adds the same button again, with the Epic logo and "Epic Friends": it opens
// the Epic friends window (Steam's own Friends List with the Epic friends) as a pop-up of that game's
// overlay, next to Steam's own Friends List. Steam's own button and window are untouched.

import type { JsxPatch } from '../steam/jsxhook';
import { steamModules } from '../steam/modules';
import { useEffect, useState } from '../h';
import { EPIC_LOGO_PATH } from './logo';
import { epicFriendsInOverlayOpen, onEpicOverlayChanged, toggleEpicFriendsInOverlay } from './friendsWindow';
import { isEpicApp } from './state';
import { t } from '../i18n';

const FRIENDS = 'FriendsList';
// Steam hides these for non-Steam shortcuts (`buttonVisible: app => !app.BIsShortcut()`); Epic games
// have their data (Epic play time, Epic friends who play, Epic achievements), so they show them.
const EPIC_DATA_WINDOWS = ['GameOverview', 'Achievements'];

/** A read-only view of the overlay's app for those buttons: not a shortcut (Steam's object untouched). */
const notShortcutViews = new WeakMap<object, any>();
function notShortcut(app: any): any {
  let v = notShortcutViews.get(app);
  if (!v) {
    v = new Proxy(app, {
      get(t, prop) {
        if (prop === 'BIsShortcut') return () => false;
        const val = Reflect.get(t, prop, t);
        return typeof val === 'function' ? val.bind(t) : val;
      },
    });
    notShortcutViews.set(app, v);
  }
  return v;
}
const MARK = 'weener-epic-friends';

/** The overlay (its browser) a toolbar belongs to, by the game it shows. */
function overlayBrowser(app: any): any {
  try {
    const appid = Number(app && app.appid);
    const w = (window as any).SteamUIStore.WindowStore.SteamUIWindows.find((x: any) => x.DesktopOverlay && x.params && Number(x.params.appid) === appid);
    return w ? w.params.browserInfo : null;
  } catch {
    return null;
  }
}

function EpicFriendsButton(p: { type: any; props: any }) {
  const [, bump] = useState(0);
  useEffect(() => onEpicOverlayChanged(() => bump((n: number) => n + 1)), []);
  const create = steamModules()!.jsxRuntime.jsx;
  const browser = overlayBrowser(p.props.app);
  if (!browser || !(window as any).__weenerEpicStore) return null;
  return create(p.type, {
    ...p.props,
    className: MARK,
    bToggled: epicFriendsInOverlayOpen(browser),
    onToggle: () => toggleEpicFriendsInOverlay(browser),
    __weenerEpicFriends: true,
  });
}

export const overlayEpicFriendsPatch: JsxPatch = {
  id: 'overlay-epic-friends',
  apply(type, props, key, create) {
    if (!props) return;
    // Game Overview / Achievements for an Epic game.
    if (EPIC_DATA_WINDOWS.includes(props.window) && props.app && typeof props.app.appid === 'number' && isEpicApp(props.app.appid) && !props.__weenerEpicData) {
      return create(type, { ...props, app: notShortcut(props.app), __weenerEpicData: true }, key);
    }
    // The Game Overview window itself (`{ appid, overview }`, empty for shortcuts): its sections read
    // Steam's stores, which weener fills for Epic games (play time, friends, achievements).
    if (!props.__weenerEpicData && props.overview && 'appid' in props && Object.keys(props).length === 2 && typeof props.overview.BIsShortcut === 'function' && isEpicApp(Number(props.appid))) {
      return create(type, { ...props, overview: notShortcut(props.overview), __weenerEpicData: true }, key);
    }
    // The toolbar's Friends button: Steam's, then the Epic one.
    if (props.window === FRIENDS && 'app' in props && 'details' in props && !props.__weenerEpicFriends) {
      const Fragment = steamModules()!.jsxRuntime.Fragment;
      return create(Fragment, { children: [create(type, { ...props, __weenerEpicFriends: true }, 'steam'), create(EpicFriendsButton, { type, props }, 'epic')] }, key);
    }
    const marked = (el: any) => el && el.props && typeof el.props.className === 'string' && el.props.className.includes(MARK);
    // Its button: the Epic logo (and the label in the toolbar's compact form).
    if ('svgicon' in props && marked({ props })) {
      const kids = props.children && props.children.type === 'span' ? create('span', { ...props.children.props, children: t('friends.window.title') }) : props.children;
      return create(type, { ...props, // A plain icon like Steam's: the button's own CSS sizes and colours it.
      svgicon: () => create('svg', { xmlns: 'http://www.w3.org/2000/svg', viewBox: '-2 -1 28 26', fill: 'currentColor', children: create('path', { d: EPIC_LOGO_PATH }) }), children: kids }, key);
    }
    // Its tooltip.
    if (props.toolTipContent && Array.isArray(props.children) && marked(props.children[0])) {
      const tip = props.toolTipContent;
      return create(type, { ...props, toolTipContent: create('div', { className: tip && tip.props ? tip.props.className : undefined, children: t('friends.window.title') }) }, key);
    }
  },
};
