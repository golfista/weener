// Epic entries in Steam's own menus (user, 2026-12-09). Each menu is Steam's menu component fed a
// `menuItems` list ({ name, steamURL?, onClick?, children? }); weener adds or changes items in that
// list, so the entries look and behave like Steam's own:
//   - Steam menu: "weener Settings" after Settings (weener's page in Steam's Settings).
//   - Store tab (title "Store Supernav"): "Epic Games Store" at the end, the Epic store in Steam's
//     browser.
//   - Friends menu (its items include steam://friends/add): "View Epic Friends List (N Online)" after
//     Steam's View Friends List, and Online / Away / Invisible / Offline set your Epic status too.
//   - Steam's account menu (the item list with Change Account): "View Friends List (N Online)",
//     Steam's own friends list, as the Epic account menu has it.

import type { JsxPatch } from '../steam/jsxhook';
import { VERSION_LABEL } from '../version';
/** The menus' entry for weener's settings page: "weener <version>" (user, 2026-12-10, instead of "weener Settings"). */
const MENU_LABEL = `weener ${VERSION_LABEL}`;
import { openInSteamBrowser } from '../steam/router';
import { t } from '../i18n';
import { openEpicFriends, epicOnlineCount } from '../epic/friendsWindow';
import { epicAccounts } from './epicAccount';
import { openWeenerSettings } from './settingsPage';

const loc = (token: string, ...args: any[]): string => {
  try {
    const lm = (window as any).LocalizationManager;
    let s = String((lm && lm.LocalizeString && lm.LocalizeString(token)) || '');
    if (!s || s.startsWith('#')) return '';
    args.forEach((a, i) => (s = s.replace(`%${i + 1}$s`, String(a))));
    return s;
  } catch {
    return '';
  }
};

function steamOnlineCount(): number {
  try {
    const fs = (window as any).friendStore;
    if (fs && typeof fs.GetOnlineFriendCount === 'function') return fs.GetOnlineFriendCount();
    const app = (window as any).g_FriendsUIApp;
    return app && app.FriendStore && typeof app.FriendStore.GetOnlineFriendCount === 'function' ? app.FriendStore.GetOnlineFriendCount() : 0;
  } catch {
    return 0;
  }
}

const openEpicWindow = () => openEpicFriends(epicAccounts().find((a: any) => a.active) || epicAccounts()[0]);

/** Steam's status numbers for its Friends menu's status items. */
const STATUS_BY_URL: Record<string, number> = {
  'steam://friends/status/online': 1,
  'steam://friends/status/away': 3,
  'steam://friends/status/invisible': 7,
  'steam://friends/status/offline': 0,
};

export const steamMenusPatch: JsxPatch = {
  id: 'steam-menus-epic',
  apply(type, props, key, create) {
    if (!props || props.__weenerMenus || !Array.isArray(props.menuItems)) return;
    const items: any[] = props.menuItems;

    // Store tab dropdown.
    if (props.title === 'Store Supernav') {
      if (items.some((i) => i && i.__weenerEpic)) return;
      const next = [...items, { name: 'Epic Games Store', children: t('library.menu.epic_store'), onClick: () => openInSteamBrowser('https://store.epicgames.com/'), __weenerEpic: true }];
      return create(type, { ...props, menuItems: next, __weenerMenus: true }, key);
    }

    // Steam menu: "weener Settings" right after Steam's Settings (user, 2026-12-09).
    const settingsAt = items.findIndex((i) => i && i.name === '#Menu_Settings');
    if (settingsAt >= 0) {
      if (items.some((i) => i && i.__weenerSettings)) return;
      const next = [...items];
      next.splice(settingsAt + 1, 0, { name: MENU_LABEL, children: MENU_LABEL, onClick: () => openWeenerSettings(), visible: items[settingsAt].visible, __weenerSettings: true });
      return create(type, { ...props, menuItems: next, __weenerMenus: true }, key);
    }

    // Friends menu.
    if (items.some((i) => i && i.steamURL === 'steam://friends/add')) {
      const next: any[] = [];
      for (const it of items) {
        const st = it && typeof it.steamURL === 'string' ? STATUS_BY_URL[it.steamURL] : undefined;
        if (st !== undefined) {
          const url = it.steamURL;
          // Steam's status for Steam, the Epic window's status for Epic (CLAUDE.md 9.4).
          next.push({
            ...it,
            steamURL: undefined,
            onClick: () => {
              try {
                (window as any).SteamClient.URL.ExecuteSteamURL(url);
              } catch {}
              try {
                const S = (window as any).__weenerEpicStore;
                if (S && typeof S.SetUserPersonaState === 'function') S.SetUserPersonaState(st);
              } catch {}
            },
          });
          continue;
        }
        next.push(it);
        if (it && it.steamURL === 'steam://open/friends') {
          const n = epicOnlineCount();
          // weener's own text: Steam's wording can't be edited into "Epic" in every language
          const label = t('library.menu.epic_friends', { count: n });
          next.push({ name: 'View Epic Friends List', children: label, onClick: openEpicWindow });
        }
      }
      return create(type, { ...props, menuItems: next, __weenerMenus: true }, key);
    }

    // Steam's account menu: View Friends List before its separator above Change Account.
    const change = items.findIndex((i) => i && i.name === '#Menu_ChangeAccount');
    if (change > 0 && !items.some((i) => i && i.steamURL === 'steam://open/friends')) {
      const sep = items[change - 1] && /^Separator/.test(String(items[change - 1].name)) ? change - 1 : change;
      const n = steamOnlineCount();
      const label = loc('#Menu_ViewFriendsList', n) || `View Friends List (${n} Online)`;
      const next = [...items.slice(0, sep), { name: 'Separator_weenerFriends' }, { name: '#Menu_ViewFriendsList', steamURL: 'steam://open/friends', children: label }, ...items.slice(sep)];
      return create(type, { ...props, menuItems: next, __weenerMenus: true }, key);
    }
  },
};
