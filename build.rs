use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/sub_font_loader_gui.manifest");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let manifest_path = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("assets")
            .join("sub_font_loader_gui.manifest");
        println!("cargo:rustc-link-arg-bin=sub_font_loader_gui=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=sub_font_loader_gui=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
    }
}
