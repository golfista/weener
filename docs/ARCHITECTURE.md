# Architecture — Epic Games Store inside the Steam client

> Technical reference for how weener works. **Product rules and decisions** (the Steam-native
> rule, the WEENER tab, artwork sources, install paths, Epic social, preset ids) are in
> [../CLAUDE.md](../CLAUDE.md) and override anything here. Milestones and the remaining work are in
> [PLAN.md](PLAN.md). Written against the code at 2026-12-08, updated 2026-12-09 (Steam UI CLSTAMP 11299077 / 11319541).
> Status marks: ☑ verified in the user's real Steam · ◐ built, untested/partly tested · ☐ not built.

weener is a standalone Steam client mod (no Millennium dependency). It makes Epic games first-class
citizens of Steam: library entries with an Epic collection, Big Picture support, installs/updates with
live progress in Steam's Downloads page, verify/repair, cloud saves, several Epic accounts, online
games (Fortnite etc.), import of existing Epic Games Launcher installs, and Epic's social side (friends
window, presence, chat, invites). Windows first; Linux and macOS later. It coexists with Millennium.

## Contents
1. How Millennium gets into Steam (reference)
2. weener's process model and the loader
3. Coexisting with Millennium (M7)
4. epicd: modules, startup, RPC, data folder
5. The Epic backend: legendary
6. The UI bundle
7. Steam-native integration reference (data shapes and internals)
8. Epic social: presence, friends window, chat, invites
9. Epic links, store pages, ownership, launching states
10. Preset shortcut ids
11. Self-update
12. Online games and anti-cheat (Linux)
13. Development workflow and debugging
14. Repo layout

---

## 1. How Millennium gets into Steam (reference: `reference/millennium`, MIT)

Windows chain, traced from source:

1. **Loader.** `wsock32.dll` dropped in the Steam root (`src/bootstrap/win32/main.c`).
   `steam.exe` delay-loads WSOCK32, Windows resolves it from the app dir first, the proxy
   forwards every export to `MSWSOCK`/system wsock32 via a `.def` file
   (`src/include/millennium/export.wsock32.def`) and in `DllMain` loads
   `millennium\lib\millennium.dll`, only if the host process is `steam.exe`.
2. **Core thread.** `millennium.dll` `DllMain` starts a thread (`src/platform/windows.cc`)
   that installs process hooks (`src/instrumentation/internal/steam_hooks.cc`).
3. **Webhelper command line.** It detours `CreateProcessInternalW`. When Steam spawns
   `steamwebhelper.exe` (the CEF browser process — no `--type=` arg), it rewrites the command
   line: `--remote-debugging-pipe --remote-debugging-io-pipes=<h_read>,<h_write>`, forces
   `bInheritHandles=TRUE` with a `STARTUPINFOEX` handle list. Result: a private Chrome
   DevTools Protocol (CDP) channel that no other local process can reach.
   (Dev mode uses `--remote-debugging-port=8080 --remote-allow-origins=*` instead — avoid
   that: any local process could then drive Steam.)
