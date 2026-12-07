pub mod archive;
pub mod font;
pub mod font_loader;
pub mod gui;
pub mod index;
pub mod model;
pub mod scanner;
pub mod service;
pub mod subtitle;

#[cfg(test)]
mod architecture_tests {
    use std::{
        collections::BTreeSet,
        fs,
        path::{Path, PathBuf},
    };

    fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .expect("read src directory")
            .flatten()
            .collect();
        entries.sort_by_key(|entry| entry.path());

        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    fn strip_cfg_test_tail<'a>(file: &Path, source: &'a str) -> &'a str {
        let marker = "#[cfg(test)]";
        let matches: Vec<_> = source.match_indices(marker).collect();
        assert!(
            matches.len() <= 1,
            "{}: found {} `{marker}` markers; consolidate all test helpers into a single trailing `mod tests`",
            file.display(),
            matches.len()
        );
        if let Some(&(idx, _)) = matches.first() {
            let after = source[idx + marker.len()..].trim_start();
            assert!(
                after.starts_with("mod tests"),
                "{}: `{marker}` must directly precede a single trailing `mod tests` block",
                file.display()
            );
            &source[..idx]
        } else {
            source
        }
    }

    fn extract_crate_dep_roots(source: &str) -> BTreeSet<String> {
        let mut deps = BTreeSet::new();
        let bytes = source.as_bytes();
        let needle = b"crate::";
        let mut pos = 0;

        while pos + needle.len() <= bytes.len() {
            if &bytes[pos..pos + needle.len()] != needle {
                pos += 1;
                continue;
            }
            pos += needle.len();

            if pos < bytes.len() && bytes[pos] == b'{' {
                pos += 1;
                let mut depth = 1usize;
                let mut current = String::new();
                let mut taking_root = true;

                while pos < bytes.len() && depth > 0 {
                    let ch = bytes[pos] as char;
                    match ch {
                        '{' => {
                            if depth == 1 && !current.is_empty() {
                                deps.insert(std::mem::take(&mut current));
                            }
                            depth += 1;
                            taking_root = false;
                        }
                        '}' => {
                            if depth == 1 && !current.is_empty() {
                                deps.insert(std::mem::take(&mut current));
                            }
                            depth -= 1;
                        }
                        ',' if depth == 1 => {
                            if !current.is_empty() {
                                deps.insert(std::mem::take(&mut current));
                            }
                            taking_root = true;
                        }
                        ':' if depth == 1 => {
                            if !current.is_empty() {
                                deps.insert(std::mem::take(&mut current));
                            }
                            taking_root = false;
                        }
                        c if depth == 1
                            && taking_root
                            && (c.is_ascii_alphanumeric() || c == '_') =>
                        {
                            current.push(c);
                        }
                        c if depth == 1
                            && taking_root
                            && c.is_ascii_whitespace()
                            && !current.is_empty() =>
                        {
                            deps.insert(std::mem::take(&mut current));
                            taking_root = false;
                        }
                        _ => {}
                    }
                    pos += 1;
                }
            } else {
                let start = pos;
                while pos < bytes.len()
                    && ((bytes[pos] as char).is_ascii_alphanumeric() || bytes[pos] == b'_')
                {
                    pos += 1;
                }
                if pos > start {
                    deps.insert(source[start..pos].to_owned());
                }
            }
        }

        deps
    }

    fn top_level_module(src_dir: &Path, file: &Path) -> Option<String> {
        let rel = file.strip_prefix(src_dir).ok()?;
        let mut components = rel.components();
        let first = components.next()?.as_os_str().to_str()?;
        if components.next().is_none() {
            let stem = first.strip_suffix(".rs")?;
            if stem == "lib" || stem == "main" {
                return None;
            }
            Some(stem.to_owned())
        } else if first == "bin" {
            None
        } else {
            Some(first.to_owned())
        }
    }

    #[test]
    fn module_dependency_matrix_is_strictly_enforced() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src_dir, &mut files);

        let allowed = |module: &str| -> &'static [&'static str] {
            match module {
                "model" | "archive" | "font_loader" => &[],
                "scanner" => &["archive"],
                "font" => &["model"],
                "subtitle" => &["model"],
                "index" => &["model", "font"],
                "service" => &[
                    "model",
                    "archive",
                    "scanner",
                    "font",
                    "subtitle",
                    "index",
                    "font_loader",
                ],
                "gui" => &["service"],
                other => panic!("unexpected top-level module in src/: {other}"),
            }
        };

        for file in files {
            let Some(module) = top_level_module(&src_dir, &file) else {
                continue;
            };
            let source = fs::read_to_string(&file).expect("read rust source file");
            let prod_source = strip_cfg_test_tail(&file, &source);
            let allowed_set: BTreeSet<&str> = allowed(&module).iter().copied().collect();

            for dep in extract_crate_dep_roots(prod_source) {
                if dep == module {
                    continue;
                }
                assert!(
                    allowed_set.contains(dep.as_str()),
                    "architecture boundary violation: {} (module `{}`) depends on `crate::{}` (allowed: {:?})",
                    file.display(),
                    module,
                    dep,
                    allowed(&module)
                );
            }
        }
    }
}
