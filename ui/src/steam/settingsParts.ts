// Steam's own settings controls, for weener's page in Steam's Settings (user, 2026-12-09: "make
// sure big picture is native and is controllable by a controller"). Steam's controller/keyboard
// navigation only moves between its own focusable components, so the page is built from them:
//   Field        a settings row: label, description, icon, children (Steam's Field: "shift-children-below")
//   ToggleField  a row with Steam's switch: the one Steam's own settings pages use (a class whose
//                render draws its round switch row; OnToggleChange), not the overridable
//                "ToggleField" that falls back to Big Picture's segmented OFF | ON
//   Button       Steam's DialogButton (…`DialogButton`,`_DialogLayout`,`Secondary`)
//   Primary      Steam's primary DialogButton (…`Primary`)
//   TextField    Steam's text input (DialogInput, bShowClearAction)
//   ButtonField  a row with one button, as Steam's settings use it (Downloads' "Clear Cache"…):
//                Steam sizes and places the button (fieldChildren, accessibilityNameOrder)
//   Focusable    Steam's Panel, the controller-navigation group: `flow-children` "row" / "column"
//                says which way the controller moves inside it (buttons side by side, rows)
// Found once among the exports of the chunks Steam has run, by what their code does (never by
// minified names). A part that isn't found is null and weener draws its own fallback.

import { scanChunks, steamChunkExports } from './modules';
import type { JsxPatch } from './jsxhook';

export interface SettingsParts {
  Field: any;
  ToggleField: any;
  Button: any;
  Primary: any;
  TextField: any;
  ButtonField: any;
  Focusable: any;
}

let parts: SettingsParts | null = null;

function source(v: any): string {
  try {
    if (v && typeof v === 'object' && typeof v.render === 'function') return Function.prototype.toString.call(v.render);
    if (typeof v === 'function') return Function.prototype.toString.call(v);
  } catch {}
  return '';
}

const complete = (p: SettingsParts | null) => !!(p && p.Field && p.ToggleField && p.Button && p.Primary && p.TextField && p.ButtonField && p.Focusable);

