// weener's page, a page of Steam's own Settings (desktop and Big Picture; user, 2026-12-09), built
// from Steam's own settings controls (steam/settingsParts.ts: Field, ToggleField, DialogButton,
// TextField) so it looks like Steam's pages and a controller can reach every control in Big
// Picture. One scrolling page:
//   Epic accounts   one card per account with its own library (games, installed), switch, sign in
//                   again, sign out; add an account or take over the Epic Games Launcher's
//   Settings        weener's options, grouped like Steam's Settings; anything a Steam screen
//                   already covers stays there (update hours: Steam Settings → Downloads; per-game
//                   options: the game's Properties; storage: Steam Settings → Storage)
//   Library         all Epic games, refresh
// Steam's own dialog classes (DialogButton, Primary, DialogInput…) for every control.

import { h, useEffect, useRef, useState } from '../h';
import { openModal } from '../patches/epicAccount';
import { VERSION_LABEL } from '../version';
import { call, on } from '../ipc';
import { loginStatus, onLoginStatus, startEpicSignIn } from '../epic/login';
import { suggestedSgdbUsername } from '../epic/state';
import { Spinner } from '../epic/spinner';
import { openEpicAccountChooser } from '../epic/accountChooser';
import { EpicAvatar } from '../epic/avatars';
import { setAskAccountOnLaunch } from '../epic/installs';
import { DEFAULT_CREATOR_CODE, KOFI_URL, SUPPORT_URL, Tick, openGuide } from './Onboarding';
import { type Pill, savePills, usePillList } from '../epic/pillPrefs';
import { EPIC_LOGO_PATH, PLATFORM_LOGO_PATHS } from '../epic/logo';
import { openInSteamBrowser } from '../steam/router';
import { loadWeenerUpdate, restartSteam } from '../steam/restart';
import { SETTINGS_BUTTON_FALLBACK, checkSettingsButtonClass, loadSettingsParts, onSettingsButtonClass, settingsButtonClass, settingsParts, settingsPartsComplete } from '../steam/settingsParts';

interface Account {
  id: string;
  displayName: string;
  needsSignIn?: boolean;
  active: boolean;
  /** Epic's own name when a nickname is set (displayName is then the nickname). */
  realName?: string;
  nickname?: string;
}
interface Library {
  games: any[];
  updatedAt: number;
}
interface Settings {
  cloudSync?: boolean;
  steamGridDbKey?: string;
  sgdbOwnKey?: boolean;
  epicPill?: boolean;
  epicPillAfterSteam?: boolean;
  epicShowBalance?: boolean;
  accountNicknames?: Record<string, string>;
  epicAvatar?: boolean;
  showSteamGameOnEpic?: boolean;
  showInSteamOnEpic?: boolean;
  shareStats?: boolean;
  askAccountOnLaunch?: boolean;
  steamAsSpacewar?: boolean;
  hideEpicInNonSteam?: boolean;
  hideRestartWhenNotNeeded?: boolean;
  /** Steam account (SteamID64) -> the Epic account used with it. */
  steamLinks?: Record<string, string>;
}

// Steam's page colours (its library and settings backgrounds, captured from the client).
const S = {
  // A page of Steam's Settings (since 2026-12-09): Steam's page scrolls and gives the title.
  page: { color: '#dcdedf', paddingBottom: 24 },
  band: { padding: '36px 48px 28px', background: 'linear-gradient(90deg, #0b3f7a 0%, #0c2546 30%, rgba(14,21,32,0) 70%)' },
  title: { fontSize: 40, fontWeight: 800, color: '#ffffff', letterSpacing: '-0.5px' },
  lead: { fontSize: 15, color: '#b8bcbf', marginTop: 6, maxWidth: 820 },
  section: { marginTop: 24 },
  heading: { fontSize: 14, letterSpacing: '2px', color: '#c3cbd6', fontWeight: 500, margin: '0 0 10px', textTransform: 'uppercase' },
  group: { fontSize: 12, letterSpacing: '1.5px', color: '#8b929a', fontWeight: 500, margin: '18px 0 6px', textTransform: 'uppercase' },
  card: { background: '#1f262f', padding: '14px 18px', fontSize: 14, lineHeight: 1.6 },
  row: { display: 'flex', alignItems: 'center', gap: 16 },
  muted: { color: '#8b929a' },
  btnStyle: { width: 'auto', minWidth: 0, padding: '0 16px', whiteSpace: 'nowrap', flexShrink: 0 },
} as const;
const btn = 'DialogButton _DialogLayout Focusable';
const btnPrimary = 'DialogButton _DialogLayout Primary Focusable';

/** Opens a page in Big Picture's own web view (as Steam's Big Picture account page does). */
function openInBigPictureWeb(url: string) {
  try {
    const w = (window as any).SteamUIStore.WindowStore.GamepadUIMainWindowInstance;
    if (w && w.Navigator && typeof w.Navigator.SteamWeb === 'function') return void w.Navigator.SteamWeb(url);
  } catch {}
  openInSteamBrowser(url);
}

/** weener's own switch, only when Steam's ToggleField wasn't found. */
function FallbackToggle(props: { checked: boolean; onChange: (v: boolean) => void }) {
  const on = props.checked;
  return (
    <div
      role="switch"
      aria-checked={on}
      tabIndex={0}
      onClick={() => props.onChange(!on)}
      style={{ width: 46, height: 24, borderRadius: 12, background: on ? '#1a9fff' : '#3d4450', position: 'relative', cursor: 'pointer', flexShrink: 0, transition: 'background 0.15s' }}
    >
      <div style={{ position: 'absolute', top: 3, left: on ? 25 : 3, width: 18, height: 18, borderRadius: 9, background: '#ffffff', transition: 'left 0.15s' }} />
    </div>
  );
}

/**
 * Steam's controller-navigation group (its Panel): the controller moves left/right inside a row
 * group and up/down inside a column group. Without one, Big Picture picks the nearest control on
 * screen, so Down could land on a button to the right (user, 2026-12-09).
 */
function Group(props: { key?: any; row?: boolean; style?: any; children?: any }) {
  const P = settingsParts().Focusable;
  const style = props.row ? { display: 'flex', alignItems: 'center', gap: 8, ...props.style } : props.style;
  if (P) return h(P, { 'flow-children': props.row ? 'row' : 'column', style, children: props.children });
  return <div style={style}>{props.children}</div>;
}

const PILL_INFO: Record<Pill['id'], { name: string; note: string; logo: string }> = {
  epic: { name: 'Epic Games', note: 'Your Epic account, its menu and balance', logo: EPIC_LOGO_PATH },
  steam: { name: 'Steam', note: "Steam's own account pill, always shown", logo: PLATFORM_LOGO_PATHS.steam },
  roblox: { name: 'Roblox', note: 'Your Roblox account', logo: '' },
};

