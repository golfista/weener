// weener's own entries in Steam's notification list: the bell's "Notifications" menu (desktop and Big
// Picture), drawn by Steam as its "General" notification (type 10: display_name, title, body, image,
// link), the kind Steam uses for its own announcements (user, 2026-12-13: "make it show here when it
// claims a free game successfully").
//
// That list belongs to Steam's server notification store, which Steam doesn't export: epicd finds it in
// a Steam function's closure over CDP (epicd/src/steamscope.rs, RPC `steam.notificationStore`) and sets
// `window.__weenerSteamNotifStore`. weener's items:
// - are added to the store's own data (`m_currentNotificationsData`) and Steam rebuilds its list
//   (`ProcessNotifications`), so Steam draws and counts them (the bell's dot) its own way;
// - go through Steam's own path for new notifications (the bell's menu lists what that path put in
//   Steam's tray), but never as a toast (user, 2026-12-13: "make it not show a toast notification"):
//   the store's BToastEnabled says no and BTrayEnabled yes for weener's ids, whatever Steam's setting
//   for that type;
// - come back after each of Steam's refreshes (its payload is wrapped) and after restarts (kept in
//   localStorage `weener.steamNotifications`, 30 days);
// - never reach Steam's servers: read / hidden marks for weener's ids are kept here, never sent.

import { call } from '../ipc';

const KEY = 'weener.steamNotifications';
const PREFIX = 'weener_';
const KEEP_SECS = 30 * 86400;

export interface WeenerNotification {
  /** Stable id (made unique with weener's prefix): pushing the same id again does nothing. */
  id: string;
  /** The small line beside the icon (Steam's "Wishlist Sale", "General"…). */
  label: string;
  title: string;
  body: string;
  /** An https picture, or empty for Steam's generic icon. */
  image?: string;
  /** Opened in Steam's browser on click. */
  link?: string;
  /** Unix seconds. */
  timestamp: number;
}

interface Stored {
  notification_id: string;
  notification_targets: number;
  notification_type: number;
  body_data: string;
  read: boolean;
  hidden: boolean;
  viewed: number;
  timestamp: number;
}

const nowSecs = () => Math.floor(Date.now() / 1000);
const ours = (id: unknown) => String(id).startsWith(PREFIX);

function load(): Stored[] {
  try {
    const a = JSON.parse(localStorage.getItem(KEY) || '[]');
    return Array.isArray(a) ? a.filter((x) => x && ours(x.notification_id)) : [];
  } catch {
    return [];
  }
}
function save(items: Stored[]) {
  const cutoff = nowSecs() - KEEP_SECS;
  try {
    localStorage.setItem(KEY, JSON.stringify(items.filter((i) => i.timestamp > cutoff).slice(-50)));
  } catch {}
}
function update(ids: string[], change: Partial<Stored>) {
  if (!ids.length) return;
  const items = load();
  let changed = false;
  for (const i of items) {
    if (ids.includes(i.notification_id)) {
      Object.assign(i, change);
      changed = true;
    }
  }
  if (changed) save(items);
}

function store(): any {
  return (window as any).__weenerSteamNotifStore;
}

/** Steam's copy of one of weener's items (Steam marks read/viewed on it). */
function forSteam(i: Stored) {
  return { ...i };
}

/** Puts weener's kept items into Steam's data (those not there yet) and lets Steam rebuild its list. */
function inject(s: any) {
  const data = s.m_currentNotificationsData;
  if (!data || !Array.isArray(data.notifications)) return;
  const have = new Set(data.notifications.map((n: any) => String(n.notification_id)));
  const items = load().filter((i) => !have.has(i.notification_id) && i.timestamp > nowSecs() - KEEP_SECS);
  if (!items.length) return;
  for (const i of items) data.notifications.push(forSteam(i));
  s.ProcessNotifications();
}

