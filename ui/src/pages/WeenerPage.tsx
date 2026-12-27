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
import { epicdMessage } from '../epicdText';
import { loginStatus, onLoginStatus, startEpicSignIn } from '../epic/login';
import { suggestedSgdbUsername } from '../epic/state';
import { Spinner } from '../epic/spinner';
import { bigPictureOnScreen, openEpicAccountChooser } from '../epic/accountChooser';
import { EpicAvatar } from '../epic/avatars';
import { setAskAccountOnLaunch } from '../epic/installs';
import { DEFAULT_CREATOR_CODE, KOFI_URL, SUPPORT_URL, Tick, openGuide } from './Onboarding';
import { type Pill, savePills, usePillList } from '../epic/pillPrefs';
import { EPIC_LOGO_PATH, PLATFORM_LOGO_PATHS } from '../epic/logo';
import { openInSteamBrowser } from '../steam/router';
import { loadWeenerUpdate, restartSteam } from '../steam/restart';
import { formatDate, formatNumber, language, steamText, t, tn } from '../i18n';
import { Group, TextInput } from '../steam/controls';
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
/** One of Steam's own texts (in Steam's language), or weener's English when this Steam build lacks the token. */
function st(token: string, fallback: string): string {
  const s = steamText(token);
  return s.startsWith('#') ? fallback : s;
}

/** A sentence that ends with a name and its own full stop: no second full stop when the name ends with one. */
function endsOnce(sentence: string, name: string): string {
  return /[.!?]$/.test(name || '') && sentence.endsWith('.') ? sentence.slice(0, -1) : sentence;
}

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

