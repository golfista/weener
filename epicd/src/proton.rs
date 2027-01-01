//! Epic games on Linux and the Steam Deck run through Proton (user, 2026-12-16: "wait isnt weener native
//! linux?" → weener is; the games are Windows games). epicd, started natively by the game's shortcut,
//! runs the game the way Steam runs a Proton game: the Steam Linux Runtime that Proton asks for and the chosen Proton's
//! `proton waitforexitandrun`, with a Wine prefix of the game's own under weener's data folder.
//!
//! Which Proton: the game's choice from Steam's Properties → Compatibility (weener keeps it for Epic games,
//! `gamesettings.json` `compatTool`; agents/decisions-launching.md), else Proton Experimental, else the
//! newest numbered Proton, else a custom one in `compatibilitytools.d` (Valve's pick and ProtonDB come
//! later). Only tools already installed are used: nothing is downloaded.

use std::path::{Path, PathBuf};

/// A Proton weener can run games with.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    /// Steam's internal name where known (`proton_experimental`, a custom tool's name), else the folder's.
    pub name: String,
    /// What Steam shows ("Proton - Experimental", "GE-Proton10-25").
    pub display: String,
    pub dir: PathBuf,
}

/// Steam's folder on Linux.
pub fn steam_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let link = home.join(".steam").join("steam");
    std::fs::canonicalize(&link).unwrap_or_else(|_| home.join(".local").join("share").join("Steam"))
}

/// Steam's internal name for one of its own Protons, from its folder ("Proton - Experimental" →
/// `proton_experimental`, "Proton 10.0" → `proton_10`, "Proton Hotfix" → `proton_hotfix`).
pub fn valve_name(folder: &str) -> Option<String> {
    let rest = folder.strip_prefix("Proton")?.trim().trim_start_matches('-').trim();
    if rest.is_empty() {
        return None;
    }
    if let Some(major) = rest.split(['.', ' ']).next().filter(|m| m.chars().all(|c| c.is_ascii_digit()) && !m.is_empty()) {
        return Some(format!("proton_{major}"));
    }
    Some(format!("proton_{}", rest.to_ascii_lowercase().replace([' ', '-'], "_")))
}

/// The internal name in a custom tool's `compatibilitytool.vdf` (the first key under `compat_tools`).
pub fn custom_name(vdf: &str) -> Option<String> {
    let mut depth = 0;
    let mut in_tools = false;
    for line in vdf.lines() {
        let l = line.split("//").next().unwrap_or("").trim();
        if l.is_empty() {
            continue;
        }
        if l == "{" {
            depth += 1;
            continue;
        }
        if l == "}" {
            depth -= 1;
            continue;
        }
        let key = l.split('"').nth(1).unwrap_or("");
        if key.eq_ignore_ascii_case("compat_tools") {
            in_tools = true;
            continue;
        }
        if in_tools && depth == 2 && !key.is_empty() {
            return Some(key.to_string());
        }
    }
    None
}

/// Every Proton installed: Steam's own (in every library's `steamapps/common`) and the custom ones.
pub fn installed(steam: &Path) -> Vec<Tool> {
    let mut out = Vec::new();
    let mut libs = vec![steam.to_path_buf()];
    if let Ok(t) = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")) {
        libs.extend(crate::thirdparty::library_paths(&t));
    }
    libs.dedup();
    for lib in libs {
        for e in std::fs::read_dir(lib.join("steamapps").join("common")).into_iter().flatten().flatten() {
            let dir = e.path();
            let folder = e.file_name().to_string_lossy().to_string();
            if !dir.join("proton").is_file() {
                continue;
            }
            if let Some(name) = valve_name(&folder) {
                if !out.iter().any(|t: &Tool| t.name == name) {
                    out.push(Tool { name, display: folder, dir });
                }
            }
        }
    }
    // Custom tools where Steam looks for them: its own folder first, then the system's.
    let extra = std::env::var("STEAM_EXTRA_COMPAT_TOOLS_PATHS").unwrap_or_default();
    let places = std::iter::once(steam.join("compatibilitytools.d")).chain(extra.split(':').filter(|p| !p.is_empty()).map(PathBuf::from)).chain(["/usr/share/steam/compatibilitytools.d", "/usr/local/share/steam/compatibilitytools.d"].map(PathBuf::from));
    for e in places.flat_map(|p| std::fs::read_dir(p).into_iter().flatten().flatten()) {
        let dir = e.path();
        if !dir.join("proton").is_file() {
            continue;
        }
        let folder = e.file_name().to_string_lossy().to_string();
        let name = std::fs::read_to_string(dir.join("compatibilitytool.vdf")).ok().and_then(|t| custom_name(&t)).unwrap_or_else(|| folder.clone());
        if !out.iter().any(|t: &Tool| t.name == name) {
            out.push(Tool { name, display: folder, dir });
        }
    }
    out
}

