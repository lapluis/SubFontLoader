use std::{
    env, fs,
    path::{Path, PathBuf},
};

struct BinVersionInfo {
    bin_name: &'static str,
    file_description: &'static str,
    product_name: &'static str,
    original_filename: &'static str,
}

fn main() {
    println!("cargo:rerun-if-changed=assets/SubFontLoader.manifest");
    println!("cargo:rerun-if-changed=Cargo.toml");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let is_msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let has_collation = env::var_os("CARGO_FEATURE_COLLATION").is_some();

    let loader_info = BinVersionInfo {
        bin_name: "SubFontLoader",
        file_description: "SubFontLoader - ASS/SSA Subtitle Font Loader",
        product_name: "SubFontLoader",
        original_filename: "SubFontLoader.exe",
    };
    embed_version_resource(&out_dir, &loader_info);

    if has_collation {
        let checker_info = BinVersionInfo {
            bin_name: "SubFontChecker",
            file_description: "SubFontChecker - ASS/SSA Subtitle Font Coverage Checker",
            product_name: "SubFontLoader",
            original_filename: "SubFontChecker.exe",
        };
        embed_version_resource(&out_dir, &checker_info);
    }

    if is_msvc {
        let manifest_path = manifest_dir.join("assets").join("SubFontLoader.manifest");
        embed_manifest("SubFontLoader", &manifest_path);

        if has_collation {
            embed_manifest("SubFontChecker", &manifest_path);
        }
    }
}

fn embed_manifest(bin_name: &str, manifest_path: &Path) {
    println!("cargo:rustc-link-arg-bin={bin_name}=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bin={bin_name}=/MANIFESTINPUT:{}",
        manifest_path.display()
    );
}

fn embed_version_resource(out_dir: &Path, info: &BinVersionInfo) {
    let major = parse_version_part("CARGO_PKG_VERSION_MAJOR");
    let minor = parse_version_part("CARGO_PKG_VERSION_MINOR");
    let patch = parse_version_part("CARGO_PKG_VERSION_PATCH");
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let license = env::var("CARGO_PKG_LICENSE").unwrap_or_else(|_| "GPL-3.0-only".to_string());

    let rc_content = format!(
        r#"#pragma code_page(65001)

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x00040004L
FILETYPE 0x00000001L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription",  "{file_description}\0"
            VALUE "FileVersion",      "{file_version}\0"
            VALUE "InternalName",     "{internal_name}\0"
            VALUE "LegalCopyright",   "Licensed under {license}\0"
            VALUE "OriginalFilename", "{original_filename}\0"
            VALUE "ProductName",      "{product_name}\0"
            VALUE "ProductVersion",   "{product_version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#,
        file_description = escape_rc_string(info.file_description),
        file_version = escape_rc_string(&pkg_version),
        internal_name = escape_rc_string(info.bin_name),
        license = escape_rc_string(&license),
        original_filename = escape_rc_string(info.original_filename),
        product_name = escape_rc_string(info.product_name),
        product_version = escape_rc_string(&pkg_version),
    );

    let rc_path = out_dir.join(format!("{}.rc", info.bin_name));
    write_if_changed(&rc_path, &rc_content);

    embed_resource::compile_for(&rc_path, [info.bin_name], embed_resource::NONE)
        .manifest_required()
        .unwrap_or_else(|err| {
            panic!(
                "failed to compile Windows version resource for {}: {err}",
                info.bin_name
            )
        });
}

fn parse_version_part(var: &str) -> u16 {
    env::var(var)
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(0)
}

fn escape_rc_string(value: &str) -> String {
    value.replace('"', "\"\"")
}

fn write_if_changed(path: &Path, content: &str) {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return;
    }
    fs::write(path, content)
        .unwrap_or_else(|err| panic!("failed to write {}: {err}", path.display()));
}
