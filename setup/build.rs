// weener's built files go inside the setup (epicd.exe, secur32.dll): from WEENER_BIN_DIR, else the
// target folder's release build. Missing ones (a plain `cargo build` of the whole workspace before
// epicd exists) become empty placeholders: that setup refuses to install (main.rs checks).
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let bin = std::env::var("WEENER_BIN_DIR").map(PathBuf::from).unwrap_or_else(|_| {
        let target = std::env::var("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|_| manifest.join("..").join("target"));
        target.join("release")
    });
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed=WEENER_BIN_DIR");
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
