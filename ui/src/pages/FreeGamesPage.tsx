// Steam Settings → Free games (alpha0.11.00; CLAUDE.md 2.12; user, 2026-12-13: "this will be a tab under
// weener settings"): weener claims Epic's giveaways for every signed-in Epic account and Steam's
// free-to-keep games (epicd/src/freegames.rs), on by default, only while the PC is idle. Built from
// Steam's own settings controls like weener's page (WeenerPage's Field / ToggleRow / ButtonRow), so it
// looks like Steam's pages and a controller reaches everything in Big Picture.

import { h, useEffect, useState } from '../h';
import { call, on } from '../ipc';
import { openInSteamBrowser } from '../steam/router';
import { ButtonRow, Field, ToggleRow } from './WeenerPage';
import { hiddenByWeener, unhideFree } from '../epic/freeHider';

type Result = { title: string; state: 'claimed' | 'owned' | 'needsYou' | 'unavailable' | 'failed'; detail?: string; at: number };
type Status = {
  enabled: boolean;
  steamOn: boolean;
  accounts: Array<{ id: string; name: string; on: boolean; active?: boolean; results?: Record<string, Result> }>;
  steam?: Record<string, Result>;
  running: boolean;
  waiting: string | null;
  hiderNeeds?: string[];
};
type EpicFree = { ns: string; id: string; title: string; slug: string | null; page: string; start: number; end: number; upcoming: boolean };
type SteamFree = { appid: number; title: string; link: string };

const muted = { color: '#8b929a', fontSize: 13 };
/** epicd's "needs you" detail for an account without a kept store sign-in (freegames.rs SIGN_IN). */
const SIGN_IN = 'sign in to the Epic Games Store';
const EPIC_WEB_LOGIN = 'https://www.epicgames.com/id/login?redirectUrl=' + encodeURIComponent('https://store.epicgames.com/en-US/');

/**
 * An account weener has no Epic store sign-in for: it becomes the active account (its own session, if
 * any, comes back), Epic's store sign-in opens in Steam's browser, and once the store is signed in the
 * previous account is made active again, which keeps this account's session for later claims.
 */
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
  openInSteamBrowser(`https://store.epicgames.com/en-US/${g.page}/${g.slug}`);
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

let storeSignInFor: string | null = null;
async function signInStoreFor(id: string, prev: string | undefined) {
  if (storeSignInFor) return;
  storeSignInFor = id;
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
  }
}

