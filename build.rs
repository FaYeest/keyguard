use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets/keyguard.ico");
    println!("cargo:rerun-if-changed=assets/keyguard.manifest");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let manifest_dir = PathBuf::from(
            env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"),
        );
        let icon_path = manifest_dir.join("assets").join("keyguard.ico");
        let manifest_path = manifest_dir.join("assets").join("keyguard.manifest");

        let mut res = tauri_winres::WindowsResource::new();
        res.set_icon(icon_path.to_str().expect("UTF-8 icon path"));
        res.set_manifest_file(manifest_path.to_str().expect("UTF-8 manifest path"));
        res.set("ProductName", "KeyGuard");
        res.set("FileDescription", "KeyGuard — Laptop Keyboard Manager");

        res.compile()
            .expect("failed to compile Windows resources via tauri-winres / windres");
    }
}
