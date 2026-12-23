// Big Picture: an "Epic Games" tab in the library (CLAUDE.md, Big Picture), next to Non-Steam.
//
// Big Picture's library tab bar gets data: tabs = [{ id, title, renderTabAddon, content }, …].
// The Non-Steam tab (id "DesktopApps") shows a collection through Steam's grid component
// (content props { collection, eSortBy, setSortBy, showSortingContextMenu }) and a count bubble
// (renderTabAddon). The Epic Games tab is built from those same pieces with weener's "Epic
// Games" collection, so it looks and behaves like Steam's own tabs.
//
// With weener's "Hide Epic games from the Non-Steam tab" (on by default; user, 2026-12-09: "there's
// a dedicated tab for epic games"), the Non-Steam tab gets a read-only view of Steam's collection
// without them. Only while weener runs: Steam's own collection is untouched, so without weener they
// are under Non-Steam as before.

import type { JsxPatch } from '../steam/jsxhook';
import { epicCollectionId } from '../library/sync';
import { allEpicGames, isEpicApp } from '../epic/state';
import { call, on } from '../ipc';
import { t } from '../i18n';

let hideEpic = true;
const loadSetting = () =>
  call('settings.get')
    .then((s: any) => (hideEpic = !(s && s.hideEpicInNonSteam === false)))
    .catch(() => setTimeout(loadSetting, 3000));
setTimeout(loadSetting, 0);
on('settings.changed', (c: any) => c && c.key === 'hideEpicInNonSteam' && (hideEpic = c.value !== false));

/** Steam's Non-Steam collection without Epic games (same arrays while nothing changed). */
const lists = new WeakMap<object, any>();
function withoutEpic(v: any): any {
  if (!v || typeof v !== 'object') return v;
  const c = lists.get(v);
  if (c) return c;
  let out: any = v;
  if (Array.isArray(v)) out = v.filter((o: any) => !isEpicApp(Number(o && typeof o === 'object' ? o.appid : o)));
  else if (v instanceof Map) out = new Map([...v].filter(([k, o]) => !isEpicApp(Number((o && o.appid) ?? k))));
  else if (v instanceof Set) out = new Set([...v].filter((k) => !isEpicApp(Number(k))));
  lists.set(v, out);
  return out;
}
const views = new WeakMap<object, any>();
function nonSteamView(collection: any): any {
  let view = views.get(collection);
  if (!view) {
    view = new Proxy(collection, {
      get(target, prop, receiver) {
        const v = Reflect.get(target, prop, receiver);
        return prop === 'visibleApps' || prop === 'allApps' || prop === 'apps' || prop === 'allAppIds' || prop === 'visibleAppIds' ? withoutEpic(v) : v;
      },
    });
    views.set(collection, view);
  }
  return view;
}