function hook(s: any): boolean {
  if (!s || s.__weenerHooked) return !!s;
  if (typeof s.ProcessNewNotificationPayload !== 'function' || typeof s.ProcessNotifications !== 'function') return false;
  s.__weenerHooked = true;
  // in the bell, never a toast (Steam asks these with the notification's type and item)
  const toast = s.BToastEnabled;
  if (typeof toast === 'function') {
    s.BToastEnabled = function (this: any, type: any, item: any) {
      return item && ours(item.notification_id) ? false : toast.call(this, type, item);
    };
  }
  const tray = s.BTrayEnabled;
  if (typeof tray === 'function') {
    s.BTrayEnabled = function (this: any, type: any, item: any) {
      return item && ours(item.notification_id) ? true : tray.call(this, type, item);
    };
  }
  const payload = s.ProcessNewNotificationPayload;
  s.ProcessNewNotificationPayload = function (this: any, e: any) {
    let p = e;
    try {
      const keep = load().filter((i) => !i.hidden);
      if (e && keep.length) {
        const have = new Set((e.notifications || []).map((n: any) => String(n.notification_id)));
        p = { ...e, notifications: [...(e.notifications || []), ...keep.filter((i) => !have.has(i.notification_id)).map(forSteam)] };
      }
    } catch {}
    return payload.call(this, p);
  };
  // read / hidden marks for weener's ids stay here (Steam's servers don't know them)
  const split = (ids: any[]) => {
    const list = Array.isArray(ids) ? ids : [];
    return [list.filter((x) => ours(x)).map(String), list.filter((x) => !ours(x))];
  };
  const read = s.NotifyServerNotificationsRead;
  if (typeof read === 'function') {
    s.NotifyServerNotificationsRead = function (this: any, ids: any[]) {
      const [mine, rest] = split(ids);
      try {
        update(mine, { read: true });
      } catch {}
      return read.call(this, rest);
    };
  }
  const hidden = s.NotifyServerNotificationsHidden;
  if (typeof hidden === 'function') {
    s.NotifyServerNotificationsHidden = function (this: any, ids: any[]) {
      const [mine, rest] = split(ids);
      try {
        update(mine, { hidden: true });
      } catch {}
      return hidden.call(this, rest);
    };
  }
  const viewed = s.MarkAllItemsViewed;
  if (typeof viewed === 'function') {
    s.MarkAllItemsViewed = function (this: any, ...a: any[]) {
      try {
        const t = nowSecs();
        const items = load();
        let changed = false;
        for (const i of items) {
          if (!i.viewed) {
            i.viewed = t;
            changed = true;
          }
        }
        if (changed) save(items);
        for (const n of this.m_currentNotificationsData?.notifications || []) if (ours(n.notification_id) && !n.viewed) n.viewed = t;
      } catch {}
      return viewed.apply(this, a);
    };
  }
  try {
    inject(s);
  } catch (e) {
    console.warn('[weener] steam notifications', e);
  }
  return true;
}

let finding: Promise<any> | null = null;
let lastTry = 0;
/** Steam's notification store, hooked; null while it can't be found (tried again a minute later). */
export async function steamNotificationStore(): Promise<any> {
  const s = store();
  if (s) return hook(s) ? s : null;
  if (finding) return finding;
  if (Date.now() - lastTry < 60_000) return null;
  lastTry = Date.now();
  finding = (async () => {
    try {
      await call('steam.notificationStore');
    } catch (e) {
      console.warn('[weener] steam notification store not found', e);
    }
    const found = store();
    return found && hook(found) ? found : null;
  })();
  try {
    return await finding;
  } finally {
    finding = null;
  }
}

/**
 * Adds an entry to Steam's notification list (once per id; kept 30 days). `persist: false` for tests:
 * shown until Steam's UI reloads.
 */
export async function pushSteamNotification(n: WeenerNotification, persist = true): Promise<boolean> {
  const id = ours(n.id) ? n.id : PREFIX + n.id;
  if (n.timestamp < nowSecs() - KEEP_SECS) return false;
  const items = load();
  if (items.some((i) => i.notification_id === id)) return false;
  const item: Stored = {
    notification_id: id,
    notification_targets: 3,
    notification_type: 10,
    body_data: JSON.stringify({ display_name: n.label, title: n.title, body: n.body, image: n.image && /^https:\/\//.test(n.image) ? n.image : '', link: n.link && /^https:\/\//.test(n.link) ? n.link : '' }),
    read: false,
    hidden: false,
    viewed: 0,
    timestamp: Math.floor(n.timestamp),
  };
  if (persist) {
    items.push(item);
    save(items);
  }
  const s = await steamNotificationStore();
  const data = s && s.m_currentNotificationsData;
  if (!data || !Array.isArray(data.notifications)) return persist; // added with Steam's next payload
  if (!data.notifications.some((x: any) => x.notification_id === id)) {
    data.notifications.push(forSteam(item));
    s.ProcessNotifications();
  }
  return true;
}

/** weener's entries (debugging). */
export function weenerSteamNotifications(): Stored[] {
  return load();
}
