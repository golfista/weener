//! weener's one-click installer (user, 2026-12-10: "a nice 1 click installer that looks nice and
//! smooth"): one window in weener's look, one Install button, one progress bar, then Steam starts.
//! The same program uninstalls (`--uninstall`, registered in Windows' Installed apps).
//!
//! It does what tools/install.ps1 does: finds Steam (HKCU\Software\Valve\Steam), refuses a
//! secur32.dll that isn't weener's, downloads legendary from its own release and checks its pinned
//! SHA-256, closes Steam, writes secur32.dll and the weener folder (weener's settings and sign-ins in
//! weener\data are kept), and adds the starter games (`epicd seed-shortcuts`). weener's own files are
//! inside this program. `weener-setup.exe` then asks `epicd install-latest` for a newer signed
//! release (Ed25519 signature, then each file's SHA-256: epicd/src/update.rs); a setup named for a
//! version (`weener-0.10.0-alpha-setup.exe`) installs exactly that version.
#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const LEGENDARY_URL: &str = "https://github.com/legendary-gl/legendary/releases/download/0.21.1/legendary_windows_x64.exe";
const LEGENDARY_SHA256: &str = "6be77857dc0a6dd33ea7442ce8b5291944ec6da53757f81ca95b57ce794baf5b";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\weener";
/// The Inno Setup installer's entry (installs made with it before this one).
const OLD_INNO_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F4E2C1B-7A3D-4C8E-9B1F-2D5A8E3C7F90}_is1";

static EPICD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/epicd.exe"));
static LOADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/secur32.dll"));
static LICENSE: &[u8] = include_bytes!("../../LICENSE");
static NOTICE: &[u8] = include_bytes!("../../NOTICE");
static ICON: &[u8] = include_bytes!("../../installer/weener.ico");
static UI: &str = include_str!("ui.html");

#[derive(Debug)]
enum Ui {
    Js(String),
    Drag,
    Minimize,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// weener-setup.exe: this version, or a newer signed release if there is one.
    Latest,
    /// weener-<version>-setup.exe: exactly this version.
    Pinned,
    Uninstall,
}

/// The light web installer (feature "web"): downloads and starts the newest full installer.
const WEB: bool = cfg!(feature = "web");
/// The newest release, as GitHub's API describes it (its assets carry their SHA-256).
const LATEST_RELEASE: &str = "https://api.github.com/repos/golfista/weener/releases/latest";

fn mode() -> Mode {
    if std::env::args().any(|a| a == "--uninstall") {
        return Mode::Uninstall;
    }
    if WEB {
        return Mode::Latest;
    }
    let name = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase())).unwrap_or_default();
    // "weener-0.10.0-alpha-setup.exe": a version right after "weener-". Browsers rename repeats to
    // "weener-setup (1).exe", which is still the latest one.
    let pinned = name.strip_prefix("weener-").is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    if pinned { Mode::Pinned } else { Mode::Latest }
}