4. **Inject.** Over CDP: `Target.getTargets` → find the `SharedJSContext` target (the hidden
   page that hosts Steam's whole React UI, desktop *and* Big Picture) →
   `Target.attachToTarget` → `Runtime.addBinding` (JS→native IPC) → `Runtime.evaluate` the
   SDK + plugin bundles → `Page.reload` so they load before Steam's UI boots.
   (`src/engine/plugin_loader.cc`, `cdp_api.cc`, `ffi_binder.cc`).
5. **Optional webhelper hook.** `millennium.hhx64.dll` is hard-linked as
   `bin\cef\cef.win64\version.dll` so it loads into every webhelper and patches CEF's
   resource handler, letting CDP `Fetch` intercept `steamloopback.host` (for theme/JS file
   patching). **weener doesn't need this** — it patches React at runtime instead.

Linux: `libXtst.so.6` proxy in the Steam runtime dir + a pressure-vessel shim for SteamRT3 (the costly
part). macOS: an app wrapper that re-execs Steam with the bootstrap preloaded.

## 2. weener's process model and the loader

```
 steam.exe ─(steamclient64)─▶ secur32.dll (weener loader, Rust)  ┐ in Steam's process:
                        └─ hooks CreateProcessInternalW           │ only command-line rewrite
                        └─ spawns  epicd  with inherited CDP      ┘ + handle hand-off
                           pipe handles (and restarts it)
 epicd (Rust, out-of-process, crash-isolated from Steam; embeds the UI bundle)
   ├─ CDP client → SharedJSContext: inject UI bundle, bindings for IPC
   ├─ Epic backend (legendary subprocess per account, LEGENDARY_CONFIG_PATH)
   ├─ job queue: install / update / repair / verify / move / uninstall with progress
   ├─ Epic social: friends, EOS STOMP presence + chat, XMPP, parties
   ├─ launcher: `epicd launch <AppName>` = the exe Steam shortcuts point to
   └─ link handler (`epicd uri`), store-page injection, preset ids, self-update
 UI bundle (TypeScript/React, runs inside SharedJSContext)
   ├─ library: Epic games as Steam shortcuts + "Epic Games" collection, artwork, play time
   ├─ patches of Steam's own components (game page, install dialog, downloads, storage, friends, chat…)
   └─ works in desktop + Big Picture because both are rendered from SharedJSContext
```

Why an out-of-process daemon: the code inside `steam.exe` stays small and can't crash Steam; all real
logic is a normal Rust binary that can be updated, debugged and tested on its own.

### 2.1 The loader (`loader/src/lib.rs`, package `weener-loader`, builds `secur32.dll`)
- `DllMain` acts only when the host process is `steam.exe`; it creates `<Steam>\weener\logs\loader.log`.
  An empty `<Steam>\weener\disabled` file makes it stand down.
- Hooks `CreateProcessInternalW` with `retour`. A launch counts as the web helper's browser process when
  the command line names `steamwebhelper` and has no `--type=`. For it the loader creates two anonymous
  pipes, adds `--remote-debugging-pipe --remote-debugging-io-pipes=<r>,<w>` and
  `--disable-blink-features=AutomationControlled` (merged into Steam's own list if Steam sets one; without
  it the debug pipe makes `navigator.webdriver` true and Cloudflare's Turnstile on Epic's login won't show
  its checkbox), and lets only those two handles be inherited (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`).
- It starts `weener\epicd.exe` with the other ends (`--cdp-read/--cdp-write/--steam-dir/--webhelper-pid`).
  steam.exe keeps its own copies of the parent ends for the life of that web-helper generation, so the web
  helper never sees the pipe break when epicd stops. A watchdog restarts epicd while its web helper is alive
  (slower after 5 restarts in a minute); this is also how `tools\dev-epicd.ps1` swaps a new epicd in.
- If `epicd.exe` is missing or the hook fails, it logs and does nothing: Steam starts normally.

### 2.2 Loader slot (Windows) — chosen: `secur32.dll`
The first plan was `psapi.dll`; tested, it never loaded: steam.exe's own static imports are pulled in from
System32 by Windows' DLLs before Steam asks for them. `secur32.dll` is imported only by Steam's own
`steamclient64.dll` (loaded from the Steam folder), so the Steam folder is searched first.

| Candidate | Verdict |
|---|---|
| `wsock32.dll` | Millennium's slot → conflict. |
| `version.dll` | Millennium moves any root `version.dll` to `millennium-legacy.version.dll` on start. |
| `psapi.dll` | Loaded from System32 before Steam asks for it; never used (tested). |
| KnownDLLs (`user32`, `gdi32`, `advapi32`, `shell32`, `ws2_32`, `ole32`…) | Can't be proxied. |
| **`secur32.dll`** | Imported by `steamclient64.dll` only. **In use.** |

Export forwarding: `loader/secur32.def` is generated from System32's export table (98 exports, ordinals
kept). 86 forward to `SSPICLI`. The other 12 go through naked passthrough stubs in
`loader/src/passthrough.rs`: 7 that secur32 implements itself plus 5 forwarders that MSVC's linker rejects
with LNK2001 (`SealMessage`, `UnsealMessage`, three `Seci*`); each stub loads the real System32 copy by full
path on first call (never from `DllMain`), saves the four argument registers and tail-jumps. `loader/build.rs`
passes the `.def` to the linker.

Re-check after every Steam update: `node tools/check-loader-slot.mjs` (exit 1 if `steamclient64.dll`
stops importing Secur32). Other candidates if it ever fails: DLLs that `steamui` or `steamclient64`
import and Windows doesn't load first (`winmm`, `iphlpapi`, `dwmapi`, `bcrypt`, `mswsock`).

### 2.3 Linux loader (`loader/linux`, package `weener-preload`, builds `libweener.so`)
`LD_PRELOAD` shim that hooks `execve`. For `steamwebhelper` without `--type=` it creates two pipes, puts
the web helper's ends on fds 3 and 4 (Chromium's `--remote-debugging-pipe` reads on 3, writes on 4), adds
the flag, and double-forks `<Steam>/weener/epicd` with the other ends. Anything missing → the exec goes on
unchanged. `<Steam>/weener/disabled` or `WEENER_DISABLED=1` turns it off; an existing
`--remote-debugging-pipe` (another mod) is left alone. `tools/test-preload-linux.sh` proves the chain
end to end with a stand-in web helper and the real epicd. ◐ Not verified inside Steam's real Linux runtime.

## 3. Coexisting with Millennium (M7: built and stand-in tested, 2026-12-07)

Both mods detour `CreateProcessInternalW`, and Chromium accepts one `--remote-debugging-pipe`.
From Millennium's source (`src/instrumentation/internal/steam_hooks.cc`): it installs its hook
from `millennium.dll`'s DllMain, creates two CDP pipes and two loopback IPC pipes, sets
`--remote-debugging-io-pipes=r,w` and `--millennium-loopback-ipc-handles=a,b` with
`ensure_param` (replacing any earlier value), builds a fresh STARTUPINFOEX whose handle list
holds only its child ends, closes those child ends after the call, and runs its CDP client
inside steam.exe on the parent ends (so those can't be taken over).

The hook installed last runs first, and the load order of the two DLLs isn't fixed, so:
- **weener's hook inside Millennium's** (weener hooked first): weener sees Millennium's line and
  splices. It duplicates Millennium's two child ends (before Millennium closes them), creates its
  own pipe pair, swaps its child ends into `--remote-debugging-io-pipes`, and builds a handle
  list with its ends plus Millennium's loopback handles. Chromium talks to weener's pipe; epicd
  gets Millennium's duplicated ends as a *guest* client (`--guest-read/--guest-write`) and relays it
  (`epicd/src/cdp.rs`, `Router`: guest ids remapped from 2^40 up, replies routed by id, session events
  to the session's owner, `attachedToTarget` / `detachedFromTarget` by `params.sessionId`, browser-wide
  events to both). steam.exe keeps all ends open, so an epicd restart is a pause for Millennium, not a
  broken pipe (tested: after a kill, Millennium's next request is answered); the watchdog keeps
  restarting epicd (slower after 5 in a minute) while relaying. Millennium attaches explicitly
  (`Target.attachToTarget`, `setDiscoverTargets`; no auto-attach), and epicd only acts on its
  own session's events. Only done when `weener\epicd.exe` exists.
- **weener's hook first** (the entry was already a jump when weener hooked): Millennium would
  replace weener's pipe, so weener leaves the launch alone and logs it (weener is off that
  session). If real Millennium turns out to load first, the fix is to intercept Millennium's
  `CreatePipe` calls during that call (weener's hook is still on the stack) and hand Millennium
  pipes that lead to epicd.
- **Millennium's files without its hook** (no pipe on the line, nobody hooked first): weener
  uses its own pipe as usual.

Test: `tools/test-coexist.ps1` (`-MillenniumFirst`, `-FilesOnly`) runs the real loader and epicd in a
scratch folder with a fake `steam.exe` (`loader/coexist-test`) whose hook copies Millennium's, and a
stand-in web helper. CI runs all three cases. ◐ Not yet run with real Millennium (needs it reinstalled,
and Steam restarted). **Never touch `bin\cef\*\version.dll`** (Millennium's webhelper hook).

---

## 4. epicd

`epicd.exe` (Rust, edition 2024; `epicd/src/*.rs`). Crates: `serde_json`, `ureq` (HTTP), `tungstenite`
(WebSocket with rustls), `base64`, `ed25519-dalek`, `sha2`, `getrandom`; Windows-only `windows-sys`,
Unix-only `libc`. The release UI bundle is embedded: `include_str!("../../ui/dist/weener.js")`, so the UI
must be built before epicd.

### 4.1 Process modes (`main.rs`)
| Invocation | What it is |
|---|---|
| `epicd.exe --cdp-read N --cdp-write N --steam-dir D --webhelper-pid P [--guest-read N --guest-write N]` | The daemon, started by the loader. |
| `epicd.exe launch <AppName>` | What Steam runs when you press Play (`launch.rs`). |
| `epicd.exe uri "<com.epicgames.launcher://…>"` | The Epic launcher link handler (`uri.rs`). |
| `epicd.exe preset-ids [Steam dir]` / `preset-ids-apply <acct> <data> <backup>` | Preset-id dry run / apply (`presetid.rs`). |
| `epicd.exe eac-check` | Prints which Easy Anti-Cheat for Linux requirements are missing (`eac.rs`). |

### 4.2 Daemon startup (`main.rs`)
1. Create `<Steam>\weener\logs\epicd.log`. Unless `weener\dev` exists: `update::guard_start` (roll back a
   version that keeps failing) and `update::apply_staged`.
2. Wrap the pipe ends in `cdp::Cdp` (and `start_guest` for Millennium). Start the update checker and, in dev
   mode, the dev pipe.
3. Build `State` (accounts, legendary driver, job queue, library lock). Detach the previous epicd's CDP
   session (`data\cdp-session.txt`).
4. Start the workers: `jobs::start_worker`, `rpc::start_launch_watch` (launch steps + `open-url.txt` hand-off),
   `sac::start_daily` (Support-A-Creator refresh), `uri::register` (HKCU link handler), `storepage::start`,
   `social::start`, `eos::start`.
5. Loop: wait for the `SharedJSContext` target, attach, `Runtime.enable`/`Page.enable`/`Runtime.addBinding`
   (`__weener_ipc`), register the bundle with `Page.addScriptToEvaluateOnNewDocument`, then either evaluate it
   (no main window yet), keep it (already running) or reload Steam's UI once (late attach). Refresh the library
   and start the refresh timer. Stay attached until `Target.detachedFromTarget` or the pipe closes. In dev mode
   a changed `weener\ui\weener.js` is swapped in and the page reloaded. Dev-only files in `weener\`: `dev-restart`
   (the loop deletes it and exits, so the loader starts the new epicd; used by `tools\dev-epicd.ps1`, which can't stop an
   elevated epicd), `dev-noattach` (epicd stays away from Steam's UI) and `dev-nobundle` (attach, inject nothing).

### 4.3 Module map
| File | Role |
|---|---|
| `main.rs` | Entry points, startup, attach/inject loop, dev UI source. |
| `cdp.rs` | CDP over the debug pipe (NUL-framed JSON), `Router` for the Millennium guest client. |
| `rpc.rs` | UI → epicd requests (each on its own thread), library refresh, install info, achievements, launch watch, events. |
| `state.rs` | Shared state: `eval` (JS in SharedJSContext), `emit` (push event to UI), paths. |
| `accounts.rs` | `data\accounts.json`, per-account legendary config dirs, active account, `lastUsed` per account (`by_last_used`: lists show the most recently used first, the active one on top). |
| `legendary.rs` | Runs `legendary -y <args>` with `LEGENDARY_CONFIG_PATH`; never interactive. |
| `login.rs` | Epic sign-in: read the authorization code from Steam's browser over CDP (or clipboard fallback), exchange codes, website cookie save/restore/clear, `web_signed_in`. |
| `jobs.rs` | Download queue: install/update/repair/verify/uninstall/move, one at a time, legendary text progress parsing, pause = kill, resume = rerun, cross-drive copy; after a move the Epic Games Launcher's files are repointed (`egl::repoint`). |
| `launch.rs` | `epicd launch`: account choice, prerequisites, cloud sync down, `legendary launch --json`, run the game inside a job object / subreaper, wait, sync up, report play time; step file for Launching/Stopping. |
| `prereqs.rs` | A game's prerequisites (legendary's `prereq_info` in `installed.json`): which one is still to run, run it, record it done (§9.5). |
| `sac.rs` | Support-A-Creator through fortnite.com's own requests with Steam's browser cookies; daily refresh (§9.6). |
| `sgdb.rs` | SteamGridDB in one click: Steam OpenID in a minimised Steam browser window, reads the person's own API key (§9.7). |
| `libscan.rs` | Library folders like Steam's: writes `steamapps\epic\weenermanifest_<App>.json` per installed game, takes over manifested games from other PCs, removes a manifest whose game folder is gone. |
| `egl.rs` | Reads Epic Games Launcher manifests (`%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests\*.item`); `repoint` rewrites its manifests and `LauncherInstalled.dat` after a move; `close_launcher`, `remove_from_startup` (the launcher is never uninstalled). |
| `art.rs` | Artwork resolution (Steam → SteamGridDB → Epic), fingerprints, cache, exe icons. |
| `avatar.rs` | Account pictures: outfit from Fortnite's own log (+ opt-in Epic avatar), fortnite-api.com icons, outfit colours. |
| `links.rs` | Store/DLC/support links for a game (asks Epic's catalog as the launcher; cached). |
| `social.rs` | Friends (REST), names/links cache, XMPP session, presence/message state, `state_json`. |
| `eos.rs` | EOS token chain (token kept in `data\eos-token.json`), STOMP connection, own presence ("In Steam"), signed DMs, party check/join, display names; presence-shape logging for debugging. |
| `uri.rs` | `com.epicgames.launcher://` parsing, handler, HKCU registration. |
| `storepage.rs` | Adds the "In Library" buttons to Epic product pages in Steam's browser. |
| `presetid.rs`, `shortcutsvdf.rs` | Preset shortcut ids and the byte-exact `shortcuts.vdf` reader/writer. |
| `update.rs` | Self-update (signed manifest, staging, rollback). Off until public. |
| `eac.rs` | EAC Linux v2 requirement check (Linux). |
| `sys.rs` | OS calls per platform (hide window, kill tree, disk free, error box, game session job/subreaper, `run_installer`: `ShellExecuteEx` `runas`, so UAC shows every time). |
| `dev.rs` | Dev control pipe `\\.\pipe\weener-dev` (Unix: `$XDG_RUNTIME_DIR/weener-dev.sock`). Its security descriptor grants SYSTEM, administrators and the interactive user at medium integrity, so dev tools reach an epicd running elevated (Steam started as administrator). Local clients only; dev installs only. |

### 4.4 IPC protocol
- UI → epicd: `window.__weener_ipc(JSON {id, method, params})` (a CDP binding); epicd runs `rpc::dispatch`
  on a new thread and answers with `window.__weener.ipc.reply(id, ok, payload)` (evaluated in
  SharedJSContext). UI side: `ui/src/ipc.ts` (`call`, `on`, 30 s timeout).
- epicd → UI events: `window.__weener.ipc.emit(event, payload)` via `State::emit`.
- RPC methods (`rpc.rs`): `hello`, `status`; `accounts.{list,login,importLauncher,webSession,webStatus,
  setActive,remove}`; `library.{list,refresh}`; `launcher.{scan,import,migrate}`; `sgdb.setup`; `sac.{current,apply}`; `paths`; `shortcuts.{get,set,remove}`;
  `art.{pending,applied,resolve,saveIcon,refreshAll}`; `gameSettings.{get,set}`; `settings.{get,set}`;
  `achievements.get`; `cloud.get`; `avatars.get`; `games.{installInfo,installSizes,links,verify,repair,
  uninstall,update,move}`; `disk.free`; `dlc.set`; `downloads.{state,install,pause,resume,remove,move}`;
  `launch.{list,stop}`; `social.{state,status,name,joinParty,steamGame,away,offline,history,send,presenceProps,xmppPresence}` (the last two are for testing presence).
- Events: `accounts.changed`, `accounts.login`, `achievements.changed`, `avatars.changed`,
  `downloads.state`, `installinfo.changed`, `launch.status`, `launcher.import`, `launcher.migrated`, `library.changed`,
  `library.error`, `library.refreshing`, `open.url`, `social.changed`, `social.invite`, `social.me`,
  `social.message`, `social.presence`.
- `settings.set` accepts a whitelist of keys (`cloudSync`, `steamGridDbKey`, `epicAvatar`, `homeShelfAdded`,
  `showSteamGameOnEpic`, `askAccountOnLaunch`, `onboardingDone`, `creatorCode`, `creatorCodeAuto`, `creatorCodeAskedAt`).

### 4.5 Library refresh (`rpc.rs: refresh_library_inner`)
For every signed-in account: `legendary list --json` (Unreal Engine marketplace items left out), owners
merged per game, DLC merged, acquired date (earliest non-in-game entitlement grant in the game's namespace),
Epic play time (`library-service…/playtime/account/<id>/all`, `artifactId` = AppName; the active account's
hours are the ones shown), installs from legendary's `installed.json` and the Epic Games Launcher manifests
(imported automatically once an owning account is signed in), real on-disk sizes (cached by path+version).
Result → `data\library.json` and the `library.changed` event. A timer refreshes periodically; installs/
uninstalls update the file at once (`mark_installs_now`).

### 4.6 Data folder `<Steam>\weener\data\`
| Path | Content |
|---|---|
| `accounts.json`, `accounts\<id>\` | Accounts; per-account legendary config (`user.json` = the login, `installed.json`, `metadata\`, `entitlements.json`, saved website cookies). |
| `library.json`, `shortcuts.json` | Merged library; AppName → shortcut appid map. |
| `settings.json`, `gamesettings.json` | weener options; per-game options (launch options, cloud toggle, auto-update, background downloads). |
| `art\`, `icons\`, `icons-exe\` | Art cache with fingerprints; library icons. |
| `installinfo\`, `disksizes.json`, `downloads.json` | Install size lookups; real disk sizes; download history ("Completed" survives restarts). |
| `launch\` | Live launch steps `<App>.json`, `<App>.stop`, one-launch `<App>.args`, `open-url.txt`. |
| `links\` | Store/DLC/support link cache. |
| `avatars\`, `avatars.json`, `outfit-colors.json` | Account pictures, outfit colours. |
| `social-names.json`, `social-links.json`, `social-friends.json`, `social-avatars.json` | Friend display names, linked platforms, the active account's friends list (loaded at start so the Epic window never empties), friends' outfit pictures (the outfits come with the sign-in chain, which a restart skips while the token lasts). |
| `social-chat.json`, `social-played.json` | The active account's Epic conversations (30 days, 500 messages each); what weener has seen friends play ("friends who play"). |
| `eos-token.json`, `eos-conn.json` | The EOS token (reused until 5 minutes before it expires, so a restart while a game runs stays connected); the last EOS connection id (a previous connection's status stays on Epic's side). |
| `presence-shapes.json` | **Debug**, local only: shapes of presences Fortnite accepts (your own from other apps, the first in-Fortnite presence of a friend). No tokens. |
| `sac.json` | Time of the last Support-A-Creator apply (time only). |
| `eos-presence-sample.json` | **Debug sample** of up to 8 raw EOS presence payloads (local only; contains friends' presence data). |
| `cdp-session.txt`, `machine-id`, `update\`, `staged*`, `skip.json` | Session bookkeeping, update staging. |
| `backup-presetids-<time>\` | Backups from a preset-id run. |
Logs are in `..\logs\` (`epicd.log`, `launch.log`, `loader.log`). `settings.json` also holds the onboarding state (`onboardingDone`) and the creator code settings. Library folders hold `steamapps\epic\weenermanifest_<App>.json`.

---

## 5. The Epic backend: legendary

legendary (upstream `legendary-gl/legendary` 0.21.1, Sep 2026; Heroic contributes back) is bundled at
`weener\legendary\legendary.exe` (pinned by SHA-256 in `tools/install.ps1`) and covers every game-side need:

| Need | legendary |
|---|---|
| Download speed / disk speed / ETA / bytes | Yes, in log lines (Heroic's regexes: `Download\t- (\S+.) MiB`, `Disk\t- (\S+.) MiB`, `ETA: (\d\d:\d\d:\d\d)`, `Downloaded: (\S+.) MiB`, `Download size: ([\d.]+) MiB`) |
| Install / update / delta patches / DLC / selective (SDL) | `install`, `--with-dlcs`, `--install-tag` |
| Verify / repair | `verify`, `install --repair` |
| Move / uninstall | `move`, `uninstall` |
| Cloud saves | `sync-saves` (EGL-compatible) |
| Import EGL installs | `egl-sync`, `import <app> <dir>`, `auth --import` |
| Online games (Fortnite) | `launch` builds the exchange-code auth args (`-AUTH_PASSWORD=… -AUTH_TYPE=exchangecode -epicapp=…`) |
| Multiple accounts | `LEGENDARY_CONFIG_PATH` per account (env var, 0.20.34+) |
| Achievements | `achievements <app> --json` (Epic GraphQL, sandboxId = namespace) |
| JSON output | `list`, `info`, `status`, `list-installed`, `launch --json`, `achievements --json` (not install/sync) |
| Platforms | PyInstaller binaries for Win/Linux/macOS |

Weak spots: progress is text-scraped (no pause command; resume restarts the counter), login breaks when Epic
changes things, no bandwidth cap. Mitigation: legendary is isolated in `legendary.rs`; if the downloader proves
not smooth enough, replace that piece with a native Rust downloader (manifests/chunks, ChunksV5) first — auth
and launch can stay on legendary. legendary is GPL-3: it is only ever run as a separate subprocess.

Job commands (`jobs.rs`): install/update = `install <app> --with-dlcs --skip-sdl [--update-only] [--base-path P]`;
repair = `install <app> --repair`; verify; uninstall = `uninstall <app> --skip-uninstaller`; move = `move <app> <base>`
(different drive: copy with progress, `move … --skip-move`, delete the old folder).

---

## 6. The UI bundle (`ui/`)

TypeScript, built with `bun build src/index.tsx --outfile dist/weener.js --format iife` (JSX factory `h` from
`ui/src/h.ts`, always Steam's own React). It runs in SharedJSContext at document start and exposes
`window.__weener` (`stats`, `call`, `on`, `sync`, `openEpicFriends`, `syncLibrary`, `allEpicGames`, `navigate`,
`clientTrace`, `downloadDebug`, `registerPatch`, `forceUninstalled`, `launchTest`, `ipc`, `version`, `bootedAt`, `readyAt`,
`mobxTrace`, `mobxRecoveries`, `openGuide`, `setPatchesOff`).

The bundle boots only in Steam's SharedJSContext (`steamloopback.host`, no `window.opener`): epicd registers it for new documents of
that target, and Steam's own windows (Properties, Settings…, since Steam UI 11319541) open as new documents from it; a second weener
booted inside one of them broke it, so no Steam window opened (2026-12-08).

Boot order (`index.tsx`): install the SteamClient hooks (before Steam registers its callbacks) → register all
patches → wait for Steam's modules (`modules.ts`) → install the JSX hook → start the Epic services
(`startEpicInstalls`, `startEpicAppCalls`, `startEpicLaunches`) → sync the library now, on `library.changed`
and every 6 h, once Steam's stores are ready. Then `startMobxGuard()` and `startOnboarding()` (§6.4); `readyAt` is set when
boot is done, and searches that touch Steam's stores wait for it.

### 6.1 Reaching Steam's code
- **Modules** (`steam/modules.ts`): Steam's UI is a Vite build (`library.js` + ~60 `chunk~*.js`). weener
  `import()`s the chunk URLs from `performance.getEntriesByType('resource')` **once** (`scanChunks`), and only chunks Steam
  has already run (`initiatorType` not `link` or `fetch`: importing a chunk Steam merely preloaded runs it early, out of order,
  which broke Steam's windows and page switching). Other code reads them through `steamChunkExports()` and never scans again;
  lookups use own-property descriptors, because reading a missing property through one of Steam's MobX objects goes through MobX
  itself, and doing that for every export at start-up left MobX stuck mid-batch (2026-12-08, §6.1b). ES modules are cached by URL so
  these are Steam's live instances. CommonJS libraries are wrapped by Vite in zero-argument functions that
  return the cached exports; calling them yields React 19.1.1, ReactDOM and `react/jsx-runtime`.
- **JSX hook** (`steam/jsxhook.ts`): wraps `jsx`/`jsxs`; every registered `JsxPatch {id, apply(type, props,
  key, create)}` sees each element and may return a replacement (or `undefined`). A patch that throws is
  disabled and Steam's original element is used. `patchStats()` reports hits/errors.
- **SteamClient hooks** (`steam/clienthooks.ts`): wrap `SteamClient.Installs / Downloads / InstallFolder /
  Apps` and notification registration; Steam's own stores are fed Epic data, and Steam's buttons are routed to
  epicd when the app is an Epic game. Never adds extra native listeners.
- **Router** (`steam/router.ts`): finds Steam's react-router history by walking React fibers from the main
  window; `navigate`, `openInSteamBrowser`.
- **Query client** (`steam/queryClient.ts`): Steam's react-query client, used only to refresh Epic apps' queries.

### 6.1b Start-up safety and debug switches (2026-12-08/09)
- **The freeze:** a second chunk scan in `friendsPlay.ts` imported every chunk in `performance` (including preloaded ones) every 3 s
  from start-up and read a property off every export. On most starts Steam's MobX was left inside a batch (`__mobxGlobals.inBatch` 1,
  hundreds of pending reactions), so nothing redrew: pages didn't switch, Settings/Properties never opened, no error anywhere.
  Fixed by the single scan above; friendsPlay now polls every 10 s and only after `readyAt` (steamChat's rescan too).
- **Safety net** `steam/mobxGuard.ts`: a MobX batch is synchronous, so one still open with reactions pending across two 1 s checks is
  closed (`inBatch = 0`); events go to `__weener.mobxRecoveries`.
- **Tracer** `debug/mobxTrace.ts` (first import in `index.tsx`; only with `localStorage weener.traceMobx=1`): hooks MobX's global
  state as Steam creates it and keeps the stack where a batch opened that stayed open (`__weener.mobxTrace()`).
- **Bisecting:** `localStorage weener.patchesOff` (`["id", …]` or `"all"`) keeps patches off from start; `__weener.setPatchesOff(ids | 'all', on)`
  at runtime.

### 6.2 Registered patches (`index.tsx`)
| Patch (file) | Target (stable shape) | What it does |
|---|---|---|
| `steamFriendsCapturePatch` (epic/steamFriendsList) | Friends List component props `{popup, friends, chats, tabset, container}`; frame `{ownerWindow, children…}` | Learns Steam's Friends List parts. |
| `epicGameGroupsPatch` | game group `{group, bSingletonGroup, bOtherGroups}` | In the Epic window, draws the Epic store's game groups. |
| `epicFriendRowPatch`, `epicGameIconPatch` | friend row `{friend}`; icon class with `OnShowGameIconContextMenu` | Epic game icon beside friends in game. |
| `epicChatMarkPatch` (epic/steamChat) | components with `props.chat` an Epic FriendChat | Marks Epic conversations so CSS hides Steam-only buttons. |
| `epicHoverLevelPatch`, `epicHoverLoaderPatch` | hover card with `community_data.__epic`; its loader | Linked-platform rows with platform logos instead of "Steam Level". |
| `supernavPatch` | supernav `{title, name, rootRoute, menuItems}` after "Profile Supernav" | The WEENER tab. |
| `routePatch`, `routeVisiblePatch` | Switch with `/library/downloads` Route; its hidden container | `/weener` page; drops `display:none` under `/weener`. |
| `installButtonPatch` | action component `{overview, bFakeActions, bShowStreamingSelector}` | Steam's INSTALL/Downloading/Switch/Purchase states. |
| `libraryListPatch` | list row `{index, item, strCollectionId, …}` | Gray uninstalled rows. |
| `contextMenuPatch` | class with `BuildManageSubmenu` | Steam's game menu for Epic games. |
| `achievementsPatch` | provider with `fnFetchLocalGameAchievements` etc. | Epic achievements in Steam's UI. |
| `epicAccountPatch` | `{title: 'Account Menu', menuContent}` | Epic account pill/menu next to Steam's; modal host; friends host. |
| `gameSectionsPatch`, `playBarPatch`, `gameInfoPatch`, `bigPictureTabsPatch`, `dlcImagePatch` (patches/gameInfo) | game page sections, play bar, info panel (`OnCoverClicked`), BP tabs | Parity with Steam games. |
| `gameLinksPatch`, `dlcStorePatch`, `dlcLinkPatch` (patches/gameLinks) | links row `{links, overview, details…}` | Store Page / DLC / Support. |
| `propertiesPatch` | properties component (`#AppProperties_ShortcutPage`) | Steam's game Properties pages. |
| `epicBadgePatch`, `epicCapsuleBadgePatch`, `storageBarPatch` | cover `{app, bShortLayout, enableTransitions}`, Storage bar | EPIC badge (one logo per picture: the outer badge marks its subtree through a React context, an inner badge in a marked subtree draws nothing; Storage rows draw a capsule that is already badged, so the old Storage-only row badge is gone), "Epic Games" usage segment. |
| `epicNewsReaderTwinPatch` (epic/news) | Steam's news reader `{appid, initialEventID, showAppIcon, …}` | For a post that is the Steam twin's, loads it by the twin's app id (the Epic game's own posts keep the Epic game's). |
| `epicFriendsViewAllPatch` (epic/friendsPlay) | "View all friends who play" `{feature: 4, primaryAction, rightColumnSection}` | For an Epic game opens the Epic Friends window instead of Steam's community page. |
| `bigPictureLibraryPatch` | BP library tabs | "Epic Games" tab. |
`epicInviteBlockPatch` (epic/steamChat) is registered for invites (§8.5). `epicChatTabPatch` (epic/steamChat) exists but is **not registered** (see CLAUDE.md 2.7).

### 6.3 Epic state modules (`ui/src/epic/`)
`state.ts` (games by shortcut appid, jobs), `installs.ts` (install dialog + Downloads feed), `launching.ts`
(Launching/Stopping), `appCalls.ts` + `gameSettings.ts` (Properties calls), `updates.ts` (scheduled updates),
`achievements.ts`, `cloud.ts`, `dlc.ts`, `ownership.ts` (`own`/`switch`/`purchase`), `login.ts` (sign-in flows,
`WEB_SIGN_IN = false`), `avatars.ts` (account/friend pictures), `logo.ts` (Epic and platform logos),
`social.ts` (pill state, Steam offline/away/game reporting; away mirrors Steam including its idle-away and is re-sent every minute), `appinfo.ts` (Steam's app info for Epic shortcuts), `creatorCode.ts` (the Item Shop's Support-A-Creator prompt, §9.6), and the social files in §8. `state.ts` also exposes `onInstalledChanged` (fires when an installed game's path/size changes: install, move, uninstall), which `appCalls.ts` turns into Steam's folder-change notice for Storage.
`library/sync.ts` puts the Epic library into Steam: shortcuts, the "Epic Games" collection, Home shelf, art
(`SetCustomArtworkForApp`), play time. Pages: `pages/WeenerPage.tsx`, `pages/SettingsPage.tsx`, `pages/Onboarding.tsx` (§6.4).

### 6.4 First-run guide (`pages/Onboarding.tsx`)
Opened by `startOnboarding()` 6 s after boot (retries for a minute until Steam's parts exist) unless `onboardingDone`, and by WEENER →
Setup guide (`openGuide`). It is its own Steam window, like Steam's survey prompt: `showModal` with `bForcePopOut` (popup 760×620), so
the main window stays usable. `findSteamParts()` finds Steam's pieces **by behaviour**, never by minified name: the modal opener is the
function whose source holds `Conflicting popout options`; the dialog has `strMiddleButtonText` + `bProgressDialog` + `onMiddleButton`; the
dropdown has `ToggleMenu`/`BuildMenu`/`SetSelectedOption` on its prototype; the checkbox renders `DialogCheckbox_Container`. Buttons: Next /
Back / Later (Later or Esc closes it for good), Finish, Done. Pages (7): Welcome · Import Epic Games Launcher Games? (`launcher.scan`, the
games to move with a tick and a library-drive dropdown each, a tick to take the launcher out of Windows startup and close it) · Add your accounts (the normal
Steam-browser sign-in, several accounts, shown in last-used order) · Show your Steam game on Fortnite and Epic? (the `showSteamGameOnEpic`
setting with a preview of your row as friends see it: Epic picture and name, "Online - In Steam" or "Online - Playing <a game you played
recently> on Steam") · SteamGridDB (`sgdb.setup`) · Support a creator · Finished. Finish saves the creator settings and `onboardingDone`, then
calls `launcher.migrate` and listens for `launcher.import` / `launcher.migrated`. ◐ Pages seen on screen; the Finish run is not yet run end to end.

---

## 7. Steam-native integration reference

Captured from the real client (2026-12-07 unless noted). Millennium's typings for these are outdated.

### 7.1 Navigation and routing
- **Top-nav tabs:** each is Steam's supernav component, props `{title, name, rootRoute, menuItems:[{name,
  route}], onClick?}`. It localizes `name` (plain strings pass through; CSS uppercases them), highlights via
  its route-match hook on `rootRoute`, and navigates there on click. The WEENER tab is that same component
  with weener's props, added after "Profile Supernav".
- **Main-window router:** react-router v5 style (Switch `t`, Route `IA`). The outer Switch holds
  `/library/downloads` (a full-width page) and `/library`; weener adds `/weener` there. Steam's visibility
  container hides that Switch with `display:none` unless one of its own desktop pages is active, and its
  parent stops re-rendering, so the inner element is patched to drop `display:none` while `history.location`
  is under `/weener`.
- **Sign-in browser:** Epic's login opens in Steam's main-window browser (router `/browser/` +
  `MainWindowBrowserManager.LoadURL`); `Target.createTarget` opens a visible window in Steam's CEF.

### 7.2 Steam's download data (real shapes)
- `RegisterForDownloadItems(cb(isDownloading, groups))`, where `groups = [{remote_client_id: "0" (this PC) |
  other devices, item_data: [item]}]`.
- `item = {appid, active, paused, completed, deferred_time, queue_index, update_result, update_error,
  completed_time, buildid, target_buildid, launch_on_completion, update_type_info: [{has_update, completed,
  progress: Stage[7], overall_percent_complete, overall_estimated_time_remaining_sec} ×3]}`.
- `Stage = {bytes_in_progress, bytes_total, estimated_time_remaining_sec}`. Download bytes go in stage 2.
- Overview = `{remote_client_id, update_state ('None'|'Updating'…), update_state_flags, update_appid,
  update_*_bytes_per_second, progress: Stage[7], overall_percent_complete (integer),
  overall_estimated_time_remaining_sec, update_start_time, update_is_install, …, download_throttle_rate,
  restrict_auto_updates(_start/_end), history: [{appid, rt_sample_time, disc_bytes_per_second,
  network_bytes_per_second, is_upload}] (130 samples, drives the graph)}`.
- Epic jobs are merged into group "0" and into **this PC's** overview while Steam is idle. Steam sends one
  overview per device (`remote_client_id` "0" = this PC; the user's other computers have their own ids): keep
  them per device, pass other devices' through untouched, and when an Epic job ends send this PC's overview (or
  an idle one), or the footer keeps showing the finished job (bug found 2026-12-07).
- ☑ Verified with simulated and real jobs: Steam's own Downloads page shows the Epic game as active (speeds,
  graph, bars, pause, ETA), queued Epic games under Up Next, and the footer progress.
- **Install vs update label:** Steam maps `update_state` through its own table: `Downloading` → "Downloading
  data" + "Installing files" (footer "Downloading x of y"), `Updating` → disk "Updating". Epic installs send
  `Downloading`, updates `Updating`. "Update on Launch" is Steam's auto-update label: `eAutoUpdateValue` 0 =
  follow the default (Settings → Downloads), shown the same way for Steam games.
- **Don't drive real Steam downloads to experiment:** clicking a scheduled item's button in testing moved the
  user's own update out of Scheduled into a paused section.

### 7.3 Install dialog
Hooks on `SteamClient.Installs` (`OpenInstallWizard`, `RegisterForShowInstallWizard`, `SetInstallFolder`,
`SetCreateShortcuts`, `ContinueInstall`, `CancelInstall`) and `SteamClient.Downloads` (`RegisterForDownloadItems`/
`Overview`, pause/resume/remove/move). Captured payload: states 5 WaitAppInfo then 7 ShowConfig;
`{rgApps:[{nAppID, lDiskSpaceRequiredBytes}], eInstallState, nDiskSpaceRequired, nDiskSpaceAvailable,
iInstallFolder, currentAppID, bSystemMenuShortcut, bDesktopShortcut, bCanChangeInstallFolder, …}`
(EInstallMgrState: 0 None, 5 WaitAppInfo, 7 ShowConfig, 9 CreateApps, 14 Complete, 15 Failed, 16 Canceled).
Drives come from `SteamClient.InstallFolder.GetInstallFolders()`. `OpenInstallWizard` called from code alone
didn't show the dialog in testing; `steam://install/<id>` did (both reach the hook). Sizes are cached
(`data\installinfo`) and prefetched from the game page. One library only → no dialog, install starts.

### 7.4 Library details
- **Collections:** read `collectionStore.collectionsFromStorage` (a Map). `userCollections` throws ("reading
  'values'") until the Library page has been shown once.
- **List rows:** component `{index, item, strCollectionId, bIsLastInCollection, …}`, `item` = overview; Steam's
  class function picks the class from `display_status`/`installed` (uninstalled `#a3aab9`). Epic rows get the
  read-only "not installed" view → Steam's gray.
- **Custom art files:** `userdata\<acct>\config\grid\<appid>{p,_hero,_logo,}.<ext>`; weener records the hash of
  what it wrote and never touches one that differs (the user's art). Applied through
  `SteamClient.Apps.SetCustomArtworkForApp`.
- **Icons:** `SteamClient.Apps.SetShortcutIcon(appid, path)`; weener points a shortcut at
  `weener\data\icons\<app>.png` once and later only rewrites that file.
- **Steam art for games also on Steam:** `IStoreBrowseService/GetItems` (include_assets) gives hashed asset paths
  + `community_icon` (`cdn.cloudflare.steamstatic.com/steamcommunity/public/images/apps/<id>/<hash>.jpg`).
- **Play time:** Epic's play-time endpoint (bearer = legendary's `user.json` token). Shown by making the
  shortcut overview's `minutes_playtime_forever` return Steam's own minutes + Epic's (accessor; Steam's writes
  land in its part; newer non-configurable overviews get the value set instead).
- **EPIC badge:** Steam's library cover is the component with props `{app, bShortLayout, enableTransitions}`
  inside a positioned focusable panel (collection grids, Home shelves); weener renders a small label after it,
  absolutely placed top-left. The sidebar row `{appid, children, includeMultiSelect, strCollectionId}` is not a
  cover. Steam games get no badge. Same cover component in Big Picture.
- **Context menu:** class component with `BuildManageSubmenu`, props `{overview, client, launchSource, …}`.
  Actions come from Steam's app-action builder: games get Uninstall (Steam's dialog →
  `Installs.OpenUninstallWizard`, routed to epicd), shortcuts "Remove non-Steam game". Epic games' menu gets a
  game-typed read-only view; "Back up game files" hidden; an error boundary falls back to Steam's menu. ◐ Not
  checked visually in every state.
- **Home shelf:** `window.showcaseStore` holds the library Home shelves (`showcases[].strCollectionId`); weener
  adds the Epic Games collection once with `showcaseStore.AddNewShowcase(id)` (Steam's own call, used by its EA
  Play shelf button; new shelves go first) and records `homeShelfAdded` so a removed shelf is never re-added.

### 7.5 Game page and Properties
- **Game page:** the sections component receives `setSections` (a Set); shortcuts get `nonsteam,notes,
  screenshots`. Epic games: `nonsteam` → `info,achievements` (Steam-only sections stay out). The info panel
  (class with `OnCoverClicked`) gets a non-shortcut view; description/developer come from
  `appDetailsStore.GetDescriptions/GetAssociations` answered from Epic metadata; release date =
  `releaseInfo[].dateAdded` (+12 h). Acquired = earliest non-in-game entitlement `grantDate` in the game's
  namespace → `rt_purchased_time` accessor.
- **Not-installed games:** see CLAUDE.md 2.3 (the read-only Proxy with `per_client_data[0] = {installed:false,
  display_status: 9}`; never mutate Steam's overview).
- **Properties:** the properties component (`{appId}`, recognised by the `#AppProperties_ShortcutPage` token)
  reads the overview from the app store and branches on `app_type === 1073741824` (shortcut). weener calls it
  inside a wrapper: during its render (and its page components') `appStore.GetAppOverviewByAppID` returns a
  game-typed view and Steam builds its game pages (kept: General, Updates, Installed Files, Controller, Game
  Recording, Customization; DLC added; betas, workshop, privacy, feedback, compatibility, performance left
  out). The details store answers for Epic apps with an Epic view at all times (folder, size, build from `CL-…`,
  cloud, launch options, `strShortcutStartDir` = game folder for "Browse local files", `iInstallFolder` = Steam
  library on the same drive). Verify = `VerifyApp` → epicd repair, reported via `GetGameActionDetails` +
  GameActionTaskChange/End. General page: launch options via `Get/SetAppLaunchOptions` (the user's own, appended
  at launch; the shortcut keeps `launch <AppName>` and must never expose it), overlay, cloud toggle. Installed
  Files gets an "Epic Games Store / Owned by …" row made with Steam's row component (`label`, `description`,
  `children` = button text, `onClick`).
- **Achievements:** Steam's achievements UI reads react-query data whose sources come from a provider with
  `fnFetchLocalGameAchievements` / `fnFetchLocalUserAchievements` / `fnGetAchievementIconURL` / `AppArtwork`;
  weener wraps those for Epic apps with `legendary achievements <AppName> --json` converted to Steam's schema
  `{groups:[{id:0,achievements:[{internal_key,api_name,name,description,hidden,icon_*}]}]}` and user
  `{achievements:{[key]:{unlocked,unlock_time,progress}},groups:{0:{…}}}`; Epic rarity is passed as Steam's global
  percentages. ☑ Rocket League 4/88 in the play bar and the section; refreshed after a play session.
- **Cloud status:** Steam's play-bar "Cloud Status" for installed Epic games: `epicd launch` records each sync;
  3 Synchronized, 8 Sync failed, 0 Unknown.
- **DLC:** Steam reads `vecDLC` from the app details (`{unAppID, strName, strState, bEnabled, lDiskUsageBytes,
  rtPurchaseDate, strHeaderFilename, …}`); each Epic DLC gets a made-up id `0x7E000000 + hash`.
- **Links row:** component `{links, overview, details, workshopVisible, …}`; shortcuts get an empty list; Epic
  games get Store Page / DLC (Fortnite: Item Shop) / Support from `games.links`.

### 7.6 Storage
`InstallFolder.GetInstallFolders` / `RegisterForInstallFolderChanges` get installed Epic games added to the
library folder on their drive (real on-disk size, measured by epicd and cached by path+version; legendary's
size counts uninstalled optional content: Fortnite 166 GB vs 71 GB on disk). `MoveInstallFolderForApp` → epicd
move; Steam's move dialog follows `RegisterForMoveContentProgress` events `{appid, eError: 20 moving | 0 done |
other failed, strBytesProcessed, strBytesToProcess}`. **legendary move refuses other drives and still exits 0**:
epicd copies, then `legendary move --skip-move`, then deletes the old folder (and repoints the Epic Games Launcher's manifest and install list). Move and Uninstall verified 2026-12-08 through Steam's own Storage buttons (Move Content dialog, confirmation). When the library learns a new path or a removal, `onInstalledChanged` → `notifyFoldersChanged` makes Steam redraw Storage; `libscan.rs` removes a library folder's `weenermanifest_*.json` once its game folder is gone, like Steam's appmanifest. Storage rows
(`{app, index, totalElements, style, folder, bShowImage, bCompactMode, role}`) get the EPIC badge at the
thumbnail (the badge itself comes from `epicBadge.ts`, once per picture); the usage bar (single prop `{backend}`) is rendered through a wrapper that moves the Epic bytes out
of Steam's Games segment and legend into an "Epic Games" one (#f2f2f2) made from Steam's own elements.

### 7.7 Big Picture
- Library tab bar gets `tabs: [{id, title, renderTabAddon, content}]` (+ `activeTab`, `onShowTab`). weener adds
  an "Epic Games" tab after Non-Steam (`DesktopApps`), reusing its grid component (`content.props` `{collection,
  eSortBy, setSortBy, showSortingContextMenu}`) with `collectionStore.GetCollection(<Epic collection id>)` and
  its count bubble. Steam keeps the chosen tab in the route and only accepts its own ids, so weener tracks its
  own tab through `onShowTab` and sets `activeTab`.
- Game page tabs are data `[{id: WhatsNew|YourStuff|Community|GameInfo, title: #AppDetails_Tab_…, content}]`;
  Epic games drop WhatsNew and Community.
- `tools/cdp.ps1 -TargetTitle "Steam Big Picture Mode" -ScreenshotOut x.png` renders Big Picture's page even
  when the idle screensaver covers the screen (synthetic input can't dismiss it).
- ☑ Epic friends are in Big Picture: an Epic Friends tab after Steam's in the Quick Access menu (`epic/bigPictureFriends.ts`).

### 7.8 Rules that come from bugs
- Never mutate Steam's overview; give one component a read-only Proxy.
- Never let weener code throw inside Steam's store lookups (it blanked the library once); wrappers are
  try/catch and fall back to Steam's value.
- Some `RegisterFor…` functions keep only one listener: wrap the registration, never add native listeners.
- Steam ignores simulated mouse/keyboard input; React does handle dispatched DOM `click` events, so
  `cdp.ps1 -Eval` can click Steam's own tabs.

---

## 8. Epic social

### 8.1 Services
| Service | Used for | Code |
|---|---|---|
| Epic friends service (REST, legendary token) | Friends list (`/friends/api/v1/<me>/summary`: ids and your nickname `alias`) | `social.rs: load_friends` |
| Epic account service (REST) | Display names and linked platforms (`externalAuths`), 100 ids per request | `social.rs` |
| EOS (Epic Online Services) | Friends' presence, chat, own presence, parties | `eos.rs` |
| XMPP over WebSocket (`xmpp-service-prod`) | Launcher-style presence/chat; current Epic clients no longer put friends' presence here; own-account elsewhere over XMPP never fires for current Fortnite | `social.rs: session` |
| Avatar service | Friends' Fortnite outfits (during the EOS chain) | `eos.rs` |
| fortnite-api.com | Cosmetic icons and colours (only cosmetic ids are sent) | `avatar.rs`, UI |

### 8.2 The EOS chain and session (`eos.rs`)
1. Refresh the account's legendary login (`legendary status`), read `user.json`.
2. `exchange` code with the legendary token → **Fortnite client token** → second exchange code →
   `epic/oauth/v2/token` (`token_type epic_id`, Fortnite's deployment id) = **EOS token**.
3. While the Fortnite session is open: fetch friends' outfits (`avatar/fortnite/ids`, 100 per request;
   cached with `outfit-colors.json`) and register a fresh **ed25519 chat key** with the public-key service
   (needs the trailing slash; returns a JWT). Then `sessions/kill` ends the Fortnite session.
4. Connect STOMP `wss://connect.epicgames.dev/v2` (headers `Authorization`, `Epic-Connect-Protocol: stomp`),
   `CONNECT`, `SUBSCRIBE` to `deploymentId/<dep>/epicAccountId/<me>` plus a second private subscription
   (`ec-coord-temporary-subscription: parties-internal`) for party messages. `core.connect.v1.connected`
   gives the connection id; own presence is published with it, and the (public, private) connection ids are
   kept for party joins.
5. Messages: `presence.v1.UPDATE` → `social::eos_presence`; `social.chat.v1.*` → `social::eos_message`;
   `party.v2.INVITE_CREATED` → `social.invite`. A 25 s STOMP heartbeat; reconnect with backoff (10 s up to
   10 min); the session ends when the token nears expiry, Steam goes offline, an Epic game runs, or the
   active account changes. The EOS token is cached and reused until 5 minutes before it expires; it is also kept in `data\eos-token.json`, so an epicd restart reuses it (before 2026-12-09 a restart while a game ran left weener disconnected until the game closed). Friends' outfits are kept in `social-avatars.json` for the same reason.
6. Own presence PATCH (`/epic/presence/v1/<dep>/<me>/presence/<connection>`): status online/away, activity text
   from `activity_text` ("In Steam", or "Playing <game> on Steam" with the setting; Epic shows the state in front of it:
   "Online - In Steam", "Away - In Steam"; changed 2026-12-09), Fortnite-style props. Removed (`DELETE`) while another device plays.
   Published states are logged (`eos presence online/away`). `record_presence_shape` keeps shapes of presences in
   `data\presence-shapes.json` (debug, local); `EXTRA_PROPS` / `REPUBLISH` (RPC `social.presenceProps`) and `social.xmppPresence` exist for
   tests. The connection id is written to `data\eos-conn.json`; removing a previous epicd's connection status on connect (an epicd restart
   left "Away - In Steam" on the user's phone) is **switched off for a test** (it only logs).
   **Two statuses (2026-12-09):** the public one above (read by the Epic Games app) and an internal one,
   `PATCH presence/internal/v1/_/{me}/presence/{private connection}` with `party.invitable: true`, which Fortnite reads for
   Online/Away and Invite (as fnbr.js / rebootpy do). Invisible removes weener's status and stays connected; Offline removes it,
   then disconnects.
7. Own account elsewhere: own `presence.v1.UPDATE` payloads whose `perNs[].conns` include a connection that
   isn't weener's, plus `check_party` every 60 s (`GET /epic/party/internal/v2/users/<me>`; a member connection
   on a platform means "In a party" on that platform). → `social.me` event. ◐
8. Sending a DM (`send_dm`): conversation per friend (`POST /epic/chat/v1/public/_/conversations`, cached),
   body = base64(JSON `{mid, sid, rid, msg, tst, seq, rec, mts, cty}`), `Sig` = base64(ed25519 over body + NUL),
   `POST …/conversations/<id>/messages?fromAccountId=<me>` with `metadata {TmV, Pub: jwt, Sig, PlfNm, PlfId}`.
   ◐ Built; not tested end to end with a friend.
9. `join_party(partyId)`: `POST /epic/party/internal/v2/parties/<party>/members/<me>/join` then
   `POST /epic/party/v2/<dep>/parties/<party>/members/<me>/connect`. ◐ Untested.
10. `display_name(id)`: names for people who aren't friends (e.g. your other account).
The Fortnite client id used here is the public one community tools use; it is compiled in and not repeated in
docs. `epicd.log` records HTTP status only. History: epicd keeps the active account's conversations in `data\social-chat.json` (30 days, 500 messages a conversation; Epic's chat service gives clients no history); the two
channels' duplicates are dropped (a copy from the *other* channel within 10 s, tracked by a `via` field; the same text twice from one channel is two messages).

### 8.3 The Epic friends window (UI)
- **Parts capture:** `steamFriendsCapturePatch` learns Steam's Friends List component (`TE`), its frame (`CE`)
  and container class from a real render. `ensureSteamParts` opens `steam://open/friends` once if needed and
  **hides** (not closes) it afterwards. The store and player classes come from Steam's own friends store
  (`friendStore.m_FriendsUIFriendStore`), so they're known at start-up.
- **Second store:** `epicFriendsStore(me)` constructs Steam's store class once (not connected to Steam),
  marks it ready, overrides favourites saving (local only) and `SetUserPersonaState` (→ `social.status`), and
  creates your Epic account as `m_self`. `updateEpicFriend(f)` writes a friend into it: persona name (original
  username) and `m_strNickname` (your alias), picture, persona state (0 offline, 3 away, 1 online), the game
  as a non-Steam game (`m_gameid` of the library shortcut or `'1'`, app id 0, group app -6), the rich-presence
  line, hover-card loader data; then `FriendGroupStore.OnFriendAdded/Removed/GameChanged(accountId, …)`. A
  stamp skips unchanged friends.
- **Stand-in ids:** `fakeAccountId` (3.9e9–4.2e9). `patchLookup` makes the *main* store's `GetPlayer`/
  `GetFriend`/`GetPlayerIfCached`/`GetFriendIfCached` answer them with Epic players; stops
  `SignOutOfFriends` while the Epic window is active; routes `SetUserPersonaState` to the Epic store while it
  is; wraps `ShowFriendChatDialog` (on `g_FriendsUIApp` and its UI store).
- **Window:** `showEpicFriends` builds `class EpicFriendsPopup extends <Steam's pop-up base>` (saved-size
  class found on any open pop-up's prototype chain, else the plain pop-up class), title kept "Epic Friends",
  hide-on-close (`SetHideOnClose`), `eCreationFlags: 18`, target browser from the main window. Its `Render`
  stores `{win, el, account}`; `EpicFriendsHost` (mounted in the Epic pill's fragment) portals
  `<epicWindowContext.Provider value><Frame ownerWindow><List …/></Frame></Provider>` into it. Focus listeners
  track which friends window was used last (`epicWindowActive`).
- **Opening:** `openEpicFriends(account)` — learn parts if needed, fill the store, load `social.state` (first
  open only), then show/bring to front. Prefetch runs once Steam's store is ready (active account first, then
  friends, then `rescanEpicChats` + `redrawChatWindows`). `accounts.changed` with a new active account resets
  the store and reloads.
- **Own header:** `updateEpicSelf` shows the game you play here (a running Epic game) or elsewhere (`social.me`).
- **Hover card:** see CLAUDE.md 9.6. **Speed:** see CLAUDE.md 9.5.
- ☐ Status menu highlight in the Epic window still shows Steam's state. ☐ Big Picture.

### 8.4 Epic chat in Steam's chat window (`steamChat.ts`)
See CLAUDE.md §12 for the behaviour list. Mechanics:
- `prepareEpicChat(standInId, epicId, selfPlayer, meEpicId)` gets Steam's `FriendChat` from
  `FriendChatStore.GetFriendChat` and installs instance methods (`prepareEpicChatOn`): history
  (`GetMessagesFromTimeRange` → `social.history` → `fakeResponse` → Steam's `GetMessagesFromResponse`),
  `SendChatMessageInternal` (local echo + `SendWithRetries` around `social.send`), `AckChatMsgOnServer`,
  `OnTyping`, `InitMessageSessionFromServer` no-ops, `LoadChatLogs`, voice/non-friend-warning off, and `self`
  → your Epic account as a Steam player.
- `patchFriendChatClass(sample)` patches the **prototype** of Steam's FriendChat for `SendChatMessageInternal`,
  `AckChatMsgOnServer`, `OnTyping`, `GetMessagesFromTimeRange`, `InitMessageSessionFromServer`, `LoadChatLogs`:
  for an Epic conversation (resolved by `setEpicResolver` from the stand-in id) the instance method wins; for a
  stand-in id that can't be resolved yet nothing goes to Steam's servers.
- `openEpicChatInSteam(epicId, open?)` prepares the conversation, then calls Steam's own
  `ShowFriendChatDialog(browserContext, standInId, true)` so it opens as a tab. Fallback `ChatPane` (the old
  in-window chat, `friendsWindow.ts`) only if Steam's chat store isn't ready.
- `social.message` events append to the prepared chat (`InternalAppendChatMsg`).
- Hidden in Epic tabs: `epicChatMarkPatch` wraps components with an Epic `props.chat` in a `display: contents`
  div (`weener-epic-chat`); a style injected into every chat pop-up hides the attachment, voice, group-invite
  and typing elements inside it.
- Toast: `emitFriendMessage(title, body, icon, tag, steamid)` encodes Steam's notification type 8 protobuf
  (fields 1 tag, 2 steamid, 3 title, 4 body, 5 icon) and feeds Steam's notification listeners
  (the `SteamClient.Notifications.RegisterForNotifications` wrapper in `clienthooks.ts`).

### 8.5 Invites (UI)
`social.invite` → `invites` map + Steam toast ("Invited you to play Fortnite") + **Steam's own invite block** in the
inviter's Epic tab: `epicInviteToChat` (steamFriendsList.ts) makes sure a stand-in exists (`ensureEpicStranger`),
prepares the Epic conversation and `addInviteToChat` (steamChat.ts) appends a
`[gameinvite appid="<Fortnite shortcut appid>" connect="weener-party:<partyId>"][/gameinvite]` message built through
Steam's own message builder. Steam's block shows its button only while the inviter plays that app, so
`GameInviteStore.GetPendingInvite` keeps `weener-party:` invites pending until accepted/dismissed/old, and
`epicInviteBlockPatch` (a JSX patch on `{gameInvite, inviter}`) hands the block a read-only Proxy of the inviter
whose persona plays the invite's app id. `ui/src/epic/appinfo.ts` wraps `appInfoStore.GetAppInfo` so Steam's app info
answers for Epic shortcuts (name, icon URL), which the block and friends' in-game icons need. Patched
`GameInvite.AcceptGameInvite` calls `social.joinParty` (EOS join + connect, `eos.rs`) and then
`steam://rungameid/<Fortnite gameid>`. The old fallback `ChatPane` still has its own Join card. ◐ Built;
not yet confirmed with a real invite.

**Sent invites** (2026-12-09): after Invite to Party (the "+" Send Special menu in an Epic tab, or the friend menu; `social.inviteToParty`),
`noteInviteSent(epicId)` (steamChat.ts) appends a `[gameinvite appid=… connect="weener-sent:<time>"]` message from your own stand-in account to that
friend's Epic chat, which Steam draws as its own block ("You invited … to play Fortnite"). ◐ Not yet seen on screen.

---

## 9. Epic links, store pages, ownership, launching states

### 9.1 `com.epicgames.launcher://` links (`uri.rs`)
`uri::register` writes `HKCU\Software\Classes\com.epicgames.launcher\shell\open\command` = `"<epicd>" uri "%1"`
(current user only; the Epic Games Launcher's machine-wide registration is untouched; removing the key hands
links back; `tools\uninstall.ps1` does that when the key is weener's). Link shapes: `apps/<ns>%3A<item>%3A<App>?
action=launch&silent=true`, `apps/<App>?action=launch|install`, `store/<path>`; everything else brings Steam
forward. `arg=` values are passed to the game as is; `args`/`params`/`launchArgs` are split; other keys become
`-k=v`. Launch: the link's args are written to `data\launch\<App>.args` for the next launch only, then
`steam.exe steam://rungameid/<(appid<<32)|0x02000000>`. Install: `steam://install/<appid>`. Store page:
`data\launch\open-url.txt` → `open.url` event → opened in Steam's browser. Games not in weener's library just
open Steam. ◐

### 9.2 Epic store pages (`storepage.rs`)
Every 2.5 s epicd lists Steam's browser targets; for an Epic product page (`store.epicgames.com/…/p/<slug>`) it
finds the library game (slug cached by `links.rs`, else the page title), asks Steam's UI whether the Steam
library has the same game, and injects a script that adds copies of Epic's purchase button ("Play Now" /
"Install" / "Play Epic version" / "Install Epic version" / "Play on Steam") right above it (a card at the top
when no button is found), re-adding them if the React page rebuilds. Buttons link to `steam://rungameid/…` or
`steam://install/…`. ◐

### 9.3 Launch (`launch.rs`)
Account for play = the active account when it owns the game, else the installer (`play_account`; legendary
`import` registers the install with the account first). Steps: `data\launch\<App>.json` phases
[prereqs → prereqsfailed →] syncing → starting → running → stopping → finishing, shown by the UI as Steam's game-action states
(`launching.ts`: `emitGameActionStart/TaskFor/End`); cloud saves down (`sync-saves`) unless disabled in the game's
Properties; `legendary launch --json` → executable + parameters + exchange code; game started inside a Windows
job object (Linux: child subreaper) and awaited until every process exits (Fortnite's launcher hands off);
launch options from Properties and one-launch link args appended; saves up; play time reported. On Linux,
EAC games first pass `eac::check_before_launch`.

### 9.4 Ownership
`ownership.ts`: `own` (active account owns it) / `switch` (only another signed-in account owns it → Steam's
Borrow state labelled "Switch", asks which owner) / `purchase` (no signed-in owner → Purchase → store page).

### 9.5 Game prerequisites (`prereqs.rs`, `sys::run_installer`, `launching.ts`)
Like Steam's first-launch install scripts. legendary records a game's prerequisites in the account's `installed.json` (`prereq_info`:
path inside the game folder, arguments, ids/name, `installed` once done) but never runs them when driven without a console.
`prereqs::pending` returns the one still to run; if the Epic Games Launcher has a manifest for the same folder it installed the copy and
ran them already, so it is marked done without running. `launch.rs` runs it before the cloud sync, once: step file phase `prereqs` with
`detail` = the name, shown as Steam's task "Running install script (<name>)" (`RunningInstallScript`). `sys::run_installer` uses
`ShellExecuteEx` with verb `runas` and waits, so **Windows' UAC prompt shows every time** (user, 2026-12-08); a declined prompt or a failing
exit code sets phase `prereqsfailed`, which raises Steam's own "Setup failed" user request (Continue anyway / Cancel; asked again next launch,
`launch.choice`). Success writes legendary's own `installed` flag. Windows only. ◐ Tested with stand-in setups; not yet with a real installer.

### 9.6 Support-A-Creator (`sac.rs`, `epic/creatorCode.ts`)
No Epic sign-in of weener's own. epicd reads Steam's browser cookies for `fortnite.com` over CDP (`Storage.getCookies`; never logged) and uses
the site's own requests with Steam's browser identity: `GET /item-shop/resources/get-support-a-creator.data` (csrf token, current creator),
`GET …/support-a-creator/validate.data?creatorCode=`, `POST /item-shop/support-a-creator/submit.data` (`creatorCode`, `csrfToken`). Answers are React
Router turbo-stream arrays (`field` reads one value). **Submitting the code the account already supports removes it** (the form toggles), so
`apply` refreshes by remove + apply with a fresh token each time and checks the result (up to 3 tries). `start_daily` re-applies it once a day
(checked hourly, first run 90 s after start) when `creatorCodeAuto` is on; Epic ends a code after 14 days. UI: `creatorCode.ts` watches Steam's
browser; when the Item Shop opens, with a saved code and auto on it checks `sac.current` (at most every 10 minutes) and re-applies if someone else
is supported; otherwise the first time and then weekly (`creatorCodeAskedAt`) it opens a prompt in Steam's dialog, in its own window, with the
code editable and a tick to remember it. WEENER → Settings → Support a creator has the code, Support / Stop applying, and links for other ways to support weener.
Nothing is applied without the person's Apply or their saved setting. ☑ requests verified on the user's account; ◐ the prompt not yet seen.
☐ Epic's store checkout field ("+ Creator Code") / a "Support weener on EGS!" button: decided, not built.

### 9.7 SteamGridDB in one click (`sgdb.rs`)
`sgdb.setup` opens SteamGridDB's Steam OpenID login (`steamcommunity.com/openid/login` returning to `/login/steam`) in a minimised Steam browser
window (`Target.createTarget`, `Browser.setWindowBounds`). A page script run every 0.8 s clicks Steam's consent form, then on SteamGridDB reads
`/api/public/prefs` → `user.api_key` (the person's own key) and creates one with `POST /api/v2/users/apikey` if there is none. Times out after 60 s;
tells the person to open Steam's Community tab once if Steam's browser is signed out. The window is closed at the end; the key goes into
`settings.json` (`steamGridDbKey`) and is never logged. ☑ ran on the user's PC in about 2 s.

### 9.8 Launcher import and migration (`launcher.migrate`, `egl.rs`)
Used by the guide's Finish. The launcher is closed first (it would rewrite its files) and, if asked, removed from Windows startup (the `EpicGamesLauncher`
value in HKCU Run). Each game is taken over in place with `legendary import` (nothing downloaded) for a signed-in owner, then moved to the chosen library's
`steamapps\epic` with `games.move` (a rename on one drive, a copy across drives); `egl::repoint` rewrites the launcher's manifest (`InstallLocation`,
`ManifestLocation`, `StagingLocation`) and `LauncherInstalled.dat` so the launcher, kept as a fallback, still finds the game. The launcher is closed again at
the end; `launcher.migrated {games, moves}` tells the UI. **The Epic Games Launcher is never uninstalled.** ◐ Built; the end-to-end run is still open.

---

## 10. Preset shortcut ids

Rules and decisions: CLAUDE.md §10. Mechanics:
- `preset_id(namespace, catalogItemId)` = `0x80000000 | (fnv1a32("weener:<ns>:<item>", lowercased) & 0x7fffffff)`.
- `plan(vdf_ids, weener, library)`: only weener games present in this account's `shortcuts.vdf`; ids of other
  shortcuts are "others" and never collided with; games sorted by AppName; `choose_id` keeps the current id on a
  clash.
- `shortcutsvdf.rs` parses Steam's binary VDF (0x00 map, 0x01 string, 0x02 int32 LE, 0x08 end) into nodes and
  writes it back byte-identically.
- `apply` copies each file it will change into the backup folder, then rewrites `appid` values, renames grid art,
  replaces whole numbers in the `"user-collections"` line of `localconfig.vdf`, moves `760\remote\<id>` and
  rewrites gameids in `760\screenshots.vdf`, and updates `data\shortcuts.json`. Run only while Steam is closed.
- `tools\apply-preset-ids.ps1` ties it together (dry run, close Steam, apply, optional start).

## 11. Self-update (`update.rs`, `tools/sign-update.mjs`, `.github/workflows/release.yml`)

Quiet updates like Steam's (user, 2026-12-07). **Off** (`ENABLED = false`, no `PUBLIC_KEY`) until the repo is
public. A release carries `update.json` (version + SHA-256 and size of each file) and `update.json.sig`
(Ed25519 over its exact bytes, base64). The public key is compiled in. Only `secur32.dll` and `epicd.exe` can be
updated (legendary stays pinned by the installer). Flow: check GitHub Releases every 6 h → download, verify
signature and every hash → stage → apply at the next epicd start (the loaded `secur32.dll` is renamed away so the
new loader is used from the next Steam start; old files kept as `*.prev.*`). A build that starts 3 times without
reaching Steam's UI is rolled back and skipped. Never in dev installs. Turning on: `node tools/sign-update.mjs
--new-key <dir>`, set the `WEENER_UPDATE_KEY` repo secret, set `PUBLIC_KEY`/`ENABLED`, install that build once by
hand. The release workflow runs on a `vX.Y.Z` tag equal to the version in `Cargo.toml`.

## 12. Online games and anti-cheat

Fortnite and similar games need an Epic exchange code at launch (legendary handles it) and EAC/BattlEye. On
Windows this works (☑ Fortnite from Steam, signed in, with Easy Anti-Cheat and the Steam overlay).

**Fortnite on Linux (updated 2026-12-29):** Epic's "EAC Linux v2" brings Fortnite to Linux in beta (2 December 2026).
There is no native build, so it runs through Proton. Requirements, from Epic's post as reported by The FPS Review
(2026-10-15) and the CachyOS wiki (Epic's own page needs a sign-in): kernel and modules signed with a well-known key
(Canonical, Fedora, Universal Blue, Debian, openSUSE/SUSE, Rocky, Microsoft's UEFI CA; CachyOS's EAC kernel works too),
no other enrolled MOK, Secure Boot and Measured Boot, TPM 2.0, IOMMU without passthrough, kernel lockdown in integrity
mode, kexec disabled, the BPF LSM active. Steam Deck and Steam Machine are **unsupported**. No processor or kernel
version rule: "AVX-512F" and "Linux 7.3+" came from AreWeAntiCheatYet alone.
- EAC v2 installs a systemd service on the host, reached on the abstract socket `@easyanticheat_eos`.
- Before launching an EAC-v2 game, `eac.rs` reads the kernel's own files (no root, no tools): `efivars SecureBoot-…`,
  `/sys/kernel/security/` (`tpm0/binary_bios_measurements`, `lockdown`, `lsm`), `tpm_version_major`, `/sys/class/iommu`,
  `/proc/cmdline`, `kexec_load_disabled`, DMI board for Steam Deck. If one is missing the launch fails with one plain
  sentence per missing requirement. In a container, what can't be read is logged, not called missing. The signing key
  and enrolled MOKs are not checked. ◐ Not yet run with EAC Linux v2 itself.
- macOS: no EAC support, so Fortnite won't run there. Other EAC/BattlEye games run under Proton only if their
  developer enabled Linux support.

## 13. Development workflow and debugging

- **Dev install:** `tools\install.ps1 -Dev [-Build] [-CloseSteam] [-StartSteam]` also creates `weener\dev` (turns
  on the dev pipe and the UI hot-swap) and copies the bundle to `weener\ui\weener.js`. Dev installs never
  self-update.
- **UI loop:** edit `ui/src`, `powershell -File tools\dev-ui.ps1` (builds, copies; epicd reloads Steam's UI in a
  few seconds; the epicd session in `cdp-session.txt` stays valid). Check `__weener.stats().errors` afterwards.
- **epicd loop:** `powershell -File tools\dev-epicd.ps1` (builds; renames the running exe to `epicd.old.exe`; writes `weener\dev-restart`,
  which the running daemon sees, deletes and exits on; the loader's watchdog starts the new one on the same pipe; `epicd launch`
  processes keep running). Older builds that don't watch the file are stopped the old way (the daemon has `--cdp-read`) after 10 s. The
  flag file exists because **Steam is often run as administrator**: epicd then runs elevated too, and a normal-integrity script can neither
  stop it nor read its command line. For the same reason the dev pipe's security descriptor grants the interactive user at medium integrity (§4.3).
- **Swap epicd and the UI in two steps:** `dev-ui.ps1` relies on the *running* epicd noticing the new `weener.js`; run together with
  `dev-epicd.ps1`, the new epicd starts after the change and never reloads the UI (it kept a 21-minute-old UI while fixes looked deployed).
  Swap epicd first, wait until it is up, then run `dev-ui.ps1`, and check `__weener.bootedAt`.
- **Run JS in Steam:** `tools\cdp.ps1 -Eval "<js>"` / `-EvalFile x.js` (SharedJSContext), `-TargetUrl <prefix>`
  (another page, e.g. Epic's site), `-Method <CDP method> -Params <json>` (raw), `-TargetTitle <window> -ScreenshotOut`.
  It talks to `\\.\pipe\weener-dev`.
- **Capture a Steam window:** `tools\capture-steam.ps1 [-Nav steam://…] [-Title …] -Out …`; `tools\screenshot.ps1`.
- **Logs:** `<Steam>\weener\logs\{epicd,launch,loader}.log`.
- **Tests:** `cargo test -p weener-loader -p epicd` (unit tests, including the CDP router, URI parsing, update
  signature/replace-loaded-DLL, preset ids, STOMP/XMPP parsing); `tools\test-coexist.ps1`;
  `tools/test-preload-linux.sh`. CI (`.github/workflows/ci.yml`) builds the UI, runs the tests and the stand-in
  test on Windows and builds/tests epicd plus the preload library on Linux.
- Steam changes can break patches: patches turn themselves off; re-run `check-loader-slot.mjs` and look at
  `stats()` after every Steam update.

## 14. Repo layout

```
Cargo.toml          workspace (loader, loader/linux, loader/coexist-test, epicd); version 0.1.0; UNLICENSED for now
loader/             secur32.dll proxy: src/lib.rs (hook, pipes, epicd spawn, Millennium splice), src/passthrough.rs, secur32.def, build.rs
loader/linux/       libweener.so LD_PRELOAD shim (package weener-preload)
loader/coexist-test/ stand-in steam.exe / steamwebhelper.exe for the Millennium test
epicd/src/          see §4.3
ui/                 package.json (bun build), tsconfig.json, src/{index.tsx, ipc.ts, h.ts, steam/, epic/, patches/, library/, pages/, debug/}
tools/              install/uninstall, dev-ui, dev-epicd, cdp, capture-steam, screenshot, click (useless on Steam), apply-preset-ids,
                    test-coexist, test-preload-linux.sh, check-loader-slot.mjs, sign-update.mjs
docs/               PLAN.md, ARCHITECTURE.md
.github/workflows/  ci.yml, release.yml
reference/          upstream sources for study (git-ignored)
```
