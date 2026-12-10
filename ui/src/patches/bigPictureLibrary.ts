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
import { isEpicApp } from '../epic/state';
import { call, on } from '../ipc';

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

const TAB_ID = 'WeenerEpicGames';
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
    const tab = {
      id: TAB_ID,
      title: 'Epic Games',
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
    return create(
      type,
      { ...props, tabs: [...tabs.slice(0, i), ns, tab, ...tabs.slice(i + 1)], activeTab: epicTabChosen ? TAB_ID : props.activeTab, onShowTab },
      key,
    );
  },
};