const PILL_INFO: Record<Pill['id'], { name: string; logo: string }> = {
  epic: { name: 'Epic Games', logo: EPIC_LOGO_PATH },
  steam: { name: 'Steam', logo: PLATFORM_LOGO_PATHS.steam },
  roblox: { name: 'Roblox', logo: '' },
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
      aria-label={t('settings.accounts.edit_nickname')}
      title={t('settings.accounts.edit_nickname')}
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
  // Steam's own button (its focus tree): Big Picture's D-pad reaches only Steam's controls, and a plain
  // button with its class names was skipped (user, 2026-12-16: "in big picture i cant move the pfp with
  // dpad buttons"); the plain one is only the fallback.
  const arrow = (left: boolean, i: number) => {
    const label = left ? t('settings.pills.move_left') : t('settings.pills.move_right');
    const icon = (
      <svg width="11" height="11" viewBox="0 0 12 12" aria-hidden="true" style={{ transform: left ? 'rotate(-90deg)' : 'rotate(90deg)' }}>
        <path d="M6 3 L11 9 L1 9 Z" fill="currentColor" />
      </svg>
    );
    const style = { minWidth: 0, width: 36, height: 32, padding: 0, display: 'flex', alignItems: 'center', justifyContent: 'center', flex: '0 0 auto' };
    const disabled = left ? i === 0 : i === list.length - 1;
    const onClick = () => move(i, left ? i - 1 : i + 1);
    const B = settingsParts().Button;
    if (B) return h(B, { key: left ? 'l' : 'r', 'aria-label': label, title: label, disabled, onClick, style, children: icon });
    return (
      <button key={left ? 'l' : 'r'} type="button" className="DialogButton _DialogLayout Secondary Focusable" aria-label={label} title={label} disabled={disabled} onClick={onClick} style={style}>
        {icon}
      </button>
    );
  };
  return (
    <Field below label={t('settings.pills.label')} description={t('settings.pills.note')}>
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
                <span onPointerDown={(e: any) => start(e, i)} style={{ color: '#67707b', cursor: dragging ? 'grabbing' : 'grab', display: 'flex', padding: '4px 2px', touchAction: 'none' }} title={t('settings.pills.drag')}>
                  <Grip />
                </span>
                <svg width="24" height="24" viewBox="0 0 24 24" aria-hidden="true" style={{ flex: '0 0 auto', color: '#dcdedf' }}>
                  {info.logo ? <path d={info.logo} fill="currentColor" /> : null}
                </svg>
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontSize: 15, color: '#dcdedf', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis' }}>{info.name}</div>
                  <div style={{ fontSize: 12, color: '#8b929a' }}>{i === 0 ? t('settings.pills.left') : i === list.length - 1 ? t('settings.pills.right') : t('settings.pills.middle')}</div>
                </div>
              </div>
              <Group row style={{ gap: 6, alignItems: 'center' }}>
                {arrow(true, i)}
                {arrow(false, i)}
                <div style={{ flex: '1 1 auto' }} />
                <Tick checked={pill.show} disabled={pill.id === 'steam'} label={t('settings.pills.show')} onChange={(v) => void savePills(list.map((x) => (x.id === pill.id ? { ...x, show: v } : x)))} />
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
  const many = Array.isArray(kids) && kids.length > 1;
  // Big Picture's buttons are wider and its page narrower: several of them go under the label and wrap
  // (an Epic account's Link and Sign out ran off the Steam Deck's screen, user 2026-12-16: "check the
  // buttons in the latest screenshot on the deck it does not fit").
  const below = props.below || (many && bigPictureOnScreen());
  // Several controls sit side by side in one row group, like Steam's own rows.
  const children = many ? <Group row style={below ? { flexWrap: 'wrap', gap: 8 } : undefined}>{kids}</Group> : kids;
  if (F) return h(F, { label: props.label, description: props.description, childrenLayout: below ? 'below' : 'inline', childrenContainerWidth: below ? 'max' : 'min', bottomSeparator: 'standard', focusable: props.focusable ?? !props.children, children });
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
    setSaved(t('settings.artwork.signing_in'));
    call('sgdb.setup', username ? { username } : {}, 150000)
      .then((r: any) => {
        if (r && r.needsUsername) {
          setSgdbName((n) => (n === null ? suggestedSgdbUsername() || String(r.suggested || '') : n));
          setSaved('');
          return;
        }
        setSgdbName(null);
        return call('settings.get').then((v: Settings) => (setKey((v && v.steamGridDbKey) || ''), setSaved(t('settings.artwork.set_up'))));
      })
      .catch((e: any) => {
        const msg = String((e && e.message) || e);
        if (username && (e?.code === 'sgdbNameRejected' || String(e?.english || msg).startsWith('SteamGridDB:'))) return setSgdbNameMsg(msg), setSaved('');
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
  const inBigPicture = () => !!(rootEl && rootEl.ownerDocument && [st('#SP_WindowTitle_BigPicture', 'Steam Big Picture Mode'), 'Steam Big Picture Mode'].includes(rootEl.ownerDocument.title));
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
      ? t('settings.login.waiting')
      : login?.state === 'signing-in'
        ? t('settings.login.signing_in')
        : login?.state === 'done'
          ? login.already
            ? t('settings.login.already', { name: login.displayName })
            : endsOnce(t('settings.login.done', { name: login.displayName }), login.displayName)
          : login?.state === 'error'
            ? epicdMessage(login) || t('settings.login.failed')
            : '';

  return (
    <div style={S.page} ref={(el: any) => el && el !== rootEl && setRootEl(el)}>
      {/* One column group: the controller goes down row by row (Big Picture). */}
      <Group>
      {/* weener's update comes first (user, 2026-12-10: "update should be the very first option at the
          top in weener settings"): Check for updates, or Restart Steam once one is ready. */}
      <div style={{ marginBottom: 14 }}>
        <Updates />
        <Feedback />
      </div>
      <div style={{ ...S.muted, fontSize: 14 }}>{t('settings.page.intro')}</div>

      {!legendaryOk && (
        <div style={S.section}>
          <div style={{ ...S.card, color: '#e79b9b' }}>{t('settings.page.backend_missing')}</div>
        </div>
      )}

      <div style={S.section}>
        <h2 style={S.heading}>{t('settings.accounts.heading')}</h2>
        {accounts.map((a) => {
          const lib = accountLibrary(games, a.id);
          const status = a.needsSignIn ? t('settings.accounts.status_needs_sign_in') : a.active ? t('settings.accounts.status_active') : t('settings.accounts.status_signed_in');
          const counts = library ? tn('settings.accounts.counts', lib.owned, { installed: formatNumber(lib.installed) }) : t('settings.accounts.counts_loading');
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
          const linkLine = linkedTo.length ? ' · ' + t('settings.accounts.linked', { names: linkedTo.map((sid) => steamNames[sid] || t('settings.accounts.linked_fallback')).join(', ') }) : '';
          if (editingThis)
            return (
              <Field key={a.id} below label={label} description={`${status} · ${counts}${linkLine}`}>
                <div style={{ flex: '1 1 auto', minWidth: 0 }}>
                  <TextInput value={editName!.value} placeholder={st('#FriendSettings_ExampleNickname', 'Nickname')} onChange={(v) => setEditName({ id: a.id, value: Array.from(v).slice(0, 32).join('') })} />
                </div>
                <Btn primary onClick={saveName}>
                  {t('settings.accounts.save')}
                </Btn>
                <Btn onClick={() => setEditName(null)}>{st('#Button_Cancel', 'Cancel')}</Btn>
              </Field>
            );
          return (
            <Field key={a.id} label={label} description={`${status} · ${counts}${linkLine}`}>
              {a.needsSignIn || !a.active ? <Btn onClick={main}>{a.needsSignIn ? t('settings.accounts.sign_in_again') : t('settings.accounts.switch')}</Btn> : null}
              <Btn onClick={() => void linkToSteam(a, steamIds)}>{t('settings.accounts.link')}</Btn>
              {linkedTo.length ? <Btn onClick={() => linkedTo.forEach((sid) => void call('accounts.steamLink', { steamId: sid, id: null }))}>{t('settings.accounts.unlink')}</Btn> : null}
              <Btn onClick={() => call('accounts.remove', { id: a.id })}>{t('settings.accounts.sign_out')}</Btn>
            </Field>
          );
        })}
        {waiting ? (
          // The add under way, like a profile of its own: it becomes the account once signed in;
          // Cancel (or leaving Epic's sign-in) puts the account you were using back.
          <ButtonRow label={<span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>{h(Spinner, { size: 16 })}{login && login.state === 'signing-in' ? t('settings.login.signing_in') : t('settings.accounts.adding')}</span>} description={endsOnce(t('settings.accounts.waiting_note', { name: (accounts.find((a) => a.active) || ({} as any)).displayName || t('settings.accounts.waiting_fallback') }), (accounts.find((a) => a.active) || ({} as any)).displayName)} onClick={() => void call('accounts.loginCancel')}>
            {st('#Button_Cancel', 'Cancel')}
          </ButtonRow>
        ) : null}
        <ButtonRow label={accounts.length ? t('settings.accounts.add_another') : t('settings.accounts.none_yet')} description={(!waiting && loginLine) || t('settings.accounts.add_note')} disabled={!!busy} onClick={() => signIn(accounts.length > 0)}>
          {accounts.length > 0 ? t('settings.accounts.add_button') : t('settings.accounts.sign_in_button')}
        </ButtonRow>
        {launcherLogin && (
          <ButtonRow label={t('settings.accounts.launcher_label')} description={t('settings.accounts.launcher_note')} disabled={!!busy} onClick={() => call('accounts.importLauncher')}>
            {t('settings.accounts.launcher_button')}
          </ButtonRow>
        )}
      </div>

      <div style={S.section}>
        <h2 style={S.heading}>{st('#Settings', 'Settings')}</h2>

        {/* the account pills in the title bar and Big Picture's header (user, 2026-12-15: "it has to be like
            a drag and drop, nice looking in the settings, with ticks that look nice") */}
        <div style={S.group}>{t('settings.pills.group')}</div>
        <PillOrder />
        <ToggleRow
          label={t('settings.balance.label')}
          description={t('settings.balance.note')}
          checked={s.epicShowBalance !== false}
          onChange={(v) => void set('epicShowBalance', v)}
        />

        <div style={S.group}>{t('settings.playing.group')}</div>
        <ToggleRow
          label={t('settings.playing.ask_account.label')}
          description={t('settings.playing.ask_account.note')}
          checked={s.askAccountOnLaunch !== false}
          onChange={(v) => void set('askAccountOnLaunch', v).then(() => setAskAccountOnLaunch(v))}
        />
        <ToggleRow
          label={t('settings.playing.cloud.label')}
          description={t('settings.playing.cloud.note')}
          checked={s.cloudSync !== false}
          onChange={(v) => void set('cloudSync', v)}
        />

        <div style={S.group}>{t('settings.friends.group')}</div>
        <ToggleRow
          label={t('settings.friends.spacewar.label')}
          description={t('settings.friends.spacewar.note')}
          checked={s.steamAsSpacewar !== false}
          onChange={(v) => void set('steamAsSpacewar', v)}
        />
        <ToggleRow
          label={t('settings.friends.in_steam.label')}
          description={t('settings.friends.in_steam.note')}
          checked={s.showInSteamOnEpic !== false}
          onChange={(v) => void set('showInSteamOnEpic', v)}
        />
        <ToggleRow
          label={t('settings.friends.steam_game.label')}
          description={t('settings.friends.steam_game.note')}
          checked={s.showSteamGameOnEpic !== false}
          onChange={(v) => void set('showSteamGameOnEpic', v)}
        />
        <ToggleRow
          label={t('settings.friends.avatar.label')}
          description={t('settings.friends.avatar.note')}
          checked={s.epicAvatar !== false}
          onChange={(v) => void set('epicAvatar', v).then(() => call('library.refresh'))}
        />

        <div style={S.group}>{t('settings.artwork.group')}</div>
        {/* weener's SteamGridDB relay is used by default; your own key only when you choose it
            (user, 2026-12-15: "keep the thing in the settings to bypass the relay") */}
        <ToggleRow
          label={t('settings.artwork.own_key.label')}
          description={t('settings.artwork.own_key.note')}
          checked={s.sgdbOwnKey === true}
          onChange={(v) => void set('sgdbOwnKey', v).then(() => call('art.refreshAll'))}
        />
        {s.sgdbOwnKey === true ? (
          <ButtonRow label="SteamGridDB" description={saved || t('settings.artwork.get_key_note')} onClick={() => sgdbSetup()}>
            {t('settings.artwork.get_key_button')}
          </ButtonRow>
        ) : null}
        {s.sgdbOwnKey === true && sgdbName !== null ? (
          // No SteamGridDB account yet (user, 2026-12-12: "show a text box with the desired username")
          <Field below label={t('settings.artwork.username_label')} description={sgdbNameMsg || t('settings.artwork.username_note')}>
            <div style={{ flex: '1 1 auto', minWidth: 0 }}>
              <TextInput value={sgdbName} placeholder={t('settings.artwork.username_placeholder')} onChange={(v) => (setSgdbName(v), setSgdbNameMsg(''))} />
            </div>
            <Btn primary disabled={!sgdbName.trim()} onClick={() => sgdbSetup(sgdbName.trim())}>
              {t('settings.artwork.create_account')}
            </Btn>
          </Field>
        ) : null}
        {s.sgdbOwnKey === true ? (
        <Field below label={t('settings.artwork.api_key_label')} description={t('settings.artwork.api_key_note')}>
          <div style={{ flex: '1 1 auto', minWidth: 0 }}>
            <TextInput password value={key} placeholder={t('settings.artwork.api_key_placeholder')} onChange={(v) => (setKey(v), setSaved(''))} />
          </div>
          <Btn onClick={() => void set('steamGridDbKey', key.trim()).then(() => (setSaved(t('settings.artwork.saved')), call('art.refreshAll')))}>
            {t('settings.accounts.save')}
          </Btn>
        </Field>
        ) : null}

        <div style={S.group}>{t('settings.creator.group')}</div>
        <CreatorSettings />

        <div style={S.group}>{t('settings.privacy.group')}</div>
        <ToggleRow
          label={t('settings.privacy.stats.label')}
          description={t('settings.privacy.stats.note')}
          checked={s.shareStats !== false}
          onChange={(v) => void set('shareStats', v)}
        />

        <div style={S.group}>{st('#Settings_Updates_Header', 'Updates')}</div>
        <Field label={st('#Settings_Updates_Header', 'Updates')} description={t('settings.downloads.note')} focusable={false} />
      </div>

      <div style={S.section}>
        <h2 style={S.heading}>{st('#Settings_Page_Library', 'Library')}</h2>
        <ToggleRow
          label={t('settings.library.hide_non_steam.label')}
          description={t('settings.library.hide_non_steam.note')}
          checked={s.hideEpicInNonSteam !== false}
          onChange={(v) => void set('hideEpicInNonSteam', v)}
        />
        <ToggleRow
          label={t('settings.library.restart_only.label')}
          description={t('settings.library.restart_only.note')}
          checked={s.hideRestartWhenNotNeeded !== false}
          onChange={(v) => void set('hideRestartWhenNotNeeded', v)}
        />
        <ButtonRow label={refreshing ? t('settings.library.updating') : tn('settings.library.counts', games.length, { installed: formatNumber(installed) })} disabled={refreshing || accounts.length === 0} onClick={() => call('library.refresh')}>
          {t('settings.library.refresh')}
        </ButtonRow>
        <ButtonRow label={t('settings.library.guide_label')} description={t('settings.library.guide_note')} onClick={() => openGuide(true)}>
          {st('#Generic_Open', 'Open')}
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
    title: t('settings.link.title', { name: a.displayName }),
    subtitle: endsOnce(t('settings.link.subtitle', { name: a.displayName }), a.displayName),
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
  return { id: String((w.App && w.App.m_CurrentUser && w.App.m_CurrentUser.strSteamID) || ''), name: name || t('settings.link.this_account') };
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
        <ButtonRow label={st('#Settings_System_Advanced_Header', 'Advanced')} description={t('settings.advanced.note')} onClick={() => setShown(true)}>
          {t('settings.advanced.show')}
        </ButtonRow>
      </div>
    );
  const when = info && info.at ? formatDate(Number(info.at) * 1000, { year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: 'numeric', second: 'numeric' }) : '';
  const undo = () =>
    openModal({
      title: t('settings.advanced.undo_label'),
      description: t('settings.advanced.undo_dialog'),
      okText: t('settings.advanced.undo_ok'),
      onOK: () =>
        void call('launcher.undoImport', {}, 120000)
          .then((r: any) => (setMsg(r.moves ? tn('settings.advanced.undo_moving', Number(r.moves)) : t('settings.advanced.undo_done')), setInfo({ canUndo: false })))
          .catch((e: any) => setMsg(String((e && e.message) || e))),
    });
  return (
    <div style={S.section}>
      <h2 style={S.heading}>{st('#Settings_System_Advanced_Header', 'Advanced')}</h2>
      <ButtonRow
        label={t('settings.advanced.undo_label')}
        description={msg || (info && info.canUndo ? tn('settings.advanced.undo_info', Number(info.games), { when }) : t('settings.advanced.undo_none'))}
        disabled={!info || !info.canUndo}
        onClick={undo}
      >
        {t('settings.advanced.undo_button')}
      </ButtonRow>
      {/* user, 2026-12-14: "add an option in advanced settings in weener to upgrade to all users tho which
          will prompt this": the installer's "everyone on this pc", Windows' administrator prompt */}
      <ButtonRow
        label={t('settings.advanced.everyone_label')}
        description={
          everyoneMsg ||
          (everyone && everyone.everyone
            ? t('settings.advanced.everyone_done')
            : everyone && !everyone.available
              ? t('settings.advanced.everyone_unavailable')
              : t('settings.advanced.everyone_note'))
        }
        disabled={!everyone || everyone.everyone || !everyone.available}
        onClick={() => {
          setEveryoneMsg(t('settings.advanced.everyone_asking'));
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
              setEveryoneMsg(t('settings.advanced.everyone_failed'));
            })
            .catch((e: any) => setEveryoneMsg(String((e && e.message) || e)));
        }}
      >
        {t('settings.advanced.everyone_button')}
      </ButtonRow>
      {/* user, 2026-12-13: "in advanced options add a uninstall option", "with a confirm, saying that this
          will delete weener and you will no longer have updating for your egs/third party games" */}
      <ButtonRow
        label={t('settings.advanced.uninstall_label')}
        description={uninstallMsg || (canUninstall === false ? t('settings.advanced.uninstall_missing') : t('settings.advanced.uninstall_note'))}
        disabled={!canUninstall}
        onClick={() =>
          openModal({
            title: t('settings.advanced.uninstall_title'),
            description: t('settings.advanced.uninstall_dialog'),
            okText: st('#UninstallDialog_Uninstall', 'Uninstall'),
            onOK: () =>
              void call('weener.uninstall', {}, 60000)
                .then(() => setUninstallMsg(t('settings.advanced.uninstall_open')))
                .catch((e: any) => setUninstallMsg(String((e && e.message) || e))),
          })
        }
      >
        {t('settings.advanced.uninstall_button')}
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
      setNote(t('settings.creator.applying'));
      call('sac.apply', { code: c.trim() })
        .then((r: any) => setNote(t('settings.creator.applied_to', { creator: r.creator })))
        .catch((e: any) => setNote(String((e && e.message) || e)));
    } else setNote('');
  };
  return (
    <div>
      <div style={{ ...S.muted, fontSize: 13, margin: '4px 0 8px' }}>{t('settings.creator.intro')}</div>
      <Field below label={t('settings.creator.code_label')}>
        <div style={{ flex: '1 1 auto', minWidth: 0 }}>
          <TextInput value={code} placeholder={t('settings.creator.code_placeholder')} onChange={setCode} />
        </div>
        <Btn disabled={!code.trim()} onClick={() => (setAuto(true), save(code, true))}>
          {t('settings.creator.apply')}
        </Btn>
        {/* weener's own code, in one click (user, 2026-12-09). */}
        <Btn onClick={() => (setCode(DEFAULT_CREATOR_CODE), setAuto(true), save(DEFAULT_CREATOR_CODE, true))}>{t('settings.creator.support_weener')}</Btn>
        {auto ? <Btn onClick={() => (setAuto(false), save(code, false))}>{t('settings.creator.stop')}</Btn> : null}
      </Field>
      <Field label={note || (auto ? t('settings.creator.applied_auto', { code }) : t('settings.creator.not_auto'))} description={t('settings.creator.ad')} focusable={false} />
      <Field label={t('settings.creator.other_ways')}>
        <Btn onClick={() => openInSteamBrowser(KOFI_URL)}>{t('settings.creator.kofi')}</Btn>
        <Btn onClick={() => openInSteamBrowser(SUPPORT_URL)}>{t('settings.creator.support_page')}</Btn>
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
/** Steam's "Up to date: last checked %1$s" with the time filled in, in Steam's language. */
function upToDate(at: number): string {
  return st('#Settings_Updates_UpToDate', 'Up to date: last checked %1$s').replace('%1$s', ago(at));
}

/** "5 minutes ago", for Steam's "Up to date: last checked %1$s". */
function ago(at: number): string {
  const s = Math.round(Date.now() / 1000 - at);
  const f = new Intl.RelativeTimeFormat(language().locale, { numeric: 'auto' });
  if (s < 60) return t('settings.updates.just_now');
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
  const when = (at: number) => formatDate(at * 1000, { dateStyle: 'medium', timeStyle: 'short' });
  if (!s) return null;
  const title = props.steam ? t('settings.updates.steam_title') : st('#Settings_Updates_Header', 'Updates');
  const Row = props.steam ? SteamUpdateRow : ButtonRow;
  if (!s.enabled) return <Field label={title} description={t('settings.updates.off')} />;
  // a developer install checks too, but only tells: it's updated by reinstalling
  if (s.dev) {
    const l = s.lastCheck;
    const text = s.checking
      ? t('settings.updates.checking')
      : s.available
        ? t('settings.updates.dev_available', { label: s.available.label })
        : l && !l.error
          ? props.steam
            ? t('settings.updates.dev_up_to_date_steam', { status: upToDate(l.at) })
            : t('settings.updates.dev_up_to_date', { when: when(l.at) })
          : l && l.error
            ? t('settings.updates.dev_error')
            : t('settings.updates.dev_idle');
    return (
      <Row label={title} description={text} disabled={!!s.checking} onClick={() => void check()}>
        {st('#Settings_Updates_CheckForUpdates', 'Check For Updates')}
      </Row>
    );
  }
  if (s.staged)
    return (
      <Row label={t('settings.updates.ready', { label: s.staged.label })} description={t('settings.updates.ready_note')} onClick={() => void restartSteam()}>
        {st('#RestartSteam', 'Restart Steam')}
      </Row>
    );
  if (props.steam) {
    const l = s.lastCheck;
    const text = s.checking ? t('settings.updates.checking') : l && l.error ? t('settings.updates.steam_error') : l ? upToDate(l.at) : `weener ${s.label}`;
    return (
      <Row label={title} description={text} disabled={!!s.checking} onClick={() => void check()}>
        {st('#Settings_Updates_CheckForUpdates', 'Check For Updates')}
      </Row>
    );
  }
  const last = s.lastCheck;
  const line = s.checking
    ? t('settings.updates.checking')
    : last && last.error
      ? t('settings.updates.error', { error: last.error })
      : last
        ? t('settings.updates.up_to_date', { when: when(last.at) })
        : t('settings.updates.idle');
  return (
    <ButtonRow label={st('#Settings_Updates_Header', 'Updates')} description={asked || last ? line : t('settings.updates.first_note')} disabled={!!s.checking} onClick={() => void check()}>
      {t('settings.updates.check_button')}
    </ButtonRow>
  );
}

/**
 * Feedback to the developer's private page (user, 2026-12-16: "under updates can you add a feedback button
 * that sends feedback directly to me in the stats.cantv.us/admin page, people are able to attach their steam
 * logs, screenshots, etc"): a row under Updates that opens the form in place (also in Big Picture). epicd
 * cleans the logs and sends it (feedback.rs); nothing goes until Send.
 */
function Feedback() {
  const [open, setOpen] = useState(false);
  const [message, setMessage] = useState('');
  const [contact, setContact] = useState('');
  const [weenerLogs, setWeenerLogs] = useState(true);
  const [steamLogs, setSteamLogs] = useState(true);
  const [shots, setShots] = useState(false);
  const [files, setFiles] = useState<string[]>([]);
  const [state, setState] = useState<{ sending?: boolean; sent?: boolean; error?: string }>({});
  if (!open)
    return (
      <ButtonRow label={t('settings.feedback.label')} description={state.sent ? t('settings.feedback.sent') : t('settings.feedback.description')} onClick={() => (setOpen(true), setState({}))}>
        {t('settings.feedback.button')}
      </ButtonRow>
    );
  const desktop = !bigPictureOnScreen();
  const addFile = async () => {
    try {
      const path: string = await (window as any).SteamClient.System.OpenFileDialog({ strTitle: t('settings.feedback.pickTitle'), bChooseDirectory: false });
      if (path && !files.includes(path)) setFiles([...files, path].slice(0, 6));
    } catch {}
  };
  const send = async () => {
    setState({ sending: true });
    let acct = '';
    try {
      acct = String(BigInt((window as any).App.m_CurrentUser.strSteamID) - 76561197960265728n);
    } catch {}
    try {
      await call('feedback.send', { message, contact, weenerLogs, steamLogs, screenshots: shots ? 3 : 0, steamAccount: acct, files }, 180000);
      setMessage('');
      setFiles([]);
      setOpen(false);
      setState({ sent: true });
    } catch (e: any) {
      setState({ error: epicdMessage(e) || String((e && e.message) || e) });
    }
  };
  return (
    <Group>
      <Field label={t('settings.feedback.title')} description={t('settings.feedback.privacy')} />
      <TextInput label={t('settings.feedback.message')} value={message} onChange={setMessage} spellCheck />
      <TextInput label={t('settings.feedback.contact')} value={contact} onChange={setContact} />
      <Tick checked={weenerLogs} label={t('settings.feedback.weenerLogs')} onChange={setWeenerLogs} />
      <Tick checked={steamLogs} label={t('settings.feedback.steamLogs')} onChange={setSteamLogs} />
      <Tick checked={shots} label={t('settings.feedback.screenshots')} onChange={setShots} />
      {files.map((f) => (
        <ButtonRow key={f} label={f.split(/[\\/]/).pop() || f} description={f} onClick={() => setFiles(files.filter((x) => x !== f))}>
          {t('settings.feedback.remove')}
        </ButtonRow>
      ))}
      {/* (Steam's file picker can't be used with a controller: not in Big Picture) */}
      {desktop ? (
        <ButtonRow label="" onClick={() => void addFile()}>
          {t('settings.feedback.addFile')}
        </ButtonRow>
      ) : null}
      <ButtonRow label={state.error || ''} disabled={!!state.sending || !message.trim()} onClick={() => void send()}>
        {state.sending ? t('settings.feedback.sending') : t('settings.feedback.send')}
      </ButtonRow>
    </Group>
  );
}

function About() {
  return (
    <div style={{ ...S.section, marginBottom: 48 }}>
      <h2 style={S.heading}>{t('settings.about.heading')}</h2>
      <ButtonRow label={t('settings.about.by', { url: CREDIT_URL })} description={t('settings.about.version', { version: VERSION_LABEL })} onClick={() => openInSteamBrowser(CREDIT_URL)}>
        {t('settings.about.visit')}
      </ButtonRow>
      <Field
        label={t('settings.about.licence_label')}
        description={t('settings.about.licence_note')}
      >
        <Btn onClick={() => openInSteamBrowser('https://www.gnu.org/licenses/gpl-3.0.html')}>{t('settings.about.licence_button')}</Btn>
        {SOURCE_URL ? <Btn onClick={() => openInSteamBrowser(SOURCE_URL)}>{t('settings.about.source')}</Btn> : null}
      </Field>
    </div>
  );
}

/** Steam's settings controls as weener's pages use them (also the Free games page). */
export { Group, Field, ToggleRow, Btn, ButtonRow };
