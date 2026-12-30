//! Repo-level release-gate guards for v5.0.0 version alignment, env-var docs, zero `.py`, and frontend safety.

use regex::Regex;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn section_version(toml: &str, section: &str) -> Option<String> {
    let mut in_section = false;
    for line in toml.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_section = l == format!("[{section}]");
            continue;
        }
        if in_section {
            if let Some(rest) = l.strip_prefix("version") {
                let rest = rest.trim_start();
                if let Some(v) = rest.strip_prefix('=') {
                    return Some(v.trim().trim_matches('"').to_string());
                }
            }
        }
    }
    None
}

#[test]
fn project_versions_aligned() {
    let ws = read("rust/Cargo.toml");
    let ver = section_version(&ws, "workspace.package").expect("workspace.package.version");
    assert_eq!(ver, "5.0.0");
    let manifest: serde_json::Value = serde_json::from_str(&read(".release-please-manifest.json")).unwrap();
    assert_eq!(manifest["."], ver, "version drift in .release-please-manifest.json");
    for krate in ["rust/knowgraph-core/Cargo.toml", "rust/knowgraph-rs/Cargo.toml"] {
        let t = read(krate);
        assert!(t.contains("version.workspace = true"), "{krate} must use version.workspace = true");
    }
    for f in ["docker-compose.yml", "deploy/cloud-run.yaml"] {
        assert!(
            read(f).contains(&format!("knowgraph-app:{ver}")),
            "version drift in {f} (expected knowgraph-app:{ver})"
        );
    }
}

#[test]
fn env_vars_documented_in_env_example_and_readme() {
    let pat = Regex::new(r#""((?:KNOWGRAPH|UPSTASH)_[A-Z0-9_]+)""#).unwrap();
    let mut declared = BTreeSet::new();
    for f in [
        "rust/knowgraph-rs/src/config.rs",
        "rust/knowgraph-rs/src/auth/session.rs",
        "rust/knowgraph-rs/src/api/routes.rs",
        "rust/knowgraph-rs/src/main.rs",
    ] {
        for c in pat.captures_iter(&read(f)) {
            declared.insert(c[1].to_string());
        }
    }
    assert!(!declared.is_empty());
    let env_example = read(".env.example");
    let readme = read("README.md");
    let missing_env: Vec<_> = declared
        .iter()
        .filter(|v| !env_example.contains(v.as_str()))
        .collect();
    let missing_readme: Vec<_> = declared
        .iter()
        .filter(|v| !readme.contains(v.as_str()))
        .collect();
    assert!(missing_env.is_empty(), "missing from .env.example: {missing_env:?}");
    assert!(missing_readme.is_empty(), "missing from README.md: {missing_readme:?}");
}

fn collect_py_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if matches!(name, ".git" | "target" | ".codegraph") {
            continue;
        }
        if p.is_dir() {
            collect_py_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "py") {
            out.push(p);
        }
    }
}

#[test]
fn zero_python_files_in_repo() {
    let mut found = Vec::new();
    collect_py_files(&root(), &mut found);
    assert!(found.is_empty(), "unexpected Python files in repo: {found:?}");
}

/// Remove `//` and `/* */` comments while preserving string literals.
fn strip_js_comments(src: &str) -> String {
    let re = Regex::new(
        r#"(?s)("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`)|/\*.*?\*/|//[^\n]*"#,
    )
    .unwrap();
    re.replace_all(src, |c: &regex::Captures| {
        c.get(1).map_or(String::new(), |m| m.as_str().to_string())
    })
    .into_owned()
}

#[test]
fn web_assets_have_no_html_sinks() {
    let dir = root().join("web/js");
    let sink = Regex::new(r"\b(innerHTML|outerHTML|insertAdjacentHTML)\b").unwrap();
    let mut n = 0;
    let mut offenders = vec![];
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "js") {
            n += 1;
            if sink.is_match(&strip_js_comments(&std::fs::read_to_string(&p).unwrap())) {
                offenders.push(p.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
    assert!(n > 0, "expected JS modules in web/js");
    assert!(offenders.is_empty(), "executable HTML sinks in: {offenders:?}");
}

#[test]
fn index_html_contract_v5_zero_cdn_and_a11y() {
    let html = read("web/index.html").to_lowercase();
    let ext = Regex::new(r#"<script\b[^>]*\bsrc\s*=\s*["'](?:https?:)?//[^"']+["']"#).unwrap();
    assert!(!ext.is_match(&html), "external CDN script tag in index.html");
    assert!(Regex::new(r#"<dialog\b[^>]*\bid="search-modal""#).unwrap().is_match(&html));
    assert!(Regex::new(r#"<dialog\b[^>]*\bid="sources-dialog""#).unwrap().is_match(&html));
    assert!(html.contains(r#"role="tablist""#) && html.contains(r#"role="tab""#));
    for id in ["renderer-toggle", "canvas-truncation-hud", "primary-tabs", "graph-mode-tabs", "data-subtabs"] {
        assert!(html.contains(&format!(r#"id="{id}""#)), "missing UI hook {id}");
    }
    assert!(html.contains("bm25f full-text search") && !html.contains("(sqlite fts5)"));
    assert!(root().join("web/vendor/knowgraph_core_bg.wasm").is_file(), "vendored wasm missing");
    assert!(root().join("web/vendor/knowgraph_core.js").is_file(), "vendored wasm glue missing");
    assert!(!root().join("web/vendor/cytoscape.min.js").exists(), "legacy cytoscape must be removed");
}

#[test]
fn local_fs_is_strictly_read_only() {
    let adapter = read("web/js/local_fs.js");
    assert!(adapter.contains(r#"mode: "read""#));
    assert!(!strip_js_comments(&adapter).contains("readwrite"));
}