function when(ms: number): string {
  const d = new Date(ms);
  return d.toLocaleString(undefined, { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
}

function stateText(r: Result | undefined): string {
  if (!r) return 'Not claimed yet';
  switch (r.state) {
    case 'claimed':
      return 'Claimed';
    case 'owned':
      return 'In library';
    case 'unavailable':
      return 'Not available for this account';
    case 'needsYou':
      return `Needs you: ${r.detail || 'open it to finish'}`;
    case 'failed':
      return 'Didn’t work, weener tries again later';
  }
}

export function FreeGamesPage() {
  const [st, setSt] = useState<Status | null>(null);
  const [list, setList] = useState<{ epic: EpicFree[]; steam: SteamFree[] } | null>(null);
  const [settings, setSettings] = useState<any>({});
  const [scored, setScored] = useState<any[]>([]);
  const [hidden, setHidden] = useState<Record<string, number>>(hiddenByWeener());
  const [, redraw] = useState(0);
  useEffect(() => {
    const f = () => redraw((n) => n + 1);
    finishListeners.add(f);
    return () => void finishListeners.delete(f);
  }, []);
  const load = () => {
    void call('free.status').then(setSt).catch(() => {});
    void call('settings.get').then((s: any) => setSettings(s || {})).catch(() => {});
  };
  useEffect(() => {
    load();
    void call('free.list').then(setList).catch(() => setList({ epic: [], steam: [] }));
    void call('free.hideList').then((l: any) => setScored(Array.isArray(l) ? l : [])).catch(() => {});
    const offs = [on('free.changed', (s: any) => setSt(s)), on('settings.changed', () => load())];
    return () => offs.forEach((o) => o && o());
  }, []);
  const set = async (key: string, value: any) => {
    await call('settings.set', { key, value }).catch(() => {});
    load();
  };
  const off: string[] = Array.isArray(settings.freeGamesOff) ? settings.freeGamesOff : [];
  const enabled = settings.freeGames !== false;
  const now = Date.now();
  const current = (list?.epic || []).filter((g) => g.start <= now && g.end > now);
  const activeId = (st?.accounts || []).find((a: any) => a.active)?.id;
  const needsStore = (st?.accounts || []).filter((a) => Object.values(a.results || {}).some((r) => r.state === 'needsYou' && r.detail === SIGN_IN));
  const upcoming = (list?.epic || []).filter((g) => g.start > now);
  return (
    <div>
      <ToggleRow
        label="Claim free games automatically"
        description="weener adds Epic's free games to every signed-in Epic account, and Steam's free-to-keep games to your Steam account, as soon as they're out. It waits while you play or the PC is busy, and leaves a captcha or an age check to you. Only free orders are completed; payment details are never touched."
        checked={enabled}
        onChange={(v) => void set('freeGames', v)}
      />
      {enabled ? (
        <div>
          {(st?.accounts || []).map((a) => (
            <ToggleRow
              key={a.id}
              label={`Claim for ${a.name}`}
              description="Epic account"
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
          <ToggleRow label="Claim Steam's free-to-keep games" description="For the Steam account you're signed in to. Never free weekends or free-to-play games." checked={settings.freeGamesSteam !== false} onChange={(v) => void set('freeGamesSteam', v)} />
          <ButtonRow
            label={st?.running ? 'Claiming…' : st?.waiting ? `Waiting: ${st.waiting}` : 'Claim now'}
            description="Claims what's free right now without waiting for the PC to be idle."
            disabled={!!st?.running}
            onClick={() => void call('free.claimNow')}
          >
            Claim now
          </ButtonRow>
        </div>
      ) : null}
      {finishing ? (
        <ButtonRow
          key="finishing"
          label={`Finishing ${finishing.title} as ${finishing.name}`}
          description={finishing.prevName ? `When you're done in Steam's browser, switch back to ${finishing.prevName}.` : "When you're done in Steam's browser, weener checks the game again."}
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
          onClick={() => void signInStoreFor(a.id, activeId)}
        >
          Sign in for {a.name}
        </ButtonRow>
      ))}
      <Field label="Free now" description={current.length ? undefined : 'Nothing is free right now.'} focusable />
      {current.map((g) => (
        <ButtonRow
          key={g.ns + g.id}
          label={g.title}
          description={
            <div>
              <div style={muted}>Epic Games Store · free until {when(g.end)}</div>
              {(st?.accounts || []).map((a) => (
                <div key={a.id} style={muted}>
                  {a.name}: {stateText(a.results && a.results[`${g.ns}:${g.id}`])}
                </div>
              ))}
            </div>
          }
          disabled={!g.slug}
          onClick={() => g.slug && openInSteamBrowser(`https://store.epicgames.com/en-US/${g.page}/${g.slug}`)}
        >
          Store page
        </ButtonRow>
      ))}
      {current.flatMap((g) =>
        (st?.accounts || [])
          .filter((a) => {
            const r = a.results && a.results[`${g.ns}:${g.id}`];
            return r && r.state === 'needsYou' && r.detail !== SIGN_IN;
          })
          .map((a) => (
            <ButtonRow
              key={'f' + a.id + g.id}
              label={`${g.title} for ${a.name} needs you`}
              description={`Epic asks for something only you can do (${(a.results || {})[`${g.ns}:${g.id}`]?.detail}). weener switches to ${a.name} and opens the game's store page in Steam's browser.`}
              onClick={() => {
                const prev = (st?.accounts || []).find((x: any) => x.active);
                void finishInBrowser(a, prev ? { id: prev.id, name: prev.name } : undefined, g);
              }}
            >
              Finish in Steam's browser
            </ButtonRow>
          )),
      )}
      {(list?.steam || []).map((g) => (
        <ButtonRow
          key={'s' + g.appid}
          label={g.title}
          description={
            <div>
              <div style={muted}>Steam · free to keep</div>
              <div style={muted}>{stateText(st?.steam && st.steam[String(g.appid)])}</div>
            </div>
          }
          onClick={() => /^https:\/\/store\.steampowered\.com\//.test(g.link) && openInSteamBrowser(g.link)}
        >
          Store page
        </ButtonRow>
      ))}
      {enabled ? (
        <ToggleRow
          label="Hide low-quality free games"
          description="Free Epic games you never installed or played are hidden in Steam's library when their score is low: Steam's reviews, critics (OpenCritic), Epic's player rating, whether the game is on Steam, and its normal price. Games you bought are never hidden. Hidden games stay in Steam's Hidden collection."
          checked={settings.freeGamesHideSlop !== false}
          onChange={(v) => void set('freeGamesHideSlop', v)}
        />
      ) : null}
      {enabled && settings.freeGamesHideSlop !== false && st?.hiderNeeds && st.hiderNeeds.length ? (
        <Field
          label="Some games wait for an account's order history"
          description={`weener hides only games no signed-in account bought, so a game waits until the order history of every account that owns it is read. Still missing: ${st.hiderNeeds.join(', ')} (one sign-in to the Epic Games Store for that account).`}
          focusable
        />
      ) : null}
      {Object.keys(hidden).length ? <Field label="Hidden by weener" focusable /> : null}
      {Object.keys(hidden).map((app) => {
        const it = scored.find((x) => x.appName === app);
        const why = it && Array.isArray(it.signals) ? it.signals.map((s: any) => s.what).filter(Boolean).join(' · ') : '';
        return (
          <ButtonRow
            key={'h' + app}
            label={(it && it.title) || app}
            description={it ? `Score ${it.score ?? '?'}${why ? ' · ' + why : ''}` : undefined}
            onClick={() => {
              unhideFree(app);
              setHidden(hiddenByWeener());
            }}
          >
            Unhide
          </ButtonRow>
        );
      })}
      {upcoming.length ? <Field label="Coming up" focusable /> : null}
      {upcoming.map((g) => (
        <Field key={g.ns + g.id} label={g.title} description={`Epic Games Store · free from ${when(g.start)} to ${when(g.end)}`} focusable />
      ))}
    </div>
  );
}
