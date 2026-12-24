use std::{fs, path::PathBuf};

fn parse_quoted_json_string(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut i = start + 1;
    let mut buf = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                let esc = *bytes.get(i)?;
                buf.push(match esc {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    other => other,
                });
            }
            b'"' => return Some((String::from_utf8_lossy(&buf).into_owned(), i + 1)),
            ch => buf.push(ch),
        }
        i += 1;
    }
    None
}

fn extract_top_level_json_string(raw: &str, target_key: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'"' => {
                let (token, mut next) = parse_quoted_json_string(bytes, i)?;
                if depth == 1 {
                    while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                        next += 1;
                    }
                    if bytes.get(next) == Some(&b':') {
                        next += 1;
                        while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                            next += 1;
                        }
                        if token == target_key && bytes.get(next) == Some(&b'"') {
                            let (val, _) = parse_quoted_json_string(bytes, next)?;
                            return Some(val);
                        }
                    }
                }
                i = next;
            }
            _ => i += 1,
        }
    }
    None
}

fn emit_app_version() {
    const REL_CONF: &str = "../../apps/windows/src-tauri/tauri.conf.json";
    println!("cargo:rerun-if-changed={REL_CONF}");
    println!("cargo:rerun-if-env-changed=MEMOWEAVE_APP_VERSION");
    if let Ok(override_ver) = std::env::var("MEMOWEAVE_APP_VERSION") {
        let trimmed = override_ver.trim();
        if !trimmed.is_empty() {
            println!("cargo:rustc-env=MEMOWEAVE_APP_VERSION={trimmed}");
            return;
        }
    }
    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"),
    );
    let conf_path = manifest_dir.join(REL_CONF);
    let raw = fs::read_to_string(&conf_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", conf_path.display()));
    let ver = extract_top_level_json_string(&raw, "version")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| panic!("missing top-level \"version\" in {}", conf_path.display()));
    println!("cargo:rustc-env=MEMOWEAVE_APP_VERSION={ver}");
}

fn main() {
    emit_app_version();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // This crate links its own executable; a dependency's Tauri resource
        // script does not give this executable a Common Controls v6 manifest.
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
    }
}
