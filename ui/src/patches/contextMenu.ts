// Steam's own right-click menu for Epic games, as for a Steam game.
//
// Steam's app context menu is a class component with a `BuildManageSubmenu` method, rendered
// with `{ overview, client, launchSource, … }`. Which actions it offers comes from the app's
// type and install state: for shortcuts it offers "Remove non-Steam game", for games
// "Uninstall" (Steam's confirmation dialog, which ends in OpenUninstallWizard and is routed to
// epicd). For Epic games the menu gets a read-only view of the overview that is a game
// (installed or not, as the Epic library says); Steam's real data is never changed.
// "Back up game files" only works for Steam content, so it's left out for Epic games.

import type { JsxPatch } from '../steam/jsxhook';
import { withBoundary } from './boundary';
import { isEpicApp, showsAsInstalled } from '../epic/state';
import { uninstalledView } from './installButton';

const GAME = 1; // EAppType Game

const views = new WeakMap<object, any>();
export function gameView(overview: any): any {
  const base = showsAsInstalled(overview.appid) ? overview : uninstalledView(overview);
  const cached = views.get(base);
  if (cached) return cached;
  const view = new Proxy(base, {
    get(target, prop, receiver) {
      if (prop === 'app_type') return GAME;
      if (prop === 'BIsShortcut' || prop === 'BIsModOrShortcut') return () => false;
      // The shortcut's real game id (Play would otherwise launch the bare appid as a Steam app).
      if (prop === 'GetGameID') return () => overview.GetGameID();
      return Reflect.get(target, prop, receiver);
    },
  });
  views.set(base, view);
  return view;
}

// True while Steam's menu renders for an Epic game (its render is synchronous).
let inEpicMenu = false;
const subclasses = new WeakMap<any, any>();
function epicMenuClass(Base: any): any {
  let C = subclasses.get(Base);
  if (!C) {
    C = class extends Base {
      render() {
        inEpicMenu = true;
        try {
          return super.render();
        } finally {
          inEpicMenu = false;
        }
      }
    };
    subclasses.set(Base, C);
  }
  return C;
}

export const contextMenuPatch: JsxPatch = {
  id: 'epic-context-menu',
  hosts: true,
  apply(type, props, key, create) {
    if (inEpicMenu && key === 'BackupFiles') return null;
    if (!props || !props.overview || !('launchSource' in props) || !('client' in props)) return;
    if (typeof type !== 'function' || !type.prototype || typeof type.prototype.BuildManageSubmenu !== 'function') return;
    if (!isEpicApp(props.overview.appid)) return;
    // If Steam's menu throws with the game view, show Steam's own menu instead and stop patching.
    const fallback = () => create(type, props);
    return withBoundary(create, 'epic-context-menu', create(epicMenuClass(type), { ...props, overview: gameView(props.overview) }), fallback, key);
  },
};
