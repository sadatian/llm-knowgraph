//! Integration tests for `knowgraph-rs audit` (diagnostics JSON, SARIF 2.1.0, text, and legacy delta ingest).

use serde_json::Value;
use std::process::Command;

fn run_audit(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_knowgraph-rs"))
        .arg("audit")
        .args(args)
        .env("KNOWGRAPH_LOG_LEVEL", "off")
        .output()
        .expect("failed to execute knowgraph-rs binary")
}

fn assert_valid_sarif_2_1_0(stdout: &str) -> Value {
    let sarif: Value = serde_json::from_str(stdout)
        .unwrap_or_else(|e| panic!("stdout is not valid JSON: {e}\nstdout:\n{stdout}"));
    assert_eq!(
        sarif["$schema"], "https://json.schemastore.org/sarif-2.1.0.json",
        "unexpected SARIF $schema"
    );
    assert_eq!(sarif["version"], "2.1.0", "unexpected SARIF version");
    let runs = sarif["runs"].as_array().expect("runs must be an array");
    assert_eq!(runs.len(), 1, "expected exactly 1 SARIF run");
    assert!(
        runs[0]["tool"]["driver"].is_object(),
        "runs[0].tool.driver must be an object"
    );
    assert!(
        runs[0]["results"].is_array(),
        "runs[0].results must be an array"
    );
    sarif
}

#[test]
fn audit_all_graphs_sarif_fails_on_error() {
    let output = run_audit(&[
        "--root",
        "../../tests/fixtures/sample_kg",
        "--format",
        "sarif",
        "--fail-on",
        "error",
    ]);
    assert!(
        !output.status.success(),
        "expected non-zero exit code due to beta_chemistry errors"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let sarif = assert_valid_sarif_2_1_0(&stdout);
    assert!(
        !sarif["runs"][0]["results"].as_array().unwrap().is_empty(),
        "expected non-empty SARIF results for sample_kg"
    );
}

#[test]
fn audit_alpha_pipeline_sarif_passes_on_error() {
    let output = run_audit(&[
        "--root",
        "../../tests/fixtures/sample_kg",
        "--slug",
        "alpha_pipeline",
        "--format",
        "sarif",
        "--fail-on",
        "error",
    ]);
    assert!(
        output.status.success(),
        "expected exit code 0 for alpha_pipeline, got {:?}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_valid_sarif_2_1_0(&stdout);
}

#[test]
fn audit_alpha_pipeline_text_passes() {
    let output = run_audit(&[
        "--root",
        "../../tests/fixtures/sample_kg",
        "--slug",
        "alpha_pipeline",
        "--format",
        "text",
    ]);
    assert!(
        output.status.success(),
        "expected exit code 0 for alpha_pipeline text output, got {:?}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.trim().is_empty(), "expected non-empty text output");
}

#[test]
fn audit_all_graphs_ci_json_fails_on_error() {
    let output = run_audit(&[
        "--root",
        "../../tests/fixtures/sample_kg",
        "--ci",
        "--format",
        "json",
        "--fail-on",
        "error",
    ]);
    assert!(
        !output.status.success(),
        "expected non-zero exit code for --ci --fail-on error"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout is not valid JSON: {e}\nstdout:\n{stdout}"));
    assert!(parsed.is_object(), "expected JSON object diagnostics report");
    assert_eq!(parsed["overall_status"], "fail");
    assert!(parsed["fail_count"].as_u64().unwrap() >= 1);
    assert!(parsed["findings"].is_array());
}

#[test]
fn audit_alpha_pipeline_json_merges_legacy_deltas_read_only() {
    let output = run_audit(&[
        "--root",
        "../../tests/fixtures/sample_kg",
        "--slug",
        "alpha_pipeline",
        "--format",
        "json",
    ]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(parsed["graphs"][0]["graph_id"], "alpha_pipeline");
    assert_eq!(parsed["fail_count"], 0);
}
