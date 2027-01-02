// What a non-Steam shortcut runs (Steam's app details), asked once per id and session.

/** weener's own program as a shortcut's target: `…\epicd.exe` on Windows, `…/epicd` on Linux (quoted or not). */
export const WEENER_EXE = /(^|[\\/"])epicd(\.exe)?"?\s*$/i;

export interface ShortcutDetails {
  exe: string;
  options: string;
}

function shortcutDetails(appId: number): Promise<ShortcutDetails | null> {
  return new Promise((resolve) => {
    const apps = (window as any).SteamClient && (window as any).SteamClient.Apps;
    if (!apps || typeof apps.RegisterForAppDetails !== 'function') return resolve(null);
    let reg: any = null;
    const done = (v: ShortcutDetails | null) => {
      clearTimeout(timer);
      try {
        reg && reg.unregister && reg.unregister();
      } catch {}
      resolve(v);
    };
    const timer = setTimeout(() => done(null), 4000);
    try {
      reg = apps.RegisterForAppDetails(appId, (d: any) => done(d && typeof d.strShortcutExe === 'string' ? { exe: d.strShortcutExe, options: typeof d.strLaunchOptions === 'string' ? d.strLaunchOptions : '' } : null));
    } catch {
      done(null);
    }
  });
}

/** Each shortcut's program and launch options this session (they never change for an id, except weener's
 *  own ones while they are being made: those aren't kept until they have their launch options). */
const detailsCache = new Map<number, ShortcutDetails | null>();
export async function cachedDetails(appId: number): Promise<ShortcutDetails | null> {
  if (detailsCache.has(appId)) return detailsCache.get(appId)!;
  const d = await shortcutDetails(appId);
  if (d && !(WEENER_EXE.test(bareExe(d.exe)) && !d.options.trim())) detailsCache.set(appId, d);
  return d;
}

/** A shortcut's program without the quotes around it (Steam on Linux writes two pairs). */
const bareExe = (exe: string) => exe.replace(/["\s]+$/, '').replace(/^["\s]+/, '');

/**
 * A copy of another PC's weener game that Steam keeps as if it were this PC's own (user, 2027-01-01:
 * "my friends are having an issue that their games duplicate"). When a shortcut's name changes on one
 * of the person's PCs, Steam can announce it to the others, and each makes a shortcut of its own for
 * it, with a new id every time that PC's Steam starts: the other PC's program, no launch options. It
 * can't be started, isn't saved in shortcuts.vdf and is gone after a Steam restart.
 * weener's own shortcuts have `launch <AppName>`, so none is ever taken for one. 'maybe': this PC's own
 * path without options, which is also a shortcut weener is making this moment; ask again later.
 */
export function foreignCopy(d: ShortcutDetails, ownExe: string): 'yes' | 'maybe' | 'no' {
  const bare = bareExe(d.exe);
  if (!WEENER_EXE.test(bare) || d.options.trim()) return 'no';
  const norm = (p: string) => p.replace(/\//g, '\\').toLowerCase();
  return ownExe && norm(bare) !== norm(bareExe(ownExe)) ? 'yes' : 'maybe';
}
