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
import { epicdMessage } from '../epicdText';
import { openInSteamBrowser } from '../steam/router';
import { Btn, ButtonRow, Field, ToggleRow } from './WeenerPage';
import { hiddenByWeener, unhideFree } from '../epic/freeHider';
import { hiddenUnplayed, unhideUnplayed } from '../epic/unplayedHider';
import { epicGameByName } from '../epic/state';
import { t, tn, steamText, formatDate, formatNumber } from '../i18n';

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
  return formatDate(ms, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
}

/** Steam's own text (translated by Steam), or weener's English when Steam's table isn't there. */
function steamOr(token: string, fallback: string): string {
  const s = steamText(token);
  return s && s !== token ? s : fallback;
}
/** Steam's name for its Hidden collection ("Hidden"). */
const hiddenName = () => steamOr('#GameList_Category_Hidden', 'Hidden');

/** A length of time: "under a minute", "12 min", "5 h", "3 days". */
function span(a: number): string {
  if (a < 60_000) return t('freegames.time.lessThanMinute');
  if (a < 3600_000) return t('freegames.time.minutes', { count: formatNumber(Math.round(a / 60_000)) });
  if (a < 48 * 3600_000) return t('freegames.time.hours', { count: formatNumber(Math.round(a / 3600_000)) });
  return tn('freegames.time.days', Math.round(a / 86_400_000));
}

/** "in 3 days", "in 5 h", "12 min ago", "just now". */
function rel(ms: number, now: number): string {
  const d = ms - now;
  const a = Math.abs(d);
  if (a < 60_000 && d < 0) return t('freegames.time.justNow');
  return d >= 0 ? t('freegames.time.in', { time: span(a) }) : t('freegames.time.ago', { time: span(a) });
}

