// weener's first-run guide (user, 2026-12-08; CLAUDE.md 2.7b). Steam's own modal and its own
// confirm dialog (title, text, Next / Back / Skip buttons), found in Steam's code by what they do:
// the modal opener is the function that shows an element with `bHideMainWindowForPopouts`, the
// dialog the one with Steam's middle button and progress mode. weener's pages go inside.
// Non-invasive: shown once, after Steam has settled; Skip moves past a page without applying it; closing the window (or Esc) closes it for good (it can be
// opened again from the WEENER page).
//
// Pages: Welcome · Epic Games Launcher import · Epic accounts · SteamGridDB · Support a creator ·
// Finished (the import and the rest run there).

import { h, useEffect, useState } from '../h';
import { VERSION_LABEL } from '../version';
import { call, on } from '../ipc';
import { startEpicSignIn, windowToFront } from '../epic/login';
import { EpicAvatar } from '../epic/avatars';
import { allEpicGames } from '../epic/state';
import { mainWindow, openInSteamBrowser } from '../steam/router';
import { steamChunkExports } from '../steam/modules';
import { showMoveContent } from '../epic/moveDialog';

/** The creator code offered by default (the author's; anyone can change or skip it). */
export const DEFAULT_CREATOR_CODE = 'golfista';
/** Support links on the creator page (empty: not shown). */
export const KOFI_URL = 'https://ko-fi.com/golfista';
export const SUPPORT_URL = 'https://golfista.zip/#support';

let steamParts: { show: any; Dialog: any; Checkbox: any; Dropdown: any } | null | undefined;
export function findSteamParts(): { show: any; Dialog: any; Checkbox: any; Dropdown: any } | null {
  if (steamParts) return steamParts;
  let show: any = null;
  let Dialog: any = null;
  let Checkbox: any = null;
  let Dropdown: any = null;
  for (const m of steamChunkExports()) {
    for (const k of Object.keys(m)) {
      const v = m[k];
      if (typeof v !== 'function') continue;
      let src = '';
      try {
        src = Function.prototype.toString.call(v);
      } catch {
        continue;
      }
      // Steam's showModal itself (not its variant that hides the main window while popped out).
      if (!show && src.includes('Conflicting popout options')) show = v;
      if (!Dialog && src.includes('strMiddleButtonText') && src.includes('bProgressDialog') && src.includes('onMiddleButton')) Dialog = v;
      // Steam's dropdown (the install dialog's "INSTALL TO"): rgOptions / selectedOption / onChange.
      if (!Dropdown && v.prototype && typeof v.prototype.ToggleMenu === 'function' && typeof v.prototype.BuildMenu === 'function' && typeof v.prototype.SetSelectedOption === 'function') Dropdown = v;
      // Steam's checkbox (the install dialog's): a class whose render draws DialogCheckbox_Container.
      if (!Checkbox && v.prototype && typeof v.prototype.render === 'function') {
        try {
          if (Function.prototype.toString.call(v.prototype.render).includes('DialogCheckbox_Container')) Checkbox = v;
        } catch {}
      }
    }
    if (show && Dialog && Checkbox && Dropdown) break;
  }
  steamParts = show && Dialog ? { show, Dialog, Checkbox, Dropdown } : null;
  return steamParts;
}

interface Account {
  id: string;
  displayName: string;
  needsSignIn?: boolean;
  active: boolean;
}
interface LauncherGame {
  appName: string;
  title: string;
  installLocation: string;
  installSize?: number;
  /** Already in Steam's library (weener knows the install, wherever it is). */
  imported?: boolean;
}
interface Folder {
  path: string;
  label: string;
  free: number;
  isDefault: boolean;
}

const PAGES = 7;
let page = 0;
let open: { Close: () => void } | null = null;
let opening = false;
// What the person chose, kept while the dialog is closed for a sign-in.
const choices = {
  importGames: new Map<string, string>(), // appName → library folder ('' = leave)
  launcherTouched: false,
  closeLauncher: true,
  creatorCode: DEFAULT_CREATOR_CODE,
  creatorAuto: true,
};

const txt = { fontSize: 14, lineHeight: 1.5, color: '#b8bcbf' };
const row = { display: 'flex', alignItems: 'center', gap: 12, padding: '6px 0' };
// Every <button> in a page has type="button": Steam's dialog wraps the body in a form whose submit
// is Next/Finish, and a plain <button> submitted it (found by the second-PC tester, 2026-12-09).
const btn = 'DialogButton _DialogLayout Focusable';
const btnPrimary = 'DialogButton _DialogLayout Primary Focusable';

