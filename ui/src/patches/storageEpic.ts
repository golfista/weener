// Settings → Storage, Epic games (CLAUDE.md, Storage): an "Epic Games" segment in the drive's
// usage bar (the rows' EPIC badge comes from epicBadge.ts).
//
// Row: Steam's Storage list row is the component with props
// { app, index, totalElements, style, folder, bShowImage, bCompactMode, role } (a virtualized
// row, absolutely placed by `style`). The badge is rendered next to it in the same list, at the
// row's thumbnail corner, the same label as on library covers.
//
// Bar: the usage bar component has the single prop { backend } (backend.folder = the install
// folder Steam is showing, which weener already extends with Epic games, so their bytes are in
// folder.nAppSize). While it renders, weener moves the Epic bytes out of Steam's "Games" segment
// and legend item into an "Epic Games" segment and legend item built from Steam's own elements.
// Both containers are recognised by their shape (seven width-% segments; legend items of
// swatch + label + size), and only while that component is rendering.

import type { JsxPatch } from '../steam/jsxhook';
import { isEpicApp } from '../epic/state';
import { formatNumber, steamText, t } from '../i18n';

const EPIC_COLOR = '#f2f2f2';
const ours = new WeakSet<object>();

// Row badge: Steam's Storage rows draw the game with its wide capsule, which epicBadge.ts already
// badges (one logo per picture), so there is no Storage-only badge.

// ---------- usage bar ----------

interface BarCtx {
  epic: number;
  capacity: number;
  games: number;
  barDone: boolean;
  legendDone: boolean;
}
let bar: BarCtx | null = null;
const wrappers = new WeakMap<Function, Function>();

/** Steam's own unit texts ("%1$s GB", translated by Steam); a unit it has no text for keeps the plain symbol. */
const STEAM_UNITS = ['AppDetails_WorkshopFileSizeBytes', 'AppDetails_WorkshopFileSizeKb', 'AppDetails_WorkshopFileSizeMb', 'AppDetails_WorkshopFileSizeGb'];
const UNIT_SYMBOLS = ['B', 'KB', 'MB', 'GB', 'TB'];

/**
 * Steam's size text: 1024-based ("644.44 GB", "1,015.16 MB"), in Steam's number format. `digits` fixes the
 * decimals (Storage: 2); without it they shrink with the size ("1.25 GB", "12.5 GB", "123 GB": Steam's
 * launch error) and bytes read Steam's "%1$s bytes".
 */
export function formatSize(bytes: number, digits?: number): string {
  let v = Math.max(0, bytes);
  let i = 0;
  while (v >= 1024 && i < UNIT_SYMBOLS.length - 1) {
    v /= 1024;
    i++;
  }
  const d = digits !== undefined ? digits : i === 0 ? 0 : v >= 100 ? 0 : v >= 10 ? 1 : 2;
  const num = formatNumber(v, { minimumFractionDigits: d, maximumFractionDigits: d });
  // Storage's bar keeps the plain "B" for bytes; the launch error uses Steam's own word
  const token = STEAM_UNITS[i] && (i > 0 || digits === undefined) ? steamText('#' + STEAM_UNITS[i], num) : '';
  return token && !token.startsWith('#') ? token : `${num} ${UNIT_SYMBOLS[i]}`;
}

function epicBytes(folder: any): number {
  let n = 0;
  for (const a of folder.vecApps || []) if (a && isEpicApp(a.nAppID)) n += Number(a.nAppSize) || 0;
  return n;
}

function wrapperFor(T: Function): Function {
  let W = wrappers.get(T);
  if (!W) {
    W = function WeenerStorageBar(props: any) {
      const folder = props && props.backend && props.backend.folder;
      const epic = folder ? epicBytes(folder) : 0;
      const prev = bar;
      bar = epic > 0 && folder.nCapacity !== 0 ? { epic, capacity: Number(props.backend.nCapacity) || Number(folder.nCapacity) || 0, games: Number(folder.nAppSize) || 0, barDone: false, legendDone: false } : null;
      try {
        return T(props);
      } finally {
        bar = prev;
      }
    };
    wrappers.set(T, W);
  }
  return W;
}

const isEl = (x: any) => x && typeof x === 'object' && 'props' in x && 'type' in x;
const withWidth = (x: any) => isEl(x) && x.type === 'div' && x.props.style && typeof x.props.style.width === 'string' && x.props.style.width.endsWith('%');
const legendItem = (x: any) => isEl(x) && Array.isArray(x.props.children) && x.props.children.length === 3 && x.props.children.every(isEl);

export const storageBarPatch: JsxPatch = {
  id: 'storage-bar-epic',
  hosts: true,
  apply(type, props, key, create) {
    if (!props) return;
    // The bar component itself: render it through the wrapper.
    if (typeof type === 'function' && !ours.has(props)) {
      const keys = Object.keys(props);
      if (keys.length === 1 && keys[0] === 'backend' && props.backend && props.backend.folder && Array.isArray(props.backend.folder.vecApps)) {
        const copy = { ...props };
        ours.add(copy);
        return create(wrapperFor(type), copy, key);
      }
      return;
    }
    if (!bar || type !== 'div' || !Array.isArray(props.children) || !bar.capacity) return;
    const kids: any[] = props.children;
    // Segments: six width-% divs then the "other" segment; Games first.
    if (!bar.barDone && kids.length === 7 && kids.slice(0, 6).every(withWidth)) {
      bar.barDone = true;
      const g = kids[0];
      const epicPct = (bar.epic * 100) / bar.capacity;
      const gamesPct = Math.max(0, parseFloat(g.props.style.width) - epicPct);
      const games = create(g.type, { ...g.props, style: { ...g.props.style, width: gamesPct + '%' } }, g.key);
      const epic = create('div', { className: g.props.className, style: { width: epicPct + '%', background: EPIC_COLOR } }, 'weener-epic');
      return create(type, { ...props, children: [games, epic, ...kids.slice(1)] }, key);
    }
    // Legend: Games item first (present when the folder has games), then the others.
    if (bar.barDone && !bar.legendDone && kids.length >= 5 && legendItem(kids[0])) {
      bar.legendDone = true;
      const g = kids[0];
      const [swatch, label, size] = g.props.children;
      const sizeEl = (bytes: number, k: any) => create(size.type, { ...size.props, children: [' ', formatSize(bytes, 2), ' '] }, k);
      const games = create(g.type, { ...g.props, children: [swatch, label, sizeEl(Math.max(0, bar.games - bar.epic), size.key)] }, g.key);
      const epic = create(
        g.type,
        {
          ...g.props,
          children: [
            create(swatch.type, { ...swatch.props, style: { ...(swatch.props.style || {}), background: EPIC_COLOR } }, 'swatch'),
            create(label.type, { ...label.props, children: [' ', t('downloads.storage.epicSegment'), ' '] }, 'label'),
            sizeEl(bar.epic, 'size'),
          ],
        },
        'weener-epic',
      );
      return create(type, { ...props, children: [games, epic, ...kids.slice(1)] }, key);
    }
  },
};
