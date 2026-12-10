// weener's public usage stats: how many people use weener right now, and which Epic games they
// play through it, shown like SteamDB (user, 2026-12-09).
//
// Each weener install sends a heartbeat every 5 minutes while Steam runs (epicd/src/stats.rs):
//   POST /beat  { id, v, game?, title? }
//   id     a random install id that changes every day (nobody can be followed over days)
//   v      weener's version
//   game   the Epic game running through weener (its AppName), title its name
// Nothing else: no account ids, names or IP addresses are stored. The request's address is only
// counted in memory (a few ids per address and hour) to keep the numbers honest.
//
// One Durable Object ("live") holds the current heartbeats in its SQLite storage; every 5 minutes
// an alarm drops installs that stopped beating, keeps a snapshot (history, peaks) and the page reads
// GET /api/now. A game shows on the page once at least two installs have reported it.

import { DurableObject } from 'cloudflare:workers';
import { PAGE } from './page';

export interface Env {
  LIVE: DurableObjectNamespace<Live>;
}

const BEAT_EVERY = 5 * 60 * 1000;
const GONE_AFTER = 11 * 60 * 1000; // two missed beats
const HISTORY_DAYS = 30;
const MIN_REPORTERS = 2;

interface Beat {
  id: string;
  v: string;
  game: string | null;
  title: string | null;
}

function cleanBeat(b: any): Beat | null {
  if (!b || typeof b.id !== 'string' || !/^[0-9a-f]{32}$/.test(b.id)) return null;
  const v = typeof b.v === 'string' && /^[0-9A-Za-z.+-]{1,32}$/.test(b.v) ? b.v : 'unknown';
  const game = typeof b.game === 'string' && /^[0-9A-Za-z_.:-]{1,64}$/.test(b.game) ? b.game : null;
  const title = game && typeof b.title === 'string' ? b.title.replace(/[\u0000-\u001f<>]/g, '').trim().slice(0, 80) || null : null;
  return { id: b.id, v, game, title };
}

export class Live extends DurableObject<Env> {
  /** Ids seen per address this hour (memory only, never stored). */
  private perAddress = new Map<string, Set<string>>();
  private hour = 0;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.blockConcurrencyWhile(async () => {
      const sql = this.ctx.storage.sql;
      sql.exec(`CREATE TABLE IF NOT EXISTS beats (id TEXT PRIMARY KEY, v TEXT, game TEXT, title TEXT, last INTEGER)`);
      sql.exec(`CREATE TABLE IF NOT EXISTS history (at INTEGER PRIMARY KEY, online INTEGER, games TEXT)`);
      sql.exec(`CREATE TABLE IF NOT EXISTS peaks (key TEXT PRIMARY KEY, title TEXT, peak INTEGER, at INTEGER)`);
      sql.exec(`CREATE TABLE IF NOT EXISTS seen (game TEXT, id TEXT, day INTEGER, PRIMARY KEY (game, id))`);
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
    const sql = this.ctx.storage.sql;
    sql.exec(`INSERT OR REPLACE INTO beats (id, v, game, title, last) VALUES (?, ?, ?, ?, ?)`, b.id, b.v, b.game, b.title, now);
    if (b.game) sql.exec(`INSERT OR REPLACE INTO seen (game, id, day) VALUES (?, ?, ?)`, b.game, b.id, Math.floor(now / 86_400_000));
    return true;
  }

  /** Games at least two installs have reported (in the last 30 days). */
  private shownGames(): Set<string> {
    const rows = this.ctx.storage.sql.exec<{ game: string }>(`SELECT game FROM seen GROUP BY game HAVING COUNT(DISTINCT id) >= ?`, MIN_REPORTERS).toArray();
    return new Set(rows.map((r) => r.game));
  }

  private current() {
    const since = Date.now() - GONE_AFTER;
    const sql = this.ctx.storage.sql;
    const online = sql.exec<{ n: number }>(`SELECT COUNT(*) AS n FROM beats WHERE last > ?`, since).one().n;
    const shown = this.shownGames();
    const games = sql
      .exec<{ game: string; title: string | null; n: number }>(`SELECT game, MAX(title) AS title, COUNT(*) AS n FROM beats WHERE last > ? AND game IS NOT NULL GROUP BY game ORDER BY n DESC`, since)
      .toArray()
      .filter((g) => shown.has(g.game));
    const playing = sql.exec<{ n: number }>(`SELECT COUNT(*) AS n FROM beats WHERE last > ? AND game IS NOT NULL`, since).one().n;
    return { online, playing, games };
  }

  async alarm(): Promise<void> {
    const now = Date.now();
    const sql = this.ctx.storage.sql;
    sql.exec(`DELETE FROM beats WHERE last <= ?`, now - GONE_AFTER);
    sql.exec(`DELETE FROM seen WHERE day < ?`, Math.floor(now / 86_400_000) - HISTORY_DAYS);
    sql.exec(`DELETE FROM history WHERE at < ?`, now - HISTORY_DAYS * 86_400_000);
    const c = this.current();
    sql.exec(`INSERT OR REPLACE INTO history (at, online, games) VALUES (?, ?, ?)`, now, c.online, JSON.stringify(Object.fromEntries(c.games.map((g) => [g.game, g.n]))));
    const peak = (key: string, title: string | null, n: number) =>
      sql.exec(`INSERT INTO peaks (key, title, peak, at) VALUES (?, ?, ?, ?) ON CONFLICT(key) DO UPDATE SET peak = excluded.peak, at = excluded.at, title = COALESCE(excluded.title, peaks.title) WHERE excluded.peak > peaks.peak`, key, title, n, now);
    peak('*', null, c.online);
    for (const g of c.games) peak(g.game, g.title, g.n);
    await this.ctx.storage.setAlarm(now + BEAT_EVERY);
  }

  now() {
    const sql = this.ctx.storage.sql;
    const c = this.current();
    const dayAgo = Date.now() - 86_400_000;
    const hist = sql.exec<{ at: number; online: number; games: string }>(`SELECT at, online, games FROM history ORDER BY at`).toArray();
    const peak24: Record<string, number> = {};
    let online24 = c.online;
    for (const h of hist) {
      if (h.at < dayAgo) continue;
      online24 = Math.max(online24, h.online);
      for (const [g, n] of Object.entries(JSON.parse(h.games) as Record<string, number>)) peak24[g] = Math.max(peak24[g] || 0, n);
    }
    const shown = this.shownGames();
    const peaks = sql.exec<{ key: string; title: string | null; peak: number; at: number }>(`SELECT key, title, peak, at FROM peaks`).toArray();
    const allTime = peaks.find((p) => p.key === '*');
    const games = new Map<string, { game: string; title: string; now: number; peak24: number; peak: number }>();
    for (const p of peaks) if (p.key !== '*' && shown.has(p.key)) games.set(p.key, { game: p.key, title: p.title || p.key, now: 0, peak24: peak24[p.key] || 0, peak: p.peak });
    for (const g of c.games) {
      const e = games.get(g.game) || { game: g.game, title: g.title || g.game, now: 0, peak24: 0, peak: 0 };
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
      history: hist.map((h) => [h.at, h.online]),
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
    if (url.pathname === '/' || url.pathname === '/index.html') {
      return new Response(PAGE, { headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'public, max-age=300' } });
    }
    return new Response('not found', { status: 404 });
  },
};