export function settingsParts(): SettingsParts {
  if (complete(parts)) return parts!;
  const found: SettingsParts = parts || { Field: null, ToggleField: null, Button: null, Primary: null, TextField: null, ButtonField: null, Focusable: null };
  for (const m of steamChunkExports()) {
    for (const k of Object.keys(m)) {
      let v: any;
      try {
        const d = Object.getOwnPropertyDescriptor(m, k);
        v = d && 'value' in d ? d.value : (m as any)[k];
      } catch {
        continue;
      }
      if (!v || (typeof v !== 'function' && typeof v !== 'object')) continue;
      const src = source(v);
      if (!src) continue;
      // Patterns cover both of Steam's builds: the beta's Vite code (`let{`, backtick strings,
      // anonymous classes) and the stable client's webpack code (`const{`, "double quotes",
      // named classes extending a module member such as `e.pF`).
      if (!found.ToggleField && /^class(?: [\w$]+)? extends [\w$.]+\{OnToggleChange\(/.test(src) && src.includes('this.checked') && src.length < 400) found.ToggleField = v;
      else if (!found.Primary && /[`"]DialogButton[`"],[`"]_DialogLayout[`"],[`"]Primary[`"]/.test(src) && src.length < 400) found.Primary = v;
      else if (!found.Button && /[`"]DialogButton[`"],[`"]_DialogLayout[`"],[`"]Secondary[`"]/.test(src) && src.length < 400) found.Button = v;
      else if (!found.Field && src.includes('childrenLayout') && src.includes('inlineWrap') && src.includes('bottomSeparator') && !src.includes('fieldChildren') && src.length > 800) found.Field = v;
      else if (!found.ButtonField && src.includes('fieldChildren') && src.includes('accessibilityNameOrder') && !/^function\s*\(\w+,\w+\)\{(?:let|const)\{accessibilityId:/.test(src) && src.length < 1500) found.ButtonField = v;
      else if (!found.TextField && src.includes('bShowClearAction') && src.includes('DialogInput') && src.includes('m_CopiedAnimation')) found.TextField = v;
      else if (!found.Focusable && /^function [\w$]+\([\w$]+\)\{(?:let|const)\{"flow-children":[\w$]+,onActivate:/.test(src)) found.Focusable = v;
    }
    if (complete(found)) break;
  }
  parts = found;
  return parts;
}

/** True once all of Steam's parts are known. */
export function settingsPartsComplete(): boolean {
  return complete(settingsParts());
}

/**
 * Looks again among the chunks Steam has run (start-up's scan stops once React is found, which can
 * be before the chunk with these controls is listed; seen on both PCs, 2026-12-09), then finds the
 * parts. Only chunks Steam already ran are imported (scanChunks' rule).
 */
export async function loadSettingsParts(): Promise<SettingsParts> {
  if (!settingsPartsComplete()) {
    await scanChunks();
    parts = null;
  }
  return settingsParts();
}

// ---- The settings button look --------------------------------------------------------------
//
// Steam's settings pages don't draw the bare ButtonField: they wrap it to add one class that gives
// the button the settings look (compact: 8×14 px padding, 13 px text). That wrapper isn't exported
// and the class name is hashed per build, so it is learned from Steam itself: the first time Steam
// draws one of its ButtonFields with a class, that class is kept. Until then weener's buttons use
// the same measured values inline (desktop Settings, 2026-12-09).
let buttonClass: string | null = null;
const listeners = new Set<() => void>();

/** The class Steam gives its settings buttons, once seen. */
export function settingsButtonClass(): string | null {
  return buttonClass;
}
/** Inline look until the class is known. */
export const SETTINGS_BUTTON_FALLBACK = { padding: '8px 14px', fontSize: 13, lineHeight: '18px', height: 'auto' };
export function onSettingsButtonClass(cb: () => void): () => void {
  listeners.add(cb);
  return () => void listeners.delete(cb);
}

/** Classes that turned out not to be the settings look (another ButtonField Steam drew first). */
const rejected = new Set<string>();

/**
 * Checks the learned class on weener's page: buttons with it and no padding mean Steam's first
 * ButtonField wasn't a settings one (user, 2026-12-12: the buttons looked "weird", Link and Sign out
 * with no padding). The class is dropped, weener's buttons go back to the measured look and the
 * next ButtonField Steam draws is tried.
 */
export function checkSettingsButtonClass(root: Element | null | undefined) {
  if (!buttonClass || !root) return;
  const first = buttonClass.split(/\s+/)[0];
  if (!first) return;
  // ButtonField puts the class on its row, DialogButton on the button itself: measure the button.
  let el: Element | null = null;
  try {
    const hit = root.querySelector('.' + CSS.escape(first));
    el = hit && (hit.tagName === 'BUTTON' ? hit : hit.querySelector('button'));
  } catch {}
  if (!el) return;
  const view = el.ownerDocument && el.ownerDocument.defaultView;
  if (!view) return;
  const pad = parseFloat(view.getComputedStyle(el).paddingLeft || '0');
  if (pad >= 6) return;
  rejected.add(buttonClass);
  console.warn('[weener] settings button class gave no padding; using the measured look', buttonClass);
  buttonClass = null;
  setTimeout(() => listeners.forEach((cb) => cb()), 0);
}

export const learnSettingsButtonPatch: JsxPatch = {
  id: 'learn-settings-button',
  apply(type, props) {
    if (buttonClass || !props || typeof props.className !== 'string' || !props.className || rejected.has(props.className)) return;
    const bf = parts && parts.ButtonField;
    if (!bf || type !== bf) return;
    buttonClass = props.className;
    setTimeout(() => listeners.forEach((cb) => cb()), 0);
  },
};
