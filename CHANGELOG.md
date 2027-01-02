# changelog

what changed in each weener release. the newest is at the top. downloads are on the
[releases page](https://github.com/golfista/weener/releases).

---

## 0.12.10-alpha, 2 january 2027

### fixes
- **games showing up twice (or twelve times)**: with the same steam account on more than one pc, steam could add another
  pc's epic games to your library again each time steam started there. weener no longer causes it, and copies that are
  already there are hidden: one entry per game. entries you added yourself stay.
- **recently added games** are in the right place in the library's "recent" order again.
- **when a game can't start** for a known reason (it isn't installed, it belongs to another epic account, epic can't be
  reached…), the message is in steam's language and no longer asks to send a crash report.

## 0.12.9-alpha, 1 january 2027

please update if you play fortnite with weener.

### fixes
- **importing fortnite**: the check after bringing in a fortnite that was already on your pc always stopped with an error
  ("eof when reading a line"), so missing or damaged files weren't repaired. it now finishes, and only looks after the parts
  of fortnite you have.
- **no unreal editor through a second epic account**: starting fortnite with another of your epic accounts could download the
  unreal editor for fortnite (26 gb) by itself after the next steam start. it no longer does. if the editor was only half
  downloaded that way, weener stops there; it doesn't delete the files it already got.
- **updates with a second epic account** bring only the parts of fortnite you have, not all of it.
- **account window in big picture**: "change account" and the question which epic account to play with now show up in big
  picture with only one saved steam sign-in. before, play could wait for a window nobody saw.
- **signing out** of an epic account also deletes its picture, and weener checks that the saved sign-in is really gone.

## 0.12.8-alpha, 1 january 2027

### installs and downloads
- **fortnite's real size**: steam's install window said 157 gb for fortnite, because it counted every optional part. it now
  shows what really gets installed, about 44 gb. other games that come in parts show their real size too.
- **no unreal editor by surprise**: installing fortnite also downloaded the unreal editor for fortnite (26 gb more) if your
  epic account has it. it's now only installed when you tick it under dlc. bringing in an existing fortnite folder no longer
  adds it either.
- **one download**: a game and its add-ons are one download with one total. fortnite's lego and save the world files, which
  fortnite already brings, are no longer downloaded a second time.
- **stuck downloads start again**: a download that gets nothing for 2 minutes is started again by itself and goes on where it
  was.
- **going on after a failed install**: steam's window only asks for the space that is still missing, and all files are checked
  at the end.

### library and games
- **pictures come faster**: after the first sign-in, games you have installed and play most get their pictures first, and
  several are fetched at once.
- **refresh sign in while playing**: when steam signs in again during an epic game, the game's page no longer goes back to
  play, and fortnite's notifications stay at the bottom left.

## 0.12.7-alpha, 29 december 2026

please update: this fixes a bug that could empty your steam favorites.

- **steam favorites**: weener could open steam's cloud storage before steam had finished loading it. at some steam starts
  that emptied steam's favorites, and the steam games in hidden, on every pc of the account; a second, empty "epic games"
  collection could show up too. weener now waits for steam. every version since 9 december 2026 has this bug. weener can't
  bring back favorites that are already gone: they have to be added again.
- **one row per game**: a game you also have on another pc no longer shows two or three times in favorites.
- linux (in development): free space is read on the drive the games go to, and the easy anti-cheat check follows epic's
  current list.

## 0.12.6-alpha, 27 december 2026

- checked on the newest steam clients, regular and beta (december 2026). regular steam now builds its screens the way the
  beta does; weener works on both.
- big picture: in steam settings → weener, an account's buttons (sign out) no longer run off a small screen when steam
  isn't the window in front.

## 0.12.5-alpha, 22 december 2026

### installs and updates
- **imported games are checked**: a game brought in from the epic games launcher, found in a library folder or kept from
  before now has its files checked right after (validating in downloads), like steam does; damaged or old files download
  again. games an earlier weener imported without a check are checked once, about a minute after steam starts, so you may
  see validating after this update. fortnite saying "pak is invalid" can come from this: until you have this version, use
  steam's "verify integrity of game files".