// Big Picture's All Games, Installed and Ready to Play tabs leave out every shortcut (Steam's
// `IsGamepadUIWindowActive() && !BIsShortcut()`): an Epic game takes a Steam game's place there too
// (parity review 2026-12-15), all of them in All Games, the installed ones in Installed and Ready to
// Play. A read-only view of Steam's collection with the Epic games added; Steam's own is untouched.
const WITH_EPIC: Record<string, 'all' | 'installed'> = { AllGames: 'all', Installed: 'installed', ReadyToPlay: 'installed' };
const epicViews = new WeakMap<object, { key: string; view: any }>();
function epicOverviews(which: 'all' | 'installed'): any[] {
  const store = (window as any).appStore;
  const out: any[] = [];
  for (const g of allEpicGames()) {
    if (which === 'installed' && !g.installed) continue;
    let o: any = null;
    try {
      o = store && store.GetAppOverviewByAppID(g.appId);
    } catch {}
    if (o) out.push(o);
  }
  return out;
}
function visible(o: any): boolean {
  try {
    const cs = (window as any).collectionStore;
    return cs && typeof cs.BIsVisible === 'function' ? !!cs.BIsVisible(o) : true;
  } catch {
    return true;
  }
}
function withEpicView(collection: any, which: 'all' | 'installed'): any {
  const games = allEpicGames();
  const key = which + ':' + games.map((g) => (which === 'installed' && !g.installed ? '' : g.appId)).join(',');
  const cached = epicViews.get(collection);
  if (cached && cached.key === key) return cached.view;
  const extra = epicOverviews(which);
  const ids = new Set(extra.map((o) => o.appid));
  const lists = new WeakMap<object, any>();
  const plus = (v: any, filterVisible: boolean) => {
    if (!Array.isArray(v)) return v;
    const c = lists.get(v);
    if (c) return c;
    const out = v.filter((o: any) => !ids.has(o && o.appid)).concat(filterVisible ? extra.filter(visible) : extra);
    lists.set(v, out);
    return out;
  };
  const view = new Proxy(collection, {
    get(target, prop, receiver) {
      const v = Reflect.get(target, prop, receiver);
      if (prop === 'allApps') return plus(v, false);
      if (prop === 'visibleApps') return plus(v, true);
      if (prop === 'GetAppCountWithToolsFilter')
        return (filter: any) => {
          let tools = false;
          try {
            tools = !!(filter && filter.BIncludesTools && filter.BIncludesTools());
          } catch {}
          return plus(Reflect.get(target, 'visibleApps', target), true).filter((o: any) => o && (tools || o.app_type != 4)).length;
        };
      return v;
    },
  });
  epicViews.set(collection, { key, view });
  return view;
}
/** A tab of Steam's with its collection swapped for the view (its content and count bubble). */
function tabWithEpic(tab: any, create: (t: any, p: any, k?: any) => any): any {
  const which = tab && WITH_EPIC[tab.id];
  const content = tab && tab.content;
  if (!which || !content || !content.props) return tab;
  // Steam's tab content: a context provider around the grid ({ collection, eSortBy, … })
  const inner = content.props.children;
  const holder = inner && inner.props && 'collection' in inner.props ? inner : 'collection' in content.props ? null : undefined;
  if (holder === undefined) return tab;
  const steamCollection = holder ? holder.props.collection : content.props.collection;
  if (!steamCollection) return tab;
  const view = withEpicView(steamCollection, which);
  const newContent = holder
    ? create(content.type, { ...content.props, children: create(holder.type, { ...holder.props, collection: view }, holder.key) }, content.key)
    : create(content.type, { ...content.props, collection: view }, content.key);
  return {
    ...tab,
    content: newContent,
    renderTabAddon: () => {
      const el = tab.renderTabAddon ? tab.renderTabAddon() : null;
      if (!el || !el.props) return el;
      if ('collection' in el.props) return create(el.type, { ...el.props, collection: view }, el.key);
      if ('count' in el.props) return create(el.type, { ...el.props, count: (view.visibleApps || []).length }, el.key);
      return el;
    },
  };
}

const TAB_ID = 'WeenerEpicGames';

/** TabMaster (the Decky plugin that arranges the library's tabs) is loaded: it builds the tab list
 *  itself, and weener's tab is one of TabMaster's (tabmaster.rs), not added here (no second one). */
function tabMasterLoaded(): boolean {
  try {
    const l = (window as any).DeckyPluginLoader;
    return !!(l && Array.isArray(l.plugins) && l.plugins.some((p: any) => p && p.name === 'TabMaster'));
  } catch {
    return false;
  }
}

/** Steam on Linux (the Steam Deck): TabMaster lives there. */
const onLinux = /Linux/i.test(navigator.userAgent) && !/Windows/i.test(navigator.userAgent);

/**
 * TabMaster's "Epic Games" tab (user, 2026-12-16: "it also needs to add tabs in the library with that
 * plugin that adds tabs", "Both"): once per Steam account, written while TabMaster isn't running (it
 * keeps its own copy while it runs); shows when TabMaster next loads. Tried until weener's collection
 * exists.
 */