fn main() {
    // Testing the light installer's download without installing: `--check-download <file>` writes
    // the newest release's version and file sizes (or the error) to that file.
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--check-download") {
        let out = args.get(i + 1).cloned().unwrap_or_else(|| std::env::temp_dir().join("weener-setup-check.txt").to_string_lossy().into_owned());
        let text = match web_files(&|_| {}) {
            Ok((e, l, v)) => format!("ok version={v} epicd={} bytes sha256={} secur32={} bytes", e.len(), sha256_hex(&e), l.len()),
            Err(e) => format!("error: {e}"),
        };
        let _ = std::fs::write(out, text);
        return;
    }
    let mode = mode();
    // The uninstaller lives in the folder it deletes: it runs from a copy in %TEMP%.
    if mode == Mode::Uninstall && relaunch_from_temp() {
        return;
    }
    // The elevated copy gets the folder the first one found (`--steam <dir>`): as another Windows
    // account (a non-admin user entering an administrator's password) it can't look it up the same way.
    let steam = std::env::args()
        .collect::<Vec<_>>()
        .windows(2)
        .find(|w| w[0] == "--steam")
        .map(|w| std::path::PathBuf::from(&w[1]))
        .filter(|p| p.join("steam.exe").exists())
        .or_else(sys::steam_dir);
    // Steam's folder is normally writable by its user; when it isn't, ask Windows for admin once.
    if let Some(dir) = steam.as_ref() {
        if !writable(dir) && !std::env::args().any(|a| a == "--elevated") {
            let mut args: Vec<String> = std::env::args().skip(1).collect();
            args.push("--elevated".into());
            if !args.iter().any(|a| a == "--steam") {
                args.push("--steam".into());
                args.push(dir.to_string_lossy().into_owned());
            }
            if sys::run_as_admin(&std::env::current_exe().unwrap_or_default(), &args) {
                return;
            }
        }
    }

    let event_loop = EventLoopBuilder::<Ui>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title(if mode == Mode::Uninstall { "uninstall weener" } else { "weener setup" })
        .with_inner_size(LogicalSize::new(520.0, 430.0))
        .with_resizable(false)
        .with_decorations(false)
        .with_window_icon(None)
        // Always in front: Big Picture's full-screen window covered it (second-PC tester, 2026-12-10).
        // --demo also presses its own button (screenshots without clicking anything).
        .with_always_on_top(true)
        .build(&event_loop)
        .expect("window");
    sys::round_corners(&window);

    // WebView2's working folder in %TEMP% (by default it lands next to the .exe, in Downloads), removed
    // with the uninstaller's own copy a moment after the window closes.
    let web_data = std::env::temp_dir().join(format!("weener-setup-{}-webview", std::process::id()));
    let mut web_context = wry::WebContext::new(Some(web_data.clone()));
    let ipc_proxy = proxy.clone();
    let webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_html(UI)
        .with_ipc_handler(move |req| {
            let msg = req.body().to_string();
            let p = ipc_proxy.clone();
            match msg.as_str() {
                "drag" => {
                    let _ = p.send_event(Ui::Drag);
                }
                "min" => {
                    let _ = p.send_event(Ui::Minimize);
                }
                "close" => {
                    let _ = p.send_event(Ui::Close);
                }
                "ready" => {
                    let note = match (&mode, &steam) {
                        (_, None) => "steam isn't installed for this windows user. <a data-url=\"https://store.steampowered.com/about/\">get steam</a>, start it once, then run this again.".to_string(),
                        (Mode::Pinned, _) => format!("installs weener {VERSION} into your steam folder. steam closes for a moment.<br>free and open source: <a data-url=\"https://github.com/golfista/weener/blob/main/LICENSE\">gpl-3.0</a> · not affiliated with valve or epic games"),
                        _ if WEB => "downloads the newest weener (about 12 mb) and installs it into your steam folder. steam closes for a moment.<br>free and open source: <a data-url=\"https://github.com/golfista/weener/blob/main/LICENSE\">gpl-3.0</a> · not affiliated with valve or epic games".to_string(),
                        _ => "installs the newest weener into your steam folder. steam closes for a moment.<br>free and open source: <a data-url=\"https://github.com/golfista/weener/blob/main/LICENSE\">gpl-3.0</a> · not affiliated with valve or epic games".to_string(),
                    };
                    let m = if mode == Mode::Uninstall { "uninstall" } else { "install" };
                    let _ = p.send_event(Ui::Js(format!("weener.setup({})", serde_json::json!({ "mode": m, "note": note }))));
                    if demo() {
                        let _ = p.send_event(Ui::Js("setTimeout(() => { const b = document.querySelector('.panel.on .go'); if (b) b.click(); }, 5000)".into()));
                    }
                    // started by the web installer: the person already pressed install there
                    if std::env::args().any(|a| a == "--auto") && mode != Mode::Uninstall && steam.is_some() {
                        let _ = p.send_event(Ui::Js("setTimeout(() => { const b = document.getElementById('go'); if (b && !b.disabled) b.click(); }, 300)".into()));
                    }
                    if steam.is_none() && mode != Mode::Uninstall {
                        let _ = p.send_event(Ui::Js("document.getElementById('go').disabled = true; document.getElementById('go').style.opacity = .4".into()));
                    }
                }
                "install" | "retry" if mode != Mode::Uninstall => {
                    if let Some(dir) = steam.clone() {
                        std::thread::spawn(move || {
                            let js = |s: String| {
                                let _ = p.send_event(Ui::Js(s));
                            };
                            if demo() {
                                return demo_run(&js, &[("downloading legendary", 18.0), ("checking legendary", 29.0), ("closing steam", 33.0), ("installing weener", 55.0), ("getting the newest weener", 66.0), ("adding your games", 80.0), ("finishing up", 90.0), ("starting steam", 100.0)], "weener is installed", "steam is starting. a short guide opens to sign in to epic.");
                            }
                            // the light installer: the newest release's files, installed right here
                            // (it started a second installer before: two windows, and a pattern
                            // antivirus software dislikes; user, 2026-12-12)
                            let result = if WEB {
                                web_files(&js).and_then(|(epicd, loader, version)| install_with(&dir, Mode::Pinned, &js, &epicd, &loader, &version))
                            } else {
                                install(&dir, mode, &js)
                            };
                            match result {
                                Ok(note) => js(format!("weener.done('weener is installed', {})", serde_json::json!(note))),
                                Err(e) => js(format!("weener.fail({})", serde_json::json!(e))),
                            }
                        });
                    }
                }
                "uninstall:keep" | "uninstall:all" | "retry" => {
                    let dir = steam.clone();
                    // "retry" repeats the last choice.
                    static KEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                    if msg != "retry" {
                        KEEP.store(msg == "uninstall:keep", std::sync::atomic::Ordering::SeqCst);
                    }
                    let keep = KEEP.load(std::sync::atomic::Ordering::SeqCst);
                    std::thread::spawn(move || {
                        let js = |s: String| {
                            let _ = p.send_event(Ui::Js(s));
                        };
                        if demo() {
                            return demo_run(&js, &[("closing steam", 10.0), ("removing weener", 45.0), ("handing epic's links back", 80.0), ("starting steam", 100.0)], "weener is uninstalled", "steam is starting without it. your epic games are still on disk.");
                        }
                        match uninstall(dir.as_deref(), keep, &js) {
                            Ok(()) => js("weener.done('weener is uninstalled', 'steam is starting without it. your epic games are still on disk.')".into()),
                            Err(e) => js(format!("weener.fail({})", serde_json::json!(e))),
                        }
                    });
                }
                m if m.starts_with("open:") => {
                    let url = &m[5..];
                    if url.starts_with("https://") {
                        sys::open(url);
                    }
                }
                _ => {}
            }
        })
        .build(&window);
    let webview = match webview {
        Ok(w) => w,
        Err(e) => {
            // No WebView2 runtime (old Windows 10): say so and open Microsoft's download page.
            sys::message(&format!("weener's setup needs Microsoft Edge WebView2, which this PC doesn't have yet ({e}).\n\nIts download page opens now: install it, then run weener's setup again."));
            sys::open("https://developer.microsoft.com/microsoft-edge/webview2/");
            return;
        }
    };

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Ui::Js(s)) => {
                let _ = webview.evaluate_script(&s);
            }
            Event::UserEvent(Ui::Drag) => {
                let _ = window.drag_window();
            }
            Event::UserEvent(Ui::Minimize) => window.set_minimized(true),
            Event::UserEvent(Ui::Close) | Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                clean_up_later(&web_data);
                *flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}