/** Steam's own checkbox with its label (falls back to a plain one if Steam's isn't found). */
export function Tick(props: { checked: boolean; label: any; disabled?: boolean; onChange: (v: boolean) => void }) {
  const C = findSteamParts()?.Checkbox;
  if (C) return h(C, { checked: props.checked, controlled: true, disabled: props.disabled, label: props.label, onChange: props.onChange });
  return (
    <label style={{ ...row, cursor: 'pointer' }}>
      <input type="checkbox" checked={props.checked} disabled={props.disabled} onChange={(e: any) => props.onChange(e.target.checked)} />
      {props.label}
    </label>
  );
}

/** Steam's own dropdown (falls back to a plain one). */
function Pick(props: { value: string; options: Array<{ data: string; label: string }>; disabled?: boolean; onChange: (v: string) => void }) {
  const D = findSteamParts()?.Dropdown;
  if (D) return h(D, { rgOptions: props.options, selectedOption: props.value, controlled: true, disabled: props.disabled, strDefaultLabel: '', onChange: (o: any) => props.onChange(String(o && o.data)) });
  return (
    <select className="DialogInput DialogTextInputBase" style={{ width: '100%' }} disabled={props.disabled} value={props.value} onChange={(e: any) => props.onChange(e.target.value)}>
      {props.options.map((o) => (
        <option key={o.data} value={o.data}>
          {o.label}
        </option>
      ))}
    </select>
  );
}

function size(n?: number): string {
  if (!n) return '';
  const gb = n / 1024 ** 3;
  return gb >= 1 ? `${gb.toFixed(1)} GB` : `${Math.max(1, Math.round(n / 1024 ** 2))} MB`;
}
const drive = (p: string) => (p || '').slice(0, 2).toUpperCase();
const steamOpen = (url: string) => (closeGuide(false), openInSteamBrowser(url));

async function libraryFolders(): Promise<Folder[]> {
  try {
    const fs: any[] = await (window as any).SteamClient.InstallFolder.GetInstallFolders();
    return (fs || []).map((f) => ({ path: String(f.strFolderPath), label: String(f.strUserLabel || f.strDriveName || f.strFolderPath), free: Number(f.nFreeSpace) || 0, isDefault: !!f.bIsDefaultFolder }));
  } catch {
    return [];
  }
}

// ---- pages -----------------------------------------------------------------------------------

// The Welcome page's pictures (epicd guide.images), loaded once.
let guideImages: { fortnite?: string; game?: string } | null = null;

function Shot(props: { src?: string; caption: string }) {
  return (
    <div style={{ flex: 1, minWidth: 0 }}>
      <div style={{ borderRadius: 4, overflow: 'hidden', background: '#1a1e24', aspectRatio: '760 / 410', boxShadow: '0 2px 6px rgba(0,0,0,0.5)' }}>
        {props.src ? <img src={props.src} style={{ width: '100%', height: '100%', objectFit: 'cover', display: 'block' }} /> : null}
      </div>
      <div style={{ fontSize: 13, color: '#8b929a', marginTop: 6 }}>{props.caption}</div>
    </div>
  );
}

function Welcome() {
  const [imgs, setImgs] = useState(guideImages);
  useEffect(() => {
    if (!guideImages) void call('guide.images').then((r: any) => setImgs((guideImages = r))).catch(() => {});
  }, []);
  return (
    <div style={{ ...txt, fontSize: 16 }}>
      <p style={{ marginTop: 4 }}>An EGS alternative directly built into steam with features that Tim Sweeney wont add under any circumstances because he hates his consumers and just cares about $$$!</p>
      <p style={{ color: '#8b929a' }}>...and its faster too, thanks claude</p>
      {/* What it looks like (user, 2026-12-09: "can these show screenshots"). */}
      <div style={{ display: 'flex', gap: 14, marginTop: 14 }}>
        <Shot src={imgs ? imgs.fortnite : undefined} caption="Fortnite in Steam, with its news, your play time and friends who play" />
        <Shot src={imgs ? imgs.game : undefined} caption="Every Epic game installs and plays through Steam" />
      </div>
    </div>
  );
}


/**
 * Where weener found the Epic Games Launcher (both layouts, egl.rs): its path with "Found!" or
 * "Not found", and "Find manually…" with Steam's own folder picker (user, 2026-12-09).
 */
