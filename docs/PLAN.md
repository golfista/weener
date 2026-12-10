# weener — build plan

Windows first. Each milestone ends with a "done when" test that the user can watch happen in their own
Steam. Rules and decisions live in [../CLAUDE.md](../CLAUDE.md); how it works is in
[ARCHITECTURE.md](ARCHITECTURE.md); the design mockups are at
https://claude.ai/artifact/BPu58u2UzyG2zfTB8CTqwX.

Status key (same in every document): ☑ verified (seen working in the user's real Steam, or measured) ·
◐ built, untested or partly tested · ☐ not built. Last reviewed 2026-12-09 (code at the last commit plus the uncommitted working tree: onboarding, SteamGridDB one click,
Support-A-Creator, game prerequisites, start-up freeze fix, presence changes).

---

## Summary

| Milestone | State |
|---|---|
| M0 Groundwork | ☑ |
| M1 Injection spike | ☑ |
| M2 Bridge, WEENER tab, Settings | ☑ |
| M3 Accounts and library | ◐ (art lookup through SteamGridDB with the one-click key; launching a game owned only by the second account) |
| M4 Downloads, install dialog, Storage | ☑ |
| M5 Launch, cloud saves, online games | ☑ |
| M6 Game page parity and Big Picture | ☑ |
| M7 Millennium coexistence | ◐ (stand-in tested; real Millennium not run) |
| M8 Epic social (friends, presence, chat, invites) | ◐ |
| M9 Epic links, store pages, ownership, DLC, launching states | ◐ |
| M10 Preset shortcut ids | ☑ applied · ☑ new purchases at Steam exit |
| M11 First-run guide, SteamGridDB one click, Support-A-Creator, game prerequisites | ◐ |
| M12 Stability and dev tooling (start-up freeze, MobX safety net, elevated Steam) | ◐ |
| Self-update | ◐ built, off until the repo is public |
| Linux | ◐ stand-in tested · ☐ real Steam |
| macOS | ☐ |
| Going public | ☐ |

---

## M0 — Groundwork ☑
- ☑ Trace how Millennium gets into Steam (`docs/ARCHITECTURE.md` §1).
- ☑ Pick a loader slot that can coexist with Millennium: `secur32.dll` (psapi and version.dll never load from
  the Steam folder; see CLAUDE.md §3).
- ☑ Evaluate legendary. It covers speeds, verify, cloud saves, accounts, launcher import and online launch.
- ☑ Design mockups built on captures of the real client (10 boards).
- ☑ Write `CLAUDE.md` and this plan.

## M1 — Injection spike ☑
Goal: our code runs inside Steam's UI, and removing it leaves Steam untouched.
- ☑ `loader/`: `secur32.dll` proxy, loaded by `steamclient64.dll`. `DllMain` acts only in `steam.exe`.
- ☑ Hook `CreateProcessInternalW` (retour). When the steamwebhelper browser process starts (no `--type=`), add
  `--remote-debugging-pipe --remote-debugging-io-pipes=<r>,<w>` (plus `--disable-blink-features=
  AutomationControlled`, so Cloudflare's check works) and pass the pipe handles through a `STARTUPINFOEX` handle list.
- ☑ Start `epicd.exe` and hand it the other end of the pipes; a watchdog restarts it. If `epicd` is missing, log it
  and carry on, so Steam stays normal.
- ☑ `epicd`: CDP client over the pipe (null-byte-framed JSON), attached to SharedJSContext.
- ☑ `tools/install.ps1` / `tools/uninstall.ps1`: check Steam is closed, copy, verify; uninstall removes exactly what
  install added (the Steam folder is left as it was; see README for what lives outside it).
- ☑ Detect Millennium (M7 replaced "stand down" with sharing the pipe).

## M2 — Bridge, WEENER tab, Settings ☑
- ☑ Two-way messages: UI → epicd through `Runtime.addBinding`, epicd → UI through `Runtime.evaluate`.
  Request/response with ids, plus push events.
- ☑ Re-inject automatically when SharedJSContext reloads; dev hot-swap of epicd and the UI.
- ☑ UI bundle: TypeScript + bun, injected at document start; module access via Vite chunk `import()`.
- ☑ Patch registry (jsx-runtime element hook): patches match stable shapes, turn themselves off on error;
  `__weener.stats()`.
- ☑ WEENER tab (Steam's own supernav component) with Epic accounts and Settings (cloud saves, SteamGridDB key,
  account picture, show Steam game on Epic).
- ☑ Epic account switcher at the top right, built from Steam's account menu (Account Details, Wallet, Rewards,
  Redeem, Friends & Chat, Change Account, Sign Out), with the account picture.

## M3 — Accounts and library ◐
- ☑ Bundle legendary 0.21.1 (SHA-256 pinned in install.ps1) in `weener\legendary\`.
- ☑ Sign-in inside Steam's browser (authorization code read over CDP), Epic Games Launcher login import, sign out.
  One `LEGENDARY_CONFIG_PATH` per account.
- ☑ Several accounts: add (keeps the current one active), switch, merged library, launch with the active account;
  switching saves/restores the website session per account. Tested with a real second account (2026-12-07).
  ☐ Launch a game owned only by the second account.
- ◐ Accounts are ordered by last use on this PC, like Steam's own list (`lastUsed` in `accounts.json`, set when an account
  becomes active or signs in; every list comes from `accounts.list`; user, 2026-12-08).
- ☑ Expired logins: shown quietly on the switcher (grey, red "!", "Sign in again…"); re-sign-in keeps the account
  folder (installs, manifests).
- ☑ Game list from every account, merged, one non-Steam shortcut per game; EPIC GAMES collection kept in sync.
  Unreal Engine marketplace items (Fab projects/plugins) are left out, as in the Epic Games Launcher; shortcuts
  for items that leave the library are removed.
- ☑ Launcher import (automatic once an owning account is signed in; nothing downloaded): Fortnite and Rocket
  League from the user's launcher install folder.
- ◐ Artwork: Steam official art and Epic store art ☑, cached, user art never touched, installed games' own exe
  icons ☑; SteamGridDB: ☑ the person's own key in one click (M11); ☐ the lookup by exact title tested with that key.
- ☑ Epic Games Store signed in inside Steam's browser (verified 2026-12-07 after signing in with Steam: the store
  shows the account, Wishlist, Gifts, Cart). The website session is only cleared on a switch or sign-out; an ended
  session is flagged on the switcher. Automatic sign-in by exchange code stays **paused** (CLAUDE.md 1.5).

## M4 — Downloads, install dialog, Storage ☑
- ☑ Job queue in epicd: install / update / verify / repair / move / uninstall, pause (kill) and resume (re-run).
- ☑ legendary progress (Heroic's regexes) → bytes, total, speeds, ETA.
- ☑ Install dialog = Steam's real dialog fed Epic data; one library → no dialog. `<library>\steamapps\epic\<Game>`.
  Install time/size shown before installing.
- ☑ Downloads page = Steam's real page: active slot, graph, Up Next, Completed (kept across restarts), footer;
  installs read "Downloading data / Installing files" like Steam's; Steam's Download Complete toast.
- ☑ INSTALL / Uninstalling states on the game page and library; a finished download shows Play at once.
- ☑ Settings → Storage: Epic games per drive with real sizes, EPIC badge and an "Epic Games" usage-bar segment;
  Move (also across drives), Verify, Uninstall. Move and Uninstall verified 2026-12-08 through Steam's own Storage
  buttons (Move Content dialog, confirmation): the row and the segment follow, and a library folder's
  `weenermanifest_*.json` goes once its game folder is gone. One EPIC logo per picture (a badge inside a badged
  capsule stands down). Steam's folder-change notice also fires once the library knows the result of a move/uninstall.
- ◐ Moving a game keeps the Epic Games Launcher (never uninstalled) pointing at it: its manifest and install list are
  rewritten (`egl::repoint`).
- ☑ Updates queued in Steam's scheduled update hours.
- ☑ DLC in Steam's DLC section and Properties → DLC (install/remove, sizes).
- Verified on real installs (Delores, Loop Hero) and moves (Q: → D:).

## M5 — Launch, cloud saves, online games ☑
- ☑ `epicd launch <AppName>`: active account (imports the install into it if needed) → `sync-saves` down →
  `legendary launch` (exchange-code login) → waits for the game process → `sync-saves` up → reports play time to
  Epic.
- ☑ Fortnite launched from Steam, signed in, with Easy Anti-Cheat (Windows) and the overlay.
- ☑ Launching (with CANCEL and the task line) and Stopping states like Steam's.
- ☑ Errors shown in Steam's style; expired logins on the account switcher.
- ◐ Game prerequisites (VC++ redistributables, Easy Anti-Cheat's service) run once before a game's first launch, always
  as administrator so Windows' UAC prompt shows every time (user, 2026-12-08): Steam's "Running install script" step,
  Steam's "Setup failed" dialog (Continue anyway / Cancel) on failure; games the Epic Games Launcher installed are marked
  done without running. Tested with stand-in setups; ☐ not yet with a real installer and its UAC prompt.

## M6 — Game page parity and Big Picture ☑
- ☑ Steam-game parity: achievements (Steam's UI, with rarity), acquired date, Epic play time (active account's),
  info panel, Properties as a Steam game (with an Epic Games Store row), Manage menu, cloud status, achievements
  refreshed after a session, links row (Store Page / DLC or Item Shop / Support).
- ☑ Big Picture: Epic games in Home/Library, tabs trimmed to what Epic has, achievements and play time.
- ☑ EPIC badge on library covers (desktop grids and Home shelves) and Big Picture covers; an "Epic Games" Big
  Picture library tab after Non-Steam; an "Epic Games" Home shelf (added once).
- ☑ News of the Steam twin of an Epic game opens in Steam's news reader on the Epic game's page (verified 2026-12-08, The
  Angler). ◐ "View all friends who play" opens the Epic Friends window; the "playing now" list is held for 30 s while
  presence refreshes so the section doesn't blink.
- ☑ Compare every mockup board side by side with the real client (2026-12-07). Library, game page, Downloads,
  install dialog, Big Picture Home/Library match the boards; Storage got the EPIC row badge and an "Epic Games"
  segment + legend item. Where a board differs from a later user decision, the decision wins: weener's options
  live in WEENER → Settings (not Steam Settings), launcher installs import automatically (no import panel), and
  the game page shows Steam's own stats (no extra Epic panels; the account is in Properties → Installed Files).
  Games with no logo anywhere (Fortnite) show Steam's title text until SteamGridDB has a key.

## M7 — Millennium coexistence ◐
- ☑ Detect Millennium (files) and share Steam's debugging pipe instead of standing down.
- ☑ Loader splices into Millennium's pipe when its hook runs inside Millennium's; leaves the launch to Millennium
  (and logs it) when it runs first; own pipe when Millennium's hook never runs.
- ☑ CDP relay in epicd: one pipe to Chromium, Millennium as a guest client, ids remapped, sessions routed per
  client (unit tests).
- ☑ Stand-in test `tools/test-coexist.ps1`: all three cases pass with the real loader and epicd (also in CI).
- ☑ New loader installed in the real Steam (2026-12-07); without Millennium it uses its own pipe as before.
- ☐ Run with real Millennium (needs it reinstalled and the new loader installed, Steam closed). If real Millennium
  loads first, add the CreatePipe interception (docs/ARCHITECTURE.md §3).
- **Done when:** Millennium and weener both load, and both work after Steam restarts.

## M8 — Epic social ◐ (user, 2026-12-08)
Friends, presence, chat and invites, all drawn by Steam's own components (CLAUDE.md §9, §11, §12).
- ☑ Approved EOS sign-in chain (Fortnite session ended at once) + STOMP connection; friends' presence over EOS.
- ☑ Epic friends window: Steam's own Friends List component fed a second instance of Steam's friends store
  (stand-in ids 3.9e9–4.2e9); online/in-game/offline groups, Epic game icons, rich presence line, nicknames with
  original names, outfit pictures on their colours, pins kept locally, status menu sets the Epic status, closing
  hides the window; opens in ~0.2 s with 443 friends; follows the active Epic account; menus look like Steam's.
- ☑ Own presence "In Steam" (Epic puts the state in front: "Online - In Steam" / "Away - In Steam"; user, 2026-12-09), steps
  aside while an Epic game runs, Steam offline mode takes Epic offline; Epic pill colours like Steam's (online/in
  game/offline/away).
- ◐ Presence follows Steam more closely (2026-12-09): away mirrors Steam's state including its automatic idle-away, the
  state is re-sent to epicd every minute, "playing elsewhere" is re-read every 30 s, the EOS token is kept on disk
  (`eos-token.json`) so an epicd restart doesn't leave weener disconnected while a game runs, friends' outfits are kept
  (`social-avatars.json`), and the Epic window's own row counts as in game while an Epic game runs here.
- ☑ Epic messages raise Steam's Friend Message toast from the friend (name and picture); clicking opens the Epic chat.
- ☑ Epic chats open in Steam's own chat window as tabs, Epic-backed (history, receive); class guard so no Epic
  conversation (even restored ones) reaches Steam's servers; attachments/voice/group invite/typing hidden in Epic
  tabs; restored tabs redraw once friends load.
- ◐ Chat **sending** (signed DMs) — built, not tested end to end with a friend.
- ◐ Setting "Show my Steam game on Epic" ("Playing <game> on Steam"); the settings whitelist now accepts it. The guide
  has a page for it with a preview of your row as friends see it (M11).
- ◐ Own account playing on another device (EOS presence + party check; pill green, own row shows the game, own
  presence removed) — built after the XMPP path proved empty; to be tested with a phone/console.
- ◐ Friend hover card: linked platforms with real logos instead of Steam Level, game art — built (latest commits).
- ◐ Party invites: second STOMP subscription, `party.v2.INVITE_CREATED` → Steam toast **and Steam's own invite
  block in the inviter's Epic tab**; its Join accepts the party invite (EOS join + connect) and opens Fortnite.
  Built (latest commits) — **not yet confirmed with a real invite**; whether Fortnite then loads into the joined
  party is unknown.
- ◐ Sent invites: after Invite to Party (the "+" menu or the friend menu) Steam's own invite block from you ("You invited …
  to play Fortnite") goes into that friend's Epic chat tab (2026-12-09); not yet seen on screen.
- ☑ **Fortnite status fixed (2026-12-09):** Fortnite reads Online/Away and Invite from the internal status
  (`presence/internal/v1/_/…`, `party.invitable`), now published next to the public one; "Online - In Steam" seen on the
  user's phone. The previous-connection removal stays off.
- ☐ Remaining: see "Remaining work" below.

## M9 — Epic links, store pages, ownership, DLC ◐ (user, 2026-12-08)
- ◐ `com.epicgames.launcher://` links taken over for the current user and run through Steam (launch/install/store,
  `arg=` passed through, unit-tested parsing).