/** An account's picture that shows a pencil on hover: click to change its nickname (user, 2026-12-15:
 *  "make the pencil appear when hovering over the pfp of the account"). */
function EditableAvatar(props: { account: Account; onEdit: () => void }) {
  const [hover, setHover] = useState(false);
  return (
    // a button, so the controller reaches it too (the pencil shows on focus as on hover)
    <button
      type="button"
      className="Focusable"
      aria-label="Edit nickname"
      title="Edit nickname"
      onClick={(e: any) => (e.stopPropagation(), props.onEdit())}
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
      onFocus={() => setHover(true)}
      onBlur={() => setHover(false)}
      style={{ position: 'relative', display: 'flex', cursor: 'pointer', borderRadius: 2, overflow: 'hidden', flex: '0 0 auto', padding: 0, margin: 0, border: 0, background: 'none' }}
    >
      <EpicAvatar account={props.account} size={40} />
      <span
        aria-hidden="true"
        style={{ position: 'absolute', inset: 0, display: 'flex', alignItems: 'center', justifyContent: 'center', background: 'rgba(0,0,0,0.55)', color: '#ffffff', opacity: hover ? 1 : 0, transition: 'opacity 0.15s' }}
      >
        <svg width="18" height="18" viewBox="0 0 24 24">
          <path fill="currentColor" d="M3 17.25V21h3.75L17.81 9.94l-3.75-3.75L3 17.25zm17.71-10.21a1 1 0 0 0 0-1.41l-2.34-2.34a1 1 0 0 0-1.41 0l-1.83 1.83 3.75 3.75 1.83-1.83z" />
        </svg>
      </span>
    </button>
  );
}

/** Six dots: the handle a row is dragged by. */
function Grip() {
  return (
    <svg width="10" height="16" viewBox="0 0 10 16" aria-hidden="true" style={{ display: 'block', flex: '0 0 auto' }}>
      {[2, 8].map((x) => [3, 8, 13].map((y) => <circle key={`${x}-${y}`} cx={x} cy={y} r="1.5" fill="currentColor" />))}
    </svg>
  );
}

/**
 * The account pills as tiles, left to right in the order they sit in the title bar and Big Picture's
 * header (user, 2026-12-15: a vertical list read "inverted"): drag a tile by its grip (dragging tracked
 * here, pointer by pointer: Steam's windows don't pass the browser's own drag and drop), or use its
 * arrows with a controller; tick to show or hide it. Steam's own pill always shows.
 */
