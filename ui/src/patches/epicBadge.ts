// A small EPIC badge on Epic games' covers in the library grid (CLAUDE.md, Library).
//
// Steam draws a library cover (collection grids, Home shelves) with a component whose props are
// { app, bShortLayout, enableTransitions } inside a positioned, focusable panel. The badge is
// rendered right after it, absolutely placed in the panel's top-left corner, so Steam's own
// layout, hover and selection are untouched. (The sidebar row, { appid, children,
// includeMultiSelect, strCollectionId }, is left alone.)

import type { JsxPatch } from '../steam/jsxhook';
import { epicLogo } from '../epic/logo';
import { isEpicApp } from '../epic/state';
import { steamModules } from '../steam/modules';

// Props objects weener created (so the re-created element isn't patched again).
const ours = new WeakSet<object>();

// One logo per picture: a capsule can draw a cover inside it (Settings → Storage rows), and both
// match a badge patch. The outer badge marks its subtree through a React context, and an inner
// badge inside a marked subtree draws nothing.
let badgedCtx: any = null;
function badgedContext(): any {
  if (!badgedCtx) {
    const mods = steamModules();
    if (mods) badgedCtx = mods.React.createContext(false);
  }
  return badgedCtx;
}

function InnerBadge(props: { create: any }) {
  const ctx = badgedContext();
  const mods = steamModules();
  if (ctx && mods && mods.React.useContext(ctx)) return null;
  return rawBadge(props.create);
}

/** The badge, unless an outer badge already marks this picture. */
function badge(create: any) {
  return create(InnerBadge, { create }, 'weener-epic-badge');
}

/** Children of an element that carries its own badge: inner badges stand down. */
function marked(create: any, child: any) {
  const ctx = badgedContext();
  return ctx ? create(ctx.Provider, { value: true, children: child }, 'weener-badged') : child;
}

function rawBadge(create: any) {
  return create(
    'div',
    {
      'aria-hidden': true,
      style: {
        position: 'absolute',
        top: 6,
        left: 6,
        zIndex: 2,
        padding: 3,
        borderRadius: 3,
        background: 'rgba(14, 16, 20, 0.82)',
        color: '#ffffff',
        fontSize: 10,
        fontWeight: 700,
        letterSpacing: '0.08em',
        lineHeight: '13px',
        pointerEvents: 'none',
        boxShadow: '0 1px 3px rgba(0,0,0,0.5)',
      },
      children: epicLogo(create, 16),
    },
    'weener-epic-badge',
  );
}

export const epicBadgePatch: JsxPatch = {
  id: 'epic-badge',
  apply(type, props, key, create) {
    if (!props || ours.has(props) || !('bShortLayout' in props)) return;
    // Covers, and Big Picture's wide "featured" capsule (first in Recent Games) on the same inner
    // layer as the covers (the one with a ref; its outer layer carries the same props without one),
    // so the badge sits on the picture the same way.
    if (!('enableTransitions' in props) && !(props.bFeatured === true && 'ref' in props)) return;
    const appid = props.app && props.app.appid;
    if (typeof appid !== 'number' || !isEpicApp(appid)) return;
    const mods = steamModules();
    if (!mods) return;
    const copy = { ...props };
    ours.add(copy);
    return create(mods.jsxRuntime.Fragment, { children: [create(type, copy, 'cover'), badge(create)] }, key);
  },
};

/**
 * Downloads page rows (and other lists that use Steam's wide capsule, `{ app, bHideFooter,
 * bHideBanners, … }`): the same logo in the capsule's top-left corner (user, 2026-12-08), in a
 * positioned wrapper so it sits on the picture.
 */
export const epicCapsuleBadgePatch: JsxPatch = {
  id: 'epic-capsule-badge',
  apply(type, props, key, create) {
    if (!props || ours.has(props) || !('bHideFooter' in props) || !('bHideBanners' in props)) return;
    const appid = props.app && props.app.appid;
    if (typeof appid !== 'number' || !isEpicApp(appid)) return;
    const copy = { ...props };
    ours.add(copy);
    // badge(), not rawBadge(): Steam's capsule hands the same props to an inner element of its own,
    // which matches again inside the marked subtree and must not draw a second logo (2026-12-09).
    return create('div', { style: { position: 'relative' }, children: [marked(create, create(type, copy, 'capsule')), badge(create)] }, key);
  },
};

/**
 * Steam's Downloads page: the active download's banner art ({ appid, nameElement }, drawn inside
 * the banner's own box) gets the Epic logo in its top-left corner, in the badge's look (user, 2026-12-09). The tag is a sibling inside Steam's box: wrapping the row in a
 * box of weener's broke the banner's layout.
 */
export const epicDownloadHeroPatch: JsxPatch = {
  id: 'epic-download-hero',
  apply(type, props, key, create) {
    if (!props || ours.has(props) || typeof type !== 'function' || !('nameElement' in props) || !props.appid) return;
    if (!isEpicApp(Number(props.appid))) return;
    const next = { ...props };
    ours.add(next);
    const tag = create(
      'div',
      {
        'aria-hidden': true,
        style: {
          position: 'absolute',
          top: 12,
          left: 12,
          zIndex: 3,
          padding: 5,
          borderRadius: 4,
          background: 'rgba(14, 16, 20, 0.72)',
          pointerEvents: 'none',
          boxShadow: '0 1px 3px rgba(0,0,0,0.5)',
        },
        // The logo alone, a little larger than the row badge (user, 2026-12-09).
        children: epicLogo(create, 28, 'logo'),
      },
      'weener-epic-hero-tag',
    );
    return create(steamModules()!.React.Fragment, { children: [create(type, next, 'art'), tag] }, key);
  },
};