function LauncherStatus(props: { launcher: any; games: number; onChanged: () => void }) {
  const l = props.launcher || {};
  const [busy, setBusy] = useState(false);
  const pick = async () => {
    try {
      const sc = (window as any).SteamClient;
      const dir: string = await sc.System.OpenFileDialog({ strTitle: 'Find the Epic Games Launcher folder', strInitialFile: l.path || '', bChooseDirectory: true });
      if (!dir) return;
      setBusy(true);
      await call('launcher.setPath', { path: dir });
      props.onChanged();
    } catch (e) {
      console.warn('[weener] find launcher', e);
    } finally {
      setBusy(false);
    }
  };
  const auto = async () => {
    setBusy(true);
    await call('launcher.setPath', { path: '' }).catch(() => null);
    setBusy(false);
    props.onChanged();
  };
  const status = !l.found ? 'Not found' : props.games ? 'Found!' : 'Found! No finished games in it yet';
  const color = l.found ? '#59bf40' : '#8b929a';
  return (
    <div style={{ ...row, alignItems: 'flex-start', background: 'rgba(0,0,0,0.18)', borderRadius: 3, padding: '10px 12px', margin: '6px 0 8px' }}>
      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ color: '#ffffff', fontSize: 15 }}>
          Epic Games Launcher <span style={{ color, fontSize: 13, marginLeft: 6 }}>{status}</span>
        </div>
        <div style={{ fontSize: 12, color: '#8b929a', wordBreak: 'break-all' }}>
          {l.path || 'Not in its usual places. If it is installed somewhere else, find it manually.'}
          {l.manual ? ' · chosen by you' : ''}
        </div>
      </div>
      <button type="button" className={btn} style={{ width: 'auto', padding: '0 14px', flexShrink: 0 }} disabled={busy} onClick={pick}>
        Find manually…
      </button>
      {l.manual ? (
        <button type="button" className={btn} style={{ width: 'auto', padding: '0 14px', flexShrink: 0 }} disabled={busy} onClick={auto}>
          Find automatically
        </button>
      ) : null}
    </div>
  );
}

function LauncherImport() {
  const [games, setGames] = useState<LauncherGame[] | null>(null);
  const [launcher, setLauncher] = useState<any>(null);
  const [folders, setFolders] = useState<Folder[]>([]);
  const [, bump] = useState(0);
  const scan = () =>
    call('launcher.scan')
      .then((r: any) => (setLauncher(r.launcher || null), setGames(r.games || [])))
      .catch(() => setGames([]));
  useEffect(() => {
    void libraryFolders().then(setFolders);
    void scan();
  }, []);
  useEffect(() => {
    if (!games || !folders.length || choices.launcherTouched) return;
    // Default: the Steam library on the same drive (a rename, nothing copied), else Steam's default.
    for (const g of games) {
      const same = folders.find((f) => drive(f.path) === drive(g.installLocation));
      const def = folders.find((f) => f.isDefault) || folders[0];
      // Already imported (user, 2026-12-09: "detect if they have already been imported"): left
      // as it is unless the person ticks it to move it into a Steam library.
      if (!choices.importGames.has(g.appName)) choices.importGames.set(g.appName, g.imported ? '' : (same || def).path);
    }
    bump((n) => n + 1);
  }, [games, folders]);
  if (!games) return <div style={txt}>Looking for the Epic Games Launcher…</div>;
  const status = <LauncherStatus launcher={launcher} games={games.length} onChanged={() => void scan()} />;
  if (!games.length)
    return (
      <div style={txt}>
        {status}
        <div>{launcher && launcher.found ? 'No finished games in the Epic Games Launcher yet. Nothing to import.' : 'Nothing to import.'}</div>
      </div>
    );
  const inSteam = (g: LauncherGame) => /[\\/]steamapps[\\/]epic[\\/]/i.test(g.installLocation);
  if (games.every((g) => g.imported && inSteam(g)))
    return (
      <div style={txt}>
        {status}
        <div>Your Epic Games Launcher games are already in Steam's library folders. Nothing to import.</div>
      </div>
    );
  const set = (app: string, v: string) => ((choices.launcherTouched = true), choices.importGames.set(app, v), bump((n) => n + 1));
  return (
    <div style={txt}>
      {status}
      <div style={{ maxHeight: 220, overflowY: 'auto', margin: '6px 0 10px' }}>
        {games.map((g) => (
          <div key={g.appName} style={row}>
            <Tick checked={!!choices.importGames.get(g.appName)} disabled={g.imported && inSteam(g)} label="" onChange={(v) => set(g.appName, v ? (folders.find((f) => drive(f.path) === drive(g.installLocation)) || folders[0]).path : '')} />
            <div style={{ flex: 1, minWidth: 0 }}>
              <div style={{ color: '#ffffff', fontSize: 15 }}>{g.title}</div>
              <div style={{ fontSize: 12, color: '#8b929a' }}>
                {g.imported ? <span style={{ color: '#a1cd44' }}>{inSteam(g) ? 'Already in Steam' : 'Already in Steam · tick to move it to a Steam library'} · </span> : null}
                {g.installLocation} {size(g.installSize) && `· ${size(g.installSize)}`}
              </div>
            </div>
            <div style={{ width: 300 }}>
              <Pick disabled={!choices.importGames.get(g.appName)} value={choices.importGames.get(g.appName) || ''} options={folders.map((f) => ({ data: f.path, label: `${f.label} (${drive(f.path)}) · ${size(f.free)} free${f.isDefault ? ' ★' : ''}` }))} onChange={(v) => set(g.appName, v)} />
            </div>
          </div>
        ))}
      </div>
      <Tick checked={choices.closeLauncher} label="Remove the Epic Games Launcher from Windows startup" onChange={(v) => ((choices.closeLauncher = v), bump((n) => n + 1))} />
      <div style={{ fontSize: 12, color: '#8b929a' }}>The Epic Games Launcher is closed while your games are imported. It stays installed, its files are backed up first and then updated to the new folders, so it still works if you ever need it.</div>
    </div>
  );
}

