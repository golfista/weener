// weener's first-run guide (user, 2026-12-08; CLAUDE.md 2.7b). Steam's own modal and its own
// confirm dialog (title, text, Next / Back / Skip buttons), found in Steam's code by what they do:
// the modal opener is the function that shows an element with `bHideMainWindowForPopouts`, the
// dialog the one with Steam's middle button and progress mode. weener's pages go inside.
// Non-invasive: shown once, after Steam has settled; Skip moves past a page without applying it; closing the window (or Esc) closes it for good (it can be
// opened again from the WEENER page).
//
// Pages: Welcome · Epic Games Launcher import · Epic accounts · Steam game on Epic · Support a
// creator · Finished (the import and the rest run there). No SteamGridDB page: weener's relay needs
// no key (user, 2026-12-15).

import { h, useEffect, useState } from '../h';
import { VERSION_LABEL } from '../version';
import { call, on } from '../ipc';
import { epicdMessage } from '../epicdText';
import { loginStatus, onLoginStatus, startEpicSignIn, windowToFront } from '../epic/login';
import { Spinner } from '../epic/spinner';
import { EpicAvatar } from '../epic/avatars';
import { allEpicGames } from '../epic/state';
import { mainWindow, openInSteamBrowser } from '../steam/router';
import { steamChunkExports } from '../steam/modules';
import { showMoveContent } from '../epic/moveDialog';
import { bigPictureOnScreen } from '../epic/accountChooser';
import { anyEpicGameRunning } from '../epic/launching';
import { settingsParts } from '../steam/settingsParts';
import { Group, TextInput } from '../steam/controls';
import { t, tn, steamText, formatNumber } from '../i18n';
import { epicFolder } from '../epic/paths';

/** Steam's own text (translated by Steam), or weener's English when Steam's table isn't there. */
function steamOr(token: string, fallback: string): string {
  const s = steamText(token);
  return s && s !== token ? s : fallback;
}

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
  /** Where it was found: "Epic Games Launcher", "Heroic", "Epic Games Launcher (Proton)"… (thirdparty.rs) */
  source?: string;
}
interface Folder {
  path: string;
  label: string;
  free: number;
  isDefault: boolean;
}

// (PAGES is META.length, below: a fixed 7 outlived the SteamGridDB page, and Finish went to a page that no longer existed; 2026-12-15)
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
/** Steam's small section heading (its settings pages' uppercase labels). */
const heading = { fontSize: 12, letterSpacing: '1.5px', textTransform: 'uppercase' as const, color: '#8b929a', margin: '14px 0 6px' };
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

/**
 * Steam's own DialogButton component (a controller reaches it in Big Picture; a plain <button> it
 * never does), sized to its text. Plain button with Steam's classes when the part isn't found.
 */
function Btn(props: { primary?: boolean; disabled?: boolean; onClick: () => void; style?: any; children?: any }) {
  const P = settingsParts();
  const B = props.primary ? P.Primary : P.Button;
  const style = { width: 'auto', minWidth: 0, flex: 'none', whiteSpace: 'nowrap', ...(guideInBigPicture ? {} : { padding: '0 14px' }), ...props.style };
  if (B) return h(B, { type: 'button', onClick: props.onClick, disabled: props.disabled, style, children: props.children });
  return (
    <button type="button" className={props.primary ? btnPrimary : btn} style={style} disabled={props.disabled} onClick={props.onClick}>
      {props.children}
    </button>
  );
}

function size(n?: number): string {
  if (!n) return '';
  const gb = n / 1024 ** 3;
  return gb >= 1 ? `${formatNumber(gb, { minimumFractionDigits: 1, maximumFractionDigits: 1 })} GB` : `${formatNumber(Math.max(1, Math.round(n / 1024 ** 2)))} MB`;
}
const drive = (p: string) => (p || '').slice(0, 2).toUpperCase();
/** Steam on Linux (the Steam Deck): paths with /, no Windows launcher to look for. */
const onLinux = /Linux/i.test(navigator.userAgent) && !/Windows/i.test(navigator.userAgent);
/** The Steam library on the same drive as a folder (Windows: the drive letter; Linux: the library folder
 *  the game is under, else none). */
const sameDrive = (f: Folder, loc: string) => (loc.startsWith('/') ? loc.startsWith(f.path.replace(/\/+$/, '') + '/') : drive(f.path) === drive(loc));
/** The import choice "keep it where it is": imported in place, not moved (a game another launcher
 *  installed defaults to it, so Heroic and the others keep working; user, 2026-12-16). */
const HERE = '@here';
const fromOtherLauncher = (g: LauncherGame) => !!g.source && g.source !== 'Epic Games Launcher';
/** A page in Big Picture's own browser (the desktop window can't be seen there). */
function openInBigPictureWeb(url: string) {
  try {
    (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance.Navigator.SteamWeb(url);
  } catch (e) {
    console.warn('[weener] guide: Big Picture browser', e);
  }
}
const steamOpen = (url: string) => (closeGuide(false), guideInBigPicture ? openInBigPictureWeb(url) : openInSteamBrowser(url));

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
      <div style={{ fontSize: guideShort ? 12 : 13, lineHeight: guideShort ? 1.35 : undefined, color: '#8b929a', marginTop: guideShort ? 4 : 6 }}>{props.caption}</div>
    </div>
  );
}

