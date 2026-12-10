// Guards for Steam's own components where a Steam bug can take Steam's whole window down
// ("Something went wrong while displaying this content").
//
// Library Home's shelves component removes its mouse listeners from its window when it goes
// away (StopGlobalMouseTracking, from componentWillUnmount). Leaving Home before it finished its
// first draw (it draws in steps) leaves the window lookup empty, the cleanup throws, and the
// throw during unmount replaces the whole main window with Steam's error screen (seen
// 2026-12-08: "Cannot read properties of undefined (reading 'removeEventListener')"). The guard
// lets that cleanup fail quietly; there is nothing left to clean up when the window is gone.

import type { JsxPatch } from '../steam/jsxhook';

const guarded = new WeakSet<object>();

export const steamHomeUnmountGuardPatch: JsxPatch = {
  id: 'steam-home-unmount-guard',
  apply(type) {
    const proto = typeof type === 'function' ? type.prototype : null;
    if (!proto || guarded.has(proto) || typeof proto.StopGlobalMouseTracking !== 'function' || typeof proto.StartGlobalMouseTracking !== 'function') return;
    guarded.add(proto);
    const stop = proto.StopGlobalMouseTracking;
    proto.StopGlobalMouseTracking = function (this: any, ...args: any[]) {
      try {
        return stop.apply(this, args);
      } catch (e) {
        console.warn('[weener] Steam Home cleanup after an early unmount', e);
      }
    };
  },
};