/** The guide's own window, and whether a sign-in it started is under way. */
let guideWindow: any = null;
let signInFromGuide = false;

function Accounts() {
  const [accounts, setAccounts] = useState<Account[]>([]);
  useEffect(() => {
    call('accounts.list').then((r: any) => setAccounts(r.accounts || []));
    return on('accounts.changed', (r: any) => setAccounts(r.accounts || []));
  }, []);
  // Epic's sign-in opens in Steam's main window, which comes to the front; the guide is its own
  // window and comes back to the front when the sign-in ends (user, 2026-12-09).
  useEffect(
    () =>
      on('accounts.login', (st: any) => {
        if (!signInFromGuide || !st || !['done', 'error', 'left'].includes(st.state)) return;
        signInFromGuide = false;
        windowToFront(guideWindow);
      }),
    [],
  );
  const signIn = (add: boolean) => {
    signInFromGuide = true;
    startEpicSignIn(add);
    const w = (window as any).SteamUIStore && (window as any).SteamUIStore.WindowStore.MainWindowInstance;
    windowToFront(w && w.BrowserWindow);
  };
  return (
    <div style={txt} ref={(el: any) => el && (guideWindow = el.ownerDocument.defaultView)}>
      {accounts.map((a) => (
        <div key={a.id} style={row}>
          <EpicAvatar account={a} size={40} dim={a.needsSignIn} />
          <div style={{ flex: 1, color: '#ffffff', fontSize: 15 }}>
            {a.displayName}
            {a.active ? <span style={{ color: '#8b929a', fontSize: 12 }}> · active</span> : null}
          </div>
          {a.needsSignIn ? (
            <button type="button" className={btn} style={{ width: 'auto', padding: '0 14px' }} onClick={() => signIn(false)}>
              Sign in again…
            </button>
          ) : null}
        </div>
      ))}
      <div style={{ ...row, marginTop: 8 }}>
        <button type="button" className={btnPrimary} style={{ width: 'auto', padding: '0 18px' }} onClick={() => signIn(accounts.length > 0)}>
          + {accounts.length ? 'Add another Epic account' : 'Sign in to Epic Games'}
        </button>
      </div>
      <div style={{ fontSize: 12, color: '#8b929a' }}>Sign-in happens in Steam's browser; your password never passes through weener.</div>
    </div>
  );
}

/** A Steam game you played recently (for the preview), else a well-known one. */
function recentSteamGame(): string {
  try {
    const apps: any[] = [...((window as any).appStore.allApps || [])];
    const g = apps
      .filter((a) => a && a.app_type === 1 && !allEpicGames().some((e) => e.appId === a.appid) && Number(a.rt_last_time_played) > 0)
      .sort((a, b) => Number(b.rt_last_time_played) - Number(a.rt_last_time_played))[0];
    if (g && g.display_name) return String(g.display_name);
  } catch {}
  return 'Hollow Knight';
}

