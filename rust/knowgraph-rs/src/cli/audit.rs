//! CI hygiene gate options and output formatters (`text`, `json`, `sarif`) for `knowgraph-rs audit`.

use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Supported output formats for `knowgraph-rs audit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum AuditFormat {
    /// Human-readable plain text summary and findings list.
    Text,
    /// Pretty-printed raw JSON report (default).
    Json,
    /// SARIF 2.1.0 JSON for GitHub Code Scanning and CI integrations.
    Sarif,
}

/// Severity threshold that causes `knowgraph-rs audit --ci` to exit non-zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum FailOn {
    /// Fail only when one or more error/fail findings are present.
    Error,
    /// Fail when one or more error/fail or warning findings are present.
    Warning,
}

/// Return the number of error/fail findings in an audit report.
pub fn count_failures(report: &Value, has_slug: bool) -> u64 {
    if has_slug {
        report["summary"]["fail_count"].as_u64().unwrap_or(0)
    } else {
        report["fail_count"].as_u64().unwrap_or(0)
    }
}

/// Return the number of warning findings in an audit report.
pub fn count_warnings(report: &Value, has_slug: bool) -> u64 {
    if has_slug {
        report["summary"]["warn_count"].as_u64().unwrap_or(0)
    } else {
        report["warn_count"].as_u64().unwrap_or(0)
    }
}

/// Determine whether the audit command should exit with a non-zero status code.
pub fn should_fail(report: &Value, has_slug: bool, fail_on: FailOn, enforce: bool) -> bool {
    if !enforce {
        return false;
    }
    let fails = count_failures(report, has_slug);
    match fail_on {
        FailOn::Error => fails > 0,
        FailOn::Warning => fails > 0 || count_warnings(report, has_slug) > 0,
    }
}

/// Format an audit report according to the requested [`AuditFormat`].
pub fn format_audit_report(report: &Value, format: AuditFormat, has_slug: bool) -> String {
    match format {
        AuditFormat::Text => to_text(report, has_slug),
        AuditFormat::Json => {
            serde_json::to_string_pretty(report).unwrap_or_else(|_| report.to_string())
        }
        AuditFormat::Sarif => {
            let sarif = to_sarif(report, has_slug);
            serde_json::to_string_pretty(&sarif).unwrap_or_else(|_| sarif.to_string())
        }
    }
}

fn severity_to_sarif_level(severity: &str) -> &'static str {
    match severity.to_ascii_lowercase().as_str() {
        "fail" | "error" => "error",
        "warn" | "warning" => "warning",
        "info" => "note",
        _ => "note",
    }
}

fn severity_to_label(severity: &str) -> &'static str {
    match severity.to_ascii_lowercase().as_str() {
        "fail" | "error" => "ERROR",
        "warn" | "warning" => "WARN",
        "info" => "INFO",
        _ => "INFO",
    }
}

fn rule_short_description(code: &str) -> String {
    let words: Vec<String> = code
        .split(['_', '-'])
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    if words.is_empty() {
        return "KnowGraph hygiene finding".to_string();
    }
    let mut sentence = words.join(" ");
    if let Some(first) = sentence.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    sentence
}

fn finding_uri(finding: &Value) -> &str {
    finding["origin_file"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| finding["graph_id"].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("__repo__")
}

/// Convert an audit report JSON value into a SARIF 2.1.0 document.
pub fn to_sarif(report: &Value, _has_slug: bool) -> Value {
    let empty: Vec<Value> = Vec::new();
    let findings = report["findings"].as_array().unwrap_or(&empty);

    let mut rules_map: BTreeMap<String, Value> = BTreeMap::new();
    let mut results: Vec<Value> = Vec::with_capacity(findings.len());

    for f in findings {
        let rule_id = f["code"].as_str().filter(|s| !s.is_empty()).unwrap_or("unknown");
        let severity = f["severity"].as_str().unwrap_or("info");
        let level = severity_to_sarif_level(severity);
        let message = f["message"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(rule_id);
        let uri = finding_uri(f);

        rules_map.entry(rule_id.to_string()).or_insert_with(|| {
            json!({
                "id": rule_id,
                "shortDescription": {
                    "text": rule_short_description(rule_id),
                },
                "defaultConfiguration": {
                    "level": level,
                },
            })
        });

        let mut physical_location = json!({
            "artifactLocation": {
                "uri": uri,
            }
        });
        if let Some(line) = f["origin_line"].as_u64() {
            if line >= 1 {
                physical_location["region"] = json!({
                    "startLine": line,
                });
            }
        }

        results.push(json!({
            "ruleId": rule_id,
            "level": level,
            "message": {
                "text": message,
            },
            "locations": [
                {
                    "physicalLocation": physical_location,
                }
            ],
        }));
    }

    let rules: Vec<Value> = rules_map.into_values().collect();

    json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [
            {
                "tool": {
                    "driver": {
                        "name": "knowgraph-rs",
                        "version": crate::VERSION,
                        "informationUri": "https://github.com/sadatian/llm-knowgraph",
                        "rules": rules,
                    }
                },
                "results": results,
            }
        ],
    })
}

/// Format an audit report as human-readable plain text.
pub fn to_text(report: &Value, has_slug: bool) -> String {
    let mut lines: Vec<String> = Vec::new();

    if has_slug {
        let summary = &report["summary"];
        if summary.is_null() {
            return "Audit: graph slug not found.\n".to_string();
        }
        let graph_id = summary["graph_id"].as_str().unwrap_or("unknown");
        let mode = summary["mode"].as_str().unwrap_or("folded");
        let status = summary["status"].as_str().unwrap_or("unknown").to_ascii_uppercase();
        let fails = count_failures(report, true);
        let warns = count_warnings(report, true);
        let infos = summary["info_count"].as_u64().unwrap_or(0);
        lines.push(format!(
            "Audit [{status}] graph={graph_id} mode={mode} errors={fails} warnings={warns} info={infos}"
        ));
    } else {
        let mode = report["mode"].as_str().unwrap_or("folded");
        let status = report["overall_status"]
            .as_str()
            .unwrap_or("unknown")
            .to_ascii_uppercase();
        let fails = count_failures(report, false);
        let warns = count_warnings(report, false);
        let infos = report["info_count"].as_u64().unwrap_or(0);
        lines.push(format!(
            "Audit [{status}] mode={mode} errors={fails} warnings={warns} info={infos}"
        ));
        if let Some(graphs) = report["graphs"].as_array() {
            for g in graphs {
                let gid = g["graph_id"].as_str().unwrap_or("unknown");
                let gstatus = g["status"].as_str().unwrap_or("unknown").to_ascii_uppercase();
                let gf = g["fail_count"].as_u64().unwrap_or(0);
                let gw = g["warn_count"].as_u64().unwrap_or(0);
                let gi = g["info_count"].as_u64().unwrap_or(0);
                lines.push(format!(
                    "  - {gid}: {gstatus} (errors={gf}, warnings={gw}, info={gi})"
                ));
            }
        }
    }

    let empty: Vec<Value> = Vec::new();
    let findings = report["findings"].as_array().unwrap_or(&empty);
    if !findings.is_empty() {
        lines.push(String::new());
        lines.push(format!("Findings ({}):", findings.len()));
        for f in findings {
            let sev = severity_to_label(f["severity"].as_str().unwrap_or("info"));
            let code = f["code"].as_str().unwrap_or("unknown");
            let uri = finding_uri(f);
            let loc = match f["origin_line"].as_u64() {
                Some(line) if line >= 1 => format!("{uri}:{line}"),
                _ => uri.to_string(),
            };
            let target_suffix = f["target_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|t| format!(" [{t}]"))
                .unwrap_or_default();
            let msg = f["message"].as_str().unwrap_or("");
            lines.push(format!("  [{sev}] {code} ({loc}){target_suffix}: {msg}"));
        }
    }

    lines.push(String::new());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_multi_report() -> Value {
        json!({
            "mode": "folded",
            "overall_status": "fail",
            "fail_count": 2,
            "warn_count": 1,
            "info_count": 1,
            "graphs": [
                {
                    "graph_id": "__repo__",
                    "status": "pass",
                    "fail_count": 0,
                    "warn_count": 0,
                    "info_count": 0
                },
                {
                    "graph_id": "beta_chemistry",
                    "status": "fail",
                    "fail_count": 2,
                    "warn_count": 1,
                    "info_count": 1
                }
            ],
            "findings": [
                {
                    "code": "dangling_edge",
                    "severity": "fail",
                    "graph_id": "beta_chemistry",
                    "target_id": "e1",
                    "record_type": "edge",
                    "origin_file": "graphs/beta_chemistry.jsonl",
                    "origin_line": 12,
                    "message": "Edge e1 references missing dst node 'n99'",
                    "details": {}
                },
                {
                    "code": "dangling_edge",
                    "severity": "error",
                    "graph_id": "beta_chemistry",
                    "target_id": "e2",
                    "record_type": "edge",
                    "origin_file": null,
                    "origin_line": 0,
                    "message": "Edge e2 references missing src node 'n0'",
                    "details": {}
                },
                {
                    "code": "orphan_node",
                    "severity": "warn",
                    "graph_id": "beta_chemistry",
                    "target_id": "n5",
                    "record_type": "node",
                    "origin_file": "graphs/beta_chemistry.jsonl",
                    "origin_line": 5,
                    "message": "Orphan node n5 has 0 incident edges",
                    "details": {}
                },
                {
                    "code": "index_drift",
                    "severity": "info",
                    "graph_id": "beta_chemistry",
                    "target_id": "_meta",
                    "record_type": "_meta",
                    "origin_file": "graphs/beta_chemistry.jsonl",
                    "origin_line": 1,
                    "message": "index.json drift for beta_chemistry",
                    "details": {}
                }
            ]
        })
    }

    fn sample_slug_report() -> Value {
        json!({
            "summary": {
                "graph_id": "alpha_pipeline",
                "mode": "folded",
                "status": "warn",
                "fail_count": 0,
                "warn_count": 2,
                "info_count": 0,
                "total_findings": 2
            },
            "findings": [
                {
                    "code": "orphan_node",
                    "severity": "warning",
                    "graph_id": "alpha_pipeline",
                    "target_id": "n1",
                    "record_type": "node",
                    "origin_file": "graphs/alpha_pipeline.jsonl",
                    "origin_line": 3,
                    "message": "Orphan node n1 has 0 incident edges",
                    "details": {}
                }
            ]
        })
    }

    #[test]
    fn counts_and_should_fail() {
        let multi = sample_multi_report();
        assert_eq!(count_failures(&multi, false), 2);
        assert_eq!(count_warnings(&multi, false), 1);
        assert!(!should_fail(&multi, false, FailOn::Error, false));
        assert!(should_fail(&multi, false, FailOn::Error, true));
        assert!(should_fail(&multi, false, FailOn::Warning, true));

        let slug = sample_slug_report();
        assert_eq!(count_failures(&slug, true), 0);
        assert_eq!(count_warnings(&slug, true), 2);
        assert!(!should_fail(&slug, true, FailOn::Error, true));
        assert!(should_fail(&slug, true, FailOn::Warning, true));
    }

    #[test]
    fn sarif_schema_and_deduped_rules() {
        let report = sample_multi_report();
        let sarif = to_sarif(&report, false);
        assert_eq!(
            sarif["$schema"],
            "https://json.schemastore.org/sarif-2.1.0.json"
        );
        assert_eq!(sarif["version"], "2.1.0");
        let driver = &sarif["runs"][0]["tool"]["driver"];
        assert_eq!(driver["name"], "knowgraph-rs");
        assert_eq!(driver["version"], crate::VERSION);
        assert_eq!(
            driver["informationUri"],
            "https://github.com/sadatian/llm-knowgraph"
        );

        let rules = driver["rules"].as_array().unwrap();
        // dangling_edge appears twice in findings but must be deduplicated in rules.
        assert_eq!(rules.len(), 3);

        let results = sarif["runs"][0]["results"].as_array().unwrap();
        assert_eq!(results.len(), 4);
        assert_eq!(results[0]["ruleId"], "dangling_edge");
        assert_eq!(results[0]["level"], "error");
        assert_eq!(
            results[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "graphs/beta_chemistry.jsonl"
        );
        assert_eq!(
            results[0]["locations"][0]["physicalLocation"]["region"]["startLine"],
            12
        );

        // When origin_file is null and origin_line is 0, fallback URI is graph_id and omit region.
        assert_eq!(results[1]["level"], "error");
        assert_eq!(
            results[1]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "beta_chemistry"
        );
        assert!(results[1]["locations"][0]["physicalLocation"]
            .get("region")
            .is_none());

        assert_eq!(results[2]["level"], "warning");
        assert_eq!(results[3]["level"], "note");
    }

    #[test]
    fn text_and_format_dispatch() {
        let report = sample_multi_report();
        let text = format_audit_report(&report, AuditFormat::Text, false);
        assert!(text.contains("Audit [FAIL] mode=folded errors=2 warnings=1 info=1"));
        assert!(text.contains("beta_chemistry: FAIL"));
        assert!(text.contains("[ERROR] dangling_edge (graphs/beta_chemistry.jsonl:12) [e1]"));
        assert!(text.contains("[WARN] orphan_node (graphs/beta_chemistry.jsonl:5) [n5]"));
        assert!(text.contains("[INFO] index_drift (graphs/beta_chemistry.jsonl:1) [_meta]"));

        let missing = json!({ "summary": null, "findings": [] });
        assert!(to_text(&missing, true).contains("not found"));

        let json_out = format_audit_report(&report, AuditFormat::Json, false);
        let parsed: Value = serde_json::from_str(&json_out).unwrap();
        assert_eq!(parsed["fail_count"], 2);

        let sarif_out = format_audit_report(&report, AuditFormat::Sarif, false);
        let sarif_parsed: Value = serde_json::from_str(&sarif_out).unwrap();
        assert_eq!(sarif_parsed["version"], "2.1.0");
    }
}
