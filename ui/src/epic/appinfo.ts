// Steam's app info for Epic shortcuts: Steam's AppInfoStore knows only Steam store apps, so its
// invite block ("invited you to play …"), friends' in-game icons and similar places show nothing
// (or "N/A") for an Epic game. For an Epic shortcut's app id weener answers with Steam's own
// app-info object filled with the game's name and icon.

import { epicGame } from './state';
import { call } from '../ipc';
import type { JsxPatch } from '../steam/jsxhook';

const made = new Map<number, any>();

function iconOf(g: any): string {
  const im = (g && g.lib && g.lib.images) || {};
  return im.AndroidIcon || im.Thumbnail || im.DieselGameBoxTall || im.OfferImageTall || '';
}

export function installEpicAppInfo() {
  const store = (window as any).appInfoStore;
  if (!store || typeof store.GetAppInfo !== 'function' || store.__weener) return false;
  // Steam's app-info class, from any app it already knows.
  const sample = store.GetAppInfo(7) || store.GetAppInfo(730);
  const proto = sample && Object.getPrototypeOf(sample);
  if (!proto) return false;
  store.__weener = true;
  const orig = store.GetAppInfo.bind(store);
  store.GetAppInfo = (appId: number, ...rest: any[]) => {
    try {
      const g = epicGame(Number(appId));
      if (g) {
        let info = made.get(Number(appId));
        if (!info) {
          info = Object.create(proto);
          info.m_unAppID = Number(appId);
          info.m_bInitialized = true;
          info.m_eAppType = 1;
          info.m_dtUpdatedFromServer = new Date();
          made.set(Number(appId), info);
        }
        info.m_strName = g.title;
        info.m_strIconURL = iconOf(g);
        // Steam builds icon_url from a Steam image hash; Epic's icon is a full URL already.
        if (!Object.prototype.hasOwnProperty.call(info, 'icon_url')) Object.defineProperty(info, 'icon_url', { get: () => info.m_strIconURL, configurable: true });
        return info;
      }
    } catch {}
    return orig(appId, ...rest);
  };
  return true;
}

// Steam's store exists shortly after start.
const t = setInterval(() => installEpicAppInfo() && clearInterval(t), 1000);

// ---- Store art for Epic games where Steam draws an app's header image ---------------------------
// Steam's app image component ({ appID, strClassNames }, e.g. the invite block's background) loads
// the Steam store header for the app id: an Epic game gets its Epic banner, same element and classes.

function bannerOf(g: any): string {
  const im = (g && g.lib && g.lib.images) || {};
  return im.DieselGameBox || im.OfferImageWide || im.DieselStoreFrontWide || im.Thumbnail || '';
}

export const epicAppImagePatch: JsxPatch = {
  id: 'epic-app-image',
  apply(type, props, key, create) {
    if (!props || typeof type !== 'function' || !('appID' in props) || !('strClassNames' in props) || Object.keys(props).length > 3) return;
    const g = epicGame(Number(props.appID));
    const src = g && bannerOf(g);
    if (!src) return;
    return create('img', { className: props.strClassNames, src, alt: '' }, key);
  },
};

// ---- Steam's store links for Epic games ----------------------------------------------------------
// Every "View store page" in Steam is built by urlStore.ResolveURL('StoreAppPage', appId): for an
// Epic game it is the game's Epic store page (the exact page once looked up, an Epic store search
// by title until then).

const storeUrls = new Map<number, string>();
function installStoreLinks(): boolean {
  const us = (window as any).urlStore;
  if (!us || typeof us.ResolveURL !== 'function' || us.__weener) return false;
  us.__weener = true;
  const orig = us.ResolveURL.bind(us);
  us.ResolveURL = (name: string, ...args: any[]) => {
    try {
      if (name === 'StoreAppPage') {
        const id = Number(args[0]);
        const g = epicGame(id);
        if (g) {
          const known = storeUrls.get(id);
          if (!known)
            call('games.links', { appName: g.appName }, 30000)
              .then((l: any) => l && l.store && storeUrls.set(id, l.store))
              .catch(() => {});
          return known || `https://store.epicgames.com/en-US/browse?q=${encodeURIComponent(g.title)}`;
        }
      }
    } catch {}
    return orig(name, ...args);
  };
  return true;
}
const t2 = setInterval(() => installStoreLinks() && clearInterval(t2), 1000);
