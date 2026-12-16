// weener's built files go inside the setup (epicd.exe, secur32.dll): from WEENER_BIN_DIR, else the
// target folder's release build. Missing ones (a plain `cargo build` of the whole workspace before
// epicd exists) become empty placeholders: that setup refuses to install (main.rs checks).
use std::path::PathBuf;

/// Every language's installer texts (`locales/<language>/installer.json`, nested ids flattened to
/// "area.id") as a sorted Rust table in `$OUT_DIR/installer_locales.rs`, so a new language folder needs
/// no code change (setup/src/lang.rs includes it).
fn embed_locales(manifest: &std::path::Path, out: &std::path::Path) {
    fn flatten(v: &serde_json::Value, prefix: &str, acc: &mut std::collections::BTreeMap<String, String>) {
        match v {
            serde_json::Value::Object(o) => {
                for (k, v) in o {
                    flatten(v, &if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") }, acc);
                }
            }
            serde_json::Value::String(s) => {
                acc.insert(prefix.to_string(), s.clone());
            }
            _ => println!("cargo:warning=locales: {prefix} is not a text; ignored"),
        }
    }
    let dir = manifest.join("..").join("locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut langs: Vec<(String, std::collections::BTreeMap<String, String>)> = Vec::new();
    let mut folders: Vec<_> = std::fs::read_dir(&dir).expect("locales folder").flatten().filter(|e| e.path().is_dir()).collect();
    folders.sort_by_key(|e| e.file_name());
    for f in folders {
        let file = f.path().join("installer.json");
        println!("cargo:rerun-if-changed={}", file.display());
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let json: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|e| panic!("{}: not valid JSON ({e})", file.display()));
        let mut acc = std::collections::BTreeMap::new();
        flatten(&json, "", &mut acc);
        langs.push((f.file_name().to_string_lossy().into_owned(), acc));
    }
    assert!(langs.iter().any(|(l, _)| l == "en"), "locales/en/installer.json is missing (English is the source)");
    let mut code = String::from("pub static LANGS: &[(&str, &[(&str, &str)])] = &[\n");
    for (lang, texts) in &langs {
        code.push_str(&format!("    ({lang:?}, &[\n"));
        for (id, text) in texts {
            code.push_str(&format!("        ({id:?}, {text:?}),\n"));
        }
        code.push_str("    ]),\n");
    }
    code.push_str("];\n");
    std::fs::write(out.join("installer_locales.rs"), code).unwrap();
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let bin = std::env::var("WEENER_BIN_DIR").map(PathBuf::from).unwrap_or_else(|_| {
        let target = std::env::var("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|_| manifest.join("..").join("target"));
        target.join("release")
    });
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed=WEENER_BIN_DIR");
    embed_locales(&manifest, &out);
    // The web installer carries no weener files (it downloads the full installer).
    let web = std::env::var("CARGO_FEATURE_WEB").is_ok();
    // weener's small service (service/) is in both: the light setup installs it too.
    for f in ["epicd.exe", "secur32.dll", "weener-apps.exe"] {
        if web && f != "weener-apps.exe" {
            std::fs::write(out.join(f), b"").unwrap();
            continue;
        }
        let src = bin.join(f);
        println!("cargo:rerun-if-changed={}", src.display());
        if std::fs::copy(&src, out.join(f)).is_err() {
            println!("cargo:warning=weener-setup: {} not found; this setup will refuse to install", src.display());
            std::fs::write(out.join(f), b"").unwrap();
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(manifest.join("..").join("installer").join("weener.ico").to_str().unwrap());
        res.set("FileDescription", "weener setup");
        res.set("ProductName", "weener");
        res.set("CompanyName", "golfista");
        res.set("LegalCopyright", "GPL-3.0-only. weener by https://golfista.zip");
        res.compile().unwrap();
    }
}