/// The tool for a game: `wanted` (Steam's internal name from the game's settings, or the folder) when it's
/// installed (also found by `label`, what Steam's menu showed: "Proton 10.0-3" is the "Proton 10.0"
/// folder), else Proton Experimental, else the newest numbered Proton, else a custom one.
pub fn choose(tools: &[Tool], wanted: Option<&str>, label: Option<&str>) -> Option<Tool> {
    // Steam's "Proton Stable": its newest stable Proton, the newest numbered one installed
    if wanted == Some("proton-stable") {
        if let Some((_, t)) = tools.iter().filter_map(|t| t.name.strip_prefix("proton_").and_then(|n| n.parse::<u32>().ok()).map(|n| (n, t))).max_by_key(|x| x.0) {
            return Some(t.clone());
        }
    }
    if let Some(w) = wanted.filter(|w| !w.is_empty()) {
        if let Some(t) = tools.iter().find(|t| t.name == w || t.display == w) {
            return Some(t.clone());
        }
        if let Some(l) = label.filter(|l| !l.is_empty()) {
            // the longest folder name the label starts with ("Proton 10.0" before "Proton 1")
            if let Some(t) = tools.iter().filter(|t| l.starts_with(&t.display)).max_by_key(|t| t.display.len()) {
                return Some(t.clone());
            }
        }
    }
    // (Valve's pick for the game's Steam version and ProtonDB's come first once weener's relay serves
    // them; roadmap "Launching on Linux") then GE-Proton when one is installed, the newest
    let ge = tools.iter().filter(|t| t.name.starts_with("GE-Proton")).max_by(|a, b| version_key(&a.name).cmp(&version_key(&b.name)));
    if let Some(t) = ge {
        return Some(t.clone());
    }
    if let Some(t) = tools.iter().find(|t| t.name == "proton_experimental") {
        return Some(t.clone());
    }
    let numbered = tools.iter().filter_map(|t| t.name.strip_prefix("proton_").and_then(|n| n.parse::<u32>().ok()).map(|n| (n, t))).max_by_key(|x| x.0);
    if let Some((_, t)) = numbered {
        return Some(t.clone());
    }
    tools.first().cloned()
}

/// The numbers in a tool's name, for ordering ("GE-Proton10-25" → [10, 25], newer than [9, 27]).
fn version_key(name: &str) -> Vec<u64> {
    name.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect()
}

/// The value of `"key"  "value"` in one of Steam's text files (the first one).
fn vdf_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let p: Vec<&str> = l.trim().split('"').collect();
        (p.len() >= 4 && p[1].eq_ignore_ascii_case(key)).then(|| p[3].to_string())
    })
}

/// Steam Linux Runtime 3.0 (sniper): what a Proton without a word about it was built for.
const SNIPER: u64 = 1628350;

/// A runtime a Proton needs that isn't installed.
#[derive(Debug, PartialEq)]
pub struct NoRuntime {
    pub app_id: u64,
}

impl NoRuntime {
    pub fn name(&self) -> String {
        match self.app_id {
            1391110 => "Steam Linux Runtime 2.0 (soldier)".into(),
            SNIPER => "Steam Linux Runtime 3.0 (sniper)".into(),
            4183110 => "Steam Linux Runtime 4.0".into(),
            id => format!("the Steam Linux Runtime with the app id {id}"),
        }
    }
}

