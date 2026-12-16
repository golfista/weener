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

#[macro_use]
mod lang;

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
/// weener's small service for installs for everyone (service/): in both setups.
static SERVICE_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/weener-apps.exe"));
/// Its name (epicd winapps.rs starts it).
const SERVICE: &str = "weenerapps";
/// This install is for everyone on the PC (the choice on the install page).
static ALL_USERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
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
        .or_else(sys::steam_dir)
        // the folder's own capitals (Steam records its path in lower case): shown in Installed apps
        .map(|p| std::fs::canonicalize(&p).ok().map(|c| PathBuf::from(c.to_string_lossy().trim_start_matches(r"\\?\").to_string())).filter(|c| c.join("steam.exe").exists()).unwrap_or(p));
    // Removing an install for everyone needs administrator rights (its entries and service are the
    // PC's); a "just me" one doesn't.
    if mode == Mode::Uninstall && !demo() && sys::machine_install() && !sys::is_admin() && !std::env::args().any(|a| a == "--elevated") {
        if !elevate(steam.as_deref(), &[]) {
            sys::message(&lang::t("dialog.admin_uninstall"));
        }
        return;
    }

    // Testing the elevation without installing: `--check-elevation <file>` (after the step above)
    // writes whether it has admin, the account and AppData it was handed, and whether it can write
    // and remove an entry for every user (HKLM) and a value in the person's own hive.
    if let Some(out) = arg_value("--check-elevation") {
        let _ = std::fs::write(out, sys::check_elevation());
        return;
    }

    // weener's service alone, by the installer's own steps (`--service install|remove --out <file>`):
    // developer installs (tools\install.ps1 -Dev has no installer) and testing. Asks for
    // administrator rights like the installer.
    if let Some(what) = arg_value("--service") {
        if !sys::is_admin() && !std::env::args().any(|a| a == "--elevated") {
            if !elevate(steam.as_deref(), &[]) {
                sys::message(&lang::t("dialog.admin_service"));
            }
            return;
        }
        let result = match (what.as_str(), steam.as_deref()) {
            ("install", Some(dir)) => install_service(dir).map(|()| "service installed".to_string()),
            // weener → Advanced → Install for everyone on this PC (user, 2026-12-14: "add an option in
            // advanced settings in weener to upgrade to all users"): what the install page's "everyone
            // on this pc" adds to a "just me" install
            ("upgrade", Some(dir)) => install_service(dir).map(|()| {
                let weener = dir.join("weener");
                let record: serde_json::Value = std::fs::read(weener.join("install.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                let version = record["version"].as_str().unwrap_or(VERSION).to_string();
                let size = |f: &str| std::fs::metadata(weener.join(f)).map(|m| m.len()).unwrap_or(0);
                let size_kb = (size("epicd.exe") + size("legendary.exe") + std::fs::metadata(dir.join("secur32.dll")).map(|m| m.len()).unwrap_or(0)) / 1024;
                let uninstaller = machine_uninstaller().unwrap_or_else(|| weener.join("weener-uninstall.exe"));
                sys::write_uninstall_entry(true, UNINSTALL_KEY, &version, &weener, &uninstaller, size_kb as u32);
                sys::delete_user_key(UNINSTALL_KEY);
                "installed for everyone".to_string()
            }),
            ("remove", _) => {
                remove_machine_parts();
                Ok("service removed".into())
            }
            _ => Err("usage: --service install|remove (steam must be found)".into()),
        };
        if let Some(out) = arg_value("--out") {
            let _ = std::fs::write(out, result.unwrap_or_else(|e| format!("error: {e}")));
        }
        return;
    }

    let event_loop = EventLoopBuilder::<Ui>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title(if mode == Mode::Uninstall { lang::t("window.uninstall_title") } else { lang::t("window.setup_title") })
        .with_inner_size(LogicalSize::new(520.0, 480.0))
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
                    // The page puts this note in as HTML: the texts are escaped, only the links are markup.
                    let link = |url: &str, text: String| format!("<a data-url=\"{url}\">{}</a>", html_escape(&text));
                    let legal = || {
                        let license = link("https://github.com/golfista/weener/blob/main/LICENSE", lang::t("note.license"));
                        // {license} is the link; the sentence around it is escaped first
                        html_escape(&lang::t("note.legal")).replace("{license}", &license)
                    };
                    let note = match (&mode, &steam) {
                        (_, None) => html_escape(&lang::t("note.steam_missing")).replace("{link}", &link("https://store.steampowered.com/about/", lang::t("note.get_steam"))),
                        (Mode::Pinned, _) => format!("{}<br>{}", html_escape(&tf!("note.install_pinned", version = VERSION)), legal()),
                        _ if WEB => format!("{}<br>{}", html_escape(&lang::t("note.install_web")), legal()),
                        _ => format!("{}<br>{}", html_escape(&lang::t("note.install_latest")), legal()),
                    };
                    let m = if mode == Mode::Uninstall { "uninstall" } else { "install" };
                    // "everyone on this pc" unless this copy was started for "just me"
                    let scope = arg_value("--scope").filter(|s| s == "me").unwrap_or_else(|| "all".into());
                    let _ = p.send_event(Ui::Js(format!("weener.setup({})", serde_json::json!({ "mode": m, "note": note, "scope": scope, "lang": lang::current(), "texts": lang::page_texts() }))));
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
                m if mode != Mode::Uninstall && (m.starts_with("install:") || m == "retry") => {
                    // the choice on the install page (user, 2026-12-14): everyone on this PC (like
                    // Steam: administrator rights, Installed apps for every user through weener's
                    // service) or just me (no administrator rights, everything for this user)
                    static SCOPE_ALL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
                    if let Some(s) = m.strip_prefix("install:") {
                        SCOPE_ALL.store(s != "me", std::sync::atomic::Ordering::SeqCst);
                    }
                    let all = SCOPE_ALL.load(std::sync::atomic::Ordering::SeqCst);
                    if let Some(dir) = steam.clone() {
                        std::thread::spawn(move || {
                            let js = |s: String| {
                                let _ = p.send_event(Ui::Js(s));
                            };
                            // Administrator rights: for everyone; a Steam folder this user can't
                            // write; or "just me" over an install for everyone (removing its parts).
                            let need_admin = all || !writable(&dir) || sys::machine_install();
                            if need_admin && !demo() && !sys::is_admin() {
                                if elevate(Some(&dir), &["--scope", if all { "all" } else { "me" }, "--auto"]) {
                                    let _ = p.send_event(Ui::Close);
                                } else {
                                    js("weener.denied()".into());
                                }
                                return;
                            }
                            ALL_USERS.store(all, std::sync::atomic::Ordering::SeqCst);
                            if demo() {
                                return demo_run(&js, &[("step.download_legendary", 18.0), ("step.check_legendary", 29.0), ("step.close_steam", 33.0), ("step.install_weener", 55.0), ("step.get_newest", 66.0), ("step.add_games", 80.0), ("step.finish", 90.0), ("step.start_steam", 100.0)], "done.installed", "done.installed_note", 5);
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
                                Ok(note) => js(format!("weener.done({}, {}, 5)", serde_json::json!(lang::t("done.installed")), serde_json::json!(note))),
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
                            return demo_run(&js, &[("step.close_steam", 10.0), ("step.remove_weener", 45.0), ("step.hand_links", 80.0), ("step.start_steam", 100.0)], "done.uninstalled", "done.uninstalled_note", 0);
                        }
                        match uninstall(dir.as_deref(), keep, &js) {
                            Ok(()) => js(format!("weener.done({}, {})", serde_json::json!(lang::t("done.uninstalled")), serde_json::json!(lang::t("done.uninstalled_note")))),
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
            sys::message(&tf!("dialog.no_webview", error = e));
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

/// One step of the progress bar (label, overall percent, small detail line).
fn step(js: &dyn Fn(String), label: &str, pct: f64, detail: &str) {
    js(format!("weener.step({}, {pct:.1}, {})", serde_json::json!(label), serde_json::json!(detail)));
}

/// A step that downloads: also its speed and the time left (user, 2026-12-12: "show the download
/// speed and estimated time"), from the bytes so far since `started`.
fn step_download(js: &dyn Fn(String), label: &str, pct: f64, got: u64, total: u64, started: Instant) {
    let secs = started.elapsed().as_secs_f64().max(0.001);
    let rate = got as f64 / secs; // bytes per second
    let detail = tf!("detail.progress", got = lang::decimal1(got as f64 / 1048576.0), total = lang::decimal1(total as f64 / 1048576.0));
    let speed = if got == 0 || secs < 0.5 { String::new() } else if rate >= 1048576.0 { tf!("detail.speed_mb", n = lang::decimal1(rate / 1048576.0)) } else { tf!("detail.speed_kb", n = format!("{:.0}", rate / 1024.0)) };
    let eta = if total > got && rate > 0.0 && secs >= 0.5 {
        let left = ((total - got) as f64 / rate).ceil() as u64;
        if left >= 60 { tf!("detail.eta_minutes", minutes = left / 60, seconds = left % 60) } else { tf!("detail.eta_seconds", seconds = left) }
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
        return Err(lang::t("error.no_files"));
    }
    let weener = steam.join("weener");
    // what kind of install this is, for the count: over a working install, back after an uninstall
    // that kept the data, or new
    let kind = if weener.join("epicd.exe").exists() { "update" } else if weener.join("data").exists() { "returning" } else { "new" };
    let dll = steam.join("secur32.dll");
    if dll.exists() && !is_weeners_loader(&dll) {
        return Err(lang::t("error.foreign_dll"));
    }

    // 1. legendary (an open-source Epic client weener drives), checked against its pinned SHA-256.
    let legendary = weener.join("legendary").join("legendary.exe");
    if std::fs::read(&legendary).map(|b| sha256_hex(&b) == LEGENDARY_SHA256).unwrap_or(false) {
        step(js, &lang::t("step.legendary_here"), 30.0, "");
    } else {
        let label = lang::t("step.download_legendary");
        step(js, &label, 2.0, &lang::t("detail.legendary"));
        let started = Instant::now();
        let bytes = download(LEGENDARY_URL, &|got, total| {
            let pct = if total > 0 { got as f64 / total as f64 } else { 0.0 };
            step_download(js, &label, 2.0 + pct * 26.0, got, total, started);
        })?;
        step(js, &lang::t("step.check_legendary"), 29.0, "sha-256");
        if sha256_hex(&bytes) != LEGENDARY_SHA256 {
            return Err(lang::t("error.legendary_hash"));
        }
        std::fs::create_dir_all(legendary.parent().unwrap()).map_err(|e| e.to_string())?;
        // Written after Steam closes (epicd may be using the old one); kept here until then.
        std::fs::write(weener_tmp(&weener).join("legendary.exe"), &bytes).map_err(|e| tf!("error.save_legendary", error = e))?;
    }

    // 2. Steam closes (its own way), and with it epicd.
    step(js, &lang::t("step.close_steam"), 33.0, &lang::t("detail.steam_returns"));
    close_steam(steam)?;

    // 3. weener's files.
    step(js, &lang::t("step.install_weener"), 45.0, &steam.display().to_string().to_lowercase());
    std::fs::create_dir_all(weener.join("logs")).map_err(|e| e.to_string())?;
    let staged_legendary = weener_tmp(&weener).join("legendary.exe");
    if staged_legendary.exists() {
        std::fs::rename(&staged_legendary, &legendary).or_else(|_| std::fs::copy(&staged_legendary, &legendary).map(|_| ())).map_err(|e| tf!("error.install_legendary", error = e))?;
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
    sys::delete_user_key(OLD_INNO_KEY);
    let _ = std::fs::remove_dir_all(weener_tmp(&weener));
    step(js, &lang::t("step.install_weener"), 60.0, "");

    // 4. A newer signed release, for weener-setup.exe (epicd checks the signature and every file).
    let mut version = this_version.to_string();
    if mode == Mode::Latest {
        step(js, &lang::t("step.get_newest"), 66.0, &lang::t("detail.signed"));
        let out = run_hidden(&weener.join("epicd.exe"), &["install-latest", &steam.to_string_lossy()]);
        if let Some(v) = out.strip_prefix("installed ") {
            version = v.trim().to_string();
        }
    }

    // 5. Starter games (Fortnite, UEFN, Rocket League, Fall Guys) with their shared ids.
    step(js, &lang::t("step.add_games"), 80.0, &lang::t("detail.games"));
    let _ = run_hidden(&weener.join("epicd.exe"), &["seed-shortcuts", &steam.to_string_lossy()]);

    // 6. Windows' Installed apps entry, with this program as the uninstaller.
    step(js, &lang::t("step.finish"), 90.0, "");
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
        // Everyone's Users group only in an install for everyone (like Steam's own folder, which every
        // user of the PC runs and updates); a "just me" install gives it to the person alone, so no
        // other account on the PC can replace the program Steam starts (review 2026-12-15, I2).
        if ALL_USERS.load(std::sync::atomic::Ordering::SeqCst) {
            let _ = run_hidden(&sys::system_exe("icacls.exe"), &[&weener.to_string_lossy(), "/grant", "*S-1-5-32-545:(OI)(CI)M", "/Q"]);
        } else if let Some(sid) = sys::person_sid() {
            let _ = run_hidden(&sys::system_exe("icacls.exe"), &[&weener.to_string_lossy(), "/grant", &format!("*{sid}:(OI)(CI)M"), "/Q"]);
            // an earlier install for everyone's grant to all users goes
            let _ = run_hidden(&sys::system_exe("icacls.exe"), &[&weener.to_string_lossy(), "/remove:g", "*S-1-5-32-545", "/Q"]);
        } else {
            let _ = run_hidden(&sys::system_exe("icacls.exe"), &[&weener.to_string_lossy(), "/grant", "*S-1-5-32-545:(OI)(CI)M", "/Q"]);
        }
    }
    let size_kb = (epicd.len() + loader.len() + std::fs::metadata(&legendary).map(|m| m.len() as usize).unwrap_or(0)) / 1024;
    let mut warning = String::new();
    if ALL_USERS.load(std::sync::atomic::Ordering::SeqCst) {
        // For everyone: weener's entry for every user, the per-user one from before goes (it would
        // list weener twice), and the service that lists the Epic games for every user.
        // The entry every user sees runs a copy kept in Program Files, where only administrators write
        // (the weener folder is writable by every user; review 2026-12-15, I4).
        let machine_uninstaller = machine_uninstaller().unwrap_or_else(|| uninstaller.clone());
        sys::write_uninstall_entry(true, UNINSTALL_KEY, &version, &weener, &machine_uninstaller, size_kb as u32);
        sys::delete_user_key(UNINSTALL_KEY);
        if let Err(e) = install_service(steam) {
            warning = tf!("done.service_warning", error = e);
        }
    } else {
        sys::write_uninstall_entry(false, UNINSTALL_KEY, &version, &weener, &uninstaller, size_kb as u32);
        // over an install for everyone: its parts go
        if sys::is_admin() {
            remove_machine_parts();
        }
    }

    // 7. Steam again.
    step(js, &lang::t("step.start_steam"), 100.0, "");
    start_steam(&steam);
    if !stats_off(&weener) {
        report(serde_json::json!({ "type": "install", "kind": kind, "v": version }));
    }
    let note = if version != this_version { tf!("done.installed_newest_note", version = version) } else { lang::t("done.installed_note") };
    Ok(if warning.is_empty() { note } else { format!("{note} {warning}") })
}

fn uninstall(steam: Option<&Path>, keep_data: bool, js: &dyn Fn(String)) -> Result<(), String> {
    let steam = steam.ok_or_else(|| lang::t("error.no_steam_to_remove"))?;
    let weener = steam.join("weener");
    let counted = !stats_off(&weener); // read before the settings are removed
    step(js, &lang::t("step.close_steam"), 10.0, &lang::t("detail.steam_returns"));
    close_steam(steam)?;
    step(js, &lang::t("step.remove_weener"), 45.0, "");
    let dll = steam.join("secur32.dll");
    if dll.exists() && is_weeners_loader(&dll) {
        std::fs::remove_file(&dll).map_err(|e| tf!("error.remove_dll", error = e))?;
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
                r.map_err(|err| tf!("error.remove_path", path = path.display(), error = err))?;
            }
        } else {
            std::fs::remove_dir_all(&weener).map_err(|e| tf!("error.remove_folder", error = e))?;
        }
    }
    step(js, &lang::t("step.hand_links"), 80.0, &lang::t("detail.links"));
    sys::remove_link_handler_if_weeners();
    remove_epic_games_from_windows(&weener);
    if sys::is_admin() {
        remove_machine_parts();
    }
    sys::delete_user_key(UNINSTALL_KEY);
    sys::delete_user_key(OLD_INNO_KEY);
    step(js, &lang::t("step.start_steam"), 100.0, "");
    start_steam(&steam);
    if counted {
        report(serde_json::json!({ "type": "uninstall", "keep": keep_data, "v": VERSION }));
    }
    Ok(())
}

/// Deletes WebView2's temporary folder, and this program when it's the uninstaller's copy in
/// %TEMP%, a few seconds after it exits (a hidden cmd waits for that).
fn clean_up_later(web_data: &Path) {
    let mut cmd = format!("\"{}\" -n 4 127.0.0.1 >nul & rmdir /s /q \"{}\"", sys::system_exe("ping.exe").display(), web_data.display());
    if let Ok(me) = std::env::current_exe() {
        let name = me.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if name.starts_with("weener-uninstall-") && me.starts_with(std::env::temp_dir()) {
            cmd.push_str(&format!(" & del /f /q \"{}\"", me.display()));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // raw_arg: cmd reads its /c line as written (quoted paths with spaces). The whole line is
        // quoted once more: cmd strips the first and last quote of a /c line that has more than two
        // ("The filename, directory name, or volume label syntax is incorrect.", PC2 2026-12-15).
        let _ = Command::new(sys::system_exe("cmd.exe")).current_dir(sys::system_dir()).arg("/c").raw_arg(format!("\"{cmd}\"")).creation_flags(0x0800_0000).spawn();
    }
}

/// Runs this setup again as administrator with `extra` switches (Windows asks). The elevated copy is
/// told the Steam folder, and the Windows account and AppData of the person who started it: a
/// non-admin account typing an administrator's password runs it as that administrator, whose HKCU
/// and AppData aren't theirs (per-user things go to the person's own). False when Windows said no.
fn elevate(steam: Option<&Path>, extra: &[&str]) -> bool {
    let mut args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--auto").collect();
    args.push("--elevated".into());
    if let Some(dir) = steam.filter(|_| !args.iter().any(|a| a == "--steam")) {
        args.push("--steam".into());
        args.push(dir.to_string_lossy().into_owned());
    }
    if let Some(sid) = sys::current_user_sid() {
        args.push("--user-sid".into());
        args.push(sid);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        args.push("--appdata".into());
        args.push(appdata.to_string_lossy().into_owned());
    }
    args.extend(extra.iter().map(|s| s.to_string()));
    sys::run_as_admin(&std::env::current_exe().unwrap_or_default(), &args)
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(".weener-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// The value after a `--name` switch.
fn arg_value(name: &str) -> Option<String> {
    std::env::args().collect::<Vec<_>>().windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
}

/// Text for inside the page's HTML.
fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `--demo`: plays the steps without touching anything (screenshots, trying the window).
fn demo() -> bool {
    std::env::args().any(|a| a == "--demo")
}

/// `steps` and the two texts are ids; `secs` is how long the install's own page waits before closing.
fn demo_run(js: &dyn Fn(String), steps: &[(&str, f64)], title: &str, note: &str, secs: u32) {
    for (label, pct) in steps {
        step(js, &lang::t(label), *pct, &lang::t("detail.demo"));
        std::thread::sleep(Duration::from_millis(1100));
    }
    js(format!("weener.done({}, {}, {secs})", serde_json::json!(lang::t(title)), serde_json::json!(lang::t(note))));
}

fn weener_tmp(weener: &Path) -> PathBuf {
    let t = weener.join("setup-tmp");
    let _ = std::fs::create_dir_all(&t);
    t
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| tf!("error.write_file", path = path.display(), error = e))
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
    std::fs::rename(path, &aside).map_err(|e| tf!("error.replace_file", path = path.display(), error = e))?;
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
    step(js, &lang::t("step.find_newest"), 1.0, "github.com/golfista/weener");
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).user_agent(format!("weener-setup/{VERSION}")).build().new_agent();
    let mut res = agent.get(LATEST_RELEASE).header("Accept", "application/vnd.github+json").call().map_err(|e| tf!("error.github_unreachable", error = e))?;
    let rel: serde_json::Value = serde_json::from_reader(res.body_mut().as_reader()).map_err(|e| tf!("error.github_answer", error = e))?;
    let version = rel["tag_name"].as_str().unwrap_or("").trim_start_matches('v').to_string();
    let asset = rel["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| a["name"].as_str().is_some_and(|n| n.starts_with("weener-") && n.ends_with("-windows.zip")))
        .ok_or_else(|| lang::t("error.no_zip"))?;
    let url = asset["browser_download_url"].as_str().filter(|u| u.starts_with("https://github.com/golfista/weener/releases/download/")).ok_or_else(|| lang::t("error.zip_address"))?;
    let want = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase).ok_or_else(|| lang::t("error.no_digest"))?;
    let label = tf!("step.download_weener", version = version);
    let started = Instant::now();
    let bytes = download(url, &|got, total| {
        let pct = if total > 0 { got as f64 / total as f64 } else { 0.0 };
        step_download(js, &label, 1.0 + pct * 1.0, got, total, started);
    })?;
    if sha256_hex(&bytes) != want {
        return Err(lang::t("error.zip_mismatch"));
    }
    files_from_zip(bytes, &version)
}

/// weener's two program files from a release zip, once its signed manifest says they are the release
/// `version`'s (the part of `web_files` that decides what is trusted).
fn files_from_zip(bytes: Vec<u8>, version: &str) -> Result<(Vec<u8>, Vec<u8>, String), String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| tf!("error.not_a_zip", error = e))?;
    let mut take = |name: &str| -> Result<Vec<u8>, String> {
        let idx = (0..zip.len()).find(|&i| zip.by_index(i).ok().is_some_and(|f| f.name().ok().is_some_and(|full| full.rsplit(['/', '\\']).next().is_some_and(|n: &str| n.eq_ignore_ascii_case(name))))).ok_or_else(|| tf!("error.zip_missing_file", name = name))?;
        let f = zip.by_index(idx).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(f, MAX_DOWNLOAD as u64 + 1), &mut out).map_err(|e| e.to_string())?;
        if out.len() > MAX_DOWNLOAD {
            return Err(tf!("error.zip_file_big", name = name));
        }
        Ok(out)
    };
    // The release's Ed25519 signature, like weener's own updater requires (review 2026-12-15, I3):
    // GitHub's digest comes from the server that serves the file, the signature from an offline key.
    let manifest = take("update.json").map_err(|e| tf!("error.unsigned", error = e))?;
    let sig = take("update.json.sig").map_err(|e| tf!("error.unsigned", error = e))?;
    let signed = verify_release(&manifest, &String::from_utf8_lossy(&sig), &RELEASE_KEY)?;
    let tag = version.trim_start_matches('v').to_string();
    if signed.version.trim_start_matches('v') != tag {
        return Err(lang::t("error.version_mismatch"));
    }
    let epicd = take("epicd.exe")?;
    let loader = take("secur32.dll")?;
    for (name, bytes) in [("epicd.exe", &epicd), ("secur32.dll", &loader)] {
        let (want_sha, want_size) = signed.files.get(name).ok_or_else(|| tf!("error.not_listed", name = name))?;
        if bytes.len() as u64 != *want_size || sha256_hex(bytes) != *want_sha {
            return Err(tf!("error.file_mismatch", name = name));
        }
    }
    Ok((epicd, loader, if version.is_empty() { VERSION.to_string() } else { version.to_string() }))
}

/// weener's release key: the same public Ed25519 key as epicd/src/update.rs `PUBLIC_KEY` (a test
/// keeps them equal).
const RELEASE_KEY: [u8; 32] = [107, 137, 1, 185, 224, 166, 92, 21, 162, 243, 104, 134, 163, 85, 125, 240, 165, 194, 85, 211, 252, 53, 58, 168, 220, 98, 130, 186, 66, 68, 187, 70];

/// A verified release manifest: its version and, per file, (SHA-256, size).
struct SignedRelease {
    version: String,
    files: std::collections::BTreeMap<String, (String, u64)>,
}

/// The signature over update.json's exact bytes (Ed25519, base64), then its content (the format of
/// epicd's `update::verify_manifest`: `{ "version", "files": { name: { "sha256", "size" } } }`).
fn verify_release(manifest: &[u8], sig_b64: &str, key: &[u8; 32]) -> Result<SignedRelease, String> {
    use base64::Engine;
    let bad = |what: &str| tf!("error.signature_bad", reason = what);
    let vk = ed25519_dalek::VerifyingKey::from_bytes(key).map_err(|_| bad("key"))?;
    let raw = base64::engine::general_purpose::STANDARD.decode(sig_b64.trim()).map_err(|_| bad("encoding"))?;
    let sig = ed25519_dalek::Signature::try_from(&raw[..]).map_err(|_| bad("shape"))?;
    vk.verify_strict(manifest, &sig).map_err(|_| bad("doesn't match"))?;
    let v: serde_json::Value = serde_json::from_slice(manifest).map_err(|_| bad("manifest"))?;
    let version = v["version"].as_str().ok_or_else(|| bad("version"))?.to_string();
    let files = v["files"]
        .as_object()
        .ok_or_else(|| bad("files"))?
        .iter()
        .filter_map(|(n, f)| Some((n.clone(), (f["sha256"].as_str()?.to_ascii_lowercase(), f["size"].as_u64()?))))
        .collect();
    Ok(SignedRelease { version, files })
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
/// A download is never kept past this size (what weener downloads is a few MB; review 2026-12-15, I3).
const MAX_DOWNLOAD: usize = 200 * 1024 * 1024;

fn download(url: &str, progress: &dyn Fn(u64, u64)) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(300))).user_agent(format!("weener-setup/{VERSION}")).build().new_agent();
    let mut res = agent.get(url).call().map_err(|e| tf!("error.download_failed", error = e))?;
    let total = res.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let mut reader = res.body_mut().as_reader();
    if total as usize > MAX_DOWNLOAD {
        return Err(lang::t("error.download_too_big"));
    }
    let mut out = Vec::with_capacity((total as usize).min(MAX_DOWNLOAD));
    let mut buf = vec![0u8; 256 * 1024];
    let mut last = Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now);
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf).map_err(|e| tf!("error.download_failed", error = e))?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > MAX_DOWNLOAD {
            return Err(lang::t("error.download_too_big"));
        }
        if last.elapsed() > Duration::from_millis(120) {
            progress(out.len() as u64, total);
            last = Instant::now();
        }
    }
    progress(out.len() as u64, total.max(out.len() as u64));
    Ok(out)
}

fn running(names: &[&str]) -> bool {
    let out = run_hidden(&sys::system_exe("tasklist.exe"), &["/FO", "CSV", "/NH"]).to_lowercase();
    names.iter().any(|n| out.contains(&format!("\"{n}\"")))
}

/// Starts Steam as the person would: through Explorer, so it never inherits the setup's
/// administrator rights (the setup asks for them when the Steam folder isn't writable). A Steam run
/// once as administrator, then normally, ended with "Disk write error" on a Steam app's manifest and
/// Steam's redistributables asking to install again (user, 2026-12-12, a friend's PC).
fn start_steam(steam: &Path) {
    let exe = steam.join("steam.exe");
    #[cfg(windows)]
    // Explorer from the Windows folder, by its full path
    if Command::new(sys::windows_dir().join("explorer.exe")).arg(&exe).spawn().is_ok() {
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
                return Err(lang::t("error.steam_wont_close"));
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
        let dir = ps_quote(&weener.to_string_lossy());
        let ps = format!("$d = '{dir}\\'; $p = Get-Process -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -and $_.Path.StartsWith($d, [StringComparison]::OrdinalIgnoreCase) }}; $p | Stop-Process -Force -ErrorAction SilentlyContinue; $t = [DateTime]::Now; while ((Get-Process -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -and $_.Path.StartsWith($d, [StringComparison]::OrdinalIgnoreCase) }}) -and ([DateTime]::Now - $t).TotalSeconds -lt 15) {{ Start-Sleep -Milliseconds 250 }}");
        let _ = run_hidden(&sys::system_exe(r"WindowsPowerShell\v1.0\powershell.exe"), &["-NoProfile", "-NonInteractive", "-Command", &ps]);
        // anything epicd left that the path check couldn't see (another account's process): by name
        if running(&["epicd.exe"]) {
            let _ = run_hidden(&sys::system_exe("taskkill.exe"), &["/IM", "epicd.exe", "/F"]);
            let t = Instant::now();
            while running(&["epicd.exe"]) && t.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    #[cfg(not(windows))]
    let _ = weener;
}

/// `C:\Program Files\weener`: where weener's service lives (only administrators can change it; the
/// Steam folder every user can write, so a service there could be replaced by anyone).
fn service_dir() -> PathBuf {
    let pf = std::env::var_os("ProgramW6432").or_else(|| std::env::var_os("ProgramFiles")).unwrap_or_else(|| "C:\\Program Files".into());
    PathBuf::from(pf).join("weener")
}

/// A copy of this program in `C:\Program Files\weener`, the uninstaller the entry for everyone runs.
fn machine_uninstaller() -> Option<PathBuf> {
    let dir = service_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let target = dir.join("weener-uninstall.exe");
    let me = std::env::current_exe().ok()?;
    if me == target {
        return Some(target);
    }
    let bytes = std::fs::read(&me).ok()?;
    replace_file(&target, &bytes).ok()?;
    Some(target)
}

/// Stops weener's service if it runs (its file is in use while it does), 15 s at most.
fn stop_service() {
    let _ = run_hidden(&sys::system_exe("sc.exe"), &["stop", SERVICE]);
    let t = Instant::now();
    while run_hidden(&sys::system_exe("sc.exe"), &["query", SERVICE]).contains("RUNNING") || run_hidden(&sys::system_exe("sc.exe"), &["query", SERVICE]).contains("PENDING") {
        if t.elapsed() > Duration::from_secs(15) {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// weener's service (service/; epicd starts it when the Epic games' entries for everyone need
/// changing; it stops by itself a few seconds later): its program in Program Files, the service
/// (started on request only, as SYSTEM, with only the "bypass traverse checking" privilege), who may
/// start it (any signed-in user; changing or stopping it stays with administrators), and the Steam
/// folder it reads (`HKLM\SOFTWARE\weener`, administrators only). Then one pass for the games
/// already installed.
fn install_service(steam: &Path) -> Result<(), String> {
    if SERVICE_EXE.is_empty() {
        return Err(lang::t("error.no_service"));
    }
    let dir = service_dir();
    std::fs::create_dir_all(&dir).map_err(|e| tf!("error.create_dir", path = dir.display(), error = e))?;
    stop_service();
    let exe = dir.join("weener-apps.exe");
    replace_file(&exe, SERVICE_EXE)?;
    remove_old_files(&[&dir]);
    let bin = format!("\"{}\"", exe.display());
    let exists = run_hidden(&sys::system_exe("sc.exe"), &["query", SERVICE]).contains("SERVICE_NAME");
    let verb = if exists { "config" } else { "create" };
    let out = run_hidden(&sys::system_exe("sc.exe"), &[verb, SERVICE, "binPath=", &bin, "start=", "demand", "obj=", "LocalSystem", "DisplayName=", "weener Installed apps"]);
    if !out.contains("SUCCESS") {
        return Err(tf!("error.service_setup", detail = out.trim()));
    }
    let _ = run_hidden(&sys::system_exe("sc.exe"), &["description", SERVICE, "Lists the Epic games weener installed in Windows' Installed apps for every user of this PC. Runs for a few seconds when a game is installed or uninstalled."]);
    let _ = run_hidden(&sys::system_exe("sc.exe"), &["privs", SERVICE, "SeChangeNotifyPrivilege"]);
    let _ = run_hidden(&sys::system_exe("sc.exe"), &["sdset", SERVICE, "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)(A;;LCRP;;;AU)"]);
    sys::set_machine_string(r"SOFTWARE\weener", "SteamPath", &steam.to_string_lossy());
    sys::set_machine_dword(r"SOFTWARE\weener", "AllUsers", 1);
    let _ = run_hidden(&sys::system_exe("sc.exe"), &["start", SERVICE]);
    Ok(())
}

/// An install for everyone's own parts (administrator rights): the service, its folder, weener's
/// entry for every user and the Epic games' ones, and `HKLM\SOFTWARE\weener`.
fn remove_machine_parts() {
    if run_hidden(&sys::system_exe("sc.exe"), &["query", SERVICE]).contains("SERVICE_NAME") {
        stop_service();
        let _ = run_hidden(&sys::system_exe("sc.exe"), &["delete", SERVICE]);
    }
    let dir = service_dir();
    for _ in 0..20 {
        if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    #[cfg(windows)]
    {
        const PS: &str = r#"Get-ChildItem 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall' -ErrorAction SilentlyContinue | Where-Object { (Get-ItemProperty $_.PSPath).WeenerAppName } | Remove-Item -Recurse -Force"#;
        let _ = run_hidden(&sys::system_exe(r"WindowsPowerShell\v1.0\powershell.exe"), &["-NoProfile", "-NonInteractive", "-Command", PS]);
    }
    sys::delete_machine_key(UNINSTALL_KEY);
    sys::delete_machine_key(r"SOFTWARE\weener");
}

/// Epic games weener put in Windows (epicd winapps.rs) leave with it: their Installed apps entries
/// (marked `WeenerAppName`), the Start menu shortcuts it made (a `[weener]` section), and the Epic
/// Games Launcher's own entries it hid (`WeenerHid`) show again. Its record goes too, so a reinstall
/// that kept data\ makes the shortcuts again.
fn remove_epic_games_from_windows(weener: &Path) {
    #[cfg(windows)]
    {
        let hive = match arg_value("--user-sid") {
            Some(sid) if sid.starts_with("S-1-") && sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => format!("Registry::HKEY_USERS\\{sid}"),
            _ => "HKCU:".into(),
        };
        let appdata = arg_value("--appdata").or_else(|| std::env::var("APPDATA").ok()).unwrap_or_default();
        let appdata = ps_quote(&appdata);
        let ps = format!("$u = '{hive}\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall'; $appdata = '{appdata}'; {PS}");
        const PS: &str = r#"Get-ChildItem $u -ErrorAction SilentlyContinue | ForEach-Object { $p = Get-ItemProperty $_.PSPath; if ($p.WeenerAppName) { Remove-Item $_.PSPath -Recurse -Force } elseif ($p.WeenerHid -eq 1) { Remove-ItemProperty $_.PSPath -Name SystemComponent, WeenerHid -ErrorAction SilentlyContinue } }; $s = Join-Path $appdata 'Microsoft\Windows\Start Menu\Programs\Steam'; Get-ChildItem -LiteralPath $s -Filter *.url -ErrorAction SilentlyContinue | Where-Object { (Get-Content -LiteralPath $_.FullName -ErrorAction SilentlyContinue) -contains '[weener]' } | Remove-Item -Force"#;
        let _ = run_hidden(&sys::system_exe(r"WindowsPowerShell\v1.0\powershell.exe"), &["-NoProfile", "-NonInteractive", "-Command", &ps]);
    }
    let _ = std::fs::remove_file(weener.join("data").join("winapps.json"));
}

/// Text for inside a PowerShell single-quoted string: PowerShell reads the typographic quotes
/// (U+2018, U+2019, U+201A, U+201B) as single quotes too, so each is doubled like the plain one (a
/// folder called `Steam’s games` is legal).
fn ps_quote(s: &str) -> String {
    s.chars().map(|c| if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') { format!("{c}{c}") } else { c.to_string() }).collect()
}

/// Runs a program without a console window; its output (stdout).
fn run_hidden(exe: &Path, args: &[&str]) -> String {
    let mut c = Command::new(exe);
    c.args(args);
    // Windows' own tools run from Windows' own folder, never from where this program sits (that can be
    // writable by others); weener's epicd keeps the folder it was started in.
    if exe.starts_with(sys::system_dir()) {
        c.current_dir(sys::system_dir());
    }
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

    /// Steam's language setting (`Language` under the person's `Software\Valve\Steam`: "latam",
    /// "brazilian"…), read from the person's own hive like the rest.
    pub fn steam_language() -> Option<String> {
        reg_string(user_root(), r"Software\Valve\Steam", "Language").or_else(|| reg_string(HKEY_CURRENT_USER, r"Software\Valve\Steam", "Language")).filter(|s| !s.trim().is_empty())
    }

    /// Windows' display language as a tag ("es-MX"), `GetUserDefaultUILanguage` turned into a name.
    pub fn windows_ui_language() -> Option<String> {
        use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
        let mut buf = [0u16; 85];
        let n = unsafe { LCIDToLocaleName(GetUserDefaultUILanguage() as u32, buf.as_mut_ptr(), buf.len() as i32, 0) };
        (n > 1).then(|| String::from_utf16_lossy(&buf[..(n as usize - 1)]))
    }

    /// Windows' own System32 folder (asked of Windows, not read from an environment variable).
    pub fn system_dir() -> PathBuf {
        let mut buf = [0u16; 520];
        let n = unsafe { windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n >= buf.len() { PathBuf::from(r"C:\Windows\System32") } else { PathBuf::from(String::from_utf16_lossy(&buf[..n])) }
    }

    /// Windows' own folder (explorer.exe lives there).
    pub fn windows_dir() -> PathBuf {
        let mut buf = [0u16; 520];
        let n = unsafe { windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if n == 0 || n >= buf.len() { PathBuf::from(r"C:\Windows") } else { PathBuf::from(String::from_utf16_lossy(&buf[..n])) }
    }

    /// A Windows tool by its full path (`sc.exe`, `WindowsPowerShell\v1.0\powershell.exe`, …): helper
    /// programs are never started by bare name, which Windows would look up in this program's own
    /// folder first (review 2026-12-15, I1).
    pub fn system_exe(rel: &str) -> PathBuf {
        system_dir().join(rel)
    }

    /// True when this process has administrator rights (elevated).
    pub fn is_admin() -> bool {
        unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
    }

    /// The Windows account running this process, as a SID string (`whoami /user`).
    pub fn current_user_sid() -> Option<String> {
        let out = super::run_hidden(&system_exe("whoami.exe"), &["/user", "/fo", "csv", "/nh"]);
        let sid = out.trim().rsplit(',').next()?.trim().trim_matches('"').to_string();
        (sid.starts_with("S-1-") && sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then_some(sid)
    }

    /// The person who started the setup (`--user-sid` when it elevated as another account), else the
    /// account running it.
    pub fn person_sid() -> Option<String> {
        super::arg_value("--user-sid").filter(|s| s.starts_with("S-1-") && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).or_else(current_user_sid)
    }

    /// The person's own registry hive: theirs from `--user-sid` (the account that started the setup,
    /// when it elevated as another account), else this process's HKCU.
    fn user_root() -> HKEY {
        static ROOT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *ROOT.get_or_init(|| {
            let sid = super::arg_value("--user-sid").filter(|s| s.starts_with("S-1-"));
            if let Some(sid) = sid {
                let k = wide(&sid);
                let mut h: HKEY = std::ptr::null_mut();
                if unsafe { RegOpenKeyExW(HKEY_USERS, k.as_ptr(), 0, KEY_ALL_ACCESS, &mut h) } == 0 {
                    return h as usize;
                }
            }
            HKEY_CURRENT_USER as usize
        }) as HKEY
    }

    fn set_string(root: HKEY, key: &str, name: &str, value: &str) {
        let (k, n, v) = (wide(key), wide(name), wide(value));
        unsafe {
            RegSetKeyValueW(root, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr() as *const _, (v.len() * 2) as u32);
        }
    }

    fn set_dword(root: HKEY, key: &str, name: &str, value: u32) {
        let (k, n) = (wide(key), wide(name));
        unsafe {
            RegSetKeyValueW(root, k.as_ptr(), n.as_ptr(), REG_DWORD, &value as *const u32 as *const _, 4);
        }
    }

    fn delete_key(root: HKEY, key: &str) {
        let k = wide(key);
        unsafe {
            RegDeleteTreeW(root, k.as_ptr());
            RegDeleteKeyW(root, k.as_ptr());
        }
    }

    /// For `--check-elevation` (see main).
    pub fn check_elevation() -> String {
        let probe = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\weener-elevation-check";
        set_string(HKEY_LOCAL_MACHINE, probe, "DisplayName", "weener elevation check");
        let machine = reg_string(HKEY_LOCAL_MACHINE, probe, "DisplayName").is_some();
        delete_key(HKEY_LOCAL_MACHINE, probe);
        let machine_gone = reg_string(HKEY_LOCAL_MACHINE, probe, "DisplayName").is_none();
        let user_probe = r"Software\weener-elevation-check";
        set_string(user_root(), user_probe, "v", "1");
        let user = reg_string(user_root(), user_probe, "v").is_some();
        delete_key(user_root(), user_probe);
        format!(
            "admin={} user_sid={} own_sid={} appdata={} hkcu_is_person={} machine_write={machine} machine_removed={machine_gone} user_write={user}",
            is_admin(),
            super::arg_value("--user-sid").unwrap_or_default(),
            current_user_sid().unwrap_or_default(),
            super::arg_value("--appdata").unwrap_or_default(),
            user_root() != HKEY_CURRENT_USER,
        )
    }

    /// A key in the person's own hive (see user_root).
    pub fn delete_user_key(key: &str) {
        delete_key(user_root(), key)
    }

    /// weener is installed for everyone on this PC (its HKLM parts exist).
    pub fn machine_install() -> bool {
        reg_string(HKEY_LOCAL_MACHINE, r"SOFTWARE\weener", "SteamPath").is_some() || reg_string(HKEY_LOCAL_MACHINE, &format!(r"{}", super::UNINSTALL_KEY), "DisplayName").is_some()
    }

    pub fn set_machine_string(key: &str, name: &str, value: &str) {
        set_string(HKEY_LOCAL_MACHINE, key, name, value)
    }

    pub fn set_machine_dword(key: &str, name: &str, value: u32) {
        set_dword(HKEY_LOCAL_MACHINE, key, name, value)
    }

    /// A key for every user of the PC (HKLM, 64-bit view: where Steam's entries are).
    pub fn delete_machine_key(key: &str) {
        delete_key(HKEY_LOCAL_MACHINE, key)
    }

    /// weener's Installed apps entry: for every user of the PC (HKLM, like Steam's own entries) or
    /// for the person (their own hive).
    pub fn write_uninstall_entry(machine: bool, key: &str, version: &str, dir: &Path, uninstaller: &Path, size_kb: u32) {
        let m = if machine { HKEY_LOCAL_MACHINE } else { user_root() };
        set_string(m, key, "DisplayName", "weener");
        set_string(m, key, "DisplayVersion", version);
        set_string(m, key, "Publisher", "golfista");
        set_string(m, key, "URLInfoAbout", "https://github.com/golfista/weener");
        set_string(m, key, "HelpLink", "https://github.com/golfista/weener");
        set_string(m, key, "DisplayIcon", &dir.join("weener.ico").to_string_lossy());
        set_string(m, key, "InstallLocation", &dir.to_string_lossy());
        set_string(m, key, "UninstallString", &format!("\"{}\" --uninstall", uninstaller.display()));
        set_dword(m, key, "NoModify", 1);
        set_dword(m, key, "NoRepair", 1);
        set_dword(m, key, "EstimatedSize", size_kb);
    }

    /// `com.epicgames.launcher://` back to the Epic Games Launcher, if weener has it.
    pub fn remove_link_handler_if_weeners() {
        let cmd = reg_string(user_root(), r"Software\Classes\com.epicgames.launcher\shell\open\command", "").unwrap_or_default();
        if cmd.to_lowercase().contains("epicd.exe") {
            delete_key(user_root(), r"Software\Classes\com.epicgames.launcher");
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
        let (t, c) = (wide(text), wide(&super::lang::t("dialog.title")));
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
    fn typographic_quotes_are_doubled_for_powershell() {
        assert_eq!(super::ps_quote("C:\\Steam’s \"games\" it's"), "C:\\Steam’’s \"games\" it''s");
    }

    #[test]
    fn release_signature_is_required() {
        // the manifest and signature of epicd's own test (tools/sign-update.mjs, a throwaway key)
        let pk = [164, 0, 235, 89, 235, 99, 100, 34, 65, 138, 223, 101, 22, 245, 235, 109, 19, 37, 212, 62, 52, 158, 49, 230, 63, 136, 124, 55, 11, 214, 165, 190];
        let bytes = br#"{"version":"0.2.0","files":{"epicd.exe":{"sha256":"f729ad1e8568b3b2c2d1d545c66478742f0bb598c6f7856d269a36eb3035615a","size":8}}}"#;
        let sig = "c7urYVAjy0wsLwqvYh36GYR8InBej2NqLJZ4/K/4YdA0XU+3rWHdD/1G/GQb6q3HFYJ7esHO17gGuB6GMHI6Bg==";
        let r = super::verify_release(bytes, sig, &pk).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert_eq!(r.files["epicd.exe"].1, 8);
        let mut tampered = bytes.to_vec();
        tampered[20] ^= 1;
        assert!(super::verify_release(&tampered, sig, &pk).is_err());
        assert!(super::verify_release(bytes, "not base64!", &pk).is_err());
        assert!(super::verify_release(bytes, sig, &super::RELEASE_KEY).is_err());
    }

    /// The installer's copy of the release key is the updater's.
    #[test]
    fn release_key_is_the_updaters() {
        let src = include_str!("../../epicd/src/update.rs");
        let line = src.lines().find(|l| l.starts_with("const PUBLIC_KEY")).unwrap();
        let nums: Vec<u8> = line.split("Some([").nth(1).unwrap().split("])").next().unwrap().split(", ").map(|t| t.trim().parse().unwrap()).collect();
        assert_eq!(nums, super::RELEASE_KEY.to_vec());
    }

    /// A real release zip (set WEENER_TEST_RELEASE_ZIP to its path; nothing is downloaded or installed).
    #[test]
    fn a_real_release_verifies() {
        let Some(path) = std::env::var_os("WEENER_TEST_RELEASE_ZIP") else { return };
        let name = std::path::Path::new(&path).file_name().unwrap().to_string_lossy().to_string();
        let version = name.strip_prefix("weener-").and_then(|n| n.strip_suffix("-windows.zip")).unwrap().to_string();
        let (epicd, loader, v) = super::files_from_zip(std::fs::read(&path).unwrap(), &version).unwrap();
        assert_eq!(v, version);
        assert!(epicd.len() > 1000 && loader.len() > 1000);
        // a different tag is refused
        assert!(super::files_from_zip(std::fs::read(&path).unwrap(), "9.9.9").is_err());
    }

    #[test]
    fn dates() {
        assert_eq!(super::iso_of(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::iso_of(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(super::iso_of(1_796_901_307), "2026-12-10T11:15:07Z");
    }
}
