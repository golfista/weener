// Steam Settings → Free games (alpha0.11.00; CLAUDE.md 2.12; user, 2026-12-13: "this will be a tab under
// weener settings"): weener claims Epic's giveaways for every signed-in Epic account and Steam's
// free-to-keep games (epicd/src/freegames.rs), on by default, only while the PC is idle. Built from
// Steam's own settings controls like weener's page (WeenerPage's Field / ToggleRow / ButtonRow / Btn), so
// it looks like Steam's pages and a controller reaches everything in Big Picture.
//
// Layout (user, 2026-12-13: "improve the free games page"): what weener is doing now and anything that
// needs the person at the top; then each free game with its art, time left and every account's state on
// one row (its actions on that row); what's coming; the per-account switches; and the hider with every
// scored game's score and where it came from.

import { h, useEffect, useState } from '../h';
import { call, on } from '../ipc';
import { openInSteamBrowser } from '../steam/router';
import { Btn, ButtonRow, Field, ToggleRow } from './WeenerPage';
import { hiddenByWeener, unhideFree } from '../epic/freeHider';
import { hiddenUnplayed, unhideUnplayed } from '../epic/unplayedHider';
import { epicGameByName } from '../epic/state';

type Result = { title: string; state: 'claimed' | 'owned' | 'needsYou' | 'unavailable' | 'failed'; detail?: string; at: number };
type Account = { id: string; name: string; on: boolean; active?: boolean; results?: Record<string, Result> };
type Status = {
  enabled: boolean;
  steamOn: boolean;
  accounts: Account[];
  steam?: Record<string, Result>;
  running: boolean;
  waiting: string | null;
  doing?: string | null;
  lastCheck?: number;
  nextCheck?: number;
  hiderNeeds?: string[];
  /** The claimer add-on (epicd/src/addon.rs): off, downloading, starting, running or error. */
  addon?: { state: string; version?: string | null; error?: string | null };
};
type EpicFree = { ns: string; id: string; title: string; slug: string | null; page: string; start: number; end: number; upcoming: boolean; originalPrice?: number; currency?: string; image?: string | null };
type SteamFree = { appid: number; title: string; link: string; originalPrice?: string | null };
type Scored = { appName: string; title?: string; score?: number | null; evidence?: number; verdict: 'hide' | 'keep' | 'unknown'; signals?: Array<{ source?: string; what?: string; score?: number; weight?: number }> };

// Steam's page colours (as WeenerPage's).
const S = {
  section: { marginTop: 24 },
  heading: { fontSize: 14, letterSpacing: '2px', color: '#c3cbd6', fontWeight: 500, margin: '0 0 10px', textTransform: 'uppercase' },
  muted: { color: '#8b929a', fontSize: 13 },
  art: { width: 150, height: 84, objectFit: 'cover', flexShrink: 0, background: '#0e141b', borderRadius: 2 },
  card: { display: 'flex', gap: 14, alignItems: 'flex-start', marginTop: 4 },
  ok: '#59bf40',
  warn: '#e4a13a',
  bad: '#c15755',
} as const;

/** epicd's "needs you" detail for an account without a kept store sign-in (freegames.rs SIGN_IN). */
const SIGN_IN = 'sign in to the Epic Games Store';
const EPIC_WEB_LOGIN = 'https://www.epicgames.com/id/login?redirectUrl=' + encodeURIComponent('https://store.epicgames.com/en-US/');
const epicPage = (g: EpicFree) => `https://store.epicgames.com/en-US/${g.page}/${g.slug}`;

/**
 * A claim that needs the person (a captcha, an age gate): that account becomes the active one and the
 * game's store page opens in Steam's browser, where they finish it; "Switch back" returns to the
 * account they were on (keeping this account's session), and weener checks the game again.
 */