- **fortnite updates**: its lego add-on no longer patches files fortnite's own update had just written, which damaged them
  and made weener download them again.
- updates of an imported game no longer read the whole game again every time.
- a finished update shows play right away instead of "update required" for a few seconds.

### cloud saves
- much quicker: weener only syncs when something changed, on your pc or in epic's cloud, and checks in the background
  like steam.
- big picture shows the cloud status with its icon on epic games.

### play time and last played
- play time is epic's own total, so it counts every pc.
- last played follows you across your pcs, in recent games and in big picture's home too.

### big picture
- an epic game comes to the front when it starts, instead of staying behind steam until you press resume.
- the account pills can be reached with the d-pad, and settings rows with several buttons fit small screens.
- the setup guide fits small screens, and signing in to epic takes you back to where you were.

### also new
- **feedback**: steam settings → weener has a feedback row under updates: write what's wrong and, if you want, attach
  weener's and steam's logs and screenshots.
- import games from heroic and legendary too, in place.

### fixes
- no more sound from pages weener opens in the background (game trailers playing out of nowhere while it claimed free
  games).
- opening an epic profile and then the store no longer leaves epic's page in the store tab.

---

## 0.12.4-alpha, 16 december 2026

### your epic games on all your pcs, like steam games
- **steam's own game ids**: each pc keeps the id steam gives a game, so new games no longer wait for a steam restart
  ("restart steam to finish syncing your game libraries" is gone). steam doesn't allow the same non-steam id on two pcs
  of one steam account and kept renumbering one pc's games at every start, which lost their icons, play button and
  the picture when streaming; a pc that had that keeps the ids steam gave it from now on.
- **one row per game**: another pc's copy of a game you also have here is left out of the library; that pc stays in
  the play button's device menu.
- **collections, favorites and hidden stay in step** across your pcs: adding or removing a game on any pc does it for
  every pc's copy.
- **stream from another pc** shows the game's picture on steam's loading screen, and asks which epic account to play
  with on the pc you're streaming to (if "choose the epic account when launching" is on).

### icons
- list icons show right away, without restarting steam.
- games no source has an icon for (some steam games, some steamgriddb ones) get one from the middle of their cover
  instead of windows' generic program icon.

### faster start
- on regular (non-beta) steam, weener no longer reloads steam's interface once at start; weener's part is up in about
  half a second.

### languages and setup
- weener's texts follow steam's language: english and latin american spanish (both of steam's spanish options).
- the setup guide works in big picture with a controller, and signing in to epic from big picture no longer leaves
  epic's page over the screen.
- after adding an epic account, the account switcher opens with the new account.

### fixes (from a full code review)
- the store's sign-in "!" clears as soon as you sign in.
- steam's own change account window stays steam's (it could come back as weener's after an epic sign-in).
- local network: your other pc is trusted from the first second after a start; switching steam accounts drops the last
  account's pcs and friends.
- the setup guide's creator code check shows the code you typed.
- desktop shortcuts made when installing keep working when a game's id changes.
- your own game status ends when the game closes.

---

## 0.12.3-alpha, 15 december 2026

### steam's library knows more about epic games
- **steam store details for epic games**: tags, genres and features (single-player, co-op, controller…), steam reviews,
  metacritic, languages and the release date, from the same game on steam when it's there, else from epic's own tags.
  steam's library filters (genre, features, tags, players) and sorts (release date, metacritic, steam review, size on
  disk) now include epic games.
- **steam deck compatibility** on epic games: valve's rating of the game's steam version, else protondb's rating mapped
  onto steam's labels (the details say where it comes from). games that are only on epic stay "unknown".
- **size on disk** for installed epic games (storage sort and the size under each game).
- steam's **installed** and **ready to play** filters list only epic games that are really installed (they listed all
  of them).
- **big picture**: epic games are in all games, and installed ones in installed / ready to play (steam leaves
  non-steam games out of those tabs).

### downloads like steam's
- **steam's download speed limit** and "suspend download limit" apply to epic downloads.
- **"allow downloads during gameplay"** (steam's setting and each game's own): epic downloads wait while a game runs
  and carry on after; a download you paused yourself stays paused.
