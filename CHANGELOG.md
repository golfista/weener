# changelog

what changed in each weener release. the newest is at the top. downloads are on the
[releases page](https://github.com/golfista/weener/releases).

---

## alpha0.10.02 (0.10.2-alpha), 10 december 2026

### updates
- **weener updates in big picture**: settings → system → updates now has a **weener updates** row right under
  steam's own software updates, with steam's "check for updates" button, and restart steam once an update is ready.
- **a newer patch while an update is waiting**: weener downloads the newer one on the side and swaps it in only once
  every file checks out, so the next steam start goes straight to the newest version. if that download fails, the
  update that was already waiting stays ready instead of being lost.

### fixes
- **other steam accounts never got the shared game ids** that make epic games match across your pcs (friends see the
  right game, art and icon). weener recognised its own shortcuts from one list shared by every steam account on the
  pc, so on any account but the first it found none. it now recognises them by what they launch, in each account's
  own shortcuts, and they get their shared ids at the next steam exit, with a backup, like the first account did.
  found on the second test pc.

---

## alpha0.10.01 (0.10.1-alpha), 10 december 2026

### updates, the steam way
- **weener now updates when steam starts, and only then.** it downloads and checks a new version in the background,
  but never swaps itself out in the middle of a session, and never restarts steam on its own.
- **while an update is waiting, the restart steam button turns orange** and says "restart steam to update weener to
  …". press it when it suits you, or just let your next steam start (or steam's own update restart) take care of it.
- **weener checks for updates whenever steam checks for its own**: at steam start, on steam's schedule, and when you
  pick "check for steam client updates" in the steam menu. still every 6 hours too.
- **"check for updates" is the first row of steam settings → weener.** it shows when it last checked, and once an
  update is ready it offers restart steam right there.
- the menus that open weener's settings now say which weener you have: **"weener alpha0.10.01"** instead of "weener
  settings" (the epic account menu and steam's steam menu).

### first-start guide
- **"later" is now "skip"**: it moves to the next page *without* applying that page. skip the launcher import and
  nothing is imported; skip the creator page and no creator code is set.
- the support-a-creator page has a **"don't use a creator code"** button: no code, nothing entered automatically, on
  to the next page.
- the usage stats switch is no longer on the guide's first page. it's in steam settings → weener.

### fixes
- **games had no artwork on a second steam account.** art set up while one steam account was signed in counted as
  done for every steam account on the pc, so the others never got it (fortnite's big picture tile was a plain blue
  box). art is now tracked per steam account, and missing art fills in on its own. found and fixed on the second test
  pc.

### live player counts: [stats.cantv.us](https://stats.cantv.us)
- weener now reports to its public stats page, laid out like steamdb: how many people are in weener right now, how
  many are in a game, the most played epic games, trends and history since day one.
- **only real players count.** each install sends epic's proof that an epic account is signed in, and each epic
  account counts once. the stats service sees the account id and name inside that proof when it checks it, and keeps
  only a scrambled fingerprint, never the id or name. game names and pictures come from epic's own catalog.
- the switch is now called **"share usage stats"** (steam settings → weener), on by default. turning it off sends one
  last message saying so (only weener's version), then nothing. the [readme](README.md#privacy) lists exactly what
  is kept.
- the setup also sends one message when it finishes installing or uninstalling (what happened and the version, no
  id), unless stats are off.
- weener's log says when usage stats reach the stats page (the first time each run), so you can check it works.

### elsewhere
- the project page moved to **[weener.cantv.us](https://weener.cantv.us)** (golfista.github.io/weener redirects
  there), with the real steam and epic logos and no more emojis.
- a [roadmap](ROADMAP.md), issue forms for bug reports and ideas, and a support section in the readme.

---

## alpha0.10.00 (0.10.0-alpha), 10 december 2026

the first public release.

- every epic game you own in steam's library, on the desktop and in big picture, with steam's install dialog,
  downloads page, storage page, updates, dlc and properties.
- fortnite and every other epic game launch from steam, signed in, with easy anti-cheat; cloud saves, play time,
  achievements and news on the game's steam page.
- several epic accounts, linked to steam accounts if you like.
- your epic friends in steam's own friends list and chat, with fortnite party invites.
- local network game transfers between your pcs, like steam's.
- a one-click installer that always installs the newest version, and signed self-updates (every file checked against
  its sha-256).