/// The Steam Linux Runtime a Proton runs in: the one its `toolmanifest.vdf` asks for
/// (`require_tool_appid`), found by its app manifest in any library. Always sniper before: Proton 11 is
/// built for runtime 4.0, and with sniper's older libraries no TLS connection worked (2027-01-01,
/// Fortnite's anti-cheat "could not reach" its server). None = the Proton asks for none.
pub fn runtime(steam: &Path, tool: &Tool) -> Result<Option<PathBuf>, NoRuntime> {
    let app_id = match std::fs::read_to_string(tool.dir.join("toolmanifest.vdf")) {
        Ok(t) => match vdf_value(&t, "require_tool_appid").and_then(|v| v.parse::<u64>().ok()) {
            Some(id) => id,
            None => return Ok(None),
        },
        Err(_) => SNIPER,
    };
    let mut libs = vec![steam.to_path_buf()];
    if let Ok(t) = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")) {
        libs.extend(crate::thirdparty::library_paths(&t));
    }
    let found = libs.iter().map(|l| l.join("steamapps")).find_map(|apps| {
        let manifest = std::fs::read_to_string(apps.join(format!("appmanifest_{app_id}.acf"))).ok()?;
        let dir = apps.join("common").join(vdf_value(&manifest, "installdir")?);
        dir.join("_v2-entry-point").is_file().then_some(dir)
    });
    // (sniper's folder without its manifest still counts, as before)
    let sniper = steam.join("steamapps").join("common").join("SteamLinuxRuntime_sniper");
    match found.or_else(|| (app_id == SNIPER && sniper.join("_v2-entry-point").is_file()).then_some(sniper)) {
        Some(d) => Ok(Some(d)),
        None => Err(NoRuntime { app_id }),
    }
}

/// The command that runs `argv` (the game's .exe and its arguments) through `tool`, as Steam runs a
/// Proton game: inside the runtime that Proton needs (`runtime`). With the environment it needs.
pub fn command(steam: &Path, tool: &Tool, runtime: Option<&Path>, prefix: &Path, game_dir: &Path, argv: &[String]) -> (Vec<String>, Vec<(String, String)>) {
    let proton = tool.dir.join("proton").to_string_lossy().to_string();
    let mut cmd = Vec::new();
    if let Some(rt) = runtime {
        let entry = rt.join("_v2-entry-point");
        cmd.extend([entry.to_string_lossy().to_string(), "--verb=waitforexitandrun".into(), "--".into()]);
    }
    cmd.extend([proton, "waitforexitandrun".into()]);
    cmd.extend(argv.iter().cloned());
    let mut tool_paths = tool.dir.to_string_lossy().to_string();
    if let Some(rt) = runtime {
        tool_paths.push(':');
        tool_paths.push_str(&rt.to_string_lossy());
    }
    let env = vec![
        ("STEAM_COMPAT_DATA_PATH".to_string(), prefix.to_string_lossy().to_string()),
        ("STEAM_COMPAT_CLIENT_INSTALL_PATH".to_string(), steam.to_string_lossy().to_string()),
        ("STEAM_COMPAT_INSTALL_PATH".to_string(), game_dir.to_string_lossy().to_string()),
        ("STEAM_COMPAT_TOOL_PATHS".to_string(), tool_paths),
    ];
    (cmd, env)
}

/// Environment a game needs on this graphics card until its bug is fixed elsewhere; what the person (or
/// Steam) already sets stays theirs. Fortnite on NVIDIA crashes in matches through vkd3d-proton: with Lumen
/// unless descriptor heaps are off, otherwise through NVIDIA's raw access chains (vkd3d-proton issue 3558,
/// open since 2026-12-03; seen on a 3080 Ti, 2027-01-01).
pub fn workarounds(app: &str, nvidia: bool, set: impl Fn(&str) -> bool) -> Vec<(&'static str, &'static str)> {
    let all: &[(&str, &str)] = if app == "Fortnite" && nvidia { &[("VKD3D_CONFIG", "no_descriptor_heap"), ("VKD3D_DISABLE_EXTENSIONS", "VK_NV_raw_access_chains")] } else { &[] };
    all.iter().copied().filter(|(k, _)| !set(k)).collect()
}