let finishing: { id: string; name: string; prev?: string; prevName?: string; title: string } | null = null;
const finishListeners = new Set<() => void>();
async function finishInBrowser(a: { id: string; name: string }, prev: { id: string; name: string } | undefined, g: EpicFree) {
  if (!g.slug) return;
  if (!prev || prev.id !== a.id) await call('accounts.setActive', { id: a.id }, 120000).catch(() => {});
  finishing = { id: a.id, name: a.name, prev: prev && prev.id, prevName: prev && prev.name, title: g.title };
  finishListeners.forEach((f) => f());
  openInSteamBrowser(epicPage(g));
}
async function switchBack() {
  const f = finishing;
  finishing = null;
  finishListeners.forEach((x) => x());
  if (f && f.prev && f.prev !== f.id) await call('accounts.setActive', { id: f.prev }, 120000).catch(() => {});
  // looked at again (on the next pass, once Steam's browser has left Epic's site)
  if (f) await call('free.recheck', { id: f.id }).catch(() => {});
  void call('free.claimNow');
}

/**
 * An account weener has no Epic store sign-in for: it becomes the active account (its own session, if
 * any, comes back), Epic's store sign-in opens in Steam's browser, and once the store is signed in the
 * previous account is made active again, which keeps this account's session for later claims.
 */
let storeSignInFor: string | null = null;
async function signInStoreFor(id: string, prev: string | undefined) {
  if (storeSignInFor) return;
  storeSignInFor = id;
  finishListeners.forEach((f) => f());
  try {
    await call('accounts.setActive', { id }, 120000);
    openInSteamBrowser(EPIC_WEB_LOGIN);
    const until = Date.now() + 10 * 60_000;
    while (Date.now() < until) {
      await new Promise((r) => setTimeout(r, 3000));
      const w: any = await call('accounts.webStatus').catch(() => null);
      if (w && w.signedIn) {
        if (prev && prev !== id) await call('accounts.setActive', { id: prev }, 120000).catch(() => {});
        void call('free.claimNow');
        return;
      }
    }
    if (prev && prev !== id) await call('accounts.setActive', { id: prev }, 120000).catch(() => {});
  } finally {
    storeSignInFor = null;
    finishListeners.forEach((f) => f());
  }
}

function when(ms: number): string {
  return new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
}

/** "in 3 days", "in 5 h", "12 min ago", "just now". */
function rel(ms: number, now: number): string {
  const d = ms - now;
  const a = Math.abs(d);
  if (a < 60_000) return d >= 0 ? 'in under a minute' : 'just now';
  const t = a < 3600_000 ? `${Math.round(a / 60_000)} min` : a < 48 * 3600_000 ? `${Math.round(a / 3600_000)} h` : `${Math.round(a / 86_400_000)} days`;
  return d >= 0 ? `in ${t}` : `${t} ago`;
}

function price(cents: number | undefined, currency: string | undefined): string | null {
  if (!cents || cents <= 0) return null;
  try {
    return new Intl.NumberFormat(undefined, { style: 'currency', currency: currency || 'USD' }).format(cents / 100);
  } catch {
    return `$${(cents / 100).toFixed(2)}`;
  }
}

