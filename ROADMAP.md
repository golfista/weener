# roadmap

what weener will support next. no dates, because tim's launcher taught us all what happens when you promise things.

☐ not built · ◐ built, still being tested

want something that isn't here? open a [feature request](https://github.com/golfista/weener/issues/new/choose).

---

## finishing the alpha

things that already exist in weener but haven't been fully tested in a real steam yet. they get finished before
anything new.

- ◐ **sending epic chat messages** from steam's chat window to a friend in fortnite, and clear errors in the chat when
  epic refuses one.
- ◐ **fortnite party invites end to end**: join from steam's invite block and land in the party when fortnite opens.
  inviting friends from steam ("invite to party") too.
- ◐ **install components as dlc**: choosing or removing fortnite's high quality assets (and other games' optional
  parts) from properties → dlc.
- ◐ **epic games launcher import**: the first-start guide moving your launcher games into your steam library folders,
  and undoing it from settings.
- ◐ **game prerequisites** (visual c++, easy anti-cheat) running on first launch with windows' admin prompt, like
  steam's install scripts.
- ◐ **steamgriddb artwork** for games steam and epic have no art for.
- ◐ **epic achievements in the steam overlay**, not just on the game page.
- ◐ **your own account playing on another device** (phone, console) showing in steam.
- ◐ **running next to millennium** with millennium actually installed (tested with stand-ins so far).
- ◐ **pre-orders** turning into normal installable games on release day.

## coming next

- ☐ **voice chat inside steam**: epic party voice in steam's own voice chat, so you can talk to your fortnite party
  without opening anything else.
- ☐ **reuse game files between epic and steam**: own a game on both stores, or buy it on steam later (after realizing
  the epic version sucks), and weener hands the files you already downloaded to the steam version, so steam only
  fetches what's different instead of the whole game again. works the other way too.
- ☐ **game linking**: own a game on steam and on epic? link them into one entry in your library, automatically or by
  hand. play uses the steam copy, and when it can't (someone in your steam family is already playing it, or steam
  won't let you for some other reason), it falls back to the epic copy. so two people can play the same game
  together while owning it only once on each store.
- ☐ **news for more games**: epic's own news posts on more game pages (only fortnite has them today; games that are
  also on steam already show steam's news).
- ◐ **[weener stats](https://stats.cantv.us), like steamdb**: a public site listing every game weener supports (today every epic games store
  game, later riot, gog and roblox too), with how many people play each one through weener right now, daily peaks
  and its whole history since day one (nothing is ever deleted), plus how many people use weener. only real players count (epic's proof that an account is signed in, each account once); the service keeps no account ids, names or addresses. the site is up; installs start
  reporting with the next weener release.
- ☐ **hide the freebies**: weener can tell which epic games you claimed for free from your epic order history. a
  switch hides the ones you never installed or played with steam's own hide this game, and keeps them in an "epic
  freebies" collection for when you want one. your library, minus the slop. free-to-play games like fortnite are
  never counted as freebies.

## faster

- ☐ **performance**: a faster first start, a faster library sync, less memory used inside steam, and a lighter
  background process. weener should cost you less than tim's launcher did, and that bar is on the floor.

## accounts and steam community

- ☐ **simpler sign-in**: sign in to epic through your steam account, so adding an account takes one click instead of a
  password, a captcha and a code from your phone.
- ☐ **linked accounts on your steam profile**: link your epic (and later riot, gog and roblox) accounts to steam and
  show them on your steam community profile, so friends can find you everywhere.
- ☐ **steam community support**: epic games on the steam community side too: the community hub, discussions and
  guides of the game's steam version where it has one, and your epic games on your steam profile.

## other launchers

the same treatment epic got, for more stores. their games in steam's library, installed and updated through steam
like steam games, and their accounts switchable from inside steam.

- ☐ **riot games** (valorant, league of legends): games in steam, riot account switcher inside steam.
- ☐ **gog**: your gog library in steam, downloads and updates through steam.
- ☐ **roblox**: roblox in steam, with an account switcher inside steam.

## more platforms

- ☐ **steam deck and linux**, installed through [decky loader](https://github.com/SteamDeckHomebrew/decky-loader).
  weener's core already builds and runs on linux; it still needs testing in a real steam there. heads up: fortnite's
  anti-cheat doesn't allow the steam deck, and on linux it needs epic's newest anti-cheat requirements (weener will
  tell you exactly which one your pc is missing). that one's on tim.
- ☐ **macos**: later. games with easy anti-cheat (fortnite) don't run on macos at all.
