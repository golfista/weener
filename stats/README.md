# weener stats

The public page showing how many people use weener right now and which Epic games they play through it
(SteamDB-style): a Cloudflare Worker with one Durable Object holding the live counts.

- `POST /beat` — an install's heartbeat (`epicd/src/stats.rs`): `{ id, v, game?, title?, art? }` (`art`: the game's public Epic store image, Epic CDNs only). `id` is a random install
  id that changes every day. No addresses are stored; a few ids per address and hour are counted in memory only.
- `GET /api/now` — live numbers, per-game players now / 24-hour peak / all-time peak, the last two days in 5-minute
  points and every day's peak since the first day (history is never deleted).
- `GET /api/game?id=<AppName>` — one listed game's chart: its 5-minute points (two days) and daily peaks (all time).
- `GET /` — the page (`src/page.ts`, laid out like SteamDB's: `#` the home page (most played, trending with 7-day sparklines, new on weener, record peaks), `#charts` the charts list, `#game=<AppName>` a game), refreshed every 15 s.

A game appears on the page once two different installs have reported it, and stays listed from then on. Installs
that miss two beats drop out.

Deploy: `npm install`, then `npx wrangler deploy` (needs a Cloudflare account). Then set `STATS_URL` in
`epicd/src/stats.rs` to `https://<your worker>/beat`; until then weener sends nothing.