- **"launch when complete"** on an epic download starts the game through steam when it finishes.
- local network transfers work between different steam accounts when steam's "game file transfer over local network"
  allows it (steam friends or anyone), like steam's own, and count in the download's size.
- a paused epic download shows steam's paused state and its real percent.

### cloud saves
- **steam's cloud conflict dialog** for epic games: when the save on this pc and the one in epic's cloud both changed
  since the last sync, steam asks which to keep (with both times) instead of the newer one silently winning. cancel
  stops the launch and moves nothing.
- a save changed on another pc while you play is never overwritten when the game closes.

### accounts and settings
- the account pills in the header are tiles you drag left or right in weener's settings, in the title bar and big
  picture.
- **nicknames for epic accounts**: hover an account's picture in weener's settings and click the pencil. the nickname
  shows everywhere in weener instead of the epic name (epic friends still see the epic name).
- **show my epic balance** can be turned off; turning it back on shows it again right away.
- weener's settings are worded like steam's own.

### safety and fixes (from a full code review)
- the installer checks the release's signature before installing, starts windows tools from the system folder, and a
  "just me" install is locked to your windows user.
- the folder with epic sign-ins is locked again if it's restored or moved.
- local network transfers answer only pcs on the local network that steam's setting allows (vpn overlays like
  tailscale count; hamachi and public addresses don't).
- epic refusing a request backs off instead of retrying fast; crash reports hide the pc name and addresses.
- moving a game never deletes a folder weener didn't create; stop acts only on the game it launched; removing dlc
  deletes its files; a signed-out account no longer stops the library refresh.
- stop ends the game at once like steam's, even during its first minute.
- epic friends: a closed game no longer stays shown, and a real game wins over "in steam".
- art from steamgriddb comes through weener's own server for games not on steam (no key needed).

### faster
- the library refresh only touches steam when something changed; art is checked 20 games at a time; download progress
  no longer rewrites files; installed games are read without starting legendary; smaller friends polling; logs rotate.

---

## 0.12.2-alpha, 15 december 2026

### fortnite's modes as their own games
- **fortnite festival, rocket racing, save the world and lego fortnite are their own games in steam**, like the epic
  launcher lists them. play opens fortnite straight into that mode; fortnite itself starts plain. installing,
  updating, verifying or moving a mode does it to fortnite, a mode can't be uninstalled on its own, and modes don't
  count twice in storage.
- each mode has its own cover, banner, logo and icon from weener's art server, and they change with the seasons by
  themselves. festival's logo sits in the middle of its banner.
