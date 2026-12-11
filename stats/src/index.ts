// weener's public usage stats: how many people use weener right now, and which Epic games they
// play through it, shown like SteamDB (user, 2026-12-09).
//
// Each weener install sends a heartbeat every 5 minutes while Steam runs (epicd/src/stats.rs):
//   POST /beat  { id, v, game?, title?, art? }
//   id     a random install id that changes every day (nobody can be followed over days)
//   v      weener's version
//   game   the Epic game running through weener (its AppName), title its name, art its Epic store
//          image (a public Epic CDN address, for the page's list)
// Nothing else: no account ids, names or IP addresses are stored. The request's address is only
// counted in memory (a few ids per address and hour) to keep the numbers honest.
//
// One Durable Object ("live") keeps the current heartbeats in memory and saves an install's heartbeat
// only when it is new, switches game, or was last saved 9 minutes ago (about a third of the database
// writes of saving every one); Cloudflare unloads an idle object, so the list is read back from the
// database when it starts. Every 5 minutes an alarm drops installs that stopped beating and saves a
// snapshot, and the page reads GET /api/now.
// History is kept forever (user, 2026-12-10: "needs to count unlimited time"): a point every 5 minutes
// for the last two days, and one row per day (the day's peak, overall and per game) for all time.
// A game shows on the page once at least two installs have reported it, and stays listed from then on.

import { DurableObject } from 'cloudflare:workers';
import { PAGE } from './page';

export interface Env {
  LIVE: DurableObjectNamespace<Live>;
}

const BEAT_EVERY = 5 * 60 * 1000;
const GONE_AFTER = 11 * 60 * 1000; // two missed beats
const DETAIL_DAYS = 2; // 5-minute points kept this long; daily rows are kept forever
const SEEN_DAYS = 30;
const SAVE_EVERY = 9 * 60 * 1000; // under GONE_AFTER, so a reloaded list still counts every active install // how long a report counts toward listing a game
const DAY = 86_400_000;
const MIN_REPORTERS = 2;

interface Beat {
  id: string;
  v: string;
  game: string | null;
  title: string | null;
  art: string | null;
}