- ◐ Epic store pages in Steam's browser get "In Library" Play/Install/Play-on-Steam buttons.
- ◐ Ownership: another signed-in account owns it → "Switch"; nobody → Purchase.
- ☑ DLC (Steam's DLC views), Fortnite "Item Shop", DLC store links.
- ☑ Epic logo on Downloads rows, badges, Storage rows; Download Complete toast.
- ☑ Per-account hours (the active account's).
- ◐ The merged Epic balance is read again right after a purchase and 8 s later (Epic's wallet can lag a moment).

## M10 — Preset shortcut ids ☑ (user, 2026-12-08)
- ☑ id = hash of Epic namespace + catalog item id; never collides with other non-Steam shortcuts; per Steam account.
- ☑ Exact `shortcuts.vdf` reader/writer; carry-over of art, collections, screenshots, weener's records; backups.
- ☑ Dry run and apply tools; applied on the user's PC (203 shortcuts, 753 art files moved).
- ☑ New purchases get their preset id when Steam exits (`epicd preset-ids-on-exit`; verified 2026-12-08). ☐ Steam's own
  per-app playtime/last-played is not moved by the code (check whether it matters; Epic hours come from Epic).

## M11 — First-run guide, SteamGridDB one click, Support-A-Creator ◐ (user, 2026-12-08/09)
- ◐ **First-run guide** (`ui/src/pages/Onboarding.tsx`): its own Steam window like Steam's survey prompt (`showModal` with
  `bForcePopOut`, so Steam stays usable), built from Steam's own modal, dialog, checkbox and dropdown, found in Steam's
  code by behaviour. Shown once after start (`onboardingDone`), re-opened from the WEENER page. Pages: Welcome · Import
  Epic Games Launcher games · Add your accounts · Show your Steam game on Fortnite and Epic? (with a preview of your row) ·
  SteamGridDB · Support a creator · Finished. Pages seen on screen.
  - ☐ The Finish run end to end: `launcher.migrate` imports the launcher's games, moves them like Steam's Move to
    `<library>\steamapps\epic` (rename on one drive, copy across), repoints the launcher's own manifests and install
    list, takes the launcher out of Windows startup (a tick) and closes it. **The Epic Games Launcher is never uninstalled.**
- ☑ **SteamGridDB in one click** (`epicd/src/sgdb.rs`, RPC `sgdb.setup`, also WEENER → "Get my key"): Steam OpenID in a
  minimised Steam browser window reads the person's own API key (created if none); ran on the user's PC in about 2 s.
  The key is stored, never logged.
- ☑ **Support-A-Creator** (`epicd/src/sac.rs`, RPCs `sac.current` / `sac.apply`): fortnite.com's own requests with Steam's
  browser cookies, no extra Epic sign-in. Submitting the code already set removes it (the site's form toggles), so a
  refresh is remove + apply; verified on the user's account. Daily refresh when on (`sac.json`).
  - ◐ The Item Shop prompt (first time, then weekly; `ui/src/epic/creatorCode.ts`) in Steam's dialog, and WEENER →
    Settings → Support a creator: built, not seen yet.
  - ☐ Epic checkout: the saved code filled into "+ Creator Code" under the payment method, or one button "Support weener on
    EGS!" (decided 2026-12-08, not built; never touches payment details).
- ☐ Remaining: run the guide's Finish end to end (see above).

## M12 — Stability and dev tooling ◐ (2026-12-08/09)
- ◐ **Start-up freeze fixed.** A second chunk scan in `friendsPlay.ts` imported every chunk Steam had only preloaded and
  read a property off every export from start-up on; on most starts that left Steam's MobX stuck mid-batch (pages
  didn't switch, Settings/Properties never opened, no error). Now there is one scan (`modules.ts`: only chunks Steam had
  run, `initiatorType` script/other), lookups read own-property descriptors, and boot-time searches wait for
  `__weener.readyAt`. The UI bundle also boots only in SharedJSContext (not in Steam's pop-up documents).
- ◐ **Safety net** `ui/src/steam/mobxGuard.ts` closes a batch left open for 2 s (`__weener.mobxRecoveries`); the debug
  tracer `ui/src/debug/mobxTrace.ts` (`localStorage weener.traceMobx=1`, `__weener.mobxTrace()`) records where a stuck batch
  opened; `localStorage weener.patchesOff` and `__weener.setPatchesOff()` turn patches off for bisecting.
- ◐ **Elevated Steam** (the user often runs Steam as administrator): the dev pipe grants SYSTEM, administrators and the
  interactive user at medium integrity, and `tools\dev-epicd.ps1` asks epicd to exit through `weener\dev-restart`
  (it can't stop an elevated epicd). Dev flag files `dev-noattach` / `dev-nobundle` tell the loader apart from the UI
  when tracing a Steam problem.
- ☑ Rule learned: swap epicd and the UI in two steps (epicd first, wait until it is up, then `dev-ui.ps1`; check
  `__weener.bootedAt`), otherwise the new epicd never reloads the UI.
- ☐ Remaining: confirm the freeze fix over several clean starts (the safety net stays until then).

## Self-update ◐ (user, 2026-12-07)
- ☑ epicd updater (`epicd/src/update.rs`): signed manifest (Ed25519, compiled-in key), SHA-256 per file, staged then
  applied at the next epicd start, loader replaced by renaming the loaded DLL, `.prev` copies, rollback after 3 starts
  that never reach Steam's UI, never in dev installs. Unit-tested, including replacing a loaded DLL and verifying a
  signature made by the release script.
- ☑ `tools/sign-update.mjs` and `.github/workflows/release.yml` (vX.Y.Z tag, must match Cargo.toml).
- ☐ **Off until the repo is public** (user's choice). Then: create the signing key (who keeps it is the user's call),
  set the `WEENER_UPDATE_KEY` secret, set `PUBLIC_KEY` and `ENABLED`, set the real repository path, and install that
  build once by hand on each PC (this PC is a dev install and never self-updates).

## After Windows
- **Linux ◐:** epicd builds and passes its tests on Linux; `LD_PRELOAD` loader tested end to end with stand-ins;
  Easy Anti-Cheat requirements check (`epicd eac-check`) run in WSL. ☐ Real Steam on Linux (pressure-vessel /
  SteamRT3), legendary Linux binary, Proton launch, EAC on real hardware, the whole social UI there.
- **macOS ☐:** app-wrapper loader; Wine/CrossOver launch; no EAC games.

---

## Remaining work

**Social and chat**
- ☐ Test chat sending end to end with a friend; show errors in the chat when Epic refuses.
- ☐ Test party invites with a friend (INVITE_CREATED payload, the native invite block's Join, whether Fortnite loads
  into the joined party); see the sent-invite block ("You invited …") on screen.
- ☐ "Text reporting is off" note in Epic chats inside Steam's chat window (the user's wording; today only the fallback pane has it).
- ☐ Chat history from Epic (no client API found; epicd keeps its own 30-day log, `social-chat.json`).
- ☐ Decide the Epic logo on chat tab names (moved to the hover card in commit 3ee9e11; `epicChatTabPatch` is
  unregistered).
- ☐ Test "own account elsewhere" with a phone or console.

**Epic store features (requested, not built)**
- ☐ Epic checkout: the saved creator code in "+ Creator Code", or the "Support weener on EGS!" button.
- ☐ Steam and Epic prices on both stores' pages; Steam reviews on Epic pages.
- ☐ Unreal Editor for Fortnite as its own entry.
- ☐ Pre-purchases / pre-orders (Ember and Blade, Bloons TD 6, Dungeon of the Endless on the first account).
- ☐ Epic achievements in Steam's overlay Achievements section/window (they read another store than the game page).
- ☐ Controller support (requested; not built).
- ☐ News source for games other than Fortnite (only Fortnite has an Epic source so far).
- ☐ No VPS yet; tell the user if one becomes necessary.

**First run and prerequisites**
- ☐ Run the guide's Finish end to end (import, move, launcher repoint, startup removal, close).
- ☐ Run a real game prerequisite with its UAC prompt.
- ☐ Confirm the Item Shop creator prompt on screen.

**Library and ids**
- ☐ Art lookup through SteamGridDB with the one-click key; launch a game owned only by the second account.

**Stability**
- ☐ Confirm the start-up freeze fix over several clean starts; then decide whether the MobX safety net stays.

**Done since the last review (were listed here):** Epic friends in Big Picture, nickname editing (Epic alias), local Epic
chat log, news feed, preset ids for later shortcuts, the "+" invite menu (Invite to Party / Ask to Join Party), the
`showSteamGameOnEpic` settings whitelist bug, the stale "press Import" launch message, the status-menu highlight (it ticks the
Epic status now).

**Platforms**
- ☐ Run with real Millennium (M7). ☐ Linux on a real Steam (via Decky Loader, later). ☐ macOS.

## Later version: party voice chat (☐)
- Epic party voice like the Epic Games Launcher's (EOS RTC voice rooms tied to the party; `/epic/party/.../conferences/connection`), in Steam's own voice UI in the Epic chat tab (mute, deafen, speaking indicators). Needs epicd to run the EOS SDK as the launcher's product; check its licence and that it doesn't clash with Fortnite's own voice. Deferred by the user (2026-12-09).

## Going public (☐)
- ☑ Licence (2026-12-09): **GPL-3.0-only** with a §7(b) term keeping "weener by https://golfista.zip" in WEENER →
  About weener; `LICENSE`, `NOTICE`, Cargo/package licence fields. Keep Millennium's MIT notices for anything borrowed;
  legendary stays a separate GPL-3 binary driven as a subprocess (no linking or porting).
- ☐ Set `SOURCE_URL` (WEENER → About weener) to the public repository, and ship legendary's licence text next to
  its binary in releases.
- ☐ Check git history for captures, emails, tokens or personal data (author names, account ids, drive labels);
  rewrite or start a fresh history if any is found.
- ☐ Scrub or move out user-specific notes: CLAUDE.md §5 (machine facts, drive labels) and §10 (account details),
  PLAN/README mentions of accounts, `tools/apply-preset-ids.ps1` example account id, `epicd/src/update.rs`
  repository path; make sure `tools/captures/` and `reference/` stay out.
- ☐ Third-party notices: Simple Icons paths (CC0), Epic Games / platform trademarks (logos used to name the
  platform), the public Fortnite client id used for the EOS chain and avatars (do not publish its secret in docs),
  fortnite-api.com, SteamGridDB terms.
- ☐ Review the Epic-rules risk statement for the EOS chain and the avatar setting in the README.
- ☐ Turn on self-update (key, secret, constants), cut a first signed release, install it by hand once.
- ☐ Keep the repository description exactly `epic vibecoded their launcher so i vibecoded it into steam to make your life easier` (checked when the repo was created); flip it public only when the user says so.

## Risks to test early
| Risk | Plan |
|---|---|
| Easy Anti-Cheat vs Steam overlay | Fortnite ran from Steam with the overlay (Windows) ☑ |
| Playtime stops early | epicd waits for the game process, not just legendary |
| Shortcut appid changes | Pin exe + title; preset ids from Epic's catalog ids; keep the mapping in epicd's data |
| Steam updates break patches | Signature-based patches that turn off cleanly; re-check the loader slot |
| Epic login changes / revocations | Pinned legendary; quiet "Sign in again" state; ask before auth experiments |
| EOS/Fortnite-client chain rejected by Epic | It is a community technique, not an official API; the user approved it; keep it isolated in `eos.rs` |
| Text-scraped progress | If flaky, replace only the downloader with Rust |
| Loader slot changes | Check that `steamclient64.dll` still imports Secur32 after Steam updates |
| Steam changes its Friends List / chat internals | The social patches find targets by props shape and turn themselves off; the Epic window then simply doesn't open |