/**
 * "Show your Steam game on Epic?" (user, 2026-12-09): the setting, with a preview of how your row
 * looks in a friend's Fortnite friends list (their social panel's look: dark card, round picture
 * with the green online dot, name, then state and text).
 */
function SteamStatus() {
  const [on, setOn] = useState(true);
  const [inSteam, setInSteam] = useState(true);
  // The card shows each status turned on in turn, fading between them (user, 2026-12-09).
  const [shown, setShown] = useState(0);
  const [visible, setVisible] = useState(true);
  useEffect(() => {
    const t = setInterval(() => {
      setVisible(false);
      setTimeout(() => (setShown((n) => n + 1), setVisible(true)), 350);
    }, 3200);
    return () => clearInterval(t);
  }, []);
  const [me, setMe] = useState<Account | null>(null);
  const game = useState(recentSteamGame)[0];
  useEffect(() => {
    call('settings.get').then((v: any) => (setOn(!(v && v.showSteamGameOnEpic === false)), setInSteam(!(v && v.showInSteamOnEpic === false))));
    call('accounts.list').then((r: any) => setMe(((r && r.accounts) || []).find((a: Account) => a.active) || ((r && r.accounts) || [])[0] || null));
  }, []);
  const set = (v: boolean) => (setOn(v), void call('settings.set', { key: 'showSteamGameOnEpic', value: v }).catch(() => {}));
  const setIn = (v: boolean) => (setInSteam(v), void call('settings.set', { key: 'showInSteamOnEpic', value: v }).catch(() => {}));
  const lines = [inSteam ? 'Online - In Steam' : 'Online', ...(on ? [`Playing ${game} on Steam`] : [])];
  // While playing, just the game (user, 2026-12-09: no "Online - " in front).
  const line = lines[shown % lines.length];
  return (
    <div style={txt}>
      <div style={{ fontSize: 12, letterSpacing: '1.5px', textTransform: 'uppercase', color: '#8b929a', margin: '4px 0 8px' }}>Your Epic friends see</div>
      <div style={{ display: 'flex', alignItems: 'center', gap: 16, padding: '14px 18px', borderRadius: 14, background: 'linear-gradient(180deg, #2a2346 0%, #1d1a33 100%)', boxShadow: 'inset 0 0 0 1px rgba(255,255,255,0.06)', maxWidth: 520 }}>
        {/* The picture is clipped round; the online dot sits on its edge, outside the clip. */}
        <div style={{ position: 'relative', width: 56, height: 56, flex: 'none' }}>
          <div style={{ width: 56, height: 56, borderRadius: '50%', overflow: 'hidden', background: '#3a3360' }}>{me ? <EpicAvatar account={me} size={56} /> : null}</div>
          <div style={{ position: 'absolute', right: -1, bottom: -1, width: 15, height: 15, borderRadius: '50%', background: '#3ccf4e', boxShadow: '0 0 0 3px #231f3d' }} />
        </div>
        <div style={{ minWidth: 0 }}>
          <div style={{ color: '#ffffff', fontSize: 19, fontWeight: 800, letterSpacing: '0.2px' }}>{me ? me.displayName : 'You'}</div>
          <div style={{ color: '#b9b4d6', fontSize: 15, marginTop: 2, whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', opacity: visible || lines.length < 2 ? 1 : 0, transition: 'opacity 350ms ease' }}>{line}</div>
        </div>
      </div>
      <div style={{ fontSize: 12, color: '#8b929a', margin: '6px 0 12px' }}>In Fortnite's friends list and the Epic Games app. Epic games you play through weener always show their own status.</div>
      <Tick checked={inSteam} label="Show that I'm in Steam" onChange={setIn} />
      <Tick checked={on} label="Show the Steam game I'm playing on Epic" onChange={set} />
    </div>
  );
}

function SteamGridDb() {
  const [state, setState] = useState<'idle' | 'working' | 'done' | 'error'>('idle');
  const [msg, setMsg] = useState('');
  useEffect(() => {
    call('settings.get').then((s: any) => s && s.steamGridDbKey && setState('done'));
  }, []);
  const go = () => {
    setState('working');
    call('sgdb.setup')
      .then(() => setState('done'))
      .catch((e: any) => (setState('error'), setMsg(String((e && e.message) || e))));
  };
  return (
    <div style={txt}>
      <p style={{ marginTop: 4 }}>Better covers, heroes, logos and icons for Epic games that aren't on Steam. weener signs you in to SteamGridDB with your Steam account and uses your own free API key.</p>
      <div style={row}>
        {state === 'done' ? (
          <div style={{ color: '#a1cd44', fontSize: 15 }}>✓ SteamGridDB is set up</div>
        ) : (
          <button type="button" className={btnPrimary} style={{ width: 'auto', padding: '0 18px' }} disabled={state === 'working'} onClick={go}>
            {state === 'working' ? 'Setting up…' : 'Set up SteamGridDB'}
          </button>
        )}
      </div>
      {state === 'error' ? <div style={{ fontSize: 12, color: '#8b929a' }}>{msg} You can skip this; Epic's own art is used meanwhile.</div> : null}
    </div>
  );
}

/** Pages skipped with Skip (user, 2026-12-10: "instead of a later button add a skip which skips the
 *  current screen"): their choice isn't applied (no import, no creator code). Next on a page un-skips it. */
const skipped = new Set<string>();
const IMPORT_PAGE = 'Import Epic Games Launcher Games?';
const CREATOR_PAGE = 'Support a creator';

/** Goes to the guide's next page (set by the guide while it shows). */
let goNext: (() => void) | null = null;

/** A small round mark after the Apply button: ✓ found (green) or ✗ not found (red). */
function Mark(props: { ok: boolean }) {
  const c = props.ok ? '#59bf40' : '#d94126';
  return (
    <svg viewBox="0 0 20 20" width="22" height="22" role="img" aria-label={props.ok ? 'found' : 'not found'} style={{ flex: 'none' }}>
      <circle cx="10" cy="10" r="9" fill={c} />
      <path d={props.ok ? 'M5.5 10.5l3 3 6-7' : 'M6.5 6.5l7 7M13.5 6.5l-7 7'} stroke="#fff" strokeWidth="2.2" fill="none" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function Creator() {
  const [, bump] = useState(0);
  // Apply (user, 2026-12-10: "add an apply button … and a checkmark if code was found or x if not
  // found"): fortnite.com checks the code exists, then sets it on the signed-in Epic account (sac.rs).
  const [applied, setApplied] = useState<{ state: 'busy' | 'ok' | 'bad' | 'error'; text: string } | null>(null);
  const apply = async () => {
    const code = choices.creatorCode.trim();
    if (!code) return;
    setApplied({ state: 'busy', text: 'Checking…' });
    try {
      const r: any = await call('sac.apply', { code }, 60000);
      setApplied({ state: 'ok', text: `Found: you now support ${(r && r.creator) || code}.` });
    } catch (e: any) {
      const msg = String((e && e.message) || e);
      if (/isn't a creator code/.test(msg)) setApplied({ state: 'bad', text: `"${code}" isn't a creator code.` });
      else setApplied({ state: 'error', text: /signed out|no token|isn't signed in/.test(msg) ? 'Sign in to Epic first (previous page), then try again.' : `Couldn't check it right now (${msg}).` });
    }
  };
  return (
    <div style={txt}>
      <p style={{ marginTop: 4 }}>Purchases in the Fortnite Item Shop and the Epic Games Store can support a creator. weener can enter the code for you when you open the Item Shop or check out.</p>
      <div style={row}>
        <span style={{ width: 110 }}>Creator code</span>
        <input className="DialogInput DialogInputPlaceholder DialogTextInputBase" style={{ width: 240 }} value={choices.creatorCode} placeholder="No creator" onChange={(e: any) => ((choices.creatorCode = e.target.value), setApplied(null), bump((n) => n + 1))} />
        <button type="button" className={btn} style={{ width: 'auto', padding: '0 18px' }} disabled={!choices.creatorCode.trim() || (applied !== null && applied.state === 'busy')} onClick={() => void apply()}>
          Apply
        </button>
        {applied && (applied.state === 'ok' || applied.state === 'bad') ? <Mark ok={applied.state === 'ok'} /> : null}
      </div>
      {applied ? <div style={{ fontSize: 13, marginLeft: 122, color: applied.state === 'ok' ? '#59bf40' : applied.state === 'busy' ? '#8b929a' : '#d94126' }}>{applied.text}</div> : null}
      <div style={{ fontSize: 13, color: '#8b929a', marginLeft: 122 }}>Code "golfista" supports weener directly! #ad</div>
      {/* No creator code at all (user, 2026-12-10): leaves the code empty and the automatic entry off, then
          moves on like Next. Next and Skip stay as they are. */}
      <div style={{ ...row, marginLeft: 122 }}>
        <button
          type="button"
          className={btn}
          style={{ width: 'auto', padding: '0 14px' }}
          onClick={() => {
            choices.creatorCode = '';
            choices.creatorAuto = false;
            bump((n) => n + 1);
            goNext && goNext();
          }}
        >
          Don't use a creator code
        </button>
      </div>
      <Tick checked={choices.creatorAuto && !!choices.creatorCode.trim()} disabled={!choices.creatorCode.trim()} label="Enter it automatically in the Item Shop and at checkout (refreshed so it doesn't expire)" onChange={(v) => ((choices.creatorAuto = v), bump((n) => n + 1))} />
      <div style={{ fontSize: 12, color: '#8b929a', margin: '2px 0 0 30px' }}>You can turn this off any time in Steam Settings → weener.</div>
      {KOFI_URL || SUPPORT_URL ? (
        <div style={{ ...row, marginTop: 8 }}>
          <span>Rather support weener another way?</span>
          {KOFI_URL ? (
            <button type="button" className={btn} style={{ width: 'auto', padding: '0 14px' }} onClick={() => steamOpen(KOFI_URL)}>
              Ko-fi
            </button>
          ) : null}
          {SUPPORT_URL ? (
            <button type="button" className={btn} style={{ width: 'auto', padding: '0 14px' }} onClick={() => steamOpen(SUPPORT_URL)}>
              Support page
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function Finished() {
  const [lines, setLines] = useState<string[]>([]);
  useEffect(() => {
    const add = (l: string) => setLines((x) => [...x, l]);
    const offs = [
      on('launcher.import', (e: any) => e && e.state === 'error' && add(`${e.appName}: ${e.message}`)),
      on('launcher.migrateFailed', (e: any) => add(`Import stopped: ${(e && e.message) || 'unknown problem'}`)),
      on('launcher.migrated', (e: any) => {
        add(e.moves ? `${e.moves} game(s) moving to Steam's folders.` : 'Your Epic Games Launcher games are in Steam.');
        // Steam's own Move Content dialog with its progress bar (user, 2026-12-10)
        const ids: number[] = (e && Array.isArray(e.movedAppIds) ? e.movedAppIds : []).map(Number).filter(Boolean);
        if (ids.length) {
          showMoveContent(ids);
          // the guide has nothing left to do: out of the way of Settings → Storage
          setTimeout(() => closeGuide(true), 600);
        }
      }),
    ];
    void finishUp(add);
    return () => offs.forEach((o) => o && o());
  }, []);
  return (
    <div style={txt}>
      <p style={{ marginTop: 4 }}>weener is setting things up. You can close this; it keeps going in the background.</p>
      {lines.map((l, i) => (
        <div key={i} style={{ fontSize: 13 }}>
          {l}
        </div>
      ))}
    </div>
  );
}

async function finishUp(add: (l: string) => void) {
  // a skipped creator page saves nothing (no code, nothing entered automatically)
  if (!skipped.has(CREATOR_PAGE)) {
    const code = choices.creatorCode.trim();
    await call('settings.set', { key: 'creatorCode', value: code }).catch(() => {});
    await call('settings.set', { key: 'creatorCodeAuto', value: !!code && choices.creatorAuto }).catch(() => {});
  }
  await call('settings.set', { key: 'onboardingDone', value: true }).catch(() => {});
  // a skipped import page imports nothing
  const games = skipped.has(IMPORT_PAGE) ? [] : [...choices.importGames].filter(([, base]) => !!base);
  if (!games.length) {
    add('All set.');
    return;
  }
  const byName = new Map(allEpicGames().map((g) => [g.appName, g.appId]));
  add(`Importing ${games.length} game(s) from the Epic Games Launcher…`);
  await call('launcher.migrate', {
    games: games.map(([appName, lib]) => ({ appName, appId: byName.get(appName) || 0, base: lib.replace(/\\+$/, '') + '\\steamapps\\epic' })),
    closeLauncher: choices.closeLauncher,
    removeStartup: choices.closeLauncher,
  }).catch((e: any) => add(`Couldn't import: ${String((e && e.message) || e)}`));
}

const META: Array<{ title: string; description?: string; body: () => any }> = [
  { title: 'Welcome to weener!', body: () => <Welcome /> },
  { title: IMPORT_PAGE, description: "These will move your games to steam's folders, you can choose to keep your current install of the Epic Games Launcher (if this breaks)", body: () => <LauncherImport /> },
  { title: 'Add your accounts', description: 'Sign in to your Epic accounts. You can add more than one; games from all of them show in your Steam library.', body: () => <Accounts /> },
  { title: 'Show your Steam game on Fortnite and Epic?', description: 'While you play a game on Steam, your Epic friends can see it.', body: () => <SteamStatus /> },
  { title: 'SteamGridDB', body: () => <SteamGridDb /> },
  { title: CREATOR_PAGE, body: () => <Creator /> },
  { title: 'Finished', body: () => <Finished /> },
];

function Guide(props: { closeModal?: () => void }) {
  const parts = findSteamParts();
  const [p, setP] = useState(page);
  useEffect(() => void (page = p), [p]);
  // Back first, on the left (user, 2026-12-10: "move back to the left"): Steam's dialog always draws
  // OK, middle, cancel; CSS order moves its middle button (Back) to the front of that button row.
  const [root, setRoot] = useState<any>(null);
  useEffect(() => {
    try {
      const doc = root && root.ownerDocument;
      const back = doc && [...doc.querySelectorAll('button, .DialogButton')].find((b: any) => (b.textContent || '').trim() === 'Back');
      if (back && back.style.order !== '-1') back.style.order = '-1';
    } catch {}
  });
  if (!parts) return null;
  const m = META[p];
  const last = p === PAGES - 1;
  goNext = last ? null : () => setP(p + 1);
  const close = () => {
    if (!last) void call('settings.set', { key: 'onboardingDone', value: true }).catch(() => {});
    props.closeModal && props.closeModal();
    open = null;
  };
  return h(parts.Dialog, {
    strTitle: m.title,
    strDescription: m.description,
    strOKButtonText: last ? 'Done' : p === PAGES - 2 ? 'Finish' : 'Next',
    onOK: () => (last ? close() : (skipped.delete(m.title), setP(p + 1))),
    ...(p > 0 && !last ? { strMiddleButtonText: 'Back', onMiddleButton: () => setP(p - 1) } : {}),
    // Skip: on to the next page without applying this one's choice (it replaced "Later")
    strCancelButtonText: last ? 'Close' : 'Skip',
    onCancel: last ? close : () => (skipped.add(m.title), setP(p + 1)),
    children: (
      <div key={p} ref={(el: any) => el && el !== root && setRoot(el)}>
        {m.body()}
        {/* The version, bottom left, level with Steam's buttons (user, 2026-12-09). */}
        <div style={{ position: 'fixed', left: 36, bottom: 30, fontSize: 12, color: '#8b929a', pointerEvents: 'none' }}>weener {VERSION_LABEL}</div>
      </div>
    ),
  });
}

function closeGuide(done: boolean) {
  try {
    open && open.Close();
  } catch {}
  open = null;
  if (done) void call('settings.set', { key: 'onboardingDone', value: true }).catch(() => {});
}

/**
 * Opens the guide (on the page it was left on) as its own Steam window, like Steam's survey
 * prompt: Steam stays usable meanwhile. Returns false when Steam's dialog parts weren't found.
 */
export function openGuide(fromStart = false): boolean {
  const parts = findSteamParts();
  const w = mainWindow();
  if (!parts || !w) return false;
  if (open || opening) return true;
  if (fromStart) page = 0;
  opening = true;
  Promise.resolve(parts.show(<Guide />, w, { strTitle: 'weener', bForcePopOut: true, popupWidth: 760, popupHeight: 620, fnOnClose: () => (open = null) }))
    .then((handle: any) => (open = handle || null))
    .catch((e: any) => console.warn('[weener] onboarding', e))
    .finally(() => (opening = false));
  return true;
}

/** First run: once Steam has settled and the guide hasn't been seen. */
export function startOnboarding() {
  setTimeout(async () => {
    const s: any = await call('settings.get').catch(() => null);
    if (s && s.onboardingDone) return;
    // Steam's window and dialog parts may not be there yet. A Steam that starts in Big Picture has
    // no desktop window until the person leaves Big Picture: the guide waits for it however long
    // that takes (it used to give up after a minute; seen on the second PC, 2026-12-09).
    while (!openGuide(true)) await new Promise((r) => setTimeout(r, 3000));
  }, 6000);
}