function PillOrder() {
  const list = usePillList();
  const [drag, setDrag] = useState<{ i: number; dx: number; to: number } | null>(null);
  // a drag in progress removes its document listeners when it ends, is cancelled or the page closes
  const endDrag = useRef<(() => void) | null>(null);
  useEffect(() => () => endDrag.current && endDrag.current(), []);
  const move = (from: number, to: number) => {
    if (from === to || to < 0 || to >= list.length) return;
    const next = list.slice();
    const [x] = next.splice(from, 1);
    next.splice(to, 0, x);
    void savePills(next);
  };
  // the tiles' centres while dragging: the drop place is the gap nearest the pointer
  const target = (container: Element | null, x: number, from: number) => {
    const tiles = container ? [...container.querySelectorAll('[data-pill-tile]')] : [];
    let to = 0;
    tiles.forEach((t, i) => {
      const r = t.getBoundingClientRect();
      if (x > r.left + r.width / 2 && i !== from) to = i < from ? i + 1 : i;
    });
    return Math.max(0, Math.min(list.length - 1, x < (tiles[0] ? tiles[0].getBoundingClientRect().left : 0) ? 0 : to));
  };
  const start = (e: any, i: number) => {
    if (e.button !== 0) return;
    const tile = e.currentTarget.closest('[data-pill-tile]');
    const container = tile && tile.parentElement;
    const x0 = e.clientX;
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {}
    if (endDrag.current) endDrag.current();
    setDrag({ i, dx: 0, to: i });
    const doc = e.currentTarget.ownerDocument;
    const onMove = (ev: any) => setDrag({ i, dx: ev.clientX - x0, to: target(container, ev.clientX, i) });
    const stop = () => {
      doc.removeEventListener('pointermove', onMove);
      doc.removeEventListener('pointerup', onUp);
      doc.removeEventListener('pointercancel', onCancel);
      endDrag.current = null;
    };
    const onUp = (ev: any) => {
      stop();
      const to = target(container, ev.clientX, i);
      setDrag(null);
      move(i, to);
    };
    // cancelled (the window lost the pointer): nothing moves
    const onCancel = () => (stop(), setDrag(null));
    endDrag.current = stop;
    doc.addEventListener('pointermove', onMove);
    doc.addEventListener('pointerup', onUp);
    doc.addEventListener('pointercancel', onCancel);
    try {
      e.currentTarget.addEventListener('lostpointercapture', (ev: any) => ev.pointerId === e.pointerId && endDrag.current === stop && onCancel(), { once: true });
    } catch {}
    e.preventDefault();
  };
  const arrow = (left: boolean, i: number) => (
    <button
      key={left ? 'l' : 'r'}
      type="button"
      className="DialogButton _DialogLayout Secondary Focusable"
      aria-label={left ? 'Move left' : 'Move right'}
      title={left ? 'Move left' : 'Move right'}
      disabled={left ? i === 0 : i === list.length - 1}
      onClick={() => move(i, left ? i - 1 : i + 1)}
      style={{ minWidth: 0, width: 28, height: 28, padding: 0, display: 'flex', alignItems: 'center', justifyContent: 'center' }}
    >
      <svg width="11" height="11" viewBox="0 0 12 12" aria-hidden="true" style={{ transform: left ? 'rotate(-90deg)' : 'rotate(90deg)' }}>
        <path d="M6 3 L11 9 L1 9 Z" fill="currentColor" />
      </svg>
    </button>
  );
  return (
    <Field below label="Order and visibility" description="Drag to change the order. Untick to hide.">
      <Group row style={{ display: 'flex', gap: 10, width: '100%', alignItems: 'stretch' }}>
        {list.map((pill, i) => {
          const info = PILL_INFO[pill.id];
          const dragging = drag && drag.i === i;
          // where the dragged tile would land: a blue bar on that side of this tile
          const marker = drag && !dragging && drag.to === i ? (drag.to > drag.i ? 'right' : 'left') : null;
          return (
            <div
              key={pill.id}
              data-pill-tile=""
              style={{
                position: 'relative',
                flex: '1 1 0',
                minWidth: 0,
                display: 'flex',
                flexDirection: 'column',
                gap: 10,
                padding: '12px 12px 10px',
                borderRadius: 4,
                background: dragging ? 'rgba(26,159,255,0.14)' : 'rgba(255,255,255,0.05)',
                outline: dragging ? '1px solid rgba(26,159,255,0.6)' : 'none',
                opacity: pill.show ? 1 : 0.55,
                transform: dragging ? `translateX(${drag!.dx}px)` : 'none',
                zIndex: dragging ? 2 : 'auto',
                boxShadow: marker === 'left' ? 'inset 3px 0 0 #1a9fff' : marker === 'right' ? 'inset -3px 0 0 #1a9fff' : dragging ? '0 6px 18px rgba(0,0,0,0.45)' : 'none',
                transition: dragging ? 'none' : 'background 0.15s, opacity 0.15s, box-shadow 0.15s',
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                <span onPointerDown={(e: any) => start(e, i)} style={{ color: '#67707b', cursor: dragging ? 'grabbing' : 'grab', display: 'flex', padding: '4px 2px', touchAction: 'none' }} title="Drag to reorder">
                  <Grip />
                </span>
                <svg width="24" height="24" viewBox="0 0 24 24" aria-hidden="true" style={{ flex: '0 0 auto', color: '#dcdedf' }}>
                  {info.logo ? <path d={info.logo} fill="currentColor" /> : null}
                </svg>
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontSize: 15, color: '#dcdedf', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis' }}>{info.name}</div>
                  <div style={{ fontSize: 12, color: '#8b929a' }}>{i === 0 ? 'Left' : i === list.length - 1 ? 'Right' : 'Middle'}</div>
                </div>
              </div>
              <Group row style={{ gap: 6, alignItems: 'center' }}>
                {arrow(true, i)}
                {arrow(false, i)}
                <div style={{ flex: '1 1 auto' }} />
                <Tick checked={pill.show} disabled={pill.id === 'steam'} label="Show" onChange={(v) => void savePills(list.map((x) => (x.id === pill.id ? { ...x, show: v } : x)))} />
              </Group>
            </div>
          );
        })}
      </Group>
    </Field>
  );
}

/**
 * A settings row: Steam's Field (label and description left, its controls right). `below`: the
 * controls take the row's width under the label, as Steam's rows with a text box do.
 */
function Field(props: { key?: any; label: any; description?: any; children?: any; focusable?: boolean; below?: boolean }) {
  const F = settingsParts().Field;
  const kids = Array.isArray(props.children) ? props.children.filter(Boolean) : props.children;
  // Several controls sit side by side in one row group, like Steam's own rows.
  const children = Array.isArray(kids) && kids.length > 1 ? <Group row>{kids}</Group> : kids;
  if (F) return h(F, { label: props.label, description: props.description, childrenLayout: props.below ? 'below' : 'inline', childrenContainerWidth: props.below ? 'max' : 'min', bottomSeparator: 'standard', focusable: props.focusable ?? !props.children, children });
  return (
    <div style={{ ...S.card, ...S.row, justifyContent: 'space-between', borderBottom: '1px solid #2a3039' }}>
      <div style={{ flexGrow: 1, minWidth: 0 }}>
        <div style={{ fontSize: 15, color: '#dcdedf' }}>{props.label}</div>
        {props.description ? <div style={{ ...S.muted, fontSize: 13, marginTop: 2 }}>{props.description}</div> : null}
      </div>
      {props.children}
    </div>
  );
}

/** A row with Steam's switch (ToggleField). */
function ToggleRow(props: { key?: any; label: string; description: string; checked: boolean; onChange: (v: boolean) => void }) {
  const T = settingsParts().ToggleField;
  if (T) return h(T, { label: props.label, description: props.description, checked: props.checked, onChange: props.onChange, bottomSeparator: 'standard' });
  return (
    <Field label={props.label} description={props.description}>
      <FallbackToggle checked={props.checked} onChange={props.onChange} />
    </Field>
  );
}

/** Steam's DialogButton (primary or not), sized to its text. */
function Btn(props: { key?: any; primary?: boolean; disabled?: boolean; onClick: () => void; children?: any }) {
  const P = settingsParts();
  const B = props.primary ? P.Primary : P.Button;
  // Steam's own size and look (as in its other settings pages); only the fallback gets a style.
  const cls = settingsButtonClass();
  // One line of text, its own width (Big Picture's buttons would otherwise fill the row).
  const style = { ...(cls ? {} : SETTINGS_BUTTON_FALLBACK), whiteSpace: 'nowrap', flex: '0 0 auto', width: 'auto' };
  if (B) return h(B, { onClick: props.onClick, disabled: props.disabled, className: cls || undefined, style, children: props.children });
  return (
    <button type="button" className={props.primary ? btnPrimary : btn} style={{ width: 'auto', minWidth: 0, padding: '0 16px', whiteSpace: 'nowrap', flexShrink: 0 }} disabled={props.disabled} onClick={props.onClick}>
      {props.children}
    </button>
  );
}

/**
 * A row with a button: Steam's ButtonField, as its own settings pages use (e.g. Downloads → Clear
 * Cache).
 */
function ButtonRow(props: { key?: any; label: any; description?: any; disabled?: boolean; onClick: () => void; children?: any }) {
  const BF = settingsParts().ButtonField;
  const cls = settingsButtonClass();
  if (BF) return h(BF, { label: props.label, description: props.description, disabled: props.disabled, onClick: props.onClick, bottomSeparator: 'standard', className: cls || undefined, style: { ...(cls ? {} : SETTINGS_BUTTON_FALLBACK), whiteSpace: 'nowrap' }, children: props.children });
  return (
    <Field label={props.label} description={props.description}>
      <Btn disabled={props.disabled} onClick={props.onClick}>
        {props.children}
      </Btn>
    </Field>
  );
}

/** Steam's text input. */
function TextInput(props: { value: string; onChange: (v: string) => void; placeholder?: string; password?: boolean; label?: string; description?: string }) {
  const T = settingsParts().TextField;
  if (T) return h(T, { label: props.label, description: props.description, value: props.value, placeholder: props.placeholder, type: props.password ? 'password' : 'text', onChange: (e: any) => props.onChange(String((e && e.target && e.target.value) ?? '')) });
  return (
    <input
      className="DialogInput DialogTextInputBase"
      type={props.password ? 'password' : 'text'}
      value={props.value}
      placeholder={props.placeholder}
      onInput={(e: any) => props.onChange(e.target.value)}
      style={{ width: '100%', height: 36, padding: '0 10px', background: '#32353c', border: 'none', color: '#dcdedf', fontSize: 14 }}
    />
  );
}

/** Games one account owns, and how many of those are installed (with any account). */
function accountLibrary(games: any[], id: string) {
  const mine = games.filter((g) => Array.isArray(g.owners) && g.owners.includes(id));
  return { owned: mine.length, installed: mine.filter((g) => g.installed && g.installed.accountId === id).length };
}

/** weener's page. In Steam's Settings (`inSettings`) Steam shows the title, so no banner. */
export function WeenerPage(props: { inSettings?: boolean } = {}) {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [legendaryOk, setLegendaryOk] = useState(true);
  // Only the classic launcher's sign-in can be taken over (epicd egl::classic_login_available).
  const [launcherLogin, setLauncherLogin] = useState(false);
  const [, bump] = useState(0);
  const login: any = loginStatus();
  const [library, setLibrary] = useState<Library | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [s, setS] = useState<Settings>({});
  // the account whose nickname is being edited, and the text so far
  const [editName, setEditName] = useState<{ id: string; value: string } | null>(null);
  const { steamIds, steamNames } = useSteamLogins();
  const [key, setKey] = useState('');
  const [saved, setSaved] = useState('');
  const [sgdbName, setSgdbName] = useState<string | null>(null);
  const [sgdbNameMsg, setSgdbNameMsg] = useState('');
  const sgdbSetup = (username?: string) => {
    setSaved('Signing in to SteamGridDB with Steam…');
    call('sgdb.setup', username ? { username } : {}, 150000)
      .then((r: any) => {
        if (r && r.needsUsername) {
          setSgdbName((n) => (n === null ? suggestedSgdbUsername() || String(r.suggested || '') : n));
          setSaved('');
          return;
        }
        setSgdbName(null);
        return call('settings.get').then((v: Settings) => (setKey((v && v.steamGridDbKey) || ''), setSaved('SteamGridDB is set up with your own key.')));
      })
      .catch((e: any) => {
        const msg = String((e && e.message) || e);
        if (username && msg.startsWith('SteamGridDB:')) return setSgdbNameMsg(msg), setSaved('');
        setSaved(msg);
      });
  };

  // Steam's controls may need one more look among Steam's chunks: redraw once they're found.
  useEffect(() => {
    if (!settingsPartsComplete()) void loadSettingsParts().then(() => bump((n: number) => n + 1));
    return onSettingsButtonClass(() => bump((n: number) => n + 1));
  }, []);
  // Drawn in Big Picture's window: sign-in opens in Big Picture's own web view (the desktop browser
  // is hidden there; second-PC tester, 2026-12-09).
  const [rootEl, setRootEl] = useState<any>(null);
  const inBigPicture = () => !!(rootEl && rootEl.ownerDocument && rootEl.ownerDocument.title === 'Steam Big Picture Mode');
  // The learned settings-button class is checked on the drawn page (settingsParts).
  useEffect(() => {
    const id = setTimeout(() => checkSettingsButtonClass(rootEl), 300);
    return () => clearTimeout(id);
  });
  const signIn = (add: boolean) => startEpicSignIn(add, inBigPicture() ? openInBigPictureWeb : undefined);

  useEffect(() => {
    call('accounts.list').then((r: any) => (setAccounts(r.accounts || []), setLegendaryOk(r.legendary !== false), setLauncherLogin(!!r.launcherLogin)));
    call('library.list').then(setLibrary);
    call('settings.get').then((v: Settings) => (setS(v || {}), setKey((v && v.steamGridDbKey) || '')));
    const offs = [
      on('accounts.changed', (r: any) => setAccounts(r.accounts || [])),
      on('settings.changed', () => void call('settings.get').then((v: Settings) => setS(v || {}))),
      onLoginStatus(() => bump((n: number) => n + 1)),
      on('library.refreshing', () => setRefreshing(true)),
      on('library.changed', (lib: any) => (setLibrary(lib), setRefreshing(false))),
      on('library.refreshed', () => setRefreshing(false)),
      on('library.error', () => setRefreshing(false)),
    ];
    return () => offs.forEach((off: any) => typeof off === 'function' && off());
  }, []);

  const set = (k: keyof Settings, v: any) => {
    setS((prev) => ({ ...prev, [k]: v }));
    return call('settings.set', { key: k, value: v }).catch(() => {
      // not saved: show what epicd has
      call('settings.get').then((cur: any) => cur && setS(cur)).catch(() => {});
      return undefined as any;
    });
  };

  // Only the last step (weener filing the account) holds the buttons; a sign-in that's waiting can
  // be cancelled or started over (2026-12-09).
  const busy = login && login.state === 'signing-in';
  const waiting = login && (login.state === 'waiting' || login.state === 'browser');
  const games = library ? library.games : [];
  const installed = games.filter((g) => g.installed).length;
  const loginLine =
    login?.state === 'waiting'
      ? "Sign in to Epic in Steam's browser…"
      : login?.state === 'signing-in'
        ? 'Signing in…'
        : login?.state === 'done'
          ? login.already
            ? `${login.displayName} was already signed in.`
            : `Signed in as ${login.displayName}${/[.!?]$/.test(login.displayName || '') ? '' : '.'}`
          : login?.state === 'error'
            ? login.message || 'Sign-in failed'
            : '';

  return (
    <div style={S.page} ref={(el: any) => el && el !== rootEl && setRootEl(el)}>
      {/* One column group: the controller goes down row by row (Big Picture). */}
      <Group>
      {/* weener's update comes first (user, 2026-12-10: "update should be the very first option at the
          top in weener settings"): Check for updates, or Restart Steam once one is ready. */}
      <div style={{ marginBottom: 14 }}>
        <Updates />
      </div>
      <div style={{ ...S.muted, fontSize: 14 }}>Your Epic Games accounts, inside Steam. Games from every signed-in account are in your library; installs and play use the active account.</div>

      {!legendaryOk && (
        <div style={S.section}>
          <div style={{ ...S.card, color: '#e79b9b' }}>The Epic backend (legendary) is missing from the weener folder. Reinstall weener.</div>
        </div>
      )}

      <div style={S.section}>
        <h2 style={S.heading}>Epic accounts</h2>
        {accounts.map((a) => {
          const lib = accountLibrary(games, a.id);
          const status = a.needsSignIn ? 'Epic signed this account out. Sign in again to play, install and update its games.' : a.active ? 'Active · used for installs and play' : 'Signed in';
          const counts = library ? `${lib.owned} ${lib.owned === 1 ? 'game' : 'games'} · ${lib.installed} installed` : 'Library loading…';
          // a nickname of your own, shown instead of the Epic name everywhere weener shows your account
          // (user, 2026-12-15: "add like a pencil here next to the name or in the pfp that opens the
          // edit tool of the profile which will allow changing the username")
          const editingThis = editName && editName.id === a.id;
          const saveName = () => {
            const next = { ...(s.accountNicknames || {}) };
            const v = (editName ? editName.value : '').trim();
            if (v) next[a.id] = Array.from(v).slice(0, 32).join('');
            else delete next[a.id];
            void set('accountNicknames', next);
            setEditName(null);
          };
          const label = (
            <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
              <EditableAvatar account={a} onEdit={() => setEditName({ id: a.id, value: a.nickname || '' })} />
              <span style={{ color: a.active ? '#57cbde' : undefined }}>{a.displayName}</span>
            </div>
          );
          const main = () => (a.needsSignIn ? signIn(false) : a.active ? call('accounts.remove', { id: a.id }) : call('accounts.setActive', { id: a.id }, 120000));
          // Steam accounts this Epic account is linked to (user, 2026-12-09): shown on its row.
          const links = s.steamLinks || {};
          const linkedTo = Object.keys(links).filter((sid) => links[sid] === a.id);
          const linkLine = linkedTo.length ? ` · Linked to ${linkedTo.map((sid) => steamNames[sid] || 'a Steam account').join(', ')}` : '';
          if (editingThis)
            return (
              <Field key={a.id} below label={label} description={`${status} · ${counts}${linkLine}`}>
                <div style={{ flex: '1 1 auto', minWidth: 0 }}>
                  <TextInput value={editName!.value} placeholder="Nickname" onChange={(v) => setEditName({ id: a.id, value: Array.from(v).slice(0, 32).join('') })} />
                </div>
                <Btn primary onClick={saveName}>
                  Save
                </Btn>
                <Btn onClick={() => setEditName(null)}>Cancel</Btn>
              </Field>
            );
          return (
            <Field key={a.id} label={label} description={`${status} · ${counts}${linkLine}`}>
              {a.needsSignIn || !a.active ? <Btn onClick={main}>{a.needsSignIn ? 'Sign in again' : 'Switch'}</Btn> : null}
              <Btn onClick={() => void linkToSteam(a, steamIds)}>Link</Btn>
              {linkedTo.length ? <Btn onClick={() => linkedTo.forEach((sid) => void call('accounts.steamLink', { steamId: sid, id: null }))}>Unlink</Btn> : null}
              <Btn onClick={() => call('accounts.remove', { id: a.id })}>Sign out</Btn>
            </Field>
          );
        })}
        {waiting ? (
          // The add under way, like a profile of its own: it becomes the account once signed in;
          // Cancel (or leaving Epic's sign-in) puts the account you were using back.
          <ButtonRow label={<span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>{h(Spinner, { size: 16 })}{login && login.state === 'signing-in' ? 'Signing in…' : 'Adding an Epic account…'}</span>} description={"Sign in to Epic in Steam's browser. Cancel, or leaving the sign-in, goes back to " + ((accounts.find((a) => a.active) || ({} as any)).displayName || 'your account') + '.'} onClick={() => void call('accounts.loginCancel')}>
            Cancel
          </ButtonRow>
        ) : null}
        <ButtonRow label={accounts.length ? 'Add another Epic account' : 'No Epic accounts yet'} description={(!waiting && loginLine) || "Epic's sign-in opens in Steam's browser."} disabled={!!busy} onClick={() => signIn(accounts.length > 0)}>
          {accounts.length > 0 ? 'Add Epic account' : 'Sign in with Epic Games'}
        </ButtonRow>
        {launcherLogin && (
          <ButtonRow label="Use the Epic Games Launcher's account" description="You'll need to sign in to the Epic Games Launcher again." disabled={!!busy} onClick={() => call('accounts.importLauncher')}>
            Use its account
          </ButtonRow>
        )}
      </div>

      <div style={S.section}>
        <h2 style={S.heading}>Settings</h2>

        {/* the account pills in the title bar and Big Picture's header (user, 2026-12-15: "it has to be like
            a drag and drop, nice looking in the settings, with ticks that look nice") */}
        <div style={S.group}>Account pills</div>
        <PillOrder />
        <ToggleRow
          label="Show Epic wallet balance"
          description="Shown next to your Epic account."
          checked={s.epicShowBalance !== false}
          onChange={(v) => void set('epicShowBalance', v)}
        />

        <div style={S.group}>Playing</div>
        <ToggleRow
          label="Ask which Epic account to use when launching"
          description="When more than one of your Epic accounts owns the game."
          checked={s.askAccountOnLaunch !== false}
          onChange={(v) => void set('askAccountOnLaunch', v).then(() => setAskAccountOnLaunch(v))}
        />
        <ToggleRow
          label="Enable Epic cloud saves for games that support it"
          description="You can turn this off for a single game in its Properties."
          checked={s.cloudSync !== false}
          onChange={(v) => void set('cloudSync', v)}
        />

        <div style={S.group}>Friends & status</div>
        <ToggleRow
          label="Show Steam friends that I'm in game"
          description="Your Steam friends see you in game while you play an Epic game (shown as Spacewar)."
          checked={s.steamAsSpacewar !== false}
          onChange={(v) => void set('steamAsSpacewar', v)}
        />
        <ToggleRow
          label='Show "In Steam" in my Epic status'
          description='Your Epic friends see "Online - In Steam" while Steam is open.'
          checked={s.showInSteamOnEpic !== false}
          onChange={(v) => void set('showInSteamOnEpic', v)}
        />
        <ToggleRow
          label="Show my Steam game on Epic"
          description="Your Epic friends see the Steam game you're playing."
          checked={s.showSteamGameOnEpic !== false}
          onChange={(v) => void set('showSteamGameOnEpic', v)}
        />
        <ToggleRow
          label="Use my Epic account avatar"
          description="Shows your Epic avatar instead of your last Fortnite outfit. weener briefly signs in as Fortnite's app to read it, which Epic doesn't allow other apps to do."
          checked={s.epicAvatar !== false}
          onChange={(v) => void set('epicAvatar', v).then(() => call('library.refresh'))}
        />

        <div style={S.group}>Artwork</div>
        {/* weener's SteamGridDB relay is used by default; your own key only when you choose it
            (user, 2026-12-15: "keep the thing in the settings to bypass the relay") */}
        <ToggleRow
          label="Use my own SteamGridDB key"
          description="weener uses its own SteamGridDB key. Turn this on to use yours instead."
          checked={s.sgdbOwnKey === true}
          onChange={(v) => void set('sgdbOwnKey', v).then(() => call('art.refreshAll'))}
        />
        {s.sgdbOwnKey === true ? (
          <ButtonRow label="SteamGridDB" description={saved || 'Sign in to SteamGridDB with Steam to get your key.'} onClick={() => sgdbSetup()}>
            Get my key
          </ButtonRow>
        ) : null}
        {s.sgdbOwnKey === true && sgdbName !== null ? (
          // No SteamGridDB account yet (user, 2026-12-12: "show a text box with the desired username")
          <Field below label="Pick a SteamGridDB username" description={sgdbNameMsg || "Choose a username for your new SteamGridDB account."}>
            <div style={{ flex: '1 1 auto', minWidth: 0 }}>
              <TextInput value={sgdbName} placeholder="Username" onChange={(v) => (setSgdbName(v), setSgdbNameMsg(''))} />
            </div>
            <Btn primary disabled={!sgdbName.trim()} onClick={() => sgdbSetup(sgdbName.trim())}>
              Create account
            </Btn>
          </Field>
        ) : null}
        {s.sgdbOwnKey === true ? (
        <Field below label="SteamGridDB API key" description="Or paste a key from steamgriddb.com → Preferences → API.">
          <div style={{ flex: '1 1 auto', minWidth: 0 }}>
            <TextInput password value={key} placeholder="API key" onChange={(v) => (setKey(v), setSaved(''))} />
          </div>
          <Btn onClick={() => void set('steamGridDbKey', key.trim()).then(() => (setSaved('Saved. Art updates with the next library sync.'), call('art.refreshAll')))}>
            Save
          </Btn>
        </Field>
        ) : null}

        <div style={S.group}>Support a creator</div>
        <CreatorSettings />

        <div style={S.group}>Privacy</div>
        <ToggleRow
          label="Share usage stats"
          description="Counts weener players and the Epic games they play on stats.cantv.us, and sends crash reports. Your Epic account's name and ID are never stored."
          checked={s.shareStats !== false}
          onChange={(v) => void set('shareStats', v)}
        />

        <div style={S.group}>Updates</div>
        <Field label="Updates" description={"Epic games follow Steam's download schedule and show in Downloads."} focusable={false} />
      </div>

      <div style={S.section}>
        <h2 style={S.heading}>Library</h2>
        <ToggleRow
          label="Hide Epic games from the Non-Steam tab"
          description="They have their own Epic Games tab in Big Picture."
          checked={s.hideEpicInNonSteam !== false}
          onChange={(v) => void set('hideEpicInNonSteam', v)}
        />
        <ToggleRow
          label="Only show the Restart Steam button when needed"
          description="It turns orange when Steam needs a restart to finish adding games."
          checked={s.hideRestartWhenNotNeeded !== false}
          onChange={(v) => void set('hideRestartWhenNotNeeded', v)}
        />
        <ButtonRow label={refreshing ? 'Updating your Epic library…' : `${games.length} Epic ${games.length === 1 ? 'game' : 'games'} · ${installed} installed`} disabled={refreshing || accounts.length === 0} onClick={() => call('library.refresh')}>
          Refresh
        </ButtonRow>
        <ButtonRow label="Setup guide" description="Import games from the Epic Games Launcher, add accounts and more." onClick={() => openGuide(true)}>
          Open
        </ButtonRow>
      </div>

      <Advanced />

      <About />
      </Group>
    </div>
  );
}

/** The signed-in Steam account: its SteamID64 and profile name. */
/** Steam's saved sign-ins: login name → SteamID64 (epicd reads loginusers.vdf) and SteamID64 →
 *  persona name, for the link picker and the rows' "Linked to …". */
function useSteamLogins(): { steamIds: Record<string, string>; steamNames: Record<string, string> } {
  const [v, setV] = useState({ steamIds: {} as Record<string, string>, steamNames: {} as Record<string, string> });
  useEffect(() => {
    void Promise.all([call('steam.loginUsers').catch(() => []), (window as any).SteamClient.User.GetLoginUsers().catch(() => [])]).then(([ids, users]: any[]) => {
      const steamIds: Record<string, string> = {};
      const steamNames: Record<string, string> = {};
      for (const u of ids || []) steamIds[String(u.accountName).toLowerCase()] = u.steamId;
      for (const u of users || []) {
        const sid = steamIds[String(u.accountName).toLowerCase()];
        if (sid) steamNames[sid] = u.personaName;
      }
      const me = steamUser();
      if (me.id && !steamNames[me.id]) steamNames[me.id] = me.name;
      setV({ steamIds, steamNames });
    });
  }, []);
  return v;
}

/** Link: Steam's own Change account window with Steam's saved sign-ins; the one picked gets this
 *  Epic account (user, 2026-12-09). With a single saved sign-in, the signed-in Steam account. */
async function linkToSteam(a: Account, steamIds: Record<string, string>) {
  const opened = await openEpicAccountChooser({
    title: `Link ${a.displayName}`,
    subtitle: `Choose a Steam account. Whenever Steam starts signed in to it, weener switches to ${a.displayName}${a.displayName.endsWith('.') ? '' : '.'}`,
    linkSteam: (name) => {
      const sid = steamIds[name.toLowerCase()];
      if (sid) void call('accounts.steamLink', { steamId: sid, id: a.id });
    },
  });
  if (!opened) {
    const me = steamUser();
    if (me.id) void call('accounts.steamLink', { steamId: me.id, id: a.id });
  }
}

function steamUser(): { id: string; name: string } {
  const w = window as any;
  let name = '';
  try {
    name = w.g_FriendsUIApp.FriendStore.m_self.m_persona.m_strPlayerName || '';
  } catch {}
  return { id: String((w.App && w.App.m_CurrentUser && w.App.m_CurrentUser.strSteamID) || ''), name: name || 'this Steam account' };
}


/**
 * Advanced (hidden until asked for; user, 2026-12-09): Undo Epic Games Launcher import. Moves the
 * imported games back to their old folders and gives the launcher its games and Windows startup
 * back. Asks first in Steam's own confirm dialog.
 */
function Advanced() {
  const [shown, setShown] = useState(false);
  const [info, setInfo] = useState<any>(null);
  const [msg, setMsg] = useState('');
  const [canUninstall, setCanUninstall] = useState<boolean | null>(null);
  const [uninstallMsg, setUninstallMsg] = useState('');
  const [everyone, setEveryone] = useState<any>(null);
  const [everyoneMsg, setEveryoneMsg] = useState('');
  useEffect(() => {
    if (!shown) return;
    void call('weener.allUsersInfo').then(setEveryone).catch(() => setEveryone(null));
    void call('launcher.importInfo').then(setInfo).catch(() => setInfo(null));
    void call('weener.uninstallInfo').then((r: any) => setCanUninstall(!!(r && r.available))).catch(() => setCanUninstall(false));
  }, [shown]);
  if (!shown)
    return (
      <div style={S.section}>
        <ButtonRow label="Advanced" description="Rarely needed options." onClick={() => setShown(true)}>
          Show
        </ButtonRow>
      </div>
    );
  const when = info && info.at ? new Date(Number(info.at) * 1000).toLocaleString() : '';
  const undo = () =>
    openModal({
      title: 'Undo Epic Games Launcher import',
      description: 'Your imported games move back to the folders they were in (follow them in Downloads), and the Epic Games Launcher follows each game as it arrives and gets its Windows startup back. Keep the launcher closed until the moves finish. The games stay in your Steam library.',
      okText: 'Undo import',
      onOK: () =>
        void call('launcher.undoImport', {}, 120000)
          .then((r: any) => (setMsg(r.moves ? `Moving ${r.moves} game(s) back: follow them in Downloads.` : 'Done: the Epic Games Launcher has its files back.'), setInfo({ canUndo: false })))
          .catch((e: any) => setMsg(String((e && e.message) || e))),
    });
  return (
    <div style={S.section}>
      <h2 style={S.heading}>Advanced</h2>
      <ButtonRow
        label="Undo Epic Games Launcher import"
        description={msg || (info && info.canUndo ? `Imported ${when}: ${info.games} game${info.games === 1 ? '' : 's'} still in Steam's folders. Moves them back and gives the launcher its games and startup back.` : 'Nothing to undo: no import from the Epic Games Launcher on this PC.')}
        disabled={!info || !info.canUndo}
        onClick={undo}
      >
        Undo import…
      </ButtonRow>
      {/* user, 2026-12-14: "add an option in advanced settings in weener to upgrade to all users tho which
          will prompt this": the installer's "everyone on this pc", Windows' administrator prompt */}
      <ButtonRow
        label="Install for everyone on this PC"
        description={
          everyoneMsg ||
          (everyone && everyone.everyone
            ? "weener is installed for everyone on this PC."
            : everyone && !everyone.available
              ? "Run weener's installer and choose \u201ceveryone on this PC\u201d."
              : "Lists weener and your Epic games in Installed apps for every user on this PC. Requires administrator rights.")
        }
        disabled={!everyone || everyone.everyone || !everyone.available}
        onClick={() => {
          setEveryoneMsg('Windows is asking for administrator rights…');
          void call('weener.allUsers', {}, 30000)
            .then(async () => {
              // done once the installer's step has run (Windows' prompt waits for the person)
              for (let i = 0; i < 90; i++) {
                await new Promise((r) => setTimeout(r, 2000));
                const r: any = await call('weener.allUsersInfo').catch(() => null);
                if (r && r.everyone) {
                  setEveryone(r);
                  setEveryoneMsg('');
                  void call('library.refresh').catch(() => {});
                  return;
                }
              }
              setEveryoneMsg("Still installed for you only: Windows didn't give administrator rights. Try again.");
            })
            .catch((e: any) => setEveryoneMsg(String((e && e.message) || e)));
        }}
      >
        Install for everyone…
      </ButtonRow>
      {/* user, 2026-12-13: "in advanced options add a uninstall option", "with a confirm, saying that this
          will delete weener and you will no longer have updating for your egs/third party games" */}
      <ButtonRow
        label="Uninstall weener"
        description={uninstallMsg || (canUninstall === false ? "weener's uninstaller isn't in this install: use Windows' Installed apps." : 'Removes weener from Steam. Steam closes and starts again without it.')}
        disabled={!canUninstall}
        onClick={() =>
          openModal({
            title: 'Uninstall weener?',
            description:
              "This deletes weener from Steam. Your Epic games and other games weener added stay in your Steam library, but they no longer install, update or launch through Steam, and Epic friends, chat and cloud saves stop too. The uninstaller asks whether to keep your settings and Epic sign-ins for a reinstall, then closes Steam, removes weener and starts Steam again.",
            okText: 'Uninstall',
            onOK: () =>
              void call('weener.uninstall', {}, 60000)
                .then(() => setUninstallMsg("weener's uninstaller is open: choose there what to keep."))
                .catch((e: any) => setUninstallMsg(String((e && e.message) || e))),
          })
        }
      >
        Uninstall…
      </ButtonRow>
    </div>
  );
}

/** Settings → Support a creator: the code and whether weener applies it (CLAUDE.md 2.7b). */
function CreatorSettings() {
  const [code, setCode] = useState('');
  const [auto, setAuto] = useState(false);
  const [note, setNote] = useState('');
  useEffect(() => {
    call('settings.get').then((v: any) => (setCode((v && v.creatorCode) || DEFAULT_CREATOR_CODE), setAuto(!!(v && v.creatorCodeAuto))));
  }, []);
  const save = async (c: string, a: boolean) => {
    await call('settings.set', { key: 'creatorCode', value: c.trim() });
    await call('settings.set', { key: 'creatorCodeAuto', value: a && !!c.trim() });
    if (a && c.trim()) {
      setNote('Applying…');
      call('sac.apply', { code: c.trim() })
        .then((r: any) => setNote(`Supporting ${r.creator} in the Item Shop and at Epic checkout.`))
        .catch((e: any) => setNote(String((e && e.message) || e)));
    } else setNote('');
  };
  return (
    <div>
      <div style={{ ...S.muted, fontSize: 13, margin: '4px 0 8px' }}>Purchases in the Fortnite Item Shop and the Epic Games Store can support a creator. weener can enter the code for you and keep it from expiring.</div>
      <Field below label="Creator code">
        <div style={{ flex: '1 1 auto', minWidth: 0 }}>
          <TextInput value={code} placeholder="Creator code" onChange={setCode} />
        </div>
        <Btn disabled={!code.trim()} onClick={() => (setAuto(true), save(code, true))}>
          Apply
        </Btn>
        {/* weener's own code, in one click (user, 2026-12-09). */}
        <Btn onClick={() => (setCode(DEFAULT_CREATOR_CODE), setAuto(true), save(DEFAULT_CREATOR_CODE, true))}>Support weener</Btn>
        {auto ? <Btn onClick={() => (setAuto(false), save(code, false))}>Stop applying</Btn> : null}
      </Field>
      <Field label={note || (auto ? `Applied automatically: ${code}` : 'Not applied automatically.')} description='Code "golfista" supports weener directly! #ad' focusable={false} />
      <Field label="Other ways to support weener">
        <Btn onClick={() => openInSteamBrowser(KOFI_URL)}>Ko-fi</Btn>
        <Btn onClick={() => openInSteamBrowser(SUPPORT_URL)}>Support page</Btn>
      </Field>
    </div>
  );
}

/** The project's public source, once published (GPL-3.0: the source must be offered). */
const SOURCE_URL = 'https://github.com/golfista/weener';
/** The author attribution weener's licence requires to stay here (NOTICE, GPL-3.0 section 7(b)). */
const CREDIT_URL = 'https://golfista.zip';

/**
 * About weener: the author attribution and the GPL's Appropriate Legal Notices (NOTICE, LICENSE).
 * The attribution line must stay visible here in every version (licence term, user 2026-12-09).
 */
/**
 * Check for updates (user, 2026-12-10): weener checks at Steam start, every 6 hours and whenever Steam
 * checks for its own updates; this checks now. A downloaded update is put in place when Steam starts,
 * so the row offers Restart Steam then (the header's Restart Steam button is orange meanwhile).
 */
/** Steam's own text (its localization), or the English fallback. */
function steamText(token: string, fallback: string): string {
  const L = (window as any).LocalizationManager;
  return (L && L.m_mapTokens instanceof Map && L.m_mapTokens.get(token)) || fallback;
}

/** "5 minutes ago", for Steam's "Up to date: last checked %1$s". */
function ago(at: number): string {
  const s = Math.round(Date.now() / 1000 - at);
  const f = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
  if (s < 60) return 'just now';
  if (s < 3600) return f.format(-Math.round(s / 60), 'minute');
  if (s < 86400) return f.format(-Math.round(s / 3600), 'hour');
  return f.format(-Math.round(s / 86400), 'day');
}

/**
 * The same row in Big Picture's System → Updates, under Steam's "Software Updates" (user, 2026-12-10:
 * "implement weener updates here in big picture"), in Steam's wording.
 */
export function SteamUpdatesRow() {
  return <Updates steam />;
}

/**
 * Big Picture's System → Updates rows are Steam's Field with a fixed-width button area and Steam's
 * plain DialogButton (its "Software Updates" row); weener's row is built the same way so its Check
 * For Updates button is as wide as Steam's (user, 2026-12-10: "just make it the check for updates
 * button that steam has"). Falls back to weener's button row.
 */
function SteamUpdateRow(props: { label: any; description?: any; disabled?: boolean; onClick: () => void; children?: any }) {
  const P = settingsParts();
  if (P.Field && P.Button)
    return h(P.Field, {
      label: props.label,
      description: props.description,
      childrenContainerWidth: 'fixed',
      bottomSeparator: 'standard',
      focusableIfEmpty: true,
      children: h(P.Button, { onClick: props.onClick, disabled: props.disabled, children: props.children }),
    });
  return (
    <ButtonRow label={props.label} description={props.description} disabled={props.disabled} onClick={props.onClick}>
      {props.children}
    </ButtonRow>
  );
}

export function Updates(props: { steam?: boolean } = {}) {
  const [s, setS] = useState<any>(null);
  const [asked, setAsked] = useState(false);
  const load = () => call('update.status').then((v: any) => (setS(v), v)).catch(() => null);
  useEffect(() => void load(), []);
  // while a check runs, follow it
  useEffect(() => {
    if (!s || !s.checking) return;
    const t = setTimeout(() => void load().then(() => loadWeenerUpdate()), 2000);
    return () => clearTimeout(t);
  }, [s]);
  const check = async () => {
    setAsked(true);
    await call('update.check').catch(() => {});
    setTimeout(() => void load(), 500);
  };
  const when = (at: number) => new Date(at * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  if (!s) return null;
  const title = props.steam ? 'weener Updates' : 'Updates';
  const Row = props.steam ? SteamUpdateRow : ButtonRow;
  if (!s.enabled) return <Field label={title} description="weener's own updates are off in this build." />;
  // a developer install checks too, but only tells: it's updated by reinstalling
  if (s.dev) {
    const l = s.lastCheck;
    const text = s.checking
      ? 'Checking for updates…'
      : s.available
        ? `weener ${s.available.label} is out. This is a developer install: update it by reinstalling.`
        : l && !l.error
          ? (props.steam ? steamText('Settings_Updates_UpToDate', 'Up to date: last checked %1$s').replace('%1$s', ago(l.at)) + '.' : `weener is up to date (checked ${when(l.at)}).`) + ' Developer install.'
          : l && l.error
            ? "Couldn't check. Developer install: it doesn't update itself."
            : "This is a developer install: weener doesn't update itself.";
    return (
      <Row label={title} description={text} disabled={!!s.checking} onClick={() => void check()}>
        {steamText('Settings_Updates_CheckForUpdates', 'Check For Updates')}
      </Row>
    );
  }
  if (s.staged)
    return (
      <Row label={`weener ${s.staged.label} is ready`} description="Restart Steam to update. Nothing restarts until you do." onClick={() => void restartSteam()}>
        {steamText('RestartSteam', 'Restart Steam')}
      </Row>
    );
  if (props.steam) {
    const l = s.lastCheck;
    const text = s.checking ? 'Checking for updates…' : l && l.error ? "Couldn't check. weener tries again on its own." : l ? steamText('Settings_Updates_UpToDate', 'Up to date: last checked %1$s').replace('%1$s', ago(l.at)) : `weener ${s.label}`;
    return (
      <Row label={title} description={text} disabled={!!s.checking} onClick={() => void check()}>
        {steamText('Settings_Updates_CheckForUpdates', 'Check For Updates')}
      </Row>
    );
  }
  const last = s.lastCheck;
  const line = s.checking
    ? 'Checking for updates…'
    : last && last.error
      ? `Couldn't check (${last.error}). weener tries again on its own.`
      : last
        ? `weener is up to date (checked ${when(last.at)}).`
        : 'weener checks when Steam starts, every 6 hours, and when Steam checks for its own updates.';
  return (
    <ButtonRow label="Updates" description={asked || last ? line : 'weener checks for updates when Steam starts and every 6 hours. They install the next time Steam starts.'} disabled={!!s.checking} onClick={() => void check()}>
      Check for updates
    </ButtonRow>
  );
}

function About() {
  return (
    <div style={{ ...S.section, marginBottom: 48 }}>
      <h2 style={S.heading}>About weener</h2>
      <ButtonRow label={`weener by ${CREDIT_URL}`} description={`Version ${VERSION_LABEL}`} onClick={() => openInSteamBrowser(CREDIT_URL)}>
        Visit
      </ButtonRow>
      <Field
        label="Licence"
        description="Free software under the GNU General Public License version 3 (GPL-3.0-only), with an additional term that keeps this credit. You may share and change it under that licence; it comes with ABSOLUTELY NO WARRANTY. Not made, endorsed or supported by Valve or Epic Games. Downloads use legendary (GPL-3.0), run as a separate program. fuck tim sweeney"
      >
        <Btn onClick={() => openInSteamBrowser('https://www.gnu.org/licenses/gpl-3.0.html')}>Licence</Btn>
        {SOURCE_URL ? <Btn onClick={() => openInSteamBrowser(SOURCE_URL)}>Source code</Btn> : null}
      </Field>
    </div>
  );
}

/** Steam's settings controls as weener's pages use them (also the Free games page). */
export { Group, Field, ToggleRow, Btn, ButtonRow };
