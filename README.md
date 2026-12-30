<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/media/weener-icon-white.svg">
    <img src="docs/media/weener-icon-dark.svg" width="112" alt="weener's icon">
  </picture>
</p>

<h1 align="center">weener</h1>

<h3 align="center">the epic launcher is dogshit and you deserve better. weener puts your whole epic library inside steam so you never have to open that piece of shit again.</h3>

your library shows up in steam, **on desktop and in big picture**. **fortnite installs from steam's downloads page and updates straight from steam**, with **no extra launcher process besides steam** running in the background eating your ram, and it **launches from steam with easy anti-cheat working**. **every game you ever claimed for free on the egs store works too**, all those weekly freebies you grabbed and forgot about are now sitting in steam, ready to install. **cloud saves sync**, **your play time counts**, and **your epic friends land in steam's own friends list and chat window**, with party invites and everything.

**your v-bucks purchases work like normal**, and so does every other in-game microtransaction. buy skins, battle passes and whatever else you want, all tied to your epic account just like before, **no launcher besides steam required**. and yes, epic still throws you a small cut back in epic rewards for feeding your addiction, same as always. that's your money funding a company that [laid off over 1000 people in march](https://www.cbsnews.com/news/epic-games-layoffs-1000-workers-fortnite-ai/). maybe that's why, who knows.

no more waiting a full minute for a glorified web page to load. no more logging in for the 900th time like it forgot who you are. no more "something went wrong" with zero explanation. no more store popups begging you to claim a free game before you can launch the one you actually opened it for. **the epic client is slow, ugly and held together with duct tape**, and nobody's going to miss it.

<h2 align="center">it's literally steam, and everything works as if it was a steam game</h2>

