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

import { h, useEffect, useState } from '../h';
import { openModal } from '../patches/epicAccount';
import { VERSION_LABEL } from '../version';
import { call, on } from '../ipc';
import { loginStatus, onLoginStatus, startEpicSignIn } from '../epic/login';
import { suggestedSgdbUsername } from '../epic/state';
import { Spinner } from '../epic/spinner';
import { openEpicAccountChooser } from '../epic/accountChooser';
import { EpicAvatar } from '../epic/avatars';
import { setAskAccountOnLaunch } from '../epic/installs';
import { DEFAULT_CREATOR_CODE, KOFI_URL, SUPPORT_URL, openGuide } from './Onboarding';
import { openInSteamBrowser } from '../steam/router';
import { loadWeenerUpdate, restartSteam } from '../steam/restart';
import { SETTINGS_BUTTON_FALLBACK, checkSettingsButtonClass, loadSettingsParts, onSettingsButtonClass, settingsButtonClass, settingsParts, settingsPartsComplete } from '../steam/settingsParts';

interface Account {
  id: string;
  displayName: string;
  needsSignIn?: boolean;
  active: boolean;
}
interface Library {
  games: any[];
  updatedAt: number;
}
interface Settings {
  cloudSync?: boolean;
  steamGridDbKey?: string;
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
function Group(props: { row?: boolean; style?: any; children?: any }) {
  const P = settingsParts().Focusable;
  const style = props.row ? { display: 'flex', alignItems: 'center', gap: 8, ...props.style } : props.style;
  if (P) return h(P, { 'flow-children': props.row ? 'row' : 'column', style, children: props.children });
  return <div style={style}>{props.children}</div>;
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
      on('library.error', () => setRefreshing(false)),
    ];
    return () => offs.forEach((off: any) => typeof off === 'function' && off());
  }, []);

  const set = (k: keyof Settings, v: any) => {
    setS((prev) => ({ ...prev, [k]: v }));
    return call('settings.set', { key: k, value: v });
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
          const label = (
            <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
              <EpicAvatar account={a} size={40} />
              <span style={{ color: a.active ? '#57cbde' : undefined }}>{a.displayName}</span>
            </div>
          );
          const main = () => (a.needsSignIn ? signIn(false) : a.active ? call('accounts.remove', { id: a.id }) : call('accounts.setActive', { id: a.id }, 120000));
          // Steam accounts this Epic account is linked to (user, 2026-12-09): shown on its row.
          const links = s.steamLinks || {};
          const linkedTo = Object.keys(links).filter((sid) => links[sid] === a.id);
          const linkLine = linkedTo.length ? ` · Linked to ${linkedTo.map((sid) => steamNames[sid] || 'a Steam account').join(', ')}` : '';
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
          <ButtonRow label="Use the Epic Games Launcher's account" description="Takes over its sign-in, so the launcher will ask you to sign in again." disabled={!!busy} onClick={() => call('accounts.importLauncher')}>
            Use its account
          </ButtonRow>
        )}
      </div>

      <div style={S.section}>
        <h2 style={S.heading}>Settings</h2>

        <div style={S.group}>Playing</div>
        <ToggleRow
          label="Choose the Epic account when launching"
          description="When two or more of your signed-in Epic accounts own a game, Play asks which account to use (Steam's Change account window) and switches to it."
          checked={s.askAccountOnLaunch !== false}
          onChange={(v) => void set('askAccountOnLaunch', v).then(() => setAskAccountOnLaunch(v))}
        />
        <ToggleRow
          label="Sync Epic cloud saves"
          description="Newer saves come down before a game starts and go up after it closes, like Steam Cloud. Each game can turn this off in Properties → General."
          checked={s.cloudSync !== false}
          onChange={(v) => void set('cloudSync', v)}
        />

        <div style={S.group}>Friends & status</div>
        <ToggleRow
          label="Show Steam friends that I'm in game"
          description="While an Epic game runs, Steam shows you playing Spacewar (Valve's test app), like Plutonium does, so Steam friends see you in game and get Steam's notification."
          checked={s.steamAsSpacewar !== false}
          onChange={(v) => void set('steamAsSpacewar', v)}
        />
        <ToggleRow
          label="Show that I'm in Steam"
          description='Your Epic friends see "Online - In Steam" while Steam is open. Off: just Online or Away.'
          checked={s.showInSteamOnEpic !== false}
          onChange={(v) => void set('showInSteamOnEpic', v)}
        />
        <ToggleRow
          label="Show my Steam game on Epic"
          description='While you play a game in Steam, your Epic friends see "Playing <game> on Steam" instead of "In Steam". Epic games keep their own status.'
          checked={s.showSteamGameOnEpic !== false}
          onChange={(v) => void set('showSteamGameOnEpic', v)}
        />
        <ToggleRow
          label="Use my Epic account avatar"
          description="Off: your picture is the Fortnite outfit you last wore. On: weener reads the avatar picked in your Epic account, which only Fortnite's own app may read, so weener briefly signs in as Fortnite's app and signs that session out right away. Epic doesn't allow other apps to do this; use it at your own risk."
          checked={s.epicAvatar !== false}
          onChange={(v) => void set('epicAvatar', v).then(() => call('library.refresh'))}
        />

        <div style={S.group}>Artwork</div>
        <ButtonRow
          label="SteamGridDB"
          description={saved || "Needed for the pictures of some Epic games and games from other stores that aren't on Steam: their covers, heroes, logos and icons. Without a key they only get Epic's store art. Art you set yourself is never replaced."}
          onClick={() => sgdbSetup()}
        >
          Get my key
        </ButtonRow>
        {sgdbName !== null ? (
          // No SteamGridDB account yet (user, 2026-12-12: "show a text box with the desired username")
          <Field below label="Pick a SteamGridDB username" description={sgdbNameMsg || "You don't have a SteamGridDB account yet. weener creates it with your Steam sign-in, then sets up your key."}>
            <div style={{ flex: '1 1 auto', minWidth: 0 }}>
              <TextInput value={sgdbName} placeholder="Username" onChange={(v) => (setSgdbName(v), setSgdbNameMsg(''))} />
            </div>
            <Btn primary disabled={!sgdbName.trim()} onClick={() => sgdbSetup(sgdbName.trim())}>
              Create account
            </Btn>
          </Field>
        ) : null}
        <Field below label="SteamGridDB API key" description="Or paste your own key (steamgriddb.com → Preferences → API).">
          <div style={{ flex: '1 1 auto', minWidth: 0 }}>
            <TextInput password value={key} placeholder="API key" onChange={(v) => (setKey(v), setSaved(''))} />
          </div>
          <Btn onClick={() => void set('steamGridDbKey', key.trim()).then(() => (setSaved('Saved. Art updates with the next library sync.'), call('art.refreshAll')))}>
            Save
          </Btn>
        </Field>

        <div style={S.group}>Support a creator</div>
        <CreatorSettings />

        <div style={S.group}>Privacy</div>
        <ToggleRow
          label="Share usage stats"
          description="Counts how many people use weener and which Epic games they play through it, for weener's public stats page (stats.cantv.us). Every 5 minutes: a random id that changes every day, weener's version, the Epic game running, and Epic's proof that you're signed in, so only real players count, each account once. The stats service sees your Epic account id and name when it checks the proof and keeps only a scrambled fingerprint, never the id or name. Turning it off sends one last message saying so (only weener's version: no id, no account), then nothing. Crash reports: when weener doesn't start or a game launch fails, it asks whether to send one; while it's on, errors after weener has started are sent without asking. A report has the error and weener's last log lines, with account ids, your Windows user name and e-mail addresses masked and lines naming people left out."
          checked={s.shareStats !== false}
          onChange={(v) => void set('shareStats', v)}
        />

        <div style={S.group}>Updates</div>
        <Field label="Updates" description={'Epic games update on Steam\'s schedule (Steam Settings → Downloads) and show in Steam\'s Downloads page. A game set to "Wait until I launch the game" in its Properties updates when you play it.'} focusable={false} />
      </div>

      <div style={S.section}>
        <h2 style={S.heading}>Library</h2>
        <ToggleRow
          label="Hide Epic games from the Non-Steam tab"
          description="Big Picture's library has an Epic Games tab, so the Non-Steam tab lists your other non-Steam games only. Only while weener runs: without it, Epic games are under Non-Steam as usual."
          checked={s.hideEpicInNonSteam !== false}
          onChange={(v) => void set('hideEpicInNonSteam', v)}
        />
        <ToggleRow
          label="Hide the Restart Steam button when no restart is needed"
          description="The button left of Steam's announcements turns orange when Steam needs a restart to finish syncing your game libraries. With this on, it only shows then."
          checked={s.hideRestartWhenNotNeeded !== false}
          onChange={(v) => void set('hideRestartWhenNotNeeded', v)}
        />
        <ButtonRow label={refreshing ? 'Updating your Epic library…' : `${games.length} Epic ${games.length === 1 ? 'game' : 'games'} · ${installed} installed`} disabled={refreshing || accounts.length === 0} onClick={() => call('library.refresh')}>
          Refresh
        </ButtonRow>
        <ButtonRow label="Setup guide" description="Import the Epic Games Launcher's games, accounts, SteamGridDB, creator code." onClick={() => openGuide(true)}>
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
            ? "weener is installed for everyone on this PC: weener and your Epic games are in Windows' Installed apps for every user, like Steam."
            : everyone && !everyone.available
              ? "weener's installer isn't in this install: run weener's setup and pick \u201ceveryone on this pc\u201d."
              : "weener is installed for you only. For everyone, weener and your Epic games are listed in Windows' Installed apps for every user of this PC, like Steam. Windows asks for administrator rights.")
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
    <ButtonRow label="Updates" description={asked || last ? line : 'weener checks when Steam starts, every 6 hours, and when Steam checks for its own updates. Updates are put in place when Steam starts.'} disabled={!!s.checking} onClick={() => void check()}>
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