function price(cents: number | undefined, currency: string | undefined): string | null {
  if (!cents || cents <= 0) return null;
  try {
    return formatNumber(cents / 100, { style: 'currency', currency: currency || 'USD' });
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
  if (!r) return accountOn ? { text: t('freegames.state.notClaimedYet') } : { text: t('freegames.state.offForAccount') };
  switch (r.state) {
    case 'claimed':
      return { text: t('freegames.state.claimed'), color: S.ok };
    case 'owned':
      return { text: t('freegames.state.inLibrary'), color: S.ok };
    case 'unavailable':
      return { text: t('freegames.state.unavailable') };
    case 'needsYou':
      // (epicd's detail text is English)
      return { text: r.detail === SIGN_IN ? t('freegames.state.needsSignIn') : r.detail ? t('freegames.state.needsYou', { detail: r.detail }) : t('freegames.state.needsYouOpen'), color: S.warn };
    case 'failed':
      return { text: t('freegames.state.failed'), color: S.bad };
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
      title={t('freegames.art.open')}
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
    const timer = setInterval(() => {
      setHidden(hiddenByWeener());
      setUnplayed(hiddenUnplayed());
      f();
    }, 30_000);
    return () => {
      finishListeners.delete(f);
      clearInterval(timer);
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
  if (!enabled) headline = t('freegames.headline.off');
  else if (addon && addon.state === 'downloading') headline = t('freegames.headline.getting');
  else if (addon && addon.state === 'error') headline = t('freegames.headline.error', { error: epicdMessage(addon) || t('freegames.headline.unknownError') });
  else if (addon && !addonUp) headline = t('freegames.headline.starting');
  else if (st?.running) headline = st.doing || t('freegames.headline.claiming');
  else if (st?.waiting) headline = t('freegames.headline.waiting', { reason: st.waiting });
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
      ? t('freegames.headline.checking')
      : auto
        ? you
          ? t('freegames.headline.join', { first: tn('freegames.headline.toGo', auto), second: tn('freegames.headline.needYou', you) })
          : tn('freegames.headline.toGo', auto)
        : you
          ? tn('freegames.headline.needYouBelow', you)
          : current.length
            ? t('freegames.headline.allClaimed')
            : t('freegames.headline.nothing');
  }
  const claimingNow = (!!st?.running && !/^next account/i.test(st.doing || '')) || (enabled && !addonUp);
  const times: string[] = [];
  if (st?.lastCheck) times.push(t('freegames.status.lastChecked', { time: rel(st.lastCheck, now) }));
  if (enabled && !st?.running && st?.nextCheck && st.nextCheck > now) times.push(t('freegames.status.nextCheck', { time: rel(st.nextCheck, now) }));
  const statusLine = [
    times.length ? times.join(' · ') + '.' : '',
    enabled && st?.waiting && !st.running ? t('freegames.status.waiting') : '',
    enabled ? t('freegames.status.oneAtATime') : '',
    enabled && addon?.version ? t('freegames.status.addonVersion', { version: addon.version }) : '',
  ]
    .filter(Boolean)
    .join(' ');

  // ---- the hider's numbers ----
  const counts: Record<string, number> = { hide: 0, keep: 0, unknown: 0 };
  for (const s of scored) counts[s.verdict] = (counts[s.verdict] || 0) + 1;
  const byScore = [...scored].sort((a, b) => (a.score ?? 101) - (b.score ?? 101) || String(a.title).localeCompare(String(b.title)));
  // quality.rs's signals, named (its texts are bare: "62% of 16 reviews", "3.8 / 5", "$19.99")
  // (the signals' own texts come from epicd in English)
  const signalsText = (it: Scored | undefined) =>
    it && Array.isArray(it.signals)
      ? it.signals
          .filter((s) => s.what)
          .map((s) => (s.source === 'steam' ? t('freegames.signal.steam', { what: s.what! }) : s.source === 'epic' ? t('freegames.signal.epic', { what: s.what! }) : s.source === 'price' ? t('freegames.signal.price', { what: s.what! }) : s.what))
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
                {t('freegames.now.freeUntil', { date: when(g.end) })}
              </div>
              <div style={{ ...S.muted, marginBottom: 2 }}>
                {was ? t('freegames.time.leftNormally', { time: span(Math.abs(g.end - now)), price: was }) : t('freegames.time.left', { time: span(Math.abs(g.end - now)) })}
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
            {t('freegames.now.finishFor', { name: a.name })}
          </Btn>
        ))}
        {g.slug ? <Btn onClick={() => openInSteamBrowser(epicPage(g))}>{steamOr('#AppDetails_Link_Store', 'Store page')}</Btn> : null}
      </Field>
    );
  };

  return (
    <div>
      <ToggleRow
        label={t('freegames.claimer.label')}
        description={t('freegames.claimer.description')}
        checked={enabled}
        onChange={(v) => void set('freeGamesClaimer', v)}
      />
      <Field label={headline} description={statusLine || undefined}>
        {/* usable while a pass waits between accounts: the rest of the pass then skips the idle check */}
        {enabled ? (
          <Btn primary={!claimingNow} disabled={claimingNow} onClick={() => void call('free.claimNow')}>
            {!addonUp ? t('freegames.claim.now') : claimingNow ? t('freegames.claim.claiming') : t('freegames.claim.now')}
          </Btn>
        ) : null}
      </Field>
      {finishing ? (
        <ButtonRow
          key="finishing"
          label={t('freegames.finishing.label', { game: finishing.title, account: finishing.name })}
          description={finishing.prevName ? t('freegames.finishing.descriptionBack', { name: finishing.prevName }) : t('freegames.finishing.description')}
          onClick={() => void switchBack()}
        >
          {finishing.prevName ? t('freegames.finishing.switchBack', { name: finishing.prevName }) : steamOr('#Button_Done', 'Done')}
        </ButtonRow>
      ) : null}
      {needsStore.map((a) => (
        <ButtonRow
          key={'si' + a.id}
          label={t('freegames.storeSignIn.label', { name: a.name })}
          description={t('freegames.storeSignIn.description')}
          disabled={storeSignInFor === a.id}
          onClick={() => void signInStoreFor(a.id, active && active.id)}
        >
          {storeSignInFor === a.id ? t('freegames.storeSignIn.waiting') : t('freegames.storeSignIn.button', { name: a.name })}
        </ButtonRow>
      ))}

      <div style={S.section}>
        <Heading>{t('freegames.now.heading')}</Heading>
        {!list ? <Field label={t('freegames.now.loading')} focusable /> : null}
        {list && !current.length && !steamGames.length ? <Field label={t('freegames.now.nothing')} description={upcoming.length ? t('freegames.now.nextStarts', { time: rel(upcoming[0].start, now) }) : undefined} focusable /> : null}
        {current.map(epicRow)}
        {steamGames.map((g) => {
          const s = steamOn ? stateOf(st?.steam && st.steam[String(g.appid)], enabled) : { text: t('freegames.steam.off'), color: undefined };
          return (
            <Field
              key={'s' + g.appid}
              label={g.title}
              description={
                <div style={S.card}>
                  <Art src={`https://cdn.akamai.steamstatic.com/steam/apps/${g.appid}/header.jpg`} />
                  <div>
                    <div style={S.muted}>{g.originalPrice ? t('freegames.steam.freeToKeepNormally', { price: g.originalPrice }) : t('freegames.steam.freeToKeep')}</div>
                    <div style={{ ...S.muted, marginTop: 3 }}>
                      <Dot color={s.color} />
                      {s.text}
                    </div>
                  </div>
                </div>
              }
            >
              <Btn onClick={() => /^https:\/\/store\.steampowered\.com\//.test(g.link) && openInSteamBrowser(g.link)}>{steamOr('#AppDetails_Link_Store', 'Store page')}</Btn>
            </Field>
          );
        })}
      </div>

      {upcoming.length ? (
        <div style={S.section}>
          <Heading>{t('freegames.upcoming.heading')}</Heading>
          {upcoming.map((g) => (
            <Field
              key={g.ns + g.id}
              label={g.title}
              description={
                <div style={S.card}>
                  <Art src={epicArt(g.image)} />
                  <div style={S.muted}>
                    {t('freegames.upcoming.range', { from: when(g.start), relative: rel(g.start, now), to: when(g.end) })}
                    {enabled ? <div style={{ marginTop: 3 }}>{t('freegames.upcoming.willClaim')}</div> : null}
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
          <Heading>{t('freegames.accounts.heading')}</Heading>
          {accounts.map((a) => (
            <ToggleRow
              key={a.id}
              label={t('freegames.accounts.claimFor', { name: a.name })}
              description={needsStore.includes(a) ? t('freegames.accounts.needsStore') : a.active ? t('freegames.accounts.active') : t('freegames.accounts.background')}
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
          {st && !accounts.length ? <Field label={t('freegames.accounts.noneLabel')} description={t('freegames.accounts.noneDescription')} focusable /> : null}
          <ToggleRow label={t('freegames.accounts.steamLabel')} description={t('freegames.accounts.steamDescription')} checked={steamOn} onChange={(v) => void set('freeGamesSteam', v)} />
        </div>
      ) : null}

      <div style={S.section}>
        <Heading>{t('freegames.hide.heading')}</Heading>
        <ToggleRow
          label={t('freegames.hide.slopLabel')}
          description={t('freegames.hide.slopDescription', { hidden: hiddenName() })}
          checked={hiderOn}
          onChange={(v) => void set('freeGamesHideSlop', v)}
        />
        <ToggleRow
          label={t('freegames.hide.unplayedLabel')}
          description={t('freegames.hide.unplayedDescription', { hidden: hiddenName() })}
          checked={settings.freeGamesHideUnplayed !== false}
          onChange={(v) => void set('freeGamesHideUnplayed', v)}
        />
        {settings.freeGamesHideUnplayed !== false && Object.keys(unplayed).length ? (
          <ButtonRow
            label={tn('freegames.hide.unplayedCount', Object.keys(unplayed).length)}
            description={t('freegames.hide.unplayedCountDescription', { hidden: hiddenName() })}
            onClick={() => setShowUnplayed(!showUnplayed)}
          >
            {showUnplayed ? t('freegames.hide.hideList') : t('freegames.hide.showList')}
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
                    <div>{t('freegames.hide.neverPlayed')}</div>
                  </div>
                }
                onClick={() => {
                  unhideUnplayed(app);
                  setUnplayed(hiddenUnplayed());
                }}
              >
                {t('freegames.hide.unhide')}
              </ButtonRow>
            ))
          : null}
        {hiderOn && st?.hiderNeeds && st.hiderNeeds.length ? (
          <Field
            label={t('freegames.hide.needsLabel')}
            description={t(st.hiderNeeds.every((n) => needsStore.some((a) => a.name === n)) ? 'freegames.hide.needsDescription' : 'freegames.hide.needsDescriptionSignIn', { names: st.hiderNeeds.join(', ') })}
            focusable
          />
        ) : null}
        {scored.length ? (
          <Field label={tn('freegames.hide.scored', scored.length)} description={t('freegames.hide.scoredSummary', { hide: counts.hide, keep: counts.keep, unknown: counts.unknown })}>
            <Btn onClick={() => setShowScores(!showScores)}>{showScores ? t('freegames.hide.hideScores') : t('freegames.hide.showScores')}</Btn>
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
                  <div>{[t('freegames.hide.hiddenBy'), it && it.score != null ? t('freegames.hide.score', { score: Math.round(it.score) }) : '', why].filter(Boolean).join(' · ')}</div>
                </div>
              }
              onClick={() => {
                unhideFree(app);
                setHidden(hiddenByWeener());
              }}
            >
              {t('freegames.hide.unhide')}
            </ButtonRow>
          );
        })}
        {showScores
          ? byScore
              .filter((it) => !hidden[it.appName])
              .map((it) => {
                const why = signalsText(it);
                const tag = it.verdict === 'hide' ? t('freegames.hide.tagLow') : it.verdict === 'keep' ? t('freegames.hide.tagKept') : t('freegames.hide.tagUnknown');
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
                        <div>{[tag, it.score != null ? t('freegames.hide.score', { score: Math.round(it.score) }) : '', why].filter(Boolean).join(' · ')}</div>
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