function Welcome() {
  const [imgs, setImgs] = useState(guideImages);
  useEffect(() => {
    if (!guideImages) void call('guide.images').then((r: any) => setImgs((guideImages = r))).catch(() => {});
  }, []);
  return (
    <div style={{ ...txt, fontSize: guideShort ? 13 : 16, lineHeight: guideShort ? 1.4 : txt.lineHeight }}>
      <p style={guideShort ? { margin: '2px 0 6px' } : { marginTop: 4 }}>{t('onboarding.welcome.intro')}</p>
      <p style={{ color: '#8b929a', ...(guideShort ? { margin: '0 0 6px' } : {}) }}>{t('onboarding.welcome.aside')}</p>
      {/* What it looks like (user, 2026-12-09: "can these show screenshots"). */}
      <div style={{ display: 'flex', gap: guideShort ? 12 : 14, marginTop: guideShort ? 8 : 14, ...(guideShort ? { maxWidth: 400 } : {}) }}>
        <Shot src={imgs ? imgs.fortnite : undefined} caption={t('onboarding.welcome.captionFortnite')} />
        <Shot src={imgs ? imgs.game : undefined} caption={t('onboarding.welcome.captionGame')} />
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
      const dir: string = await sc.System.OpenFileDialog({ strTitle: t('onboarding.launcher.pickTitle'), strInitialFile: l.path || '', bChooseDirectory: true });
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
  const status = !l.found ? t('onboarding.launcher.notFound') : props.games ? t('onboarding.launcher.found') : t('onboarding.launcher.foundEmpty');
  const color = l.found ? '#59bf40' : '#8b929a';
  return (
    <div style={{ ...row, alignItems: 'flex-start', background: 'rgba(0,0,0,0.18)', borderRadius: 3, padding: '10px 12px', margin: '6px 0 8px' }}>
      <div style={{ flex: 1, minWidth: 0 }}>
        <div style={{ color: '#ffffff', fontSize: 15 }}>
          Epic Games Launcher <span style={{ color, fontSize: 13, marginLeft: 6 }}>{status}</span>
        </div>
        <div style={{ fontSize: 12, color: '#8b929a', wordBreak: 'break-all' }}>
          {l.path || t('onboarding.launcher.notInUsualPlaces')}
          {l.manual ? ' · ' + t('onboarding.launcher.chosenByYou') : ''}
        </div>
      </div>
      {/* Windows' folder picker can't be used with a controller or seen on a TV: not in Big Picture. */}
      {guideInBigPicture ? null : (
        <Group row style={{ flex: 'none' }}>
          <Btn disabled={busy} onClick={pick}>
            {t('onboarding.launcher.findManually')}
          </Btn>
          {l.manual ? (
            <Btn disabled={busy} onClick={auto}>
              {t('onboarding.launcher.findAutomatically')}
            </Btn>
          ) : null}
        </Group>
      )}
    </div>
  );
}

/** What was found besides this PC's Epic Games Launcher: one line per launcher with its games. */
function OtherLaunchers(props: { others: Array<{ name: string; games: number }> }) {
  if (!props.others.length) return null;
  return (
    <div style={{ background: 'rgba(0,0,0,0.18)', borderRadius: 3, padding: '8px 12px', margin: '6px 0 8px' }}>
      {props.others.map((o) => (
        <div key={o.name} style={{ color: '#ffffff', fontSize: 15 }}>
          {o.name} <span style={{ color: '#59bf40', fontSize: 13, marginLeft: 6 }}>{tn('onboarding.launcher.gamesFound', o.games)}</span>
        </div>
      ))}
    </div>
  );
}

function LauncherImport() {
  const [games, setGames] = useState<LauncherGame[] | null>(null);
  const [launcher, setLauncher] = useState<any>(null);
  const [others, setOthers] = useState<Array<{ name: string; games: number }>>([]);
  const [folders, setFolders] = useState<Folder[]>([]);
  const [, bump] = useState(0);
  const scan = () =>
    call('launcher.scan')
      .then((r: any) => (setLauncher(r.launcher || null), setOthers(Array.isArray(r.others) ? r.others : []), setGames(r.games || [])))
      .catch(() => setGames([]));
  useEffect(() => {
    void libraryFolders().then(setFolders);
    void scan();
  }, []);
  useEffect(() => {
    if (!games || !folders.length || choices.launcherTouched) return;
    // Default: the Steam library on the same drive (a rename, nothing copied), else Steam's default.
    for (const g of games) {
      const same = folders.find((f) => sameDrive(f, g.installLocation));
      const def = folders.find((f) => f.isDefault) || folders[0];
      if (!choices.importGames.has(g.appName) && fromOtherLauncher(g)) choices.importGames.set(g.appName, g.imported ? '' : HERE);
      // Already imported (user, 2026-12-09: "detect if they have already been imported"): left
      // as it is unless the person ticks it to move it into a Steam library.
      if (!choices.importGames.has(g.appName)) choices.importGames.set(g.appName, g.imported ? '' : (same || def).path);
    }
    bump((n) => n + 1);
  }, [games, folders]);
  if (!games) return <div style={txt}>{t(onLinux ? 'onboarding.launcher.lookingLinux' : 'onboarding.launcher.looking')}</div>;
  // Linux: no Windows launcher to look for; the launchers found (Heroic, Proton's…) instead
  const status = onLinux ? (
    <OtherLaunchers others={others} />
  ) : (
    <div>
      <LauncherStatus launcher={launcher} games={games.filter((g) => !fromOtherLauncher(g)).length} onChanged={() => void scan()} />
      <OtherLaunchers others={others} />
    </div>
  );
  if (!games.length)
    return (
      <div style={txt}>
        {status}
        <div>{onLinux ? t('onboarding.launcher.noneLinux') : launcher && launcher.found ? t('onboarding.launcher.noneFinished') : t('onboarding.launcher.nothing')}</div>
      </div>
    );
  const inSteam = (g: LauncherGame) => /[\\/]steamapps[\\/]epic[\\/]/i.test(g.installLocation);
  if (games.every((g) => g.imported && inSteam(g)))
    return (
      <div style={txt}>
        {status}
        <div>{t('onboarding.launcher.allInSteam')}</div>
      </div>
    );
  const set = (app: string, v: string) => ((choices.launcherTouched = true), choices.importGames.set(app, v), bump((n) => n + 1));
  return (
    <div style={txt}>
      {status}
      <Group style={{ maxHeight: guideInBigPicture ? 'none' : 220, overflowY: guideInBigPicture ? 'visible' : 'auto', margin: '6px 0 10px' }}>
        {games.map((g) => (
          <Group row key={g.appName} style={{ ...row, gap: 12 }}>
            <Tick checked={!!choices.importGames.get(g.appName)} disabled={g.imported && inSteam(g)} label="" onChange={(v) => set(g.appName, v ? (fromOtherLauncher(g) ? HERE : (folders.find((f) => sameDrive(f, g.installLocation)) || folders[0]).path) : '')} />
            <div style={{ flex: 1, minWidth: 0 }}>
              <div style={{ color: '#ffffff', fontSize: 15 }}>{g.title}</div>
              <div style={{ fontSize: 12, color: '#8b929a' }}>
                {g.imported ? <span style={{ color: '#a1cd44' }}>{inSteam(g) ? t('onboarding.launcher.alreadyInSteam') : t('onboarding.launcher.alreadyInSteamMove')} · </span> : null}
                {fromOtherLauncher(g) ? `${g.source} · ` : ''}
                {g.installLocation} {size(g.installSize) && `· ${size(g.installSize)}`}
              </div>
            </div>
            <div style={{ width: 300, flex: 'none' }}>
              <Pick disabled={!choices.importGames.get(g.appName)} value={choices.importGames.get(g.appName) || (fromOtherLauncher(g) ? HERE : (folders.find((f) => sameDrive(f, g.installLocation)) || folders[0] || { path: '' }).path)} options={[{ data: HERE, label: t('onboarding.launcher.keepHere') }, ...folders.map((f) => ({ data: f.path, label: t('onboarding.launcher.folder', { label: f.label, drive: onLinux ? f.path : drive(f.path), size: size(f.free) }) + (f.isDefault ? ' ★' : '') }))]} onChange={(v) => set(g.appName, v)} />
            </div>
          </Group>
        ))}
      </Group>
      {onLinux ? null : <Tick checked={choices.closeLauncher} label={t('onboarding.launcher.removeStartup')} onChange={(v) => ((choices.closeLauncher = v), bump((n) => n + 1))} />}
      <div style={{ fontSize: 12, color: '#8b929a' }}>{onLinux ? t('onboarding.launcher.inPlaceNote') : t('onboarding.launcher.closedNote')}</div>
      {!onLinux && games.some(fromOtherLauncher) ? <div style={{ fontSize: 12, color: '#8b929a' }}>{t('onboarding.launcher.inPlaceNote')}</div> : null}
    </div>
  );
}

/** The guide shows in Big Picture's window (set when it opens). */
let guideInBigPicture = false;
/** Big Picture on a short screen (the Steam Deck's 800 px): smaller pictures and pages, so the guide
 *  and its buttons fit between Big Picture's header and footer (user, 2026-12-16, Deck screenshots:
 *  "onboarding ui does not fit in the deck's screen"). */
let guideShort = false;
function bigPictureWindow(): Window | undefined {
  try {
    return (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance.BrowserWindow || undefined;
  } catch {
    return undefined;
  }
}

/** A sign-in started from the guide in Big Picture (the guide closed for it). */
let bigPictureSignIn = false;
let signInWatched = false;
/** Once the Big Picture sign-in ends (Epic's code in, an error, or the person left Epic's page),
 *  the guide opens again on the page it was on (its choices are kept while it's closed). */
function watchGuideSignIn() {
  if (signInWatched) return;
  signInWatched = true;
  on('accounts.login', (st: any) => {
    if (!bigPictureSignIn || !st || !['signing-in', 'done', 'error', 'left'].includes(st.state)) return;
    bigPictureSignIn = false;
    // after login.ts has taken Big Picture back from Epic's page
    setTimeout(() => openGuide(), 800);
  });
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
        if (!signInFromGuide || !st || !['signing-in', 'done', 'error', 'left'].includes(st.state)) return;
        // back as soon as Epic's code is in (signing-in), not when the whole sign-in ends
        if (st.state !== 'signing-in') signInFromGuide = false;
        windowToFront(guideWindow);
      }),
    [],
  );
  const [, redraw] = useState(0);
  useEffect(() => onLoginStatus(() => redraw((n: number) => n + 1)), []);
  const ls = loginStatus();
  const pending = !!ls && (ls.state === 'waiting' || ls.state === 'signing-in');
  const signIn = (add: boolean) => {
    // Big Picture: Epic's page opens in Big Picture's browser, under the guide's modal; the guide
    // steps aside and comes back on this page when the sign-in ends (watchGuideSignIn).
    if (guideInBigPicture) {
      bigPictureSignIn = true;
      closeGuide(false);
      startEpicSignIn(add, openInBigPictureWeb, { guide: true });
      return;
    }
    signInFromGuide = true;
    startEpicSignIn(add, undefined, { guide: true });
    const w = (window as any).SteamUIStore && (window as any).SteamUIStore.WindowStore.MainWindowInstance;
    windowToFront(w && w.BrowserWindow);
  };
  return (
    <div style={txt} ref={(el: any) => el && (guideWindow = el.ownerDocument.defaultView)}>
      {accounts.map((a) => (
        <Group row key={a.id} style={{ ...row, gap: 12 }}>
          <EpicAvatar account={a} size={40} dim={a.needsSignIn} />
          <div style={{ flex: 1, color: '#ffffff', fontSize: 15 }}>
            {a.displayName}
            {a.active ? <span style={{ color: '#8b929a', fontSize: 12 }}> · {t('onboarding.accounts.active')}</span> : null}
          </div>
          {a.needsSignIn ? <Btn onClick={() => signIn(false)}>{t('onboarding.accounts.signInAgain')}</Btn> : null}
        </Group>
      ))}
      {pending ? (
        <Group row style={{ ...row, marginTop: 8, gap: 10 }}>
          <Spinner size={18} />
          <span style={{ flex: 1, color: '#dcdedf' }}>{ls!.state === 'signing-in' ? t('onboarding.accounts.signingIn') : t('onboarding.accounts.waiting')}</span>
          {ls!.state === 'waiting' ? <Btn onClick={() => void call('accounts.loginCancel')}>{steamOr('#Button_Cancel', 'Cancel')}</Btn> : null}
        </Group>
      ) : (
        <Group row style={{ ...row, marginTop: 8 }}>
          <Btn primary style={guideInBigPicture ? {} : { padding: '0 18px' }} onClick={() => signIn(accounts.length > 0)}>
            + {accounts.length ? t('onboarding.accounts.addAnother') : t('onboarding.accounts.signIn')}
          </Btn>
        </Group>
      )}
      <div style={{ fontSize: 12, color: '#8b929a' }}>{t('onboarding.accounts.note')}</div>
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
    const timer = setInterval(() => {
      setVisible(false);
      setTimeout(() => (setShown((n) => n + 1), setVisible(true)), 350);
    }, 3200);
    return () => clearInterval(timer);
  }, []);
  const [me, setMe] = useState<Account | null>(null);
  const game = useState(recentSteamGame)[0];
  useEffect(() => {
    call('settings.get').then((v: any) => (setOn(!(v && v.showSteamGameOnEpic === false)), setInSteam(!(v && v.showInSteamOnEpic === false))));
    call('accounts.list').then((r: any) => setMe(((r && r.accounts) || []).find((a: Account) => a.active) || ((r && r.accounts) || [])[0] || null));
  }, []);
  const set = (v: boolean) => (setOn(v), void call('settings.set', { key: 'showSteamGameOnEpic', value: v }).catch(() => {}));
  const setIn = (v: boolean) => (setInSteam(v), void call('settings.set', { key: 'showInSteamOnEpic', value: v }).catch(() => {}));
  const lines = [inSteam ? t('onboarding.steamStatus.onlineInSteam') : t('onboarding.steamStatus.online'), ...(on ? [t('onboarding.steamStatus.playing', { game })] : [])];
  // While playing, just the game (user, 2026-12-09: no "Online - " in front).
  const line = lines[shown % lines.length];
  return (
    <div style={txt}>
      <div style={{ fontSize: 12, letterSpacing: '1.5px', textTransform: 'uppercase', color: '#8b929a', margin: '4px 0 8px' }}>{t('onboarding.steamStatus.heading')}</div>
      <div style={{ display: 'flex', alignItems: 'center', gap: 16, padding: '14px 18px', borderRadius: 14, background: 'linear-gradient(180deg, #2a2346 0%, #1d1a33 100%)', boxShadow: 'inset 0 0 0 1px rgba(255,255,255,0.06)', maxWidth: 520 }}>
        {/* The picture is clipped round; the online dot sits on its edge, outside the clip. */}
        <div style={{ position: 'relative', width: 56, height: 56, flex: 'none' }}>
          <div style={{ width: 56, height: 56, borderRadius: '50%', overflow: 'hidden', background: '#3a3360' }}>{me ? <EpicAvatar account={me} size={56} /> : null}</div>
          <div style={{ position: 'absolute', right: -1, bottom: -1, width: 15, height: 15, borderRadius: '50%', background: '#3ccf4e', boxShadow: '0 0 0 3px #231f3d' }} />
        </div>
        <div style={{ minWidth: 0 }}>
          <div style={{ color: '#ffffff', fontSize: 19, fontWeight: 800, letterSpacing: '0.2px' }}>{me ? me.displayName : t('onboarding.steamStatus.you')}</div>
          <div style={{ color: '#b9b4d6', fontSize: 15, marginTop: 2, whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', opacity: visible || lines.length < 2 ? 1 : 0, transition: 'opacity 350ms ease' }}>{line}</div>
        </div>
      </div>
      <div style={{ fontSize: 12, color: '#8b929a', margin: '6px 0 12px' }}>{t('onboarding.steamStatus.note')}</div>
      <Tick checked={inSteam} label={t('onboarding.steamStatus.showInSteam')} onChange={setIn} />
      <Tick checked={on} label={t('onboarding.steamStatus.showGame')} onChange={set} />
    </div>
  );
}

/** Pages skipped with Skip (user, 2026-12-10: "instead of a later button add a skip which skips the
 *  current screen"): their choice isn't applied (no import, no creator code). Next on a page un-skips it. */
const skipped = new Set<string>();
const IMPORT_PAGE = 'import';
const CREATOR_PAGE = 'creator';
/** Passed to finishUp's `add` when nothing is left running (not shown). */
const ALL_SET = '\\u0000all-set';

/** Goes to the guide's next page (set by the guide while it shows). */
let goNext: (() => void) | null = null;

/** A small round mark after the Apply button: ✓ found (green) or ✗ not found (red). */
function Mark(props: { ok: boolean }) {
  const c = props.ok ? '#59bf40' : '#d94126';
  return (
    <svg viewBox="0 0 20 20" width="22" height="22" role="img" aria-label={props.ok ? t('onboarding.creator.markFound') : t('onboarding.creator.markNotFound')} style={{ flex: 'none' }}>
      <circle cx="10" cy="10" r="9" fill={c} />
      <path d={props.ok ? 'M5.5 10.5l3 3 6-7' : 'M6.5 6.5l7 7M13.5 6.5l-7 7'} stroke="#fff" strokeWidth="2.2" fill="none" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function Creator() {
  const [, bump] = useState(0);
  // Apply (user, 2026-12-10: "add an apply button … and a checkmark if code was found or x if not
  // found"): fortnite.com checks the code exists, then sets it on the signed-in Epic account (sac.rs).
  const [applied, setApplied] = useState<{ state: 'busy' | 'ok' | 'bad' | 'error'; text: string; checking?: boolean } | null>(null);
  const apply = async () => {
    const code = choices.creatorCode.trim();
    if (!code) return;
    setApplied({ state: 'busy', text: t('onboarding.creator.checking'), checking: true });
    try {
      const r: any = await call('sac.apply', { code }, 60000);
      setApplied({ state: 'ok', text: t('onboarding.creator.found', { creator: (r && r.creator) || code }) });
    } catch (e: any) {
      // (epicd's English messages are read here, never shown)
      const msg = String((e && (e.english || e.message)) || e);
      // (epicd's error key; `code` stays the creator code the person typed: review 2026-12-16)
      const errCode = e && e.code;
      if (errCode === 'sacNotACode' || (!errCode && /isn't a creator code/.test(msg))) setApplied({ state: 'bad', text: t('onboarding.creator.notCode', { code }) });
      else if (errCode === 'sacNotSignedIn' || errCode === 'noAccount' || errCode === 'noActiveAccount' || /signed out|no token|isn't signed in|no login|not signed in/i.test(msg)) {
        // Not signed in to Epic yet: weener does it in the background (user, 2026-12-12: "weener has to
        // do it on the background for the best experience"): the code is saved with automatic entry
        // on, and epicd enters it as soon as an Epic account signs in.
        choices.creatorCode = code;
        void call('settings.set', { key: 'creatorCode', value: code }).catch(() => {});
        void call('settings.set', { key: 'creatorCodeAuto', value: true }).catch(() => {});
        setApplied({ state: 'busy', text: t('onboarding.creator.saved', { code }) });
      } else setApplied({ state: 'error', text: t('onboarding.creator.error', { message: msg }) });
    }
  };
  const hasCode = !!choices.creatorCode.trim();
  const status = applied
    ? { color: applied.state === 'ok' ? '#59bf40' : applied.state === 'busy' ? '#8b929a' : '#d94126', text: applied.text }
    : choices.creatorCode.trim().toLowerCase() === DEFAULT_CREATOR_CODE
      ? { color: '#8b929a', text: t('onboarding.creator.ownCode', { code: DEFAULT_CREATOR_CODE }) }
      : null;
  // Reworked 2026-12-13 (user: "also improve this page"): the code, its check and "no code" on one
  // row; the automatic entry under it; other ways to support weener apart, under Steam's small heading.
  return (
    <div style={txt}>
      <p style={{ marginTop: 4 }}>{t('onboarding.creator.intro')}</p>
      <div style={heading}>{t('onboarding.creator.heading')}</div>
      <Group row style={{ ...row, padding: '2px 0' }}>
        {/* Steam's text field: a controller reaches it, and Big Picture brings up its keyboard */}
        {/* Big Picture's buttons are larger: the field takes what's left of the row (a fixed 360 px
            pushed "Don't use a code" past the dialog's edge; user, 2026-12-15) */}
        <div style={guideInBigPicture ? { flex: 1, minWidth: 0 } : { width: 240, flex: 'none' }}>
          <TextInput spellCheck={false} value={choices.creatorCode} placeholder={t('onboarding.creator.placeholder')} onChange={(v) => ((choices.creatorCode = v), setApplied(null), bump((n) => n + 1))} />
        </div>
        <Btn style={guideInBigPicture ? {} : { padding: '0 18px' }} disabled={!hasCode || (applied !== null && applied.state === 'busy')} onClick={() => void apply()}>
          {applied && applied.state === 'busy' && applied.checking ? t('onboarding.creator.checking') : t('onboarding.creator.apply')}
        </Btn>
        {applied && (applied.state === 'ok' || applied.state === 'bad') ? <Mark ok={applied.state === 'ok'} /> : null}
        {/* No creator code at all (user, 2026-12-10): leaves the code empty and the automatic entry off,
            then moves on like Next. */}
        <Btn
          style={{ marginLeft: 'auto' }}
          onClick={() => {
            choices.creatorCode = '';
            choices.creatorAuto = false;
            bump((n) => n + 1);
            goNext && goNext();
          }}
        >
          {t('onboarding.creator.noCode')}
        </Btn>
      </Group>
      <div style={{ fontSize: 13, minHeight: 20, color: status ? status.color : '#8b929a' }}>{status ? status.text : ' '}</div>
      <div style={{ marginTop: 10 }}>
        <Tick checked={choices.creatorAuto && hasCode} disabled={!hasCode} label={t('onboarding.creator.auto')} onChange={(v) => ((choices.creatorAuto = v), bump((n) => n + 1))} />
      </div>
      <div style={{ fontSize: 12, color: '#8b929a', margin: '2px 0 0 30px' }}>{t('onboarding.creator.autoNote')}</div>
      {KOFI_URL || SUPPORT_URL ? (
        <div>
          <div style={{ ...heading, marginTop: 22, paddingTop: 14, borderTop: '1px solid rgba(255,255,255,0.08)' }}>{t('onboarding.creator.otherWays')}</div>
          <Group row style={{ ...row, padding: '2px 0' }}>
            {KOFI_URL ? (
              <Btn style={guideInBigPicture ? {} : { padding: '0 18px' }} onClick={() => steamOpen(KOFI_URL)}>
                Ko-fi
              </Btn>
            ) : null}
            {SUPPORT_URL ? (
              <Btn style={guideInBigPicture ? {} : { padding: '0 18px' }} onClick={() => steamOpen(SUPPORT_URL)}>
                {t('onboarding.creator.supportPage')}
              </Btn>
            ) : null}
          </Group>
        </div>
      ) : null}
    </div>
  );
}

/** Steam app ids for these Epic games once the library has them (a first start syncs the library
 *  while the import runs: ids looked up at once were 0 and no progress showed; user, 2026-12-12). */
function appIdsWhenReady(names: string[], known: number[], timeoutMs = 120000): Promise<number[]> {
  const start = Date.now();
  return new Promise((resolve) => {
    const tick = () => {
      const byName = new Map(allEpicGames().map((g) => [g.appName, g.appId]));
      const ids = names.map((n) => byName.get(n) || 0);
      if (ids.every(Boolean) || Date.now() - start > timeoutMs) return resolve([...new Set([...known, ...ids].filter(Boolean))]);
      setTimeout(tick, 1500);
    };
    tick();
  });
}

function Finished() {
  const [lines, setLines] = useState<string[]>([]);
  // import progress (user, 2026-12-12: "it did not show any progress bar when importing games")
  const [prog, setProg] = useState<{ done: number; total: number; phase: 'import' | 'move' | 'done' } | null>(null);
  // nothing left running: Steam's blue check in the middle (user, 2026-12-13: "center all set with a
  // blue checkmark")
  const [allSet, setAllSet] = useState(false);
  useEffect(() => {
    const add = (l: string) => (l === ALL_SET ? setAllSet(true) : setLines((x) => [...x, l]));
    const offs = [
      on('launcher.import', (e: any) => {
        if (e && e.state === 'error') add(t('onboarding.finished.importError', { app: e.appName, message: epicdMessage(e) }));
        if (e && (e.state === 'done' || e.state === 'error')) setProg((p) => (p ? { ...p, done: Math.min(p.total, p.done + 1) } : p));
      }),
      on('launcher.migrateFailed', (e: any) => add(t('onboarding.finished.importStopped', { message: epicdMessage(e) || t('onboarding.finished.unknownProblem') }))),
      on('launcher.migrated', (e: any) => {
        if (e.moves) add(tn('onboarding.finished.movingToSteam', Number(e.moves)));
        else setAllSet(true);
        setProg((p) => (p ? { ...p, done: p.total, phase: e.moves ? 'move' : 'done' } : p));
        // Steam's own Move Content dialog with its progress bar (user, 2026-12-10)
        const known: number[] = (e && Array.isArray(e.movedAppIds) ? e.movedAppIds : []).map(Number).filter(Boolean);
        const names: string[] = e && Array.isArray(e.movedAppNames) ? e.movedAppNames : [];
        if (!e.moves) return;
        void appIdsWhenReady(names, known).then((ids) => {
          if (!ids.length) return;
          showMoveContent(ids);
          // the guide has nothing left to do: out of the way of Settings → Storage
          setTimeout(() => closeGuide(true), 600);
        });
      }),
    ];
    void finishUp(add, (total) => setProg({ done: 0, total, phase: 'import' })).then((r: any) => {
      if (r && r.waiting) setProg(null);
    });
    return () => offs.forEach((o) => o && o());
  }, []);
  if (allSet)
    return (
      <div style={{ ...txt, display: 'flex', flexDirection: 'column', alignItems: 'center', justifyContent: 'center', textAlign: 'center', minHeight: guideShort ? 240 : 380 }}>
        <svg viewBox="0 0 64 64" width="84" height="84" role="img" aria-label={t('onboarding.finished.doneLabel')}>
          <circle cx="32" cy="32" r="30" fill="#1a9fff" />
          <path d="M19 33.5l9 9 17-19" stroke="#fff" strokeWidth="5" fill="none" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <div style={{ color: '#ffffff', fontSize: 26, fontWeight: 700, marginTop: 18 }}>{t('onboarding.finished.allSet')}</div>
        <div style={{ marginTop: 6, maxWidth: 460 }}>{t('onboarding.finished.allSetBody')}</div>
        {lines.map((l, i) => (
          <div key={i} style={{ fontSize: 13, marginTop: i ? 2 : 14 }}>
            {l}
          </div>
        ))}
      </div>
    );
  return (
    <div style={txt}>
      <p style={{ marginTop: 4 }}>{t('onboarding.finished.setting')}</p>
      {lines.map((l, i) => (
        <div key={i} style={{ fontSize: 13 }}>
          {l}
        </div>
      ))}
      {prog && prog.phase !== 'done' ? (
        <div style={{ marginTop: 10 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 13, color: '#dcdedf' }}>
            <Spinner size={16} />
            {prog.phase === 'import' ? t('onboarding.finished.importing', { done: prog.done, total: prog.total }) : t('onboarding.finished.moving')}
          </div>
          {/* Steam's progress bar look (Downloads' blue on dark) */}
          <div style={{ height: 6, background: '#3d4450', borderRadius: 3, marginTop: 6, overflow: 'hidden' }}>
            <div style={{ height: '100%', width: `${prog.total ? Math.round((prog.done / prog.total) * 100) : 0}%`, background: '#1a9fff', transition: 'width 0.3s' }} />
          </div>
        </div>
      ) : null}
    </div>
  );
}

async function finishUp(add: (l: string) => void, started: (total: number) => void = () => {}): Promise<any> {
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
    add(ALL_SET);
    return;
  }
  const byName = new Map(allEpicGames().map((g) => [g.appName, g.appId]));
  add(tn('onboarding.finished.importingFromLauncher', games.length));
  started(games.length);
  const r: any = await call('launcher.migrate', {
    // "Keep it where it is": imported in place (no base, nothing moved)
    games: games.map(([appName, lib]) => ({ appName, appId: byName.get(appName) || 0, base: lib === HERE ? '' : epicFolder(lib) })),
    closeLauncher: choices.closeLauncher && !onLinux,
    removeStartup: choices.closeLauncher && !onLinux,
  }).catch((e: any) => add(t('onboarding.finished.couldntImport', { message: String((e && e.message) || e) })));
  // no Epic account yet: epicd keeps the import and it runs after the first sign-in
  if (r && r.waiting) add(t('onboarding.finished.waitingForSignIn'));
  return r;
}

/** An import that waited for the first sign-in (epicd's launcher.resumeImport): runs it now, with
 *  the games' Steam ids, and shows Steam's Move Content window for the moves. */
let resumeWatched = false;
function watchPendingImport() {
  if (resumeWatched) return;
  resumeWatched = true;
  on('launcher.resumeImport', async (e: any) => {
    const list: any[] = (e && Array.isArray(e.games) ? e.games : []).filter((g: any) => g && g.appName && g.base);
    if (!list.length) return;
    await appIdsWhenReady(list.map((g) => g.appName), [], 60000);
    const byName = new Map(allEpicGames().map((g) => [g.appName, g.appId]));
    const off = on('launcher.migrated', (m: any) => {
      off && off();
      const names: string[] = m && Array.isArray(m.movedAppNames) ? m.movedAppNames : [];
      if (!m || !m.moves) return;
      void appIdsWhenReady(names, (m.movedAppIds || []).map(Number).filter(Boolean)).then((moved) => moved.length && showMoveContent(moved));
    });
    await call('launcher.migrate', {
      games: list.map((g) => ({ appName: g.appName, appId: byName.get(g.appName) || 0, base: g.base })),
      closeLauncher: !!e.removeStartup,
      removeStartup: !!e.removeStartup,
    }).catch(() => off && off());
  });
}

/** The guide's pages; `id` is what Skip remembers, the texts are read when the page is drawn. */
const META: Array<{ id: string; title: () => string; description?: () => string; body: () => any }> = [
  { id: 'welcome', title: () => t('onboarding.welcome.title'), body: () => <Welcome /> },
  { id: IMPORT_PAGE, title: () => t(onLinux ? 'onboarding.launcher.titleLinux' : 'onboarding.launcher.title'), description: () => t(onLinux ? 'onboarding.launcher.descriptionLinux' : 'onboarding.launcher.description'), body: () => <LauncherImport /> },
  { id: 'accounts', title: () => t('onboarding.accounts.title'), description: () => t('onboarding.accounts.description'), body: () => <Accounts /> },
  { id: 'steamStatus', title: () => t('onboarding.steamStatus.title'), description: () => t('onboarding.steamStatus.description'), body: () => <SteamStatus /> },
  { id: CREATOR_PAGE, title: () => t('onboarding.creator.title'), body: () => <Creator /> },
  { id: 'finished', title: () => t('onboarding.finished.title'), body: () => <Finished /> },
];

function Guide(props: { closeModal?: () => void }) {
  const PAGES = META.length;
  const parts = findSteamParts();
  const [p, setP] = useState(page);
  useEffect(() => void (page = p), [p]);
  // Back first, on the left (user, 2026-12-10: "move back to the left"): Steam's dialog always draws
  // OK, middle, cancel; CSS order moves the Back button to the front of that button row. Not in Big
  // Picture: its controller navigation follows the buttons' real order, so a button moved by CSS
  // couldn't be reached with the D-pad (user, 2026-12-15: "cant go left to close?!"). There Steam's own
  // order stays (Next, Skip, Back/Close, like its own dialogs), and Back (Close on the first page)
  // is the cancel button, the one B presses: B goes back, as everywhere in Big Picture.
  const [root, setRoot] = useState<any>(null);
  // Big Picture: the page's height is capped to what's left of the screen once Big Picture's header,
  // footer and the dialog's own title and buttons are counted; a taller page scrolls inside (focus
  // moving to a control scrolls it into view). Big Picture's modal grows with its content and went
  // past the Deck's screen, buttons and all.
  const [bodyMax, setBodyMax] = useState(0);
  const backText = steamOr('#Button_Prev', 'Back');
  const closeText = steamOr('#Generic_Close', 'Close');
  const bp = guideInBigPicture;
  // Big Picture: each page starts with Next focused (focus stayed on the button in the same place,
  // e.g. Close after going Back; Steam's controller focus follows DOM focus). A dialog remounted per
  // page lost focus altogether, 2026-12-15.
  const last = p >= PAGES - 1;
  const okText = last ? steamOr('#Button_Done', 'Done') : p === PAGES - 2 ? steamOr('#GuidedTour_Frame_Finish', 'Finish') : steamOr('#Button_Next', 'Next');
  useEffect(() => {
    if (!bp || !root) return;
    try {
      let box: any = root;
      for (let i = 0; box && i < 10; i++, box = box.parentElement) {
        const b = [...box.querySelectorAll('button, .DialogButton')].find((x: any) => (x.textContent || '').trim() === okText);
        if (b) {
          b.focus();
          break;
        }
      }
    } catch {}
  }, [p, root]);
  useEffect(() => {
    if (!bp || !root) return;
    const win = root.ownerDocument && root.ownerDocument.defaultView;
    if (!win) return;
    const fit = () => {
      try {
        // Steam's modal area (the first scrolling box around the dialog: between Big Picture's header
        // and footer) and the dialog in it; the dialog's title, padding and buttons are what's left
        // once this page is taken out. Big Picture's units are the window's CSS pixels (the Deck's
        // 1280×800 screen is 854×534 at 1.5×), so everything is measured, nothing assumed.
        let area: any = root.parentElement;
        let box: any = root;
        for (let i = 0; area && i < 16; i++) {
          const oy = win.getComputedStyle(area).overflowY;
          if (oy === 'auto' || oy === 'scroll') break;
          box = area;
          area = area.parentElement;
        }
        // (the area's padding and the dialog's margins: what the area holds besides the dialog)
        const px = (v: string) => parseFloat(v) || 0;
        const as = area ? win.getComputedStyle(area) : null;
        const bs = win.getComputedStyle(box);
        const extra = as ? px(as.paddingTop) + px(as.paddingBottom) + px(bs.marginTop) + px(bs.marginBottom) : 0;
        const room = area ? area.clientHeight - extra - 2 : win.innerHeight - 100;
        const chrome = box.getBoundingClientRect().height - root.getBoundingClientRect().height;
        const max = Math.max(160, Math.floor(room - chrome));
        setBodyMax((old: number) => (Math.abs(old - max) > 2 ? max : old));
      } catch {}
    };
    fit();
    const t2 = win.setTimeout(fit, 300);
    win.addEventListener('resize', fit);
    return () => (win.clearTimeout(t2), win.removeEventListener('resize', fit));
  }, [p, root]);
  useEffect(() => {
    if (bp) return;
    try {
      // only inside this dialog
      const first = backText;
      let box: any = root;
      for (let i = 0; box && i < 10; i++, box = box.parentElement) {
        const b = [...box.querySelectorAll('button, .DialogButton')].find((x: any) => (x.textContent || '').trim() === first);
        if (b) {
          if (b.style.order !== '-1') b.style.order = '-1';
          break;
        }
      }
    } catch {}
  });
  if (!parts) return null;
  const m = META[Math.min(p, PAGES - 1)];
  goNext = last ? null : () => setP(p + 1);
  const close = () => {
    if (!last) void call('settings.set', { key: 'onboardingDone', value: true }).catch(() => {});
    props.closeModal && props.closeModal();
    open = null;
  };
  return h(parts.Dialog, {
    strTitle: m.title(),
    strDescription: m.description ? m.description() : undefined,
    strOKButtonText: okText,
    onOK: () => (last ? close() : (skipped.delete(m.id), setP(p + 1))),
    // Skip: on to the next page without applying this one's choice (it replaced "Later")
    ...(bp
      ? {
          ...(last ? {} : { strMiddleButtonText: steamOr('#Button_Skip', 'Skip'), onMiddleButton: () => (skipped.add(m.id), setP(p + 1)) }),
          strCancelButtonText: p > 0 && !last ? backText : closeText,
          onCancel: p > 0 && !last ? () => setP(p - 1) : close,
        }
      : {
          ...(p > 0 && !last ? { strMiddleButtonText: backText, onMiddleButton: () => setP(p - 1) } : {}),
          strCancelButtonText: last ? closeText : steamOr('#Button_Skip', 'Skip'),
          onCancel: last ? close : () => (skipped.add(m.id), setP(p + 1)),
        }),
    children: (
      <div key={p} ref={(el: any) => el && el !== root && setRoot(el)} style={bp && bodyMax ? { maxHeight: bodyMax, overflowY: 'auto', overflowX: 'hidden' } : undefined}>
        {m.body()}
        {/* The version, bottom left, level with Steam's buttons (user, 2026-12-09). Big Picture's
            modal isn't the whole window: there it ends the page instead. */}
        <div style={bp ? { fontSize: guideShort ? 12 : 13, color: '#8b929a', marginTop: guideShort ? 8 : 16 } : { position: 'fixed', left: 36, bottom: 30, fontSize: 12, color: '#8b929a', pointerEvents: 'none' }}>weener {VERSION_LABEL}</div>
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
  const bp = bigPictureOnScreen();
  const w = bp ? bigPictureWindow() : mainWindow();
  if (!parts || !w) return false;
  if (open || opening) return true;
  if (fromStart) page = 0;
  opening = true;
  guideInBigPicture = bp;
  guideShort = bp && (w.innerHeight || 1000) < 900;
  watchGuideSignIn();
  // In Big Picture: a modal in Big Picture's own window (the desktop window can't be seen there).
  const opts = bp ? { strTitle: 'weener', fnOnClose: () => (open = null) } : { strTitle: 'weener', bForcePopOut: true, popupWidth: 760, popupHeight: 620, fnOnClose: () => (open = null) };
  Promise.resolve(parts.show(<Guide />, w, opts))
    .then((handle: any) => (open = handle || null))
    .catch((e: any) => console.warn('[weener] onboarding', e))
    .finally(() => (opening = false));
  return true;
}

/**
 * "Add an account" asked for in a PC's own program over Steam (epicd outside.rs; user, 2027-01-01): Epic's
 * sign-in page in the window the person sees. epicd asks again every second until Steam can show it.
 */
let addAsked = false;
export function startAddFromOutside() {
  on('accounts.addHere', async (r: any) => {
    // (Steam has settled, as for the guide: its start goes to the library's home after this runs)
    if (!r || !r.id || addAsked || performance.now() < 6000 || anyEpicGameRunning()) return;
    const bp = bigPictureOnScreen();
    if (bp ? !bigPictureWindow() : !mainWindow()) return;
    addAsked = true;
    try {
      const have: any = await call('accounts.list');
      if (!(await call('accounts.addOpened', { id: r.id }))) return;
      // the guide in Big Picture lies over its browser: it steps aside and comes back after
      const guide = bp && !!open;
      if (guide) {
        bigPictureSignIn = true;
        closeGuide(false);
      }
      startEpicSignIn((have.accounts || []).length > 0, bp ? openInBigPictureWeb : undefined, { guide });
    } catch (e) {
      console.warn('[weener] adding an account', e);
    } finally {
      addAsked = false;
    }
  });
}

/** First run: once Steam has settled and the guide hasn't been seen. */
export function startOnboarding() {
  watchPendingImport();
  setTimeout(async () => {
    const s: any = await call('settings.get').catch(() => null);
    if (s && s.onboardingDone) return;
    // Steam's window and dialog parts may not be there yet. A Steam that starts in Big Picture has
    // no desktop window until the person leaves Big Picture: the guide waits for it however long
    // that takes (it used to give up after a minute; seen on the second PC, 2026-12-09).
    // (not over a sign-in under way: one asked for outside Steam opens right after the start)
    while (['waiting', 'signing-in'].includes(loginStatus()?.state || '') || !openGuide(true)) await new Promise((r) => setTimeout(r, 3000));
  }, 6000);
}