/** Epic's public image CDNs only. */
const ART = /^https:\/\/(cdn1\.epicgames\.com|cdn2\.unrealengine\.com|cdn1\.unrealengine\.com)\/[^\s"'<>()\\]{1,400}$/;

function cleanBeat(b: any): Beat | null {
  if (!b || typeof b.id !== 'string' || !/^[0-9a-f]{32}$/.test(b.id)) return null;
  const v = typeof b.v === 'string' && /^[0-9A-Za-z.+-]{1,32}$/.test(b.v) ? b.v : 'unknown';
  const game = typeof b.game === 'string' && /^[0-9A-Za-z_.:-]{1,64}$/.test(b.game) ? b.game : null;
  const title = game && typeof b.title === 'string' ? b.title.replace(/[\u0000-\u001f<>]/g, '').trim().slice(0, 80) || null : null;
  const art = game && typeof b.art === 'string' && ART.test(b.art) ? b.art : null;
  return { id: b.id, v, game, title, art };
}

export class Live extends DurableObject<Env> {
  /** Ids seen per address this hour (memory only, never stored). */
  private perAddress = new Map<string, Set<string>>();
  private hour = 0;
  /** The current heartbeats, by install id; `saved` is when the row in `beats` was last written. */
  private live = new Map<string, Beat & { last: number; saved: number }>();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.blockConcurrencyWhile(async () => {
      const sql = this.ctx.storage.sql;
      sql.exec(`CREATE TABLE IF NOT EXISTS beats (id TEXT PRIMARY KEY, v TEXT, game TEXT, title TEXT, art TEXT, last INTEGER)`);
      sql.exec(`CREATE TABLE IF NOT EXISTS history (at INTEGER PRIMARY KEY, online INTEGER, playing INTEGER, games TEXT)`);
      sql.exec(`CREATE TABLE IF NOT EXISTS peaks (key TEXT PRIMARY KEY, title TEXT, art TEXT, peak INTEGER, at INTEGER)`);
      sql.exec(`CREATE TABLE IF NOT EXISTS seen (game TEXT, id TEXT, day INTEGER, PRIMARY KEY (game, id))`);
      sql.exec(`CREATE TABLE IF NOT EXISTS daily (day INTEGER PRIMARY KEY, peak INTEGER, playing INTEGER, games TEXT)`);
      sql.exec(`CREATE TABLE IF NOT EXISTS listed (game TEXT PRIMARY KEY, since INTEGER)`);
      const since = Date.now() - GONE_AFTER;
      for (const r of sql.exec<{ id: string; v: string; game: string | null; title: string | null; art: string | null; last: number }>(`SELECT id, v, game, title, art, last FROM beats WHERE last > ?`, since).toArray())
        this.live.set(r.id, { id: r.id, v: r.v, game: r.game, title: r.title, art: r.art, last: r.last, saved: r.last });
      if ((await this.ctx.storage.getAlarm()) == null) await this.ctx.storage.setAlarm(Date.now() + BEAT_EVERY);
    });
  }

  beat(b: Beat, address: string): boolean {
    const hour = Math.floor(Date.now() / 3_600_000);
    if (hour !== this.hour) {
      this.hour = hour;
      this.perAddress.clear();
    }
    const ids = this.perAddress.get(address) || new Set<string>();
    if (!ids.has(b.id) && ids.size >= 8) return false; // one address, too many installs
    ids.add(b.id);
    this.perAddress.set(address, ids);
    const now = Date.now();
    const prev = this.live.get(b.id);
    const entry = { ...b, last: now, saved: prev ? prev.saved : 0 };
    if (!prev || prev.game !== b.game || now - prev.saved >= SAVE_EVERY) {
      this.ctx.storage.sql.exec(`INSERT OR REPLACE INTO beats (id, v, game, title, art, last) VALUES (?, ?, ?, ?, ?, ?)`, b.id, b.v, b.game, b.title, b.art, now);
      entry.saved = now;
    }
    this.live.set(b.id, entry);
    return true;
  }

  /** Games that have ever been reported by at least two installs (listed for good once they were). */
  private shownGames(): Set<string> {
    const rows = this.ctx.storage.sql.exec<{ game: string }>(`SELECT game FROM listed`).toArray();
    return new Set(rows.map((r) => r.game));
  }

  /** Adds today's point to the day's row: the day's peak overall and per game. */
  private addToDay(now: number, online: number, playing: number, games: { game: string; n: number }[]) {
    const sql = this.ctx.storage.sql;
    const day = Math.floor(now / DAY);
    const row = sql.exec<{ peak: number; playing: number; games: string }>(`SELECT peak, playing, games FROM daily WHERE day = ?`, day).toArray()[0];
    const per: Record<string, number> = row ? JSON.parse(row.games) : {};
    for (const g of games) per[g.game] = Math.max(per[g.game] || 0, g.n);
    sql.exec(`INSERT OR REPLACE INTO daily (day, peak, playing, games) VALUES (?, ?, ?, ?)`, day, Math.max(row ? row.peak : 0, online), Math.max(row ? row.playing : 0, playing), JSON.stringify(per));
  }

  private current() {
    const since = Date.now() - GONE_AFTER;
    const shown = this.shownGames();
    let online = 0, playing = 0;
    const per = new Map<string, { game: string; title: string | null; art: string | null; n: number }>();
    for (const b of this.live.values()) {
      if (b.last <= since) continue;
      online++;
      if (!b.game) continue;
      playing++;
      const g = per.get(b.game) || { game: b.game, title: null, art: null, n: 0 };
      g.n++;
      g.title = g.title || b.title;
      g.art = g.art || b.art;
      per.set(b.game, g);
    }
    const games = [...per.values()].filter((g) => shown.has(g.game)).sort((a, b) => b.n - a.n);
    return { online, playing, games };
  }

  async alarm(): Promise<void> {
    const now = Date.now();
    const sql = this.ctx.storage.sql;
    for (const [id, b] of this.live) if (b.last <= now - GONE_AFTER) this.live.delete(id);
    sql.exec(`DELETE FROM beats WHERE last <= ?`, now - 2 * GONE_AFTER);
    // who played what today, for listing a game once two installs have played it (one row per install
    // and game a day: ids change daily)
    const today = Math.floor(now / DAY);
    for (const b of this.live.values()) if (b.game) sql.exec(`INSERT OR IGNORE INTO seen (game, id, day) VALUES (?, ?, ?)`, b.game, b.id, today);
    sql.exec(`DELETE FROM seen WHERE day < ?`, today - SEEN_DAYS);
    sql.exec(`INSERT OR IGNORE INTO listed (game, since) SELECT game, ? FROM seen GROUP BY game HAVING COUNT(DISTINCT id) >= ?`, now, MIN_REPORTERS);
    const c = this.current();
    sql.exec(`INSERT OR REPLACE INTO history (at, online, playing, games) VALUES (?, ?, ?, ?)`, now, c.online, c.playing, JSON.stringify(Object.fromEntries(c.games.map((g) => [g.game, g.n]))));
    this.addToDay(now, c.online, c.playing, c.games);
    sql.exec(`DELETE FROM history WHERE at < ?`, now - DETAIL_DAYS * DAY);
    const peak = (key: string, title: string | null, n: number) =>
      sql.exec(`INSERT INTO peaks (key, title, peak, at) VALUES (?, ?, ?, ?) ON CONFLICT(key) DO UPDATE SET peak = excluded.peak, at = excluded.at, title = COALESCE(excluded.title, peaks.title) WHERE excluded.peak > peaks.peak`, key, title, n, now);
    peak('*', null, c.online);
    for (const g of c.games) {
      peak(g.game, g.title, g.n);
      if (g.art || g.title) sql.exec(`UPDATE peaks SET art = COALESCE(?, art), title = COALESCE(?, title) WHERE key = ? AND (art IS NOT COALESCE(?, art) OR title IS NOT COALESCE(?, title))`, g.art, g.title, g.game, g.art, g.title);
    }
    await this.ctx.storage.setAlarm(now + BEAT_EVERY);
  }

  now() {
    const sql = this.ctx.storage.sql;
    const c = this.current();
    const dayAgo = Date.now() - DAY;
    const hist = sql.exec<{ at: number; online: number; playing: number; games: string }>(`SELECT at, online, playing, games FROM history ORDER BY at`).toArray();
    const peak24: Record<string, number> = {};
    let online24 = c.online;
    for (const h of hist) {
      if (h.at < dayAgo) continue;
      online24 = Math.max(online24, h.online);
      for (const [g, n] of Object.entries(JSON.parse(h.games) as Record<string, number>)) peak24[g] = Math.max(peak24[g] || 0, n);
    }
    const shown = this.shownGames();
    const peaks = sql.exec<{ key: string; title: string | null; art: string | null; peak: number; at: number }>(`SELECT key, title, art, peak, at FROM peaks`).toArray();
    const allTime = peaks.find((p) => p.key === '*');
    // the last 14 days' peaks per game (the home page's sparklines and trending list) and when each game was first listed
    const today = Math.floor(Date.now() / DAY);
    const recent = new Map<number, Record<string, number>>();
    for (const d of sql.exec<{ day: number; games: string }>(`SELECT day, games FROM daily WHERE day > ?`, today - 14).toArray()) recent.set(d.day, JSON.parse(d.games));
    const spark = (id: string) => Array.from({ length: 14 }, (_, i) => (recent.get(today - 13 + i) || {})[id] || 0);
    const since = new Map(sql.exec<{ game: string; since: number }>(`SELECT game, since FROM listed`).toArray().map((r) => [r.game, r.since] as [string, number]));
    type Row = { game: string; title: string; art: string | null; now: number; peak24: number; peak: number; peakAt: number | null; since: number | null; spark: number[] };
    const games = new Map<string, Row>();
    for (const p of peaks) if (p.key !== '*' && shown.has(p.key)) games.set(p.key, { game: p.key, title: p.title || p.key, art: p.art, now: 0, peak24: peak24[p.key] || 0, peak: p.peak, peakAt: p.at, since: since.get(p.key) ?? null, spark: spark(p.key) });
    for (const g of c.games) {
      const e = games.get(g.game) || { game: g.game, title: g.title || g.game, art: g.art, now: 0, peak24: 0, peak: 0, peakAt: null, since: since.get(g.game) ?? null, spark: spark(g.game) };
      e.now = g.n;
      e.peak24 = Math.max(e.peak24, g.n);
      e.peak = Math.max(e.peak, g.n);
      games.set(g.game, e);
    }
    return {
      online: c.online,
      playing: c.playing,
      peak24: online24,
      peakAllTime: Math.max(allTime ? allTime.peak : 0, c.online),
      peakAllTimeAt: allTime ? allTime.at : null,
      games: [...games.values()].sort((a, b) => b.now - a.now || b.peak24 - a.peak24),
      history: hist.map((h) => [h.at, h.online, h.playing]),
      daily: sql.exec<{ day: number; peak: number; playing: number }>(`SELECT day, peak, playing FROM daily ORDER BY day`).toArray().map((d) => [d.day * DAY, d.peak, d.playing]),
      at: Date.now(),
    };
  }

  /** One game's numbers for its chart: 5-minute points (last two days) and daily peaks (all time). */
  game(id: string) {
    const sql = this.ctx.storage.sql;
    if (!this.shownGames().has(id)) return null;
    const pick = (json: string) => (JSON.parse(json) as Record<string, number>)[id] || 0;
    const peak = sql.exec<{ title: string | null; art: string | null; peak: number; at: number }>(`SELECT title, art, peak, at FROM peaks WHERE key = ?`, id).toArray()[0];
    return {
      game: id,
      title: (peak && peak.title) || id,
      art: peak ? peak.art : null,
      peak: peak ? peak.peak : 0,
      peakAt: peak ? peak.at : null,
      history: sql.exec<{ at: number; games: string }>(`SELECT at, games FROM history ORDER BY at`).toArray().map((h) => [h.at, pick(h.games)]),
      daily: sql.exec<{ day: number; games: string }>(`SELECT day, games FROM daily ORDER BY day`).toArray().map((d) => [d.day * DAY, pick(d.games)]),
      at: Date.now(),
    };
  }
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const url = new URL(req.url);
    const live = env.LIVE.getByName('live');
    if (url.pathname === '/beat' && req.method === 'POST') {
      const text = await req.text();
      if (text.length > 1024) return new Response('too large', { status: 413 });
      let b: Beat | null = null;
      try {
        b = cleanBeat(JSON.parse(text));
      } catch {}
      if (!b) return new Response('bad beat', { status: 400 });
      const address = req.headers.get('cf-connecting-ip') || '';
      const ok = await live.beat(b, address);
      return new Response(null, { status: ok ? 204 : 429 });
    }
    if (url.pathname === '/api/now') {
      return Response.json(await live.now(), { headers: { 'cache-control': 'public, max-age=10', 'access-control-allow-origin': '*' } });
    }
    if (url.pathname === '/api/game') {
      const id = url.searchParams.get('id') || '';
      const g = /^[0-9A-Za-z_.:-]{1,64}$/.test(id) ? await live.game(id) : null;
      if (!g) return new Response('not found', { status: 404 });
      return Response.json(g, { headers: { 'cache-control': 'public, max-age=60', 'access-control-allow-origin': '*' } });
    }
    if (url.pathname === '/' || url.pathname === '/index.html') {
      return new Response(PAGE, { headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'public, max-age=300' } });
    }
    return new Response('not found', { status: 404 });
  },
};
