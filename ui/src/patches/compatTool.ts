// Properties → Compatibility for an Epic game on Linux and the Steam Deck (user, 2026-12-16: "keep Steam's
// own Compatibility page, but for Epic games weener takes over what it does", "this").
//
// Steam's page is one dropdown, "Select compatibility tool": "Default (…)" (value '') and the installed
// tools by Steam's internal name; picking one calls Steam's CompatManager.SpecifyCompatTool. Steam would
// then run the shortcut's program (epicd, a Linux program) through Proton and the launch would fail. For an
// Epic game the pick is kept by weener instead (gamesettings compatTool, used by epicd's proton.rs), the
// menu shows weener's pick, "Default (…)" names the Proton weener runs it with when nothing is picked, and
// Steam itself is told "Default" (''), which also clears a tool Steam had mapped to the shortcut before.
//
// Found by shape (Steam's code read on the Deck, stable 2026-12): the selector component's element has
// exactly { nAppId, label }; inside it, Steam's dropdown gets { label, rgOptions, selectedOption, onChange }
// with the same label. Anything else is left alone.

import type { JsxPatch } from '../steam/jsxhook';
import { h, useEffect, useState } from '../h';
import { call } from '../ipc';
import { epicGame } from '../epic/state';
import { gameSettings, setGameSetting } from '../epic/gameSettings';
import { steamText } from '../i18n';

/** The Epic game whose compatibility selector is being drawn, and its label. */
let current: { appId: number; label: string } | null = null;

/** The Proton weener uses when nothing is picked (epicd proton.default), once per session, with the
 *  internal names of the installed ones. */
let defaultTool: { name: string; display: string; installed?: string[] } | null | undefined;
function loadDefault(): Promise<void> {
  if (defaultTool !== undefined) return Promise.resolve();
  return call('proton.default')
    .then((r: any) => void (defaultTool = r && r.display ? r : null))
    .catch(() => void (defaultTool = null));
}

function EpicCompatDropdown(props: { T: any; steam: any; appName: string }) {
  const { T, steam, appName } = props;
  const [sel, setSel] = useState<string>(gameSettings(appName).compatTool || '');
  const [, redraw] = useState(0);
  useEffect(() => {
    void loadDefault().then(() => redraw((n: number) => n + 1));
  }, []);
  // A tool Steam itself had mapped to this shortcut (before weener's page, or with weener off): it
  // becomes weener's pick (unless weener has one) and Steam's mapping is cleared.
  useEffect(() => {
    const steamSel = String(steam.selectedOption || '');
    if (!steamSel) return;
    if (!gameSettings(appName).compatTool) {
      const opt = (steam.rgOptions || []).find((o: any) => o && o.data === steamSel);
      setGameSetting(appName, 'compatTool', steamSel);
      setGameSetting(appName, 'compatToolLabel', String((opt && opt.label) || ''));
      setSel(steamSel);
    }
    try {
      steam.onChange({ data: '', label: '' });
    } catch {}
  }, [steam.selectedOption]);
  // Only the Protons installed (Steam would download a picked one; weener keeps the pick, so it can't),
  // with Default and Steam's "Proton Stable" (the newest installed one); the one already picked stays.
  const installed = defaultTool && Array.isArray(defaultTool.installed) ? new Set(defaultTool.installed) : null;
  const shown = (steam.rgOptions || []).filter((o: any) => !installed || !o || o.data === '' || o.data === 'proton-stable' || o.data === sel || installed.has(String(o.data)));
  const options = shown.map((o: any) => {
    if (!o || o.data !== '' || !defaultTool) return o;
    const tpl = steamText('#Settings_SteamPlay_DefaultToolEntry');
    // Steam's own name for it when its menu has it ("Proton Experimental"), else the folder's
    const own = (steam.rgOptions || []).find((x: any) => x && x.data === defaultTool!.name);
    const name = String((own && own.label) || defaultTool.display);
    return { ...o, label: tpl && tpl.includes('%1$s') ? tpl.replace('%1$s', name) : o.label };
  });
  return h(T, {
    ...steam,
    __weenerCompat: true,
    rgOptions: options,
    selectedOption: sel,
    onChange: (o: any) => {
      const data = String((o && o.data) || '');
      setSel(data);
      setGameSetting(appName, 'compatTool', data);
      setGameSetting(appName, 'compatToolLabel', data ? String((o && o.label) || '') : '');
      // Steam keeps "Default" for the shortcut, so it runs epicd natively
      try {
        if (steam.selectedOption) steam.onChange({ ...o, data: '' });
      } catch {}
    },
  });
}

export const compatToolPatch: JsxPatch = {
  id: 'epic-compat-tool',
  apply(type, props, key, create) {
    if (!props || typeof props !== 'object') return;
    // Steam's selector component: remember which game it's for (another game's or the global one clears it)
    if ('nAppId' in props && 'label' in props && Object.keys(props).length === 2) {
      const id = Number(props.nAppId) || 0;
      current = id && epicGame(id) ? { appId: id, label: String(props.label) } : null;
      return;
    }
    if (!current || props.__weenerCompat || !Array.isArray(props.rgOptions) || !('selectedOption' in props) || typeof props.onChange !== 'function') return;
    if (String(props.label) !== current.label) return;
    const g = epicGame(current.appId);
    if (!g) return;
    return create(EpicCompatDropdown, { T: type, steam: props, appName: g.appName }, key);
  },
};