this is the rule behind every feature. weener doesn't build some janky lookalike ui like epic does with everything. it pipes your library into **the real steam screens**: the library, game page, install dialog, downloads, storage, properties, friends list, chat, notifications and big picture. **fortnite and every free egs game behave like steam games**, because as far as steam's concerned, they are. weener is literally **a mod for steam**: it modifies the steam client itself, like [decky loader](https://github.com/SteamDeckHomebrew/decky-loader) does, and it's based on [millennium](https://github.com/SteamClientHomebrew/Millennium), the steam client modding framework (you don't need either one installed).

the only page weener adds is **steam settings → weener**, where your epic accounts and weener's options live, because steam has nothing for that. one page, and it's still better than the entire epic launcher.

and yes, **weener is vibecoded**. so are fortnite and the epic launcher, and you can tell not much effort went into them either. the difference is weener didn't need much effort, **because steam actually works**.

> [!WARNING]
> **currently in alpha, windows only.** weener is an unofficial project, not made or endorsed by valve or epic
> games (tim would never). it changes how the steam client runs and talks to epic's services in ways epic doesn't
> document for other apps (see [epic accounts](#epic-accounts-and-sign-in)). use it at your own risk, and check the
> [status table](#status) before relying on a feature.

<h3 align="center">support weener</h3>

<p align="center">weener is <b>free</b>, but you can always support me by giving me a small cut of your v-bucks by using code <b><code>golfista</code></b> in the item shop #ad, or using the links below:</p>

<p align="center">
  <a href="https://github.com/sponsors/golfista"><img src="https://img.shields.io/badge/github%20sponsors-golfista-ea4aaa?logo=githubsponsors&logoColor=white" alt="github sponsors"></a>
  <a href="https://ko-fi.com/golfista"><img src="https://img.shields.io/badge/ko--fi-golfista-ff5e5b?logo=kofi&logoColor=white" alt="ko-fi"></a>
</p>

<p align="center"><sub>more in <a href="#support-me">support me</a></sub></p>

---

## videos

**fortnite party invites from steam's own chat**: a friend invites you, the invite shows up in steam's chat, one click on play game, fortnite opens and you're in the party. no launcher **besides steam** was opened in the making of this video.

<p align="center"><a href="docs/media/invite.mp4"><img src="docs/media/invite-preview.webp" width="720" alt="an epic friend's fortnite invite in steam's chat, play game, fortnite opens straight into the party"></a></p>

<p align="center"><sub>click it for the full-quality video</sub></p>

**short ones**: switching epic accounts in steam's own change account window, steam asking which account to play with,
and steam's install dialog for an epic game:

<table>
<tr>
<td width="33%"><a href="docs/media/clips/epic-account-switcher.mp4"><img src="docs/media/clips/epic-account-switcher.webp" alt="the epic account menu next to steam's, then steam's change account window with the epic accounts"></a></td>
<td width="33%"><a href="docs/media/clips/epic-account-picker.mp4"><img src="docs/media/clips/epic-account-picker.webp" alt="play fortnite: steam asks which of three epic accounts to play with"></a></td>
<td width="33%"><a href="docs/media/clips/install-dialog.mp4"><img src="docs/media/clips/install-dialog.webp" alt="steam's install dialog for an epic game, with steam's library drives"></a></td>
</tr>
</table>

---

## screenshots

**an epic game in steam's library**, looking better than it ever did in tim's launcher: epic's art, your epic play
time, friends who play, news, store page, item shop and support:

![Fortnite's page in Steam's library](docs/media/fortnite.jpg)

**every epic game you own** in an EPIC GAMES collection, each cover with a small EPIC badge so you remember who you
escaped from:

![Steam's library with the EPIC GAMES collection](docs/media/library.jpg)

**installing**: steam's own install dialog with your steam library drives…

![Steam's install dialog for an Epic game](docs/media/install-dialog.jpg)

…and the download on the game page, in the library list and in the footer bar, like any steam game. no launcher
besides steam to babysit:

![An Epic game downloading on its Steam page](docs/media/downloading-page.jpg)

**steam's downloads page** with the epic download: speed graph, progress, up next and completed. turns out a
downloads page can just work, tim:

![Steam's Downloads page with an Epic download](docs/media/downloads.jpg)

**steam's storage page**, with an epic games segment and an "epic games only" filter:

![Steam Settings → Storage with Epic games](docs/media/storage.png)

**your epic friends in steam's own friends list**, and fortnite party invites from steam's friend menu:

<table>
<tr>
<td width="50%"><img src="docs/media/epic-friends.png" alt="The Epic Friends window: Steam's Friends List with Epic friends, their games and parties"></td>
<td width="50%"><img src="docs/media/invite-menu.png" alt="Steam's friend menu on an Epic friend: Invite to Party, Ask to Join Party, Send Message"></td>
</tr>
</table>

**all your epic accounts**: the epic account menu sits next to steam's, change account opens steam's own account
switcher with your epic accounts, and a game more than one of them owns asks which one to play with:

<table>
<tr>
<td width="34%"><img src="docs/media/epic-account-menu.png" alt="The Epic account menu next to Steam's: Account Details, View My Wallet, Epic Rewards Balance, Redeem, View Friends List, Change Account, Sign Out"></td>
<td width="33%"><img src="docs/media/epic-change-account.png" alt="Steam's Change account window with the Epic accounts"></td>
<td width="33%"><img src="docs/media/epic-account-picker.png" alt="Play Fortnite: choose the Epic account to play with"></td>
</tr>
</table>

**steam settings → weener**: your epic accounts and weener's options. the one page weener had to build itself:

![Steam Settings → weener](docs/media/settings.png)

<sub>names in these screenshots are made up. no, that's not really tim's account.</sub>

---

## contents
- [videos](#videos) · [screenshots](#screenshots) · [what it does](#what-it-does)
- [install](#install) · [uninstall](#uninstall) · [first start](#first-start)
- [security](#security) · [epic accounts and sign-in](#epic-accounts-and-sign-in) · [privacy](#privacy)
- [status](#status) · [roadmap](ROADMAP.md) · [changelog](CHANGELOG.md) · [limits and known issues](#limits-and-known-issues)
- [how it works](#how-it-works) · [building from source](#building-from-source)
- [support me](#support-me) · [licence](#licence)

---

## what it does

everything tim's launcher does, minus tim's launcher.

**your library**
- every epic game you own is in steam's library, installed or not, with steam's own install button, plus an
  "EPIC GAMES" collection and an "epic games" tab in big picture. a small EPIC badge marks them.
- artwork comes from steam when the game is also on steam, otherwise from steamgriddb (no key needed; one click adds
  your own free key if you want), otherwise from epic's store. it updates by itself, and art you set yourself is never
  replaced.
- steam's library filters and sorts (genre, features, players, reviews, metacritic, release date, size on disk) work on
  epic games too, and each one shows its steam deck compatibility.
- fortnite's modes (festival, rocket racing, save the world, lego fortnite) are their own library entries, like in tim's
  launcher.
- several pcs, one library: a game you have on two pcs is one row, and your collections, favorites and hidden games
  stay the same on all of them.
- search works with short names: `fn`, `rl`, `uefn`, `gta5`… try that in tim's launcher.
- unreal editor for fortnite is its own library entry. pre-orders show steam's pre-purchase state with the release
  date.

**free games** (steam settings → free games)
- **the free games claimer is an optional add-on**, off until you turn it on. it isn't part of weener's open source:
  turning it on downloads it from weener's server (stats.cantv.us), and weener runs it only if it carries weener's
  signature. it's a program by golfista that runs on your pc with your windows account's rights, like any app you
  install; it works through weener's requests, never through steam's debug connection.
- with it on, epic's weekly free games (and its holiday mystery games) are claimed for **every signed-in epic account**, and
  steam's free-to-keep games for your steam account, as soon as they're out. only while the pc is idle: no game
  running, no full-screen app, cpu and graphics card not busy. accounts go one at a time with a random pause between
  them.
- only free orders are completed and payment details are never touched. a captcha, an age check or a security
  check is never answered for you: the page says the game needs you and opens it in steam's browser.
- **low-quality free games are hidden** in steam's library (steam's own "hide this game", in its hidden collection):
  a score from steam's reviews, critics (opencritic), epic's player rating, whether the game is on steam and its
  normal price. only games you got for free and never installed or played; games you bought are never hidden, and a
  game you unhide stays visible. this part is in weener itself, with or without the add-on.

**installing and updating**
- steam's own install dialog, downloads page (speeds, graph, up next, scheduled, completed, footer bar), storage page
  (move, verify, uninstall) and properties (dlc, installed files, update behaviour) all work for epic games. updates
  follow steam's auto-update hours and show the same states a steam game shows (update queued, updating, patching…).
- **bring the games you already have**: games installed with the epic games launcher, heroic or legendary are picked up
  where they are. weener checks their files right after, like steam does with games it finds on a drive, and downloads
  only what's damaged or out of date. the first-start guide can also move them into your steam library folders. the
  epic games launcher itself is never uninstalled: weener backs up its files first and keeps it working, in case you
  ever miss it (you won't).
- steam's download speed limit, "allow downloads during gameplay" and "launch when complete" apply to epic downloads
  too. if your connection drops, the download waits and carries on by itself.
- a game and its dlc update as one download. steam's **verify integrity of game files** checks every file and
  downloads only what's damaged, and weener checks the files each install or update wrote before calling it done.
- **local network game transfer**, like steam's: another pc of yours running weener on the same network sends the
  files it already has, and only the rest comes from epic. steam's own setting decides who may send and receive. from
  downloads you can manage the other pc's downloads (change device) and install games on it.
- new installs go to `<Steam library>\steamapps\epic\<Game>`. an sd card or drive moved to another weener pc shows
  its epic games there too.
- downloading is done by [legendary](https://github.com/legendary-gl/legendary), an open-source epic client made by
  people who aren't tim.

**playing**
- press play in steam. weener starts the game signed in (online games such as fortnite included), waits until it exits
  so steam shows its overlay, and reports play time to epic. steam's launching, stopping and cloud-error dialogs are
  the ones you already know.
- **cloud saves** sync only when something changed, so there's nothing to wait for when nothing did. if the save on this
  pc and the one in epic's cloud both changed, steam's own cloud conflict dialog asks which one to keep.
- **play time** is epic's own total, so it counts every pc you play on, and last played follows you from pc to pc.
- a game's prerequisites (visual c++, easy anti-cheat) run once on first launch, like steam's install scripts.
- achievements (with epic rarity), hours, acquired date, news, friends who play, controller support and the game's
  features show on its steam page as for a steam game.
- several epic accounts can be signed in at once, and they stay signed in. the active one installs and plays; play
  can ask which account to use. an epic account can be linked to a steam account, so switching steam accounts
  switches epic accounts.
- `com.epicgames.launcher://` links (the website's launch buttons, fortnite.com islands) open through steam instead
  of waking up tim's launcher. epic store pages in steam's browser show play / install through steam, steam's price
  and reviews; steam store pages show the epic price, so you can see where your money goes.

**epic friends**
- an **epic friends** window that is steam's own friends list, filled with your epic friends: online status, the game
  and mode they're in, fortnite parties, nicknames, outfit pictures, linked platforms, and steam's friend requests
  view with mutual friends. also in big picture and the in-game overlay.
- your epic friends see **"Online - In Steam"** (or "Playing <game> on Steam", if you allow it) while an epic game
  isn't running, so they know you got out. steam's away and offline modes carry over.
- **chat** with epic friends in tabs of steam's own chat window, with steam's notifications and your whole epic
  conversation, including what you wrote on your phone or console. fortnite party invites appear as steam's invite
  block, with join.

**support a creator** (optional): weener can enter a support-a-creator code of your choice in the fortnite item shop
and at epic's checkout and keep it from expiring. prefilled with the author's code; change it or turn it off any
time. if tim's getting your money anyway, someone else might as well get a cut.

**your language**: weener follows steam's language. english and latin american spanish so far.

**feedback**: something broken? **steam settings → weener → feedback** sends a message straight to the author, with
weener's logs, steam's logs and screenshots if you attach them.

**coming later**
- **voice chat inside steam**: epic party voice in steam's own voice chat, so you can talk to your fortnite party
  without opening anything else.
- **steam deck**: already running on a real steam deck here (installs, playing through proton, cloud saves), but there's
  nothing to download yet. it will install through [decky loader](https://github.com/SteamDeckHomebrew/decky-loader).
  heads up: fortnite's anti-cheat doesn't allow the steam deck, and that one's on tim, not us.
- **other launchers**: riot games, gog and roblox get the same treatment: their games in steam's library, an
  account switcher inside steam, and updates handled by steam like a steam game's. more games, fewer launchers.

the full list of what's planned is in the **[roadmap](ROADMAP.md)**.

---

## install

you need **windows 10 or 11 (64-bit)** and the **steam desktop client**. you don't need the epic games launcher.

1. download **[`weener-setup.exe`](https://github.com/golfista/weener/releases/latest/download/weener-setup.exe)** and run it. it always installs the
   newest weener, even if you downloaded it a while ago.
2. click **install**. that's it: it downloads legendary, closes steam for a moment, installs weener and starts
   steam again. the setup is code-signed, but windows can still warn about a new file until enough people have run it:
   choose more info → run anyway.

(the release also has `weener-<version>-windows.zip` with `Install weener.cmd`, for installing without the setup.)

the installer adds exactly two things to your steam folder: **`secur32.dll`** (a small loader) and the **`weener\`**
folder. it refuses to overwrite a `secur32.dll` that isn't weener's. it downloads legendary from its official github
release and checks it against a pinned sha-256 before using it.

## uninstall

uninstall weener from windows settings → apps → installed apps (or, for a zip install, double-click
**`Uninstall weener.cmd`**, or run `tools\uninstall.ps1`). it removes `secur32.dll` and the `weener\` folder, and
hands `com.epicgames.launcher://` links back to the epic games launcher, if you really want tim back.

what uninstalling leaves alone:
- epic games you installed stay on disk. uninstall them in steam first if you want them gone.
- the epic games' steam shortcuts, the "EPIC GAMES" collection and their artwork stay in steam until you remove them.
- your epic sign-ins and settings in weener **are deleted** with the `weener\` folder, unless you tick "keep my
  settings and epic sign-ins" in the uninstaller.

to switch weener off without uninstalling, create an empty file `<Steam>\weener\disabled` and restart steam.

## first start

a short guide opens in its own steam window: import your epic games launcher games, sign in to your epic accounts (in
steam's browser; you can add several), choose what your epic friends see, set up steamgriddb artwork, and pick a
creator to support. every page can be skipped. open it again from **steam settings → weener**.

signing in happens in steam's own browser. if epic shows "verify you are human", tick the box yourself. "sign in with
steam" works on epic's page too.

---

## security

tim's launcher wants your trust. weener tries to need less of it.

- **your sign-ins are protected like steam's.** the epic website sessions, the epic online services token, the chat
  log and the local network key are encrypted for your windows user (dpapi, what windows and chrome use for saved
  passwords). legendary's own login files, which it must read as plain text, are in a folder only your windows user,
  system and administrators can open.
- **nothing inside steam can be driven from outside.** weener talks to steam over a private debugging *pipe*, never a
  network port, and web pages in steam's browser can't reach weener. the code running inside `steam.exe` is tiny (it
  starts weener's own process and hands it the pipe); a weener crash can't take steam down.
- **sign-in codes are read only from epic's own page** in steam's browser. weener never sees your password and never
  reads the clipboard.
- **links can't run arbitrary commands.** an epic launcher link can pass a game only fortnite's island switches.
- **patches turn themselves off** when a steam update changes what they target, instead of breaking steam.
- **local network transfer** follows steam's setting. connections are signed and encrypted, received files are
  checked against epic's hashes, and only your own pcs (same steam account) can see your games or manage downloads.
  with "steam friends" selected, a pc that claims a friend's steam account can receive game files; weener can't check
  that claim the way steam's servers can.
- **updates are signed.** self-update downloads only releases signed with the project's key, checks every file's sha-256, and rolls back a
  version that fails to start.

found a security problem? please open a private security advisory on this repository rather than a public issue.

## epic accounts and sign-in

- logins are legendary's, one per account, renewed automatically, so you're not logging in for the 900th time. if
  epic ends one, weener shows a quiet "sign in again…" state, never a pop-up. re-signing keeps your installs.
- **epic online services sign-in (for friends, status and chat).** epic doesn't offer other apps a way to read
  friends' status or to chat. to do it anyway, weener turns your login into a one-time code, signs in **briefly as
  fortnite's own client** (the public client id community tools use), gets an epic online services token, reads your
  friends' pictures, and **ends that fortnite session at once**. this runs while an epic account is signed in, steam
  is online and no epic game is running. epic could object to this.
- **"use my epic account avatar"** (on by default) does a similar short sign-in to read the avatar you picked. turn it
  off in steam settings → weener to use your last fortnite outfit instead.
- if epic asks an account to accept updated terms during sign-in, steam's dialog asks you; nothing is accepted unless
  you press accept.

## privacy

**free games**: the claimer add-on is downloaded only when you turn it on. to claim for an epic account that isn't the active one, weener puts that account's kept epic store
sign-in into steam's browser for the claim and puts the active account's back right after. to know which games were
free, it reads each account's epic order history (amounts and game ids only) and keeps, on this pc, which games came
through $0 orders. the list of free games comes from weener's server (stats.cantv.us), which reads epic's and steam's
public lists. scores use public data (steam's store, epic's store with opencritic) and are kept a week on this pc.

weener sends **usage stats** for its public stats page, [stats.cantv.us](https://stats.cantv.us) (on by default; turn
it off in steam settings → weener → share usage stats, or on the guide's first page). **crash reports**: when weener
doesn't start or a game launch fails, it asks whether to send one; with the switch on, errors after weener has started
are sent without asking. a report has weener's version, the error and the last lines of its log, with epic account ids, your windows user name and e-mail addresses
masked and log lines that name people (sign-ins, friends, invites, presence) left out. only the author can read them;
they're kept 30 days. every 5 minutes while steam
runs: a random id that changes every day, weener's version, the epic game running through weener, if any (its epic
app name and catalog ids, which are public; the page takes names and pictures from epic's catalog), and **epic's
proof that you're signed in** (an id token, signed by epic).

the proof is how the page counts only real players, each epic account once. **the stats service sees your epic
account id and display name when it checks the proof.** it doesn't keep them: it keeps a scrambled fingerprint of the
account instead (made with a secret key, so it can't be turned back into the id). the service is run by the author
and its code isn't public, so here is exactly what it keeps:
- while you're online (about 20 minutes after your last heartbeat): the random id, the game, and the account's
  fingerprint.
- for 30 days: which games were played on which day, under a fingerprint that changes every day (a game is only
  listed once two epic accounts have played it).
- the counts: players per game every 5 minutes for two days, each day's peak forever, and all-time peaks.
- countries: how many epic accounts were online from each country each day, kept forever and shown only to the author.
  cloudflare, which runs the server, works the country out from the connection; your address isn't kept. so that each
  account counts once a day, a scrambled mark that changes every day is kept until the day is over, without the country.
- unique users: an estimate of how many different epic accounts have used weener (a hyperloglog sketch: it can
  count accounts but can't tell whether any particular account is in it).

never your account id, your name, your friends or your address. turning the switch off sends one last message saying
so (only weener's version: no id, no proof, no game), so the page can count how many people opted out; after that,
nothing is sent at all.

the setup also sends one message when it finishes installing or uninstalling (only what happened: a new install, an
update or a reinstall, or an uninstall and whether you kept your settings, plus weener's version; no id), unless you
turned stats off. the author uses these counts, with github's download counts, on a private page.

**feedback** is sent only when you press send: your message, a way to contact you if you add one, and only the logs and
screenshots you tick or pick. weener's and steam's logs are cleaned like crash reports first; screenshots and files you
pick yourself go as they are. only the author can read it, and it's kept 90 days.

apart from that, weener connects to:
- **epic's services**, with your own login: library, downloads (through legendary), cloud saves, play time,
  achievements, friends, status, chat, parties, store pages and prices, wallet balance.
- **steam's store and apis**, to match artwork, prices and reviews for games that are also on steam (game titles are
  searched).
- **weener's server** (stats.cantv.us), for artwork of games that aren't on steam.
- **steamgriddb**, only if you set up your own key (game titles and that key).
- **protondb**, for the steam deck compatibility of games valve hasn't rated (only the game's steam id is sent).
- **fortnite.com**, only for support-a-creator, through steam's browser sign-in.
- **fortnite-api.com**, for fortnite outfit pictures (only cosmetic ids are sent).
- **github**, for weener's own updates.
- **other pcs on your local network** running weener, only when steam's local network transfer setting allows it.

everything weener keeps is in `<Steam>\weener\`. its logs record http status codes, never tokens, codes or messages.

---

## status

☑ seen working in a real steam · ◐ built, not fully tested · ☐ not built

| feature | status |
|---|---|
| library, collection, big picture tab, artwork, search short names | ☑ |
| install dialog, downloads, storage (move, uninstall), scheduled updates, dlc, update states | ☑ |
| verify integrity; checking written files after installs and updates | ◐ |
| launch, cloud saves, fortnite with easy anti-cheat, play time | ☑ |
| game prerequisites on first launch | ◐ (tested with stand-in installers) |
| several epic accounts; steam-account link | ☑ accounts · ◐ link |
| import from the epic games launcher, heroic and legendary (in place, or moved into steam folders) | ◐ |
| checking imported games' files | ◐ |
| local network transfer and remote installs | ☑ installs between two pcs · ◐ updates, stop transfer |
| epic friends window, status, pictures, big picture, overlay | ☑ |
| friend requests in steam's requests view | ◐ |
| receiving epic chat in steam's chat window | ☑ |
| sending epic chat, party invites (join) | ◐ (not yet tested with a friend) |
| prices and reviews on both stores, unreal editor for fortnite, controller support | ☑ |
| pre-orders | ◐ |
| one row per game across weener pcs; collections, favorites and hidden in step | ☑ |
| cloud conflict dialog, steam's download limits, library filters for epic games | ☑ |
| english and latin american spanish | ☑ |
| feedback from weener's settings | ☑ |
| coexisting with millennium | ◐ (tested with stand-ins) |
| self-update | ◐ |
| steam deck and linux (through decky loader) | ◐ runs on a steam deck, not released yet |
| macos | ☐ |
| voice chat in steam (epic party voice) | ☐ |
| riot games, gog and roblox (library, account switcher, updates through steam) | ☐ |

## limits and known issues

- steam updates can change the internals weener patches. affected features switch themselves off until weener is
  updated; the rest keeps working.
- remote play together needs real steam store games.
- epic doesn't share the status of people who aren't your friends yet, so friend requests can't show it.

---

## how it works

```
steam.exe ──▶ secur32.dll (weener loader) ── starts epicd and gives it a private debugging pipe into Steam's UI
                                  │
Steam's web helper (CEF) ◀─pipe─▶ epicd.exe (Rust, its own process)
                                    ├─ injects the UI bundle into Steam's UI before Steam draws it
                                    ├─ runs legendary per Epic account (installs, launch, cloud saves)
                                    ├─ talks to Epic's friends, status and chat services
                                    └─ launches games (`epicd launch <game>` is what each Steam shortcut runs)
UI bundle (TypeScript) inside Steam ── feeds Epic data into Steam's own React components
```

1. **loader.** a tiny stand-in for windows' `secur32.dll` in the steam folder (only steam's own `steamclient64.dll`
   loads it from there). when steam starts its browser process, it adds a private debugging pipe and starts `epicd`
   with it. if `epicd` is missing or crashes, steam works normally.
2. **epicd** attaches to steam's ui page over that pipe, injects the ui bundle and serves its requests.
3. **ui bundle.** steam's ui is a react app. weener wraps element creation and gives steam's own components epic data,
   through read-only views; each patch finds its target by shape and turns itself off if it's gone. no lookalike
   screens, no web page pretending to be an app.
4. **epic friends.** the friends window is steam's own friends list component fed a second, unconnected copy of
   steam's friends store holding epic friends; epic chats are steam's chat objects backed by epic.

details: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). plans and open work: [docs/PLAN.md](docs/PLAN.md).


## building from source

needs a stable **rust** toolchain (msvc target), **bun**, and windows powershell 5.1.

```powershell
# 1. The UI bundle first: epicd embeds ui/dist/weener.js when it compiles
cd ui
bun run build
bunx --bun tsc --noEmit -p .    # typecheck
cd ..

# 2. Rust workspace
cargo build --release -p weener-loader -p epicd
cargo test -p epicd -p weener-loader

# 3. Build and install into Steam in one step (closes and restarts Steam)
powershell -File tools\install.ps1 -Build -CloseSteam -StartSteam

# 4. The one-click setup (carries the epicd.exe and secur32.dll built in step 2; run it with --demo to
#    see it without installing anything). Named weener-setup.exe it installs the newest signed release;
#    renamed weener-<version>-setup.exe it installs exactly its own version.
cargo build --release -p weener-setup
```

the scripts build into `%LOCALAPPDATA%\weener-build\target` (set `CARGO_TARGET_DIR` to match when you run cargo by
hand). for development, `tools\install.ps1 -Dev -Build` makes a dev install: `tools\dev-ui.ps1` reloads steam's ui
with a new bundle and `tools\dev-epicd.ps1` swaps epicd, both without restarting steam. in steam's ui context,
`__weener.stats()` lists every patch with its hits and errors. a dev install also opens a local pipe for driving
steam (`tools\cdp.ps1`), limited to your windows user; don't use dev installs day to day.

releases are built by `.github/workflows/release.yml` from a `vX.Y.Z` tag: the setup, a zip, and a signed update
manifest.

## support me

weener is free and always will be. if it saved you from tim's launcher, you can say thanks here:

- **[github sponsors](https://github.com/sponsors/golfista)**: monthly or one-time, right here on github.
- **[ko-fi](https://ko-fi.com/golfista)**: buy me a coffee.
- **creator code `golfista` in fortnite**: enter it in the item shop (support a creator) and eligible purchases
  send me a cut, at no extra cost to you. tim's taking your money anyway, so someone else might as well get some.
  weener's support-a-creator setting can enter it for you and keep it from expiring.

starring the repo and telling your friends helps too.

## licence

**GPL-3.0-only**, with one additional term under section 7(b): the attribution **"weener by https://golfista.zip"**
must stay visible in weener's settings (steam settings → weener → about) in every copy and modified version. see
[LICENSE](LICENSE) and [NOTICE](NOTICE). (the licence row in that about section ends with a personal message for tim.
it's not part of the licence.)

- **legendary** (GPL-3.0) is downloaded as a separate, unmodified program and run as a subprocess; its source is at
  https://github.com/legendary-gl/legendary.
- code borrowed from **millennium** (MIT) keeps its notice.
- the epic games, playstation, xbox, nintendo and steam logos are trademarks of their owners and are used only to name
  the platform they stand for (vector paths from simple icons, CC0).
- weener is an independent project, not affiliated with valve or epic games. tim sweeney had nothing to do with it,
  and it shows.
