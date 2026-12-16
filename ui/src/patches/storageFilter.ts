// Storage's item list (Steam Settings → Storage, desktop and Big Picture): "Epic Games only" and
// "Steam games only" in Steam's own sort menu (user, 2026-12-09: "in filters add a egs only and
// steam only games"). Steam's menu is its dropdown { rgOptions, onSortChangeCallback, initialValue };
// the list is { id, folder }, drawing folder.vecApps (and its count). Picking a filter gives the
// list a read-only view of the folder with only those apps; picking one of Steam's sorts clears it.
// Steam's folder object is never changed.

import type { JsxPatch } from '../steam/jsxhook';
import { isEpicApp } from '../epic/state';
import { steamReact } from '../steam/modules';
import { t } from '../i18n';

const EPIC_ONLY = 9001;
const STEAM_ONLY = 9002;

let filter = 0;
const listeners = new Set<() => void>();
function setFilter(v: number) {
  if (v === filter) return;
  filter = v;
  listeners.forEach((cb) => cb());
}

function keep(appId: number): boolean {
  if (filter === EPIC_ONLY) return isEpicApp(appId);
  // Steam's own games: not a non-Steam shortcut (their ids have the top bit set), not Epic.
  if (filter === STEAM_ONLY) return appId > 0 && appId < 0x80000000 && !isEpicApp(appId);
  return true;
}

const views = new WeakMap<object, { f: number; view: any }>();
function folderView(folder: any): any {
  if (!filter || !folder || !Array.isArray(folder.vecApps)) return folder;
  const v = views.get(folder);
  if (v && v.f === filter) return v.view;
  const apps = folder.vecApps.filter((a: any) => keep(Number(a && a.nAppID)));
  const view = new Proxy(folder, { get: (t, p, r) => (p === 'vecApps' ? apps : Reflect.get(t, p, r)) });
  views.set(folder, { f: filter, view });
  return view;
}

function useFilter() {
  const R = steamReact();
  const [, bump] = R.useState(0);
  R.useEffect(() => {
    const cb = () => bump((n: number) => n + 1);
    listeners.add(cb);
    return () => void listeners.delete(cb);
  }, []);
}

function FilteredList(props: { __orig: any; __props: any; __create: any }) {
  useFilter();
  const { __orig: Orig, __props: p, __create: create } = props;
  return create(Orig, { ...p, folder: folderView(p.folder) });
}

const wrappers = new WeakMap<any, any>();
function wrapperFor(type: any) {
  let W = wrappers.get(type);
  if (!W) {
    W = (pp: any) => FilteredList(pp);
    wrappers.set(type, W);
  }
  return W;
}

/** The sort menu: Steam's three sorts (Alphabetical, Last Played, Size on Disk) are data 1, 5, 8. */
function isStorageSort(props: any): boolean {
  const o = props && props.rgOptions;
  return Array.isArray(o) && typeof props.onSortChangeCallback === 'function' && o.length >= 3 && o.some((x: any) => x && x.data === 8) && o.some((x: any) => x && x.data === 5) && !o.some((x: any) => x && x.data === 10);
}

export const storageFilterPatch: JsxPatch = {
  id: 'storage-filter',
  apply(type, props, key, create) {
    if (!props || props.__weener) return;
    if (isStorageSort(props)) {
      const cb = props.onSortChangeCallback;
      const rgOptions = [...props.rgOptions, { data: EPIC_ONLY, label: t('downloads.storage.epicOnly') }, { data: STEAM_ONLY, label: t('downloads.storage.steamOnly') }];
      return create(type, {
        ...props,
        __weener: true,
        rgOptions,
        onSortChangeCallback: (v: number) => {
          setFilter(v === EPIC_ONLY || v === STEAM_ONLY ? v : 0);
          // A filter lists its games by size, like Steam's default.
          cb(v === EPIC_ONLY || v === STEAM_ONLY ? 8 : v);
        },
      }, key);
    }
    // The list: { id, folder } where the folder has its apps.
    if (typeof type === 'function' && props.folder && Array.isArray(props.folder.vecApps) && 'id' in props && Object.keys(props).length === 2) {
      return create(wrapperFor(type), { __orig: type, __props: { ...props, __weener: true }, __create: create }, key);
    }
  },
};