let tabMasterAsked = false;
export function ensureTabMasterTab(tries = 0) {
  if (!onLinux || tabMasterAsked || tries > 20) return;
  const id = epicCollectionId();
  let acct = '';
  try {
    acct = String(BigInt((window as any).App.m_CurrentUser.strSteamID) - 76561197960265728n);
  } catch {}
  if (!id || !acct || acct === '0') {
    setTimeout(() => ensureTabMasterTab(tries + 1), 30000);
    return;
  }
  const running = tabMasterLoaded();
  void call('tabmaster.ensure', { steamAccount: acct, collectionId: id, title: t('library.bp_tab'), running })
    .then((r: any) => {
      // while TabMaster runs, asked again at the next start (when it may not have loaded yet)
      if (r && r.reason !== 'running') tabMasterAsked = true;
      if (r && r.added) console.log('[weener] TabMaster: Epic Games tab added; it shows when TabMaster next loads');
    })
    .catch(() => {});
}
// Steam keeps the chosen tab in the library route and only accepts its own tab ids (others
// fall back to All Games), so weener remembers when its tab is chosen through Steam's own
// onShowTab (click, L1/R1) and shows it as active until another tab is chosen.
let epicTabChosen = false;

export const bigPictureLibraryPatch: JsxPatch = {
  id: 'epic-bp-library-tab',
  apply(type, props, key, create) {
    const tabs = props && props.tabs;
    if (!Array.isArray(tabs) || tabs.some((t: any) => t && t.id === TAB_ID)) return;
    const i = tabs.findIndex((t: any) => t && t.id === 'DesktopApps');
    if (i < 0) return;
    const nonSteam = tabs[i];
    const content = nonSteam.content;
    if (!content || !content.props || !('collection' in content.props)) return;
    const id = epicCollectionId();
    const store = (window as any).collectionStore;
    const collection = id && store && typeof store.GetCollection === 'function' ? store.GetCollection(id) : null;
    if (!collection) return;
    const count = () => (collection.visibleApps ? collection.visibleApps.length : 0);
    // with TabMaster, its own "Epic Games" tab (tabmaster.rs) takes this one's place
    const own = !tabMasterLoaded();
    const tab = {
      id: TAB_ID,
      title: t('library.bp_tab'),
      renderTabAddon: () => {
        const el = nonSteam.renderTabAddon ? nonSteam.renderTabAddon() : null;
        return el && el.props && 'count' in el.props ? create(el.type, { ...el.props, count: count() }) : null;
      },
      content: create(content.type, { ...content.props, collection }, TAB_ID),
    };
    const onShowTab = (id: string) => {
      epicTabChosen = id === TAB_ID;
      return props.onShowTab ? props.onShowTab(id) : undefined;
    };
    // Non-Steam without the Epic games, when weener's setting says so.
    let ns = nonSteam;
    if (hideEpic) {
      const view = nonSteamView(content.props.collection);
      ns = {
        ...nonSteam,
        renderTabAddon: () => {
          const el = nonSteam.renderTabAddon ? nonSteam.renderTabAddon() : null;
          return el && el.props && 'count' in el.props ? create(el.type, { ...el.props, count: (view.visibleApps || []).length }) : el;
        },
        content: create(content.type, { ...content.props, collection: view }, content.key),
      };
    }
    const withEpic = (t: any) => {
      try {
        return tabWithEpic(t, create);
      } catch {
        return t;
      }
    };
    return create(
      type,
      { ...props, tabs: [...tabs.slice(0, i).map(withEpic), ns, ...(own ? [tab] : []), ...tabs.slice(i + 1).map(withEpic)], activeTab: own && epicTabChosen ? TAB_ID : props.activeTab, onShowTab },
      key,
    );
  },
};