/// Whether NVIDIA's own driver runs this PC's graphics.
pub fn nvidia() -> bool {
    Path::new("/proc/driver/nvidia/version").exists() || Path::new("/dev/nvidiactl").exists()
}

/// legendary's `config.ini` text with `[<app>] wine_prefix = <pfx>` set, so its cloud saves find a Windows
/// save folder (`%APPDATA%`, Documents…) inside the game's Proton prefix. None when it's already so.
pub fn with_wine_prefix(ini: &str, app: &str, pfx: &str) -> Option<String> {
    with_option(ini, app, "wine_prefix", pfx)
}

/// The same for any of a game's options: the section and the line added or replaced.
pub fn with_option(ini: &str, app: &str, key: &str, value: &str) -> Option<String> {
    let header = format!("[{app}]");
    let line = format!("{key} = {value}");
    let mut out: Vec<String> = Vec::new();
    let mut in_section = false;
    let mut found_section = false;
    let mut done = false;
    for l in ini.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            if in_section && !done {
                out.push(line.clone());
                done = true;
            }
            in_section = t == header;
            found_section |= in_section;
        } else if in_section && t.split('=').next().map(str::trim) == Some(key) {
            if t == line {
                return None;
            }
            out.push(line.clone());
            done = true;
            continue;
        }
        out.push(l.to_string());
    }
    if in_section && !done {
        out.push(line.clone());
    } else if !found_section {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push(header);
        out.push(line);
    }
    Some(out.join("\n") + "\n")
}

/// Sets it in an account's legendary config folder.
pub fn set_wine_prefix(cfg: &Path, app: &str, pfx: &Path) {
    let file = cfg.join("config.ini");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    if let Some(new) = with_wine_prefix(&text, app, &pfx.to_string_lossy()) {
        let _ = crate::sys::write_atomic(&file, new);
    }
}