- fixed: uninstalling unreal editor for fortnite could delete all of fortnite (it lives in fortnite's folder).

### launching
- **the first launch asks for the game's terms in steam's own eula window** when the epic account hasn't accepted
  them yet (fortnite's eula, epic's terms, a publisher's), like epic's launcher. accept records it with epic, cancel
  stops the launch.
- **launch choices in steam's own "select launch option" window**: rocket league's "launch without anti-cheat",
  "launch in vr" and the like.
- launch arguments: steam's launch options now understand steam's `%command%` form, and the epic games launcher's
  per-game additional command line is brought over once.

### art keeps itself current, like a steam game's
- art follows its source and updates by itself; only art you set yourself (through steam, your own icon, a file you
  replaced, a logo you moved) is kept.
- fixed: old art that stayed forever on some pcs (fortnite's 2017 art), and games showing their title twice on the
  banner (alan wake 2, control and others) after the steamgriddb key was lost. setting the key again in weener's
  settings brings steamgriddb's art back.
- epic shortcuts of games no signed-in account has any more (an account that was signed out) leave the library.

### game pages
- games that are also on steam get a **steam store page** link and a small steam logo next to the developer
  ("view on steam").

### updates
- updates no longer read the whole game before downloading and again after: files are checked while they download,
  and the check at the end only compares them.

### epic friends
- friends playing rocket league show under rocket league with its picture (they were under "other games" with n/a),
  and friends in fortnite no longer show as playing fortnite festival.
- the epic friends window keeps the size and place you give it.

## 0.12.1-alpha, 15 december 2026

### fewer restarts
- restarting steam right after closing it no longer needs a second restart for new epic games to get their shared
  ids: steam now waits a moment (at most 15 seconds) while weener finishes writing them.

### big picture
- switching epic accounts always brings the new account's friends: switching away from an account with no epic friends
  and back left the list empty.
- big picture's account page follows an epic account switch right away (it kept the old account until big picture
  was reopened).
- "signed in as golfista." no longer gets a second period after names that end in one.

### bad connections
- a download that can't reach epic (no internet, wi-fi dropped, epic unreachable) waits and tries again by itself,
  like steam ("content servers unreachable"): after 15 seconds, then longer, at most every 10 minutes, and carries on
  where it stopped. before, it failed and needed retry by hand. drops in the middle of a download were already ridden
  out (tested with a 5-minute outage).

### safer saves
- every file weener keeps (your games' shortcuts, per-game settings, downloads, accounts list, caches) is now saved the
  safe way: a crash or power cut mid-save leaves the previous version instead of an empty file. the shortcuts and
  per-game settings also keep a backup copy that's used if the file is ever damaged.

### epic friends
- **epic chats show your whole conversation**, the messages you sent and got on your phone, console or another pc
  too, loaded from epic when you open the chat, like steam's chat history.
- **offline epic friends show "last online 3 hours ago"**, the way steam shows its offline friends, from epic's own
  record.

## 0.12.0-alpha, 14 december 2026

versions are written the usual way from now on: 0.12.0-alpha, then 0.12.1-alpha, … (it was alpha0.11.00).

### epic friends
- **epic friends now use epic launcher's own connection**, the one that doesn't drop when fortnite signs in, for your
  friends, chat and invites; a small second connection only shows "online - in steam" to your friends while you're not
  in a game.
- **epic friends stop blinking offline**: weener keeps your epic friends' status through a dropped or renewed
  connection, the way steam and epic's launcher do, and only friends epic says went offline change. a short drop
  isn't shown at all, and weener reconnects within a second after renewing its epic sign-in (it waited 10 seconds),
  and within seconds after a network drop.
  while you're really offline (steam's offline mode, or epic unreachable for more than 30 seconds) your friends show
  offline, as before.
- **epic friends stay live while you play**: when fortnite's own sign-in ends weener's epic connection mid-game, weener
  reconnects within seconds the way epic's launcher does (no fortnite sign-in), so your epic friends, chat and invites
  keep updating in game (they all went offline before), and your fortnite status stays visible to your friends.
- reconnecting to epic takes about 2 seconds instead of 5–15.
- epic friends playing a game while epic's launcher (or another app of theirs) is open now show the game; they showed
  just "online" whenever the launcher updated their status.
- **epic friends inside big picture's friends panel**: they're now a fifth tab, with the epic logo, after favorites,
  friends, groups and chats in steam's own friends panel (L1/R1 get there), instead of a separate quick access tab.
  an epic friend's chat opens in the same chat pane as a steam friend's, and an epic message opened from
  notifications goes straight to it.
- opening an epic chat clears the new-message dot on that friend's notifications, as a steam friend's.
- big picture's notifications list shows an epic friend's platform icon (playstation, xbox, switch, phone, or epic on a
  pc) on their messages, like the pop-ups.
- after leaving big picture, opening an epic chat on the desktop works again without restarting steam.

### windows, like steam
- **epic games in windows, like steam's games**: each installed epic game is in windows' installed apps (name, icon,
  publisher, folder) and gets a start menu shortcut, so windows search finds it (steam's install dialog tick decides,
  on by default). its uninstall in windows opens steam's own uninstall confirm. the shortcut and the entry go when the
  game is uninstalled; the epic games launcher's old entry for the same game is hidden meanwhile, so its uninstall
  can't delete the files behind weener's back. weener's uninstaller removes them all.
- **install for everyone, like steam**: weener's setup asks "everyone on this pc" (picked, with windows' admin shield on
  the button) or "just me" (no administrator rights). for everyone, weener and your epic games are in installed apps for
  every user: a small weener service (weener-apps.exe in program files) writes their entries; it runs only for a few
  seconds when a game installs or uninstalls, then stops. a "just me" install can switch later: steam settings → weener
  → advanced → install for everyone. removing an install for everyone asks for administrator rights.

### free games
- exploring new ways of claiming free games.

### signed programs
- weener's programs and installers are now code-signed, so windows shows who made them instead of an unknown
  publisher.

### disk space, like steam's
- epic downloads hold the space they still need while they download, the way steam sets its downloads' space aside,
  so a steam download started meanwhile can't take it and leave the epic one failing halfway.
- a game that doesn't fit shows steam's own "not enough free disk space" in downloads, and waits: it starts again by
  itself once the drive has room (or with steam's retry). a drive that fills up halfway stops the download right away
  instead of letting it carry on broken.
- with one steam library, steam's install dialog now shows up when the game doesn't fit ("not enough space"), as
  steam's does, instead of starting a download that can't finish.
- play on a game whose update doesn't fit shows steam's "not enough disk space available to update this game".
- copies from another pc on your network no longer start when the drive can't hold them.
- uninstalling a game while it updates stops the update right away instead of finishing it first.

### also
- **uninstall weener from steam**: steam settings → weener → advanced → uninstall weener (asks first, then runs
  weener's own uninstaller).
- the setup guide's last page says "all set" with a check, the creator code page is tidier, and the steamgriddb page
  says why it's needed (pictures for epic games and games from other stores that aren't on steam).
- weener's settings are saved in one step: an epicd stopped mid-save could empty them (the setup guide came back and
  the steamgriddb key was gone).
- after a claim or a purchase, epic's "ready to install" box on its store pages turns into weener's install button
  every time (it sometimes stayed epic's), finds the game on edition pages (a deluxe edition installs the game you
  have), and opens steam's install dialog right away for a game already on one of your accounts.
- hiding free games has its own switches; it no longer stops when claiming is turned off.
- the installer closes itself 5 seconds after it finishes.

---

## alpha0.11.00 (0.11.0-alpha), 13 december 2026

### free games, claimed for you
- **a new "free games" page in steam settings**, under weener. epic's weekly free games are claimed for **every
  signed-in epic account**, and steam's free-to-keep games for your steam account, as soon as they're out. weener only
  claims while the pc is idle (no game, no full-screen app, cpu and graphics card not busy), one account at a time
  with a random pause between them. on by default; each account has its own switch.
- only free orders are completed and payment details are never touched. a captcha, an age check or a security check
  is left to you: the page shows "needs you" with **finish in steam's browser**. an account weener has no epic store
  sign-in for gets **sign in for <account>** (once; after that it claims by itself).
- **low-quality free games are hidden** in steam's library with steam's own "hide this game": a score from steam's
  reviews, critics (opencritic), epic's player rating, whether the game is on steam and its normal price. only games
  you got for free (from your epic order history) and never installed or played; games you bought are never hidden,
  and a game you unhide stays visible. the page lists what weener hid, with its score and an unhide button.
- based on [epic-free-games-claim](https://github.com/spin311/epic-free-games-claim) by spin311, rebuilt inside steam.

### also
- weener's pages in steam settings use steam's own controls on regular steam too (the free games page showed plain
  switches and buttons there).

---

## alpha0.10.08 (0.10.8-alpha), 13 december 2026

### fixes
- **fortnite's icon is always the default blue "F"** in steam's library list and on desktop shortcuts. on pcs where
  fortnite isn't installed it showed epic's seasonal app icon (purple this season).

---

## alpha0.10.07 (0.10.7-alpha), 13 december 2026

### fixes first
- **weener works on regular steam again** (not only the steam beta): since 0.10.05 weener showed nothing at all on
  steam's regular client, which still loads its interface the older way. it now finds steam's parts on both.
- **the epic friends window is the same on both**: only epic chats under "unread messages" (a steam friend's chat
  showed there), and the favourites strip for pinning epic friends shows on regular steam too.

### new
- **sign in with steam skips steam's "sign in" page**: when you pick "sign in with steam" on epic's sign-in, weener
  confirms steam's page for you, out of sight. if steam itself isn't signed in, its window shows so you can sign in.
- **no more flash of the sign-in code**: epic's last sign-in page now shows a loading screen instead.
- **the setup guide can finish before you add an epic account**: your epic games launcher games are imported as soon
  as you sign in (before, the import ran with no account and nothing could be moved).

### fixes
- **the installer closes everything weener runs** before it updates (a weener program still running made it fail
  with "being used by another process"), and replaces a file that's still in use.
- **the crash-report question shows above big picture** (it opened behind it).

---

## alpha0.10.06 (0.10.6-alpha), 13 december 2026

### fixes
- **weener's ui didn't start on some pcs with 0.10.05** (nothing of weener showed in steam). the start-up order is
  back as it was in 0.10.04, and if weener's ui still can't start, its log now says why.
- **the installer finds steam** when your windows account isn't an administrator (it asked for admin and then
  couldn't see steam) or when steam was moved.
- **fortnite gets steam input** for switch and generic controllers (weener had turned steam input off for games with
  controller support); other games keep steam's own default again.

### crash reports
- **when weener doesn't start or a game launch fails, it asks whether to send a crash report.** with "share usage
  stats" on (the default), errors after weener has started are sent without asking. a report has weener's version,
  the error and its last log lines, with epic account ids, your windows user name and e-mail addresses masked and
  lines that name people left out. only the author can read them; they're kept 30 days.

---

## alpha0.10.05 (0.10.5-alpha), 13 december 2026

### steam friends see you in game
- **while an epic game runs, steam shows you playing spacewar** (valve's test app, the way plutonium does it), so
  steam friends see you're in game. a switch in steam settings → weener → friends & status turns it off.

### launching
- **desktop shortcuts and steam://rungameid links ask which epic account to use too**, now on by default, in their
  own window that looks like steam's change account window (in big picture, steam's own pop-up). closing it cancels
  the launch.
- **launches are faster**: when weener already knows the game is up to date, legendary's own update check is
  skipped. if epic's one-time sign-in code doesn't come through, weener asks once more instead of starting the game
  without it.

### slow and unstable connections
- legendary tries again (up to 3 times) when a request to epic fails, and waits up to 60 s for epic instead of 10 s.
  the log names the real error, and a launch that fails because epic can't be reached says to check the connection.
- epic friends reconnect within a minute after the connection drops (it could take 5 minutes).
- fortnite's news loads much faster on high ping: one connection to weener's server, posts fetched several at a time.
- art and news come through weener's server (stats.cantv.us) and wait longer for it; if it can't be reached weener
  says so in its log and goes to epic and the playstation store directly.

### fortnite's art
- **cover, banner, logo and the "F" icon always come from weener's server**, for the current season, even with a
  steamgriddb key. a lookup that fails (no connection) no longer replaces good art with nothing.

### setup and sign-in
- **weener-setup.exe is now a small download (4 mb)** that downloads the newest weener, checks it against github's
  sha-256 and installs it, all in one window, with download speed and time left. the installer is now black with
  steam's colours.
- **steamgriddb works with a brand-new account**: weener asks for a username, creates the account and its key.
- **signing in no longer gets stuck when steam hides its browser pages from weener**: weener reads epic's code page
  with steam's browser session instead.
- adding an account shows a loading circle, the setup window comes back as soon as epic hands over the code, and
  leaving the sign-in (going to your library) cancels it and puts your account back.
- the creator code is saved and entered by itself after you sign in, instead of asking you to sign in first.
- the launcher import shows its progress and opens steam's move window once the games are in your library.
- the installer starts steam with your normal rights (not as administrator) and makes weener's folder writable for
  steam's user, which fixes "disk write error" and launches stuck on pcs where the steam folder needs admin.

### fixes
- the restart steam button turns orange right after the first library sync (it waited for another restart), and red
  while a weener update waits.
- friends who play: no rows with a "?" after switching accounts; your account no longer shows signed out of the epic
  store after leaving an unfinished add.
- add epic account works again after steam rebuilds its window; weener's settings buttons keep steam's look.
- desktop shortcuts show the game's icon; restart steam starts steam again when windows refused the first way.

---

## alpha0.10.04 (0.10.4-alpha), 12 december 2026

### fortnite's library art, this season's
- **cover and wide cover** are epic's own key art for the current season (they were the 2017 save the world art).
- **the banner and logo on fortnite's page** are the season's ps5 game hub art without the title, and the season's
  logo on its own. all four change with each season by themselves.

### faster art and news, through weener's server
- weener's server (stats.cantv.us) keeps the current art links and fortnite's news, and checks them every 30 minutes,
  so new art shows within the hour and the news on fortnite's page loads faster. if the server can't be reached,
  weener says so in its log and reads epic and the playstation store itself.

### launching
- **desktop shortcuts and steam://rungameid links ask which epic account to use too**, when "choose the epic account
  when launching" is on: in their own window that looks like steam's change account window, so steam's main window
  isn't taken over. in big picture it's steam's own pop-up. closing it cancels the launch. steam's play button works
  as before.
- **desktop shortcuts show the game's icon** (they showed a blank page): weener's icons are also .ico files now, and
  shortcuts made before are fixed.

### fixes
- **add epic account opens epic's sign-in again**: it could load in a browser steam wasn't showing.
- leaving an unfinished add no longer leaves the active account looking signed out of the epic store until a switch.
- **friends who play**: no more rows with a "?" and no name after switching accounts.
- weener's settings buttons keep steam's look (they could lose their padding).
- **restart steam starts steam again**: it could close steam and leave it closed.
- usage stats count again after epic changes the keys it signs with.

---

## alpha0.10.03 (0.10.3-alpha), 11 december 2026

### steam cloud, like a steam game
- **cloud status no longer says "unknown".** weener now checks every installed game's saves against epic's cloud (when
  steam starts, every hour, and when you open a game it hasn't checked yet), and the play bar says what a steam game
  would: **up to date**, **out of sync**, **checking**, or **sync failed**. nothing moves during a check.
- **steam's retry works on epic games**: click an out of sync or failed cloud status and steam's own dialog syncs the
  saves for real, newer side wins.
- **fix: some games' saves were never synced.** a game whose save folder legendary hadn't been told yet was skipped on
  every sync, while weener counted it as done. legendary now sets the folder it works out from the game's own data,
  like the epic launcher does. those games show out of sync until their next play or a retry.

### removing an epic account, like steam
- **installed games stay** when you remove the account that owned them, with steam's **purchase** button (it opens the
  epic store page). sign in to an account that owns one and it's taken over in place, nothing downloaded. you can
  still uninstall them without an account.

### downloads and installs
- **files are checked as each one finishes downloading**, instead of all at the end in steam's validating step.
- **dlc and install-component changes wait for steam's auto-update hours**, like a steam game's (update queued, steam's
  update button, scheduled in downloads), and start by themselves inside those hours.
- a second component change made while one waits or runs is no longer dropped; fortnite's components no longer show
  twice in properties → dlc when two epic accounts have it.
- **fix: a steam game's download page showed no "downloading data" or graph** while weener was loaded (steam's
  download lists are kept per device now).
- the launcher import's moves show steam's **move content dialog** in settings → storage, so the main window stays
  usable; one move at a time, like steam (another move answers "busy"); the progress bar fills (it stayed empty, also
  in storage's own move dialog).

### library
- **adding an account with lots of games is much faster**: games go into steam 8 at a time and the epic games
  collection fills as they arrive (177 games took over 2 minutes).
- library refreshes no longer pile up after a sign-in.
- **fix: fortnite and some other games showed steam's generic icon** on a pc where their shortcut had no icon set.

### friends and status
- your epic status ("playing <game> on steam", steam's offline mode) is sent again every minute, so a weener restart
  no longer leaves only "in steam" until the game changes.
- an epic chat opened from the epic friends window inside a game's overlay opens in that overlay.
- big picture: the desktop overlay's epic friends window closes when big picture opens (it showed as a black box).

### big picture
- the play button follows epic updates (it kept saying play while an epic update ran).
- the weener updates row is built like steam's software updates row, same button width; "last checked just now."

### first-start guide
- the creator code page has an **apply** button: fortnite.com checks the code (green check if it's found, red x if
  not). back is on the left of next and skip.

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
