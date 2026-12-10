fn main() {
    // The UI bundle is embedded with include_str!; rebuild when it changes.
    println!("cargo:rerun-if-changed=../ui/dist/weener.js");
}