/** Epic's CDN resizes on request (its store does the same); the giveaway art is 2560 px wide. */
function epicArt(url: string | null | undefined): string | null {
  if (!url || !/^https:\/\/cdn\d*\.epicgames\.com\//.test(url)) return null;
  return url + (url.includes('?') ? '&' : '?') + 'resize=1&w=368&h=208&quality=medium';
}

/** One account's state for a game, short, with its colour. */
function stateOf(r: Result | undefined, accountOn: boolean): { text: string; color?: string } {
  if (!r) return accountOn ? { text: 'Not claimed yet' } : { text: 'Off for this account' };
  switch (r.state) {
    case 'claimed':
      return { text: 'Claimed', color: S.ok };
    case 'owned':
      return { text: 'In library', color: S.ok };
    case 'unavailable':
      return { text: 'Not available for this account' };
    case 'needsYou':
      return { text: r.detail === SIGN_IN ? 'Needs a store sign-in' : `Needs you: ${r.detail || 'open it to finish'}`, color: S.warn };
    case 'failed':
      return { text: 'Didn’t work, weener tries again later', color: S.bad };
  }
  return { text: '' };
}

function Art(props: { src: string | null }) {
  const [broken, setBroken] = useState(false);
  if (!props.src || broken) return null;
  return <img src={props.src} style={S.art} onError={() => setBroken(true)} />;
}

/**
 * A library game's picture as Steam's library draws it (its header art, from Steam's own image store),
 * clickable: opens the game's page in Steam's library (user, 2026-12-13: "show images and make them
 * clickable, when clicking them it will redirect to the library thing"). steam://nav/games/details works
 * on the desktop and in Big Picture.
 */
function LibraryArt(props: { appName: string }) {
  const [broken, setBroken] = useState(false);
  const g = epicGameByName(props.appName);
  if (!g || !g.appId || broken) return null;
  let src: string | null = null;
  try {
    const store = (window as any).appStore;
    const ov = store && store.GetAppOverviewByAppID(g.appId);
    const urls = ov && store.GetCustomLandcapeImageURLs(ov);
    if (Array.isArray(urls) && typeof urls[0] === 'string') src = urls[0];
  } catch {}
  if (!src) return null;
  const open = () => {
    try {
      (window as any).SteamClient.URL.ExecuteSteamURL(`steam://nav/games/details/${g.appId}`);
    } catch {}
  };
  return (
    <img
      src={src}
      title="Open in your library"
      onClick={(e: any) => {
        e && e.stopPropagation && e.stopPropagation();
        open();
      }}
      onError={() => setBroken(true)}
      style={{ width: 120, height: 56, objectFit: 'cover', flexShrink: 0, borderRadius: 2, cursor: 'pointer', background: '#0e141b' }}
    />
  );
}

function epicTitle(appName: string): string | undefined {
  const g = epicGameByName(appName);
  return g ? g.title : undefined;
}

function Dot(props: { color?: string }) {
  return <span style={{ display: 'inline-block', width: 7, height: 7, borderRadius: 4, marginRight: 7, background: props.color || '#4b5563', verticalAlign: 'middle' }} />;
}

function Heading(props: { children?: any }) {
  return <h2 style={S.heading}>{props.children}</h2>;
}

export function FreeGamesPage() {
  const [st, setSt] = useState<Status | null>(null);
  const [list, setList] = useState<{ epic: EpicFree[]; steam: SteamFree[] } | null>(null);
  const [settings, setSettings] = useState<any>({});
  const [scored, setScored] = useState<Scored[]>([]);
  const [hidden, setHidden] = useState<Record<string, number>>(hiddenByWeener());
  const [showScores, setShowScores] = useState(false);
  const [unplayed, setUnplayed] = useState<Record<string, number>>(hiddenUnplayed());
  const [showUnplayed, setShowUnplayed] = useState(false);
  const [, redraw] = useState(0);
  useEffect(() => {
    const f = () => redraw((n) => n + 1);
    finishListeners.add(f);
    // relative times ("in 5 min") and what the hider did since
    const t = setInterval(() => {
      setHidden(hiddenByWeener());
      setUnplayed(hiddenUnplayed());
      f();
    }, 30_000);
    return () => {
      finishListeners.delete(f);
      clearInterval(t);
    };
  }, []);
  const load = () => {
    void call('free.status').then(setSt).catch(() => {});
    void call('settings.get').then((s: any) => setSettings(s || {})).catch(() => {});
  };
  useEffect(() => {
    load();
    void call('free.list').then(setList).catch(() => setList({ epic: [], steam: [] }));
    void call('free.hideList').then((l: any) => setScored(Array.isArray(l) ? l : [])).catch(() => {});
    let later: any = 0;
    const offs = [
      on('free.changed', (s: any) => setSt(s)),
      on('settings.changed', () => {
        load();
        // the hider applies a change a moment later
        clearTimeout(later);
        later = setTimeout(() => (setUnplayed(hiddenUnplayed()), setHidden(hiddenByWeener())), 4000);
      }),
      on('free.hideList', (l: any) => {
        if (Array.isArray(l)) setScored(l);
        // the hider applies the list a moment later
        clearTimeout(later);
        later = setTimeout(() => (setHidden(hiddenByWeener()), setUnplayed(hiddenUnplayed())), 3000);
      }),
    ];
    return () => {
      clearTimeout(later);
      offs.forEach((o) => o && o());
    };
  }, []);
  const set = async (key: string, value: any) => {
    await call('settings.set', { key, value }).catch(() => {});
    load();
  };

  const off: string[] = Array.isArray(settings.freeGamesOff) ? settings.freeGamesOff : [];
  // The claimer is an opt-in add-on, not part of weener (user, 2026-12-13): off until turned on.
  const enabled = settings.freeGamesClaimer === true;
  const addon = st?.addon;
  const addonUp = addon?.state === 'running';
  const steamOn = settings.freeGamesSteam !== false;
  const hiderOn = settings.freeGamesHideSlop !== false;
  const now = Date.now();
  const accounts = st?.accounts || [];
  const active = accounts.find((a) => a.active);
  const current = (list?.epic || []).filter((g) => g.start <= now && g.end > now);
  const upcoming = (list?.epic || []).filter((g) => g.start > now).sort((a, b) => a.start - b.start);
  const steamGames = list?.steam || [];
  const resultFor = (a: Account, g: EpicFree) => a.results && a.results[`${g.ns}:${g.id}`];
  const needsStore = accounts.filter((a) => Object.values(a.results || {}).some((r) => r.state === 'needsYou' && r.detail === SIGN_IN));

  // ---- what weener is doing ----
  let headline: string;
  if (!enabled) headline = 'The free games claimer is off';
  else if (addon && addon.state === 'downloading') headline = 'Getting the free games claimer…';
  else if (addon && addon.state === 'error') headline = `The free games claimer isn't working: ${addon.error || 'unknown error'}`;
  else if (addon && !addonUp) headline = 'Starting the free games claimer…';
  else if (st?.running) headline = st.doing || 'Claiming…';
  else if (st?.waiting) headline = `Waiting: ${st.waiting}`;
  else {
    // left to weener (not tried yet, or retried later) and left to the person (a captcha, a sign-in)
    let auto = 0;
    let you = 0;
    for (const g of current)
      for (const a of accounts) {
        const r = resultFor(a, g);
        if (off.includes(a.id) || (r && ['claimed', 'owned', 'unavailable'].includes(r.state))) continue;
        if (r && r.state === 'needsYou') you++;
        else auto++;
      }
    headline = !list
      ? 'Checking…'
      : auto
        ? `${auto} ${auto === 1 ? 'claim' : 'claims'} to go${you ? `, ${you} ${you === 1 ? 'needs' : 'need'} you` : ''}`
        : you
          ? `${you} ${you === 1 ? 'claim needs' : 'claims need'} you (below)`
          : current.length
            ? 'Every free game is claimed'
            : 'Nothing to claim right now';
  }
  const claimingNow = (!!st?.running && !/^next account/i.test(st.doing || '')) || (enabled && !addonUp);
  const times: string[] = [];
  if (st?.lastCheck) times.push(`Last checked ${rel(st.lastCheck, now)}`);
  if (enabled && !st?.running && st?.nextCheck && st.nextCheck > now) times.push(`next check ${rel(st.nextCheck, now)}`);
  const statusLine = [
    times.length ? times.join(' · ') + '.' : '',
    enabled && st?.waiting && !st.running ? 'weener claims once you stop playing and the PC is idle, or now with Claim now.' : '',
    enabled ? 'Accounts are claimed one at a time, a few minutes apart.' : '',
    enabled && addon?.version ? `Claimer add-on ${addon.version}.` : '',
  ]
    .filter(Boolean)
    .join(' ');

  // ---- the hider's numbers ----
  const counts: Record<string, number> = { hide: 0, keep: 0, unknown: 0 };
  for (const s of scored) counts[s.verdict] = (counts[s.verdict] || 0) + 1;
  const byScore = [...scored].sort((a, b) => (a.score ?? 101) - (b.score ?? 101) || String(a.title).localeCompare(String(b.title)));
  // quality.rs's signals, named (its texts are bare: "62% of 16 reviews", "3.8 / 5", "$19.99")
  const named: Record<string, string> = { steam: 'Steam ', opencritic: 'critics ', epic: 'Epic rating ', price: 'normally ' };
  const signalsText = (it: Scored | undefined) =>
    it && Array.isArray(it.signals)
      ? it.signals
          .filter((s) => s.what)
          .map((s) => (s.source === 'opencritic' ? s.what : (named[s.source || ''] || '') + s.what))
          .join(' · ')
      : '';

  const epicRow = (g: EpicFree) => {
    const was = price(g.originalPrice, g.currency);
    const needing = accounts.filter((a) => {
      const r = resultFor(a, g);
      return r && r.state === 'needsYou' && r.detail !== SIGN_IN;
    });
    return (
      <Field
        key={g.ns + g.id}
        label={g.title}
        focusable={!needing.length && !g.slug}
        description={
          <div style={S.card}>
            <Art src={epicArt(g.image)} />
            <div style={{ minWidth: 0 }}>
              <div style={S.muted}>
                Free until {when(g.end)}
              </div>
              <div style={{ ...S.muted, marginBottom: 2 }}>
                {rel(g.end, now).replace(/^in /, '')} left{was ? ` · normally ${was}` : ''}
              </div>
              {accounts.map((a) => {
                const s = stateOf(resultFor(a, g), enabled && !off.includes(a.id));
                return (
                  <div key={a.id} style={{ ...S.muted, marginTop: 3 }}>
                    <Dot color={s.color} />
                    <span style={{ color: '#c3cbd6' }}>{a.name}</span>: {s.text}
                  </div>
                );
              })}
            </div>
          </div>
        }
      >
        {needing.map((a) => (
          <Btn key={a.id} primary onClick={() => void finishInBrowser(a, active ? { id: active.id, name: active.name } : undefined, g)}>
            Finish for {a.name}
          </Btn>
        ))}
        {g.slug ? <Btn onClick={() => openInSteamBrowser(epicPage(g))}>Store page</Btn> : null}
      </Field>
    );
  };

  return (
    <div>
      <ToggleRow
        label="Claim free games automatically (add-on)"
        description="An optional add-on adds Epic's free games to every signed-in Epic account, and Steam's free-to-keep games to your Steam account, as soon as they're out. It isn't part of weener's open source: turning this on downloads it from weener's server, and weener runs it only with weener's signature. It waits while you play or the PC is busy, and leaves a captcha or an age check to you. Only free orders are completed; payment details are never touched."
        checked={enabled}
        onChange={(v) => void set('freeGamesClaimer', v)}
      />
      <Field label={headline} description={statusLine || undefined}>
        {/* usable while a pass waits between accounts: the rest of the pass then skips the idle check */}
        {enabled ? (
          <Btn primary={!claimingNow} disabled={claimingNow} onClick={() => void call('free.claimNow')}>
            {!addonUp ? 'Claim now' : claimingNow ? 'Claiming…' : 'Claim now'}
          </Btn>
        ) : null}
      </Field>
      {finishing ? (
        <ButtonRow
          key="finishing"
          label={`Finishing ${finishing.title} as ${finishing.name}`}
          description={finishing.prevName ? `When you're done in Steam's browser, switch back to ${finishing.prevName}; weener checks the game again.` : "When you're done in Steam's browser, weener checks the game again."}
          onClick={() => void switchBack()}
        >
          {finishing.prevName ? `Switch back to ${finishing.prevName}` : 'Done'}
        </ButtonRow>
      ) : null}
      {needsStore.map((a) => (
        <ButtonRow
          key={'si' + a.id}
          label={`${a.name} needs one sign-in to the Epic Games Store`}
          description="weener switches to this account, opens Epic's store sign-in, and switches back once you're signed in. After that it claims for this account by itself."
          disabled={storeSignInFor === a.id}
          onClick={() => void signInStoreFor(a.id, active && active.id)}
        >
          {storeSignInFor === a.id ? 'Waiting for the sign-in…' : `Sign in for ${a.name}`}
        </ButtonRow>
      ))}

      <div style={S.section}>
        <Heading>Free now</Heading>
        {!list ? <Field label="Loading the giveaways…" focusable /> : null}
        {list && !current.length && !steamGames.length ? <Field label="Nothing is free right now" description={upcoming.length ? `The next giveaway starts ${rel(upcoming[0].start, now)}.` : undefined} focusable /> : null}
        {current.map(epicRow)}
        {steamGames.map((g) => {
          const s = steamOn ? stateOf(st?.steam && st.steam[String(g.appid)], enabled) : { text: 'Off for Steam', color: undefined };
          return (
            <Field
              key={'s' + g.appid}
              label={g.title}
              description={
                <div style={S.card}>
                  <Art src={`https://cdn.akamai.steamstatic.com/steam/apps/${g.appid}/header.jpg`} />
                  <div>
                    <div style={S.muted}>Steam · free to keep{g.originalPrice ? ` · normally ${g.originalPrice}` : ''}</div>
                    <div style={{ ...S.muted, marginTop: 3 }}>
                      <Dot color={s.color} />
                      {s.text}
                    </div>
                  </div>
                </div>
              }
            >
              <Btn onClick={() => /^https:\/\/store\.steampowered\.com\//.test(g.link) && openInSteamBrowser(g.link)}>Store page</Btn>
            </Field>
          );
        })}
      </div>

      {upcoming.length ? (
        <div style={S.section}>
          <Heading>Coming up</Heading>
          {upcoming.map((g) => (
            <Field
              key={g.ns + g.id}
              label={g.title}
              description={
                <div style={S.card}>
                  <Art src={epicArt(g.image)} />
                  <div style={S.muted}>
                    Free from {when(g.start)} ({rel(g.start, now)}) to {when(g.end)}
                    {enabled ? <div style={{ marginTop: 3 }}>weener claims it once it starts.</div> : null}
                  </div>
                </div>
              }
              focusable
            />
          ))}
        </div>
      ) : null}

      {enabled ? (
        <div style={S.section}>
          <Heading>Accounts</Heading>
          {accounts.map((a) => (
            <ToggleRow
              key={a.id}
              label={`Claim for ${a.name}`}
              description={
                needsStore.includes(a)
                  ? 'Epic account · needs one sign-in to the Epic Games Store first (above)'
                  : a.active
                    ? 'Epic account · active'
                    : "Epic account · claimed in the background with this account's own store sign-in"
              }
              checked={!off.includes(a.id)}
              onChange={(v) =>
                void call('settings.get').then((s: any) => {
                  // from the saved list, not the drawn one (two quick switches keep both)
                  const cur: string[] = Array.isArray(s && s.freeGamesOff) ? s.freeGamesOff : [];
                  return set('freeGamesOff', v ? cur.filter((x) => x !== a.id) : [...cur.filter((x) => x !== a.id), a.id]);
                })
              }
            />
          ))}
          {st && !accounts.length ? <Field label="No Epic account is signed in" description="Add one on weener's page; its free games are claimed from then on." focusable /> : null}
          <ToggleRow label="Claim Steam's free-to-keep games" description="For the Steam account you're signed in to. Never free weekends or free-to-play games." checked={steamOn} onChange={(v) => void set('freeGamesSteam', v)} />
        </div>
      ) : null}

      <div style={S.section}>
        <Heading>Hiding free games</Heading>
        <ToggleRow
          label="Hide low-quality free games"
          description="Free Epic games you never installed or played are hidden in Steam's library when their score is low: Steam's reviews, critics (OpenCritic), Epic's player rating, whether the game is on Steam, and its normal price. Games you bought are never hidden. Hidden games go into Steam's Hidden collection; turning this off shows them again."
          checked={hiderOn}
          onChange={(v) => void set('freeGamesHideSlop', v)}
        />
        <ToggleRow
          label="Hide free games you've never played"
          description="Free Epic games (claimed or $0, bought by none of your accounts) with no play time that aren't installed go into Steam's Hidden collection, whatever their score. A game comes back once you install or play it, and one you unhide stays shown. Turning this off shows them all again."
          checked={settings.freeGamesHideUnplayed !== false}
          onChange={(v) => void set('freeGamesHideUnplayed', v)}
        />
        {settings.freeGamesHideUnplayed !== false && Object.keys(unplayed).length ? (
          <ButtonRow
            label={`${Object.keys(unplayed).length} never-played free ${Object.keys(unplayed).length === 1 ? 'game' : 'games'} hidden`}
            description="In Steam's Hidden collection (Library → Hidden). Show them all again by turning the switch off."
            onClick={() => setShowUnplayed(!showUnplayed)}
          >
            {showUnplayed ? 'Hide list' : 'Show list'}
          </ButtonRow>
        ) : null}
        {showUnplayed && settings.freeGamesHideUnplayed !== false
          ? Object.keys(unplayed).map((app) => (
              <ButtonRow
                key={'u' + app}
                label={(epicTitle(app) || app) as any}
                description={
                  <div style={{ ...S.card, alignItems: 'center' }}>
                    <LibraryArt appName={app} />
                    <div>Never played · hidden by weener</div>
                  </div>
                }
                onClick={() => {
                  unhideUnplayed(app);
                  setUnplayed(hiddenUnplayed());
                }}
              >
                Unhide
              </ButtonRow>
            ))
          : null}
        {hiderOn && st?.hiderNeeds && st.hiderNeeds.length ? (
          <Field
            label="Some games wait for an account's order history"
            description={`weener hides only games no signed-in account bought, so a game waits until the order history of every account that owns it is read. Still missing: ${st.hiderNeeds.join(', ')}${st.hiderNeeds.every((n) => needsStore.some((a) => a.name === n)) ? ' (the sign-in above reads it).' : ' (one sign-in to the Epic Games Store for that account).'}`}
            focusable
          />
        ) : null}
        {scored.length ? (
          <Field label={`${scored.length} free ${scored.length === 1 ? 'game' : 'games'} scored`} description={`${counts.hide} below the line (60 of 100) · ${counts.keep} kept · ${counts.unknown} without enough to go on (never hidden)`}>
            <Btn onClick={() => setShowScores(!showScores)}>{showScores ? 'Hide scores' : 'Show scores'}</Btn>
          </Field>
        ) : null}
        {Object.keys(hidden).map((app) => {
          const it = scored.find((x) => x.appName === app);
          const why = signalsText(it);
          return (
            <ButtonRow
              key={'h' + app}
              label={
                <span>
                  <Dot color={S.bad} />
                  {(it && it.title) || app}
                </span>
              }
              description={
                <div style={{ ...S.card, alignItems: 'center' }}>
                  <LibraryArt appName={app} />
                  <div>{`Hidden by weener${it && it.score != null ? ` · score ${Math.round(it.score)}` : ''}${why ? ' · ' + why : ''}`}</div>
                </div>
              }
              onClick={() => {
                unhideFree(app);
                setHidden(hiddenByWeener());
              }}
            >
              Unhide
            </ButtonRow>
          );
        })}
        {showScores
          ? byScore
              .filter((it) => !hidden[it.appName])
              .map((it) => {
                const why = signalsText(it);
                const tag = it.verdict === 'hide' ? 'Low score, not hidden (you unhid it, or it waits for an order history)' : it.verdict === 'keep' ? 'Kept' : 'Not enough to go on';
                return (
                  <Field
                    key={'q' + it.appName}
                    label={
                      <span>
                        <Dot color={it.verdict === 'keep' ? S.ok : it.verdict === 'hide' ? S.warn : undefined} />
                        {it.title || it.appName}
                      </span>
                    }
                    description={
                      <div style={{ ...S.card, alignItems: 'center' }}>
                        <LibraryArt appName={it.appName} />
                        <div>{`${tag}${it.score != null ? ` · score ${Math.round(it.score)}` : ''}${why ? ' · ' + why : ''}`}</div>
                      </div>
                    }
                    focusable
                  />
                );
              })
          : null}
      </div>
    </div>
  );
}