/// The tools Steam itself has mapped to apps (`config/config.vdf` → `CompatToolMapping` → `"<appid>"` →
/// `"name"`). For a weener shortcut that's wrong: Steam would run epicd through Proton.
pub fn steam_mappings(config_vdf: &str) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let Some(start) = config_vdf.find("\"CompatToolMapping\"") else { return out };
    let mut depth = 0i32;
    let mut app: Option<u64> = None;
    for line in config_vdf[start..].lines().skip(1) {
        let l = line.trim();
        if l == "{" {
            depth += 1;
            continue;
        }
        if l == "}" {
            depth -= 1;
            if depth <= 0 {
                break;
            }
            continue;
        }
        let parts: Vec<&str> = l.split('"').collect();
        let key = parts.get(1).copied().unwrap_or("");
        if depth == 1 {
            app = key.parse().ok();
        } else if depth == 2 && key.eq_ignore_ascii_case("name") {
            let name = parts.get(3).copied().unwrap_or("").to_string();
            if let (Some(a), false) = (app, name.is_empty()) {
                out.push((a, name));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn wine_prefix_in_legendary_config() {
        let p = "/d/prefixes/App/pfx";
        // no section yet
        assert_eq!(super::with_wine_prefix("[Legendary]\nlocale = en\n", "App", p).unwrap(), "[Legendary]\nlocale = en\n\n[App]\nwine_prefix = /d/prefixes/App/pfx\n");
        // a section with other lines, followed by another section
        let ini = "[App]\nlaunch_args = -x\n[Other]\nwine_prefix = /o\n";
        assert_eq!(super::with_wine_prefix(ini, "App", p).unwrap(), "[App]\nlaunch_args = -x\nwine_prefix = /d/prefixes/App/pfx\n[Other]\nwine_prefix = /o\n");
        // an old value replaced, the same one left alone
        let old = "[App]\nwine_prefix = /old\n";
        let new = super::with_wine_prefix(old, "App", p).unwrap();
        assert_eq!(new, "[App]\nwine_prefix = /d/prefixes/App/pfx\n");
        assert!(super::with_wine_prefix(&new, "App", p).is_none());
        // the section last in the file
        assert_eq!(super::with_wine_prefix("[App]\n", "App", p).unwrap(), "[App]\nwine_prefix = /d/prefixes/App/pfx\n");
    }

    #[test]
    fn steam_compat_mappings() {
        let vdf = "\"InstallConfigStore\"\n{\n\t\"Software\"\n\t{\n\t\t\"CompatToolMapping\"\n\t\t{\n\t\t\t\"0\"\n\t\t\t{\n\t\t\t\t\"name\"\t\t\"proton_experimental\"\n\t\t\t\t\"config\"\t\t\"\"\n\t\t\t}\n\t\t\t\"2558915109\"\n\t\t\t{\n\t\t\t\t\"name\"\t\t\"proton_9\"\n\t\t\t}\n\t\t\t\"77\"\n\t\t\t{\n\t\t\t\t\"name\"\t\t\"\"\n\t\t\t}\n\t\t}\n\t\t\"Other\"\n\t\t{\n\t\t\t\"1\"\n\t\t\t{\n\t\t\t\t\"name\"\t\t\"x\"\n\t\t\t}\n\t\t}\n\t}\n}";
        assert_eq!(super::steam_mappings(vdf), vec![(0, "proton_experimental".to_string()), (2558915109, "proton_9".to_string())]);
        assert!(super::steam_mappings("nothing").is_empty());
    }
}

#[cfg(test)]
mod choose_tests {
    use super::*;

    #[test]
    fn fortnite_on_nvidia_gets_its_workarounds() {
        let names = |v: Vec<(&str, &str)>| v.into_iter().map(|(k, _)| k.to_string()).collect::<Vec<_>>();
        assert_eq!(names(workarounds("Fortnite", true, |_| false)), ["VKD3D_CONFIG", "VKD3D_DISABLE_EXTENSIONS"]);
        // the person's own value stays, the other is still set
        assert_eq!(names(workarounds("Fortnite", true, |k| k == "VKD3D_CONFIG")), ["VKD3D_DISABLE_EXTENSIONS"]);
        assert!(workarounds("Fortnite", false, |_| false).is_empty() && workarounds("Sugar", true, |_| false).is_empty());
    }

    #[test]
    fn the_runtime_its_proton_asks_for() {
        let root = std::env::temp_dir().join(format!("weener-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (steam, other) = (root.join("steam"), root.join("library two"));
        let write = |p: PathBuf, t: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        let proton = |name: &str, needs: Option<&str>| {
            let dir = steam.join("steamapps/common").join(name);
            write(dir.join("proton"), "");
            if let Some(n) = needs {
                write(dir.join("toolmanifest.vdf"), &format!("\"manifest\"\n{{\n  \"version\" \"2\"\n  \"commandline\" \"/proton %verb%\"\n{n}}}\n"));
            }
            Tool { name: name.into(), display: name.into(), dir }
        };
        let p11 = proton("Proton - Experimental", Some("  \"require_tool_appid\" \"4183110\"\n"));
        let p10 = proton("Proton 10.0", Some("  \"require_tool_appid\" \"1628350\"\n"));
        let (old, free) = (proton("Proton old", None), proton("Own", Some("")));
        // nothing installed: which one is missing
        assert_eq!(runtime(&steam, &p11), Err(NoRuntime { app_id: 4183110 }));
        assert_eq!(runtime(&steam, &p11).unwrap_err().name(), "Steam Linux Runtime 4.0");
        // found by its manifest, in another library too; sniper isn't taken for it
        write(steam.join("steamapps/common/SteamLinuxRuntime_sniper/_v2-entry-point"), "");
        assert!(runtime(&steam, &p11).is_err());
        write(steam.join("steamapps/libraryfolders.vdf"), &format!("\"libraryfolders\"\n{{\n\"1\"\n{{\n\"path\" \"{}\"\n}}\n}}\n", other.display()));
        write(other.join("steamapps/appmanifest_4183110.acf"), "\"AppState\"\n{\n\t\"appid\"\t\t\"4183110\"\n\t\"installdir\"\t\t\"SteamLinuxRuntime_4\"\n}\n");
        assert!(runtime(&steam, &p11).is_err()); // still downloading: no entry point yet
        write(other.join("steamapps/common/SteamLinuxRuntime_4/_v2-entry-point"), "");
        let rt4 = other.join("steamapps/common/SteamLinuxRuntime_4");
        assert_eq!(runtime(&steam, &p11), Ok(Some(rt4.clone())));
        let sniper = steam.join("steamapps/common/SteamLinuxRuntime_sniper");
        assert_eq!(runtime(&steam, &p10), Ok(Some(sniper.clone())));
        assert_eq!(runtime(&steam, &old), Ok(Some(sniper)));
        assert_eq!(runtime(&steam, &free), Ok(None));
        // and the command and STEAM_COMPAT_TOOL_PATHS name it
        let (cmd, env) = command(&steam, &p11, Some(&rt4), Path::new("/p"), Path::new("/g"), &["game.exe".to_string()]);
        assert_eq!(cmd, [rt4.join("_v2-entry-point").to_string_lossy().to_string(), "--verb=waitforexitandrun".into(), "--".into(), p11.dir.join("proton").to_string_lossy().to_string(), "waitforexitandrun".into(), "game.exe".into()]);
        assert!(env.iter().any(|(k, v)| k == "STEAM_COMPAT_TOOL_PATHS" && *v == format!("{}:{}", p11.dir.display(), rt4.display())));
        let (cmd, _) = command(&steam, &free, None, Path::new("/p"), Path::new("/g"), &[]);
        assert_eq!(cmd, [free.dir.join("proton").to_string_lossy().to_string(), "waitforexitandrun".into()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn steam_names() {
        assert_eq!(valve_name("Proton - Experimental").as_deref(), Some("proton_experimental"));
        assert_eq!(valve_name("Proton 10.0").as_deref(), Some("proton_10"));
        assert_eq!(valve_name("Proton 9.0 (Beta)").as_deref(), Some("proton_9"));
        assert_eq!(valve_name("Proton Hotfix").as_deref(), Some("proton_hotfix"));
        assert_eq!(valve_name("SteamLinuxRuntime_sniper"), None);
        let vdf = "\"compatibilitytools\"\n{\n  \"compat_tools\"\n  {\n    \"GE-Proton10-25\" // Internal name of this tool\n    {\n      \"install_path\" \".\"\n    }\n  }\n}";
        assert_eq!(custom_name(vdf).as_deref(), Some("GE-Proton10-25"));
    }

    #[test]
    fn picks_the_wanted_then_experimental_then_newest() {
        let t = |n: &str| Tool { name: n.into(), display: n.into(), dir: PathBuf::from(n) };
        let tools = vec![t("proton_9"), t("proton_11"), t("GE-Proton10-25"), t("proton_experimental")];
        assert_eq!(choose(&tools, Some("GE-Proton10-25"), None).unwrap().name, "GE-Proton10-25");
        // nothing picked: GE-Proton (the newest), else Experimental, else the newest numbered one
        assert_eq!(choose(&tools, Some("not installed"), None).unwrap().name, "GE-Proton10-25");
        let mut more = tools.clone();
        more.push(t("GE-Proton9-27"));
        assert_eq!(choose(&more, None, None).unwrap().name, "GE-Proton10-25");
        let no_ge: Vec<Tool> = tools.iter().filter(|x| !x.name.starts_with("GE")).cloned().collect();
        assert_eq!(choose(&no_ge, None, None).unwrap().name, "proton_experimental");
        assert_eq!(choose(&tools[..2], None, None).unwrap().name, "proton_11");
        assert_eq!(choose(&tools[2..3], None, None).unwrap().name, "GE-Proton10-25");
        assert!(choose(&[], None, None).is_none());
        assert_eq!(choose(&tools, Some("proton-stable"), Some("Proton Stable")).unwrap().name, "proton_11");
        // Steam's name unknown here, its menu label matches the folder
        let valve = vec![Tool { name: "proton_10".into(), display: "Proton 10.0".into(), dir: PathBuf::from("a") }, Tool { name: "proton_1".into(), display: "Proton 1".into(), dir: PathBuf::from("b") }];
        assert_eq!(choose(&valve, Some("proton_100"), Some("Proton 10.0-3")).unwrap().name, "proton_10");
    }
}
