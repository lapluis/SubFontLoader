use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/SubFontLoader.manifest");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let manifest_path = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("assets")
            .join("SubFontLoader.manifest");
        println!("cargo:rustc-link-arg-bin=SubFontLoader=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=SubFontLoader=/MANIFESTINPUT:{}",
            manifest_path.display()
        );

        if env::var_os("CARGO_FEATURE_COLLATION").is_some() {
            println!("cargo:rustc-link-arg-bin=SubFontChecker=/MANIFEST:EMBED");
            println!(
                "cargo:rustc-link-arg-bin=SubFontChecker=/MANIFESTINPUT:{}",
                manifest_path.display()
            );
        }
    }
}