/// The uninstaller can't delete the folder it runs from: copy it to %TEMP% and run that copy.
fn relaunch_from_temp() -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let temp = std::env::temp_dir();
    if me.starts_with(&temp) {
        return false;
    }
    let copy = temp.join(format!("weener-uninstall-{}.exe", std::process::id()));
    if std::fs::copy(&me, &copy).is_err() {
        return false;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    Command::new(&copy).args(&args).spawn().is_ok()
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(".weener-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// One step of the progress bar (label, overall percent, small detail line).
fn step(js: &dyn Fn(String), label: &str, pct: f64, detail: &str) {
    js(format!("weener.step({}, {pct:.1}, {})", serde_json::json!(label), serde_json::json!(detail)));
}

/// A step that downloads: also its speed and the time left (user, 2026-12-12: "show the download
/// speed and estimated time"), from the bytes so far since `started`.
fn step_download(js: &dyn Fn(String), label: &str, pct: f64, got: u64, total: u64, started: Instant) {
    let secs = started.elapsed().as_secs_f64().max(0.001);
    let rate = got as f64 / secs; // bytes per second
    let detail = format!("{:.1} of {:.1} mb", got as f64 / 1048576.0, total as f64 / 1048576.0);
    let speed = if got == 0 || secs < 0.5 { String::new() } else if rate >= 1048576.0 { format!("{:.1} mb/s", rate / 1048576.0) } else { format!("{:.0} kb/s", rate / 1024.0) };
    let eta = if total > got && rate > 0.0 && secs >= 0.5 {
        let left = ((total - got) as f64 / rate).ceil() as u64;
        if left >= 60 { format!("{} min {} s left", left / 60, left % 60) } else { format!("{left} s left") }
    } else {
        String::new()
    };
    js(format!("weener.step({}, {pct:.1}, {}, {}, {})", serde_json::json!(label), serde_json::json!(detail), serde_json::json!(speed), serde_json::json!(eta)));
}

/// The stats page's install/uninstall count (user, 2026-12-10, for the private dashboard): one small
/// message when setup finishes, `{ type, kind | keep, v }`, no id. Not sent when the person switched
/// stats off (settings.json `shareStats: false`), nor in --demo. Errors are ignored.
const STATS_EVENT: &str = "https://stats.cantv.us/event";

fn stats_off(weener: &Path) -> bool {
    std::fs::read_to_string(weener.join("data").join("settings.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).is_some_and(|v| v["shareStats"] == serde_json::json!(false))
}

fn report(event: serde_json::Value) {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(8))).http_status_as_error(false).user_agent(format!("weener-setup/{VERSION}")).build().new_agent();
    let _ = agent.post(STATS_EVENT).header("Content-Type", "application/json").send(event.to_string());
}

fn install(steam: &Path, mode: Mode, js: &dyn Fn(String)) -> Result<String, String> {
    install_with(steam, mode, js, EPICD, LOADER, VERSION)
}

/// The install itself, with weener's two program files (`epicd`, `loader`) and their version.
fn install_with(steam: &Path, mode: Mode, js: &dyn Fn(String), epicd: &[u8], loader: &[u8], this_version: &str) -> Result<String, String> {
    if epicd.is_empty() || loader.is_empty() {
        return Err("this setup was built without weener's files. download it again from github.".into());
    }
    let weener = steam.join("weener");
    // what kind of install this is, for the count: over a working install, back after an uninstall
    // that kept the data, or new
    let kind = if weener.join("epicd.exe").exists() { "update" } else if weener.join("data").exists() { "returning" } else { "new" };
    let dll = steam.join("secur32.dll");
    if dll.exists() && !is_weeners_loader(&dll) {
        return Err("your steam folder has a secur32.dll that isn't weener's. setup won't replace another program's file.".into());
    }

    // 1. legendary (an open-source Epic client weener drives), checked against its pinned SHA-256.
    let legendary = weener.join("legendary").join("legendary.exe");
    if std::fs::read(&legendary).map(|b| sha256_hex(&b) == LEGENDARY_SHA256).unwrap_or(false) {
        step(js, "legendary is already here", 30.0, "");
    } else {
        step(js, "downloading legendary", 2.0, "the open-source epic client weener uses for downloads");
        let started = Instant::now();
        let bytes = download(LEGENDARY_URL, &|got, total| {
            let pct = if total > 0 { got as f64 / total as f64 } else { 0.0 };
            step_download(js, "downloading legendary", 2.0 + pct * 26.0, got, total, started);
        })?;
        step(js, "checking legendary", 29.0, "sha-256");
        if sha256_hex(&bytes) != LEGENDARY_SHA256 {
            return Err("legendary's download didn't match its known sha-256, so it wasn't used. try again later.".into());
        }
        std::fs::create_dir_all(legendary.parent().unwrap()).map_err(|e| e.to_string())?;
        // Written after Steam closes (epicd may be using the old one); kept here until then.
        std::fs::write(weener_tmp(&weener).join("legendary.exe"), &bytes).map_err(|e| format!("couldn't save legendary: {e}"))?;
    }

    // 2. Steam closes (its own way), and with it epicd.
    step(js, "closing steam", 33.0, "it comes back at the end");
    close_steam(steam)?;

    // 3. weener's files.
    step(js, "installing weener", 45.0, &steam.display().to_string().to_lowercase());
    std::fs::create_dir_all(weener.join("logs")).map_err(|e| e.to_string())?;
    let staged_legendary = weener_tmp(&weener).join("legendary.exe");
    if staged_legendary.exists() {
        std::fs::rename(&staged_legendary, &legendary).or_else(|_| std::fs::copy(&staged_legendary, &legendary).map(|_| ())).map_err(|e| format!("couldn't install legendary: {e}"))?;
    }
    remove_old_files(&[steam, &weener]);
    replace_file(&dll, loader)?;
    replace_file(&weener.join("epicd.exe"), epicd)?;
    write(&weener.join("LICENSE"), LICENSE)?;
    write(&weener.join("NOTICE"), NOTICE)?;
    write(&weener.join("weener.ico"), ICON)?;
    // A developer install's switches and leftovers, and the old Inno Setup uninstaller.
    let _ = std::fs::remove_file(weener.join("dev"));
    let _ = std::fs::remove_dir_all(weener.join("ui"));
    let _ = std::fs::remove_file(weener.join("epicd.old.exe"));
    let _ = std::fs::remove_file(weener.join("unins000.exe"));
    let _ = std::fs::remove_file(weener.join("unins000.dat"));
    sys::delete_key(OLD_INNO_KEY);
    let _ = std::fs::remove_dir_all(weener_tmp(&weener));
    step(js, "installing weener", 60.0, "");

    // 4. A newer signed release, for weener-setup.exe (epicd checks the signature and every file).
    let mut version = this_version.to_string();
    if mode == Mode::Latest {
        step(js, "getting the newest weener", 66.0, "signed release, sha-256 checked");
        let out = run_hidden(&weener.join("epicd.exe"), &["install-latest", &steam.to_string_lossy()]);
        if let Some(v) = out.strip_prefix("installed ") {
            version = v.trim().to_string();
        }
    }

    // 5. Starter games (Fortnite, UEFN, Rocket League, Fall Guys) with their shared ids.
    step(js, "adding your games", 80.0, "fortnite, rocket league, fall guys");
    let _ = run_hidden(&weener.join("epicd.exe"), &["seed-shortcuts", &steam.to_string_lossy()]);

    // 6. Windows' Installed apps entry, with this program as the uninstaller.
    step(js, "finishing up", 90.0, "");
    let uninstaller = weener.join("weener-uninstall.exe");
    if let Ok(me) = std::env::current_exe() {
        let _ = std::fs::copy(me, &uninstaller);
    }
    let dll_hash = sha256_hex(loader);
    let record = serde_json::json!({ "version": version, "installedAt": iso_now(), "installer": "weener-setup", "dllSha256": dll_hash });
    let _ = std::fs::write(weener.join("install.json"), serde_json::to_vec_pretty(&record).unwrap());
    // weener's folder is written by Steam's own user (epicd, the game launcher, its logs), also when
    // the Steam folder itself isn't writable without admin (the setup then ran elevated and the folder
    // inherited "read only" for users; a launch waiting on its files could hang; 2026-12-12). Users
    // may modify it, like Steam's own installer sets its folder. data\accounts keeps its own locked
    // list (it doesn't inherit).
    #[cfg(windows)]
    {
        let _ = run_hidden(Path::new("icacls"), &[&weener.to_string_lossy(), "/grant", "*S-1-5-32-545:(OI)(CI)M", "/Q"]);
    }
    let size_kb = (epicd.len() + loader.len() + std::fs::metadata(&legendary).map(|m| m.len() as usize).unwrap_or(0)) / 1024;
    sys::write_uninstall_entry(UNINSTALL_KEY, &version, &weener, &uninstaller, size_kb as u32);

    // 7. Steam again.
    step(js, "starting steam", 100.0, "");
    start_steam(&steam);
    if !stats_off(&weener) {
        report(serde_json::json!({ "type": "install", "kind": kind, "v": version }));
    }
    Ok(if version != this_version { format!("weener {version} (the newest). steam is starting: a short guide opens to sign in to epic.") } else { "steam is starting. a short guide opens to sign in to epic.".into() })
}

fn uninstall(steam: Option<&Path>, keep_data: bool, js: &dyn Fn(String)) -> Result<(), String> {
    let steam = steam.ok_or("steam wasn't found, so there's nothing to remove from it.")?;
    let weener = steam.join("weener");
    let counted = !stats_off(&weener); // read before the settings are removed
    step(js, "closing steam", 10.0, "it comes back at the end");
    close_steam(steam)?;
    step(js, "removing weener", 45.0, "");
    let dll = steam.join("secur32.dll");
    if dll.exists() && is_weeners_loader(&dll) {
        std::fs::remove_file(&dll).map_err(|e| format!("couldn't remove secur32.dll: {e}"))?;
    }
    if weener.exists() {
        if keep_data {
            // Everything but data\ (settings, Epic sign-ins, art cache): a reinstall picks it up.
            for e in std::fs::read_dir(&weener).into_iter().flatten().flatten() {
                // data\ (settings, sign-ins) and legendary\ (so a reinstall doesn't download it again).
                if e.file_name() == "data" || e.file_name() == "legendary" {
                    continue;
                }
                let path = e.path();
                let r = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
                r.map_err(|err| format!("couldn't remove {}: {err}", path.display()))?;
            }
        } else {
            std::fs::remove_dir_all(&weener).map_err(|e| format!("couldn't remove the weener folder: {e}"))?;
        }
    }
    step(js, "handing epic's links back", 80.0, "com.epicgames.launcher:// goes back to the epic games launcher");
    sys::remove_link_handler_if_weeners();
    sys::delete_key(UNINSTALL_KEY);
    sys::delete_key(OLD_INNO_KEY);
    step(js, "starting steam", 100.0, "");
    start_steam(&steam);
    if counted {
        report(serde_json::json!({ "type": "uninstall", "keep": keep_data, "v": VERSION }));
    }
    Ok(())
}

/// Deletes WebView2's temporary folder, and this program when it's the uninstaller's copy in
/// %TEMP%, a few seconds after it exits (a hidden cmd waits for that).
fn clean_up_later(web_data: &Path) {
    let mut cmd = format!("ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"", web_data.display());
    if let Ok(me) = std::env::current_exe() {
        let name = me.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if name.starts_with("weener-uninstall-") && me.starts_with(std::env::temp_dir()) {
            cmd.push_str(&format!(" & del /f /q \"{}\"", me.display()));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // raw_arg: cmd reads its /c line as written (quoted paths with spaces).
        let _ = Command::new("cmd").arg("/c").raw_arg(&cmd).creation_flags(0x0800_0000).spawn();
    }
}

/// `--demo`: plays the steps without touching anything (screenshots, trying the window).
fn demo() -> bool {
    std::env::args().any(|a| a == "--demo")
}

fn demo_run(js: &dyn Fn(String), steps: &[(&str, f64)], title: &str, note: &str) {
    for (label, pct) in steps {
        step(js, label, *pct, "demo: nothing is changed");
        std::thread::sleep(Duration::from_millis(1100));
    }
    js(format!("weener.done({}, {})", serde_json::json!(title), serde_json::json!(note)));
}

fn weener_tmp(weener: &Path) -> PathBuf {
    let t = weener.join("setup-tmp");
    let _ = std::fs::create_dir_all(&t);
    t
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("couldn't write {}: {e}", path.display()))
}

/// A program file that may still be running (epicd.exe, secur32.dll): Windows won't overwrite it but
/// lets it be renamed, so the old one moves aside (`<name>.old-<time>`, deleted by the next install)
/// and the new one is written. ("couldn't write …\epicd.exe: … being used by another process (os
/// error 32)" on a friend's PC, 2026-12-13.)
fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if std::fs::write(path, bytes).is_ok() {
        return Ok(());
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let aside = path.with_file_name(format!("{}.old-{stamp}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    std::fs::rename(path, &aside).map_err(|e| format!("couldn't replace {}: {e}", path.display()))?;
    write(path, bytes)
}

/// Program files an earlier install moved aside (replace_file), if nothing uses them any more.
fn remove_old_files(dirs: &[&Path]) {
    for d in dirs {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().contains(".old-") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn is_weeners_loader(dll: &Path) -> bool {
    std::fs::read(dll).map(|b| b.windows(21).any(|w| w == b"weener_loader_version")).unwrap_or(false)
}

/// The light installer's files: the newest release's zip (weener-<version>-windows.zip) from GitHub,
/// checked against the SHA-256 GitHub publishes for it, and the epicd.exe and secur32.dll inside it,
/// with their version.
fn web_files(js: &dyn Fn(String)) -> Result<(Vec<u8>, Vec<u8>, String), String> {
    step(js, "finding the newest weener", 1.0, "github.com/golfista/weener");
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).user_agent(format!("weener-setup/{VERSION}")).build().new_agent();
    let mut res = agent.get(LATEST_RELEASE).header("Accept", "application/vnd.github+json").call().map_err(|e| format!("couldn't reach github: {e}"))?;
    let rel: serde_json::Value = serde_json::from_reader(res.body_mut().as_reader()).map_err(|e| format!("github's answer: {e}"))?;
    let version = rel["tag_name"].as_str().unwrap_or("").trim_start_matches('v').to_string();
    let asset = rel["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"].as_str().is_some_and(|n| n.starts_with("weener-") && n.ends_with("-windows.zip")))
        .ok_or("the newest release has no zip")?;
    let url = asset["browser_download_url"].as_str().filter(|u| u.starts_with("https://github.com/golfista/weener/releases/download/")).ok_or("the zip's address isn't github's")?;
    let want = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase).ok_or("github sent no sha-256 for the zip")?;
    let label = format!("downloading weener {version}");
    let started = Instant::now();
    let bytes = download(url, &|got, total| {
        let pct = if total > 0 { got as f64 / total as f64 } else { 0.0 };
        step_download(js, &label, 1.0 + pct * 1.0, got, total, started);
    })?;
    if sha256_hex(&bytes) != want {
        return Err("the download doesn't match github's sha-256; nothing was installed. try again.".into());
    }
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("the download isn't a zip: {e}"))?;
    let mut take = |name: &str| -> Result<Vec<u8>, String> {
        let idx = (0..zip.len()).find(|&i| zip.by_index(i).ok().is_some_and(|f| f.name().ok().is_some_and(|full| full.rsplit(['/', '\\']).next().is_some_and(|n: &str| n.eq_ignore_ascii_case(name))))).ok_or(format!("{name} isn't in the download"))?;
        let mut f = zip.by_index(idx).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut out).map_err(|e| e.to_string())?;
        Ok(out)
    };
    let epicd = take("epicd.exe")?;
    let loader = take("secur32.dll")?;
    Ok((epicd, loader, if version.is_empty() { VERSION.to_string() } else { version }))
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// The current time as "2026-12-10T06:15:07Z" (install.json, as install.ps1 writes it).
fn iso_now() -> String {
    iso_of(unix_now() as i64)
}

fn iso_of(t: i64) -> String {
    let (days, secs) = (t.div_euclid(86400), t.rem_euclid(86400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A download with progress callbacks (bytes so far, total).
fn download(url: &str, progress: &dyn Fn(u64, u64)) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(300))).user_agent(format!("weener-setup/{VERSION}")).build().new_agent();
    let mut res = agent.get(url).call().map_err(|e| format!("download failed: {e}"))?;
    let total = res.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let mut reader = res.body_mut().as_reader();
    let mut out = Vec::with_capacity(total as usize);
    let mut buf = vec![0u8; 256 * 1024];
    let mut last = Instant::now() - Duration::from_secs(1);
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf).map_err(|e| format!("download failed: {e}"))?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if last.elapsed() > Duration::from_millis(120) {
            progress(out.len() as u64, total);
            last = Instant::now();
        }
    }
    progress(out.len() as u64, total.max(out.len() as u64));
    Ok(out)
}

fn running(names: &[&str]) -> bool {
    let out = run_hidden(Path::new("tasklist"), &["/FO", "CSV", "/NH"]).to_lowercase();
    names.iter().any(|n| out.contains(&format!("\"{n}\"")))
}

/// Starts Steam as the person would: through Explorer, so it never inherits the setup's
/// administrator rights (the setup asks for them when the Steam folder isn't writable). A Steam run
/// once as administrator, then normally, ended with "Disk write error" on a Steam app's manifest and
/// Steam's redistributables asking to install again (user, 2026-12-12, a friend's PC).
fn start_steam(steam: &Path) {
    let exe = steam.join("steam.exe");
    #[cfg(windows)]
    if Command::new("explorer.exe").arg(&exe).spawn().is_ok() {
        return;
    }
    let _ = Command::new(exe).spawn();
}

/// Closes Steam its own way (`steam.exe -shutdown`) and waits for it and epicd to exit.
fn close_steam(steam: &Path) -> Result<(), String> {
    if running(&["steam.exe", "steamwebhelper.exe"]) {
        if running(&["steam.exe"]) {
            let _ = Command::new(steam.join("steam.exe")).arg("-shutdown").spawn();
        }
        let start = Instant::now();
        while running(&["steam.exe", "steamwebhelper.exe"]) {
            if start.elapsed() > Duration::from_secs(90) {
                return Err("steam didn't close within 90 seconds. close it (steam menu → exit) and try again.".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        // epicd exits when Steam's pipe closes: a moment for it
        std::thread::sleep(Duration::from_millis(800));
    }
    close_weener_processes(&steam.join("weener"));
    Ok(())
}

/// Everything running from weener's folder (user, 2026-12-13: "it has to close everything related"):
/// every epicd.exe (the daemon, a game launcher, the Spacewar helper, the step that runs after Steam
/// exits) and weener's own legendary.exe; a legendary from another app (Heroic has one) and the games
/// are left alone. Waits until they're gone (their files stay locked until then), 15 s at most.
fn close_weener_processes(weener: &Path) {
    #[cfg(windows)]
    {
        let dir = weener.to_string_lossy().replace('\'', "''");
        let ps = format!("$d = '{dir}\\'; $p = Get-Process -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -and $_.Path.StartsWith($d, [StringComparison]::OrdinalIgnoreCase) }}; $p | Stop-Process -Force -ErrorAction SilentlyContinue; $t = [DateTime]::Now; while ((Get-Process -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -and $_.Path.StartsWith($d, [StringComparison]::OrdinalIgnoreCase) }}) -and ([DateTime]::Now - $t).TotalSeconds -lt 15) {{ Start-Sleep -Milliseconds 250 }}");
        let _ = run_hidden(Path::new("powershell"), &["-NoProfile", "-NonInteractive", "-Command", &ps]);
        // anything epicd left that the path check couldn't see (another account's process): by name
        if running(&["epicd.exe"]) {
            let _ = run_hidden(Path::new("taskkill"), &["/IM", "epicd.exe", "/F"]);
            let t = Instant::now();
            while running(&["epicd.exe"]) && t.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    #[cfg(not(windows))]
    let _ = weener;
}

/// Runs a program without a console window; its output (stdout).
fn run_hidden(exe: &Path, args: &[&str]) -> String {
    let mut c = Command::new(exe);
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c.output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
}

#[cfg(windows)]
mod sys {
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Registry::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn reg_string(root: HKEY, key: &str, value: &str) -> Option<String> {
        let (k, v) = (wide(key), wide(value));
        let mut len: u32 = 0;
        unsafe {
            if RegGetValueW(root, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut len) != 0 || len == 0 {
                return None;
            }
            let mut buf = vec![0u16; (len as usize).div_ceil(2)];
            if RegGetValueW(root, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut len) != 0 {
                return None;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        }
    }

    /// Steam's folder: the one this Windows user's Steam records, else the machine-wide install
    /// entry, else Steam's standard folders. (Only the first was read: a non-admin Windows account
    /// whose setup elevated as an administrator found no Steam at all; a friend's PC, 2026-12-12.)
    pub fn steam_dir() -> Option<PathBuf> {
        let candidates = [
            reg_string(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
            reg_string(HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
            reg_string(HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
            std::env::var("ProgramFiles(x86)").ok().map(|p| format!("{p}\\Steam")),
            std::env::var("ProgramFiles").ok().map(|p| format!("{p}\\Steam")),
        ];
        candidates.into_iter().flatten().map(|p| PathBuf::from(p.replace('/', "\\"))).find(|p| p.join("steam.exe").exists())
    }

    fn set_string(key: &str, name: &str, value: &str) {
        let (k, n, v) = (wide(key), wide(name), wide(value));
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr() as *const _, (v.len() * 2) as u32);
        }
    }

    fn set_dword(key: &str, name: &str, value: u32) {
        let (k, n) = (wide(key), wide(name));
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_DWORD, &value as *const u32 as *const _, 4);
        }
    }

    pub fn delete_key(key: &str) {
        let k = wide(key);
        unsafe {
            RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr());
            RegDeleteKeyW(HKEY_CURRENT_USER, k.as_ptr());
        }
    }

    pub fn write_uninstall_entry(key: &str, version: &str, dir: &Path, uninstaller: &Path, size_kb: u32) {
        set_string(key, "DisplayName", "weener");
        set_string(key, "DisplayVersion", version);
        set_string(key, "Publisher", "golfista");
        set_string(key, "URLInfoAbout", "https://github.com/golfista/weener");
        set_string(key, "HelpLink", "https://github.com/golfista/weener");
        set_string(key, "DisplayIcon", &dir.join("weener.ico").to_string_lossy());
        set_string(key, "InstallLocation", &dir.to_string_lossy());
        set_string(key, "UninstallString", &format!("\"{}\" --uninstall", uninstaller.display()));
        set_dword(key, "NoModify", 1);
        set_dword(key, "NoRepair", 1);
        set_dword(key, "EstimatedSize", size_kb);
    }

    /// `com.epicgames.launcher://` back to the Epic Games Launcher, if weener has it.
    pub fn remove_link_handler_if_weeners() {
        let cmd = reg_string(HKEY_CURRENT_USER, r"Software\Classes\com.epicgames.launcher\shell\open\command", "").unwrap_or_default();
        if cmd.to_lowercase().contains("epicd.exe") {
            delete_key(r"Software\Classes\com.epicgames.launcher");
        }
    }

    pub fn open(url: &str) {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let (op, u) = (wide("open"), wide(url));
        unsafe {
            ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), u.as_ptr(), std::ptr::null(), std::ptr::null(), 1);
        }
    }

    pub fn run_as_admin(exe: &Path, args: &[String]) -> bool {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        let params = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(" ");
        let (op, e, p) = (wide("runas"), wide(&exe.to_string_lossy()), wide(&params));
        unsafe { ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), e.as_ptr(), p.as_ptr(), std::ptr::null(), 1) as isize > 32 }
    }

    pub fn message(text: &str) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};
        let (t, c) = (wide(text), wide("weener setup"));
        unsafe {
            MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_OK | MB_ICONWARNING);
        }
    }

    /// Windows 11's rounded corners on the borderless window.
    pub fn round_corners(window: &tao::window::Window) {
        use tao::platform::windows::WindowExtWindows;
        use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
        let hwnd = window.hwnd() as HWND;
        let pref: u32 = 2; // DWMWCP_ROUND
        unsafe {
            DwmSetWindowAttribute(hwnd, 33, &pref as *const u32 as *const _, 4);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::iso_of(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::iso_of(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(super::iso_of(1_796_901_307), "2026-12-10T11:15:07Z");
    }
}
