//! Lightweight, lock-free operational metrics with Prometheus text exposition.

use axum::http::HeaderMap;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use subtle::ConstantTimeEq;

pub const PROMETHEUS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

static METRICS: OnceLock<Metrics> = OnceLock::new();

/// Global lock-free metrics singleton.
pub fn global() -> &'static Metrics {
    METRICS.get_or_init(Metrics::new)
}

pub struct Metrics {
    active_tenants: AtomicUsize,
    tenant_evictions_total: AtomicU64,
    compile_duration_us_last: AtomicU64,
    compile_duration_us_sum: AtomicU64,
    compile_count: AtomicU64,
    gdrive_api_requests_total: AtomicU64,
    gdrive_api_errors_total: AtomicU64,
    gdrive_api_rate_limits_total: AtomicU64,
    http_requests_total: AtomicU64,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub const fn new() -> Self {
        Self {
            active_tenants: AtomicUsize::new(0),
            tenant_evictions_total: AtomicU64::new(0),
            compile_duration_us_last: AtomicU64::new(0),
            compile_duration_us_sum: AtomicU64::new(0),
            compile_count: AtomicU64::new(0),
            gdrive_api_requests_total: AtomicU64::new(0),
            gdrive_api_errors_total: AtomicU64::new(0),
            gdrive_api_rate_limits_total: AtomicU64::new(0),
            http_requests_total: AtomicU64::new(0),
        }
    }

    #[inline]
    pub fn set_active_tenants(&self, count: usize) {
        self.active_tenants.store(count, Ordering::Relaxed);
    }

    #[inline]
    pub fn inc_tenant_evictions(&self, n: u64) {
        if n > 0 {
            self.tenant_evictions_total.fetch_add(n, Ordering::Relaxed);
        }
    }

    #[inline]
    pub fn record_compile_duration(&self, duration: Duration) {
        let us = duration.as_micros().min(u64::MAX as u128) as u64;
        self.compile_duration_us_last.store(us, Ordering::Relaxed);
        self.compile_duration_us_sum.fetch_add(us, Ordering::Relaxed);
        self.compile_count.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn inc_gdrive_request(&self) {
        self.gdrive_api_requests_total.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn inc_gdrive_error(&self) {
        self.gdrive_api_errors_total.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn inc_gdrive_rate_limit(&self) {
        self.gdrive_api_rate_limits_total.fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn inc_http_request(&self) {
        self.http_requests_total.fetch_add(1, Ordering::Relaxed);
    }

    /// Snapshot metrics into a concise, privacy-safe JSON object for `/api/v1/health`.
    pub fn summary_json(&self, active_tenants: usize) -> Value {
        self.set_active_tenants(active_tenants);
        let compile_last_ms =
            round_ms(self.compile_duration_us_last.load(Ordering::Relaxed));
        let compile_sum_ms =
            round_ms(self.compile_duration_us_sum.load(Ordering::Relaxed));
        json!({
            "active_tenants": active_tenants,
            "tenant_evictions_total": self.tenant_evictions_total.load(Ordering::Relaxed),
            "compile_duration_ms": compile_last_ms,
            "compile_duration_ms_sum": compile_sum_ms,
            "compile_count": self.compile_count.load(Ordering::Relaxed),
            "gdrive_api_requests_total": self.gdrive_api_requests_total.load(Ordering::Relaxed),
            "gdrive_api_errors_total": self.gdrive_api_errors_total.load(Ordering::Relaxed),
            "gdrive_api_rate_limits_total": self.gdrive_api_rate_limits_total.load(Ordering::Relaxed),
            "http_requests_total": self.http_requests_total.load(Ordering::Relaxed),
            "process_resident_memory_bytes": process_resident_memory_bytes(),
        })
    }

    /// Render all operational metrics in Prometheus text exposition format (v0.0.4).
    /// Contains zero PII, emails, OAuth tokens, tenant keys, or Drive folder IDs.
    pub fn render_prometheus(&self, active_tenants: usize) -> String {
        self.set_active_tenants(active_tenants);
        let evictions = self.tenant_evictions_total.load(Ordering::Relaxed);
        let compile_last_ms =
            self.compile_duration_us_last.load(Ordering::Relaxed) as f64 / 1000.0;
        let compile_sum_ms =
            self.compile_duration_us_sum.load(Ordering::Relaxed) as f64 / 1000.0;
        let compile_count = self.compile_count.load(Ordering::Relaxed);
        let gdrive_req = self.gdrive_api_requests_total.load(Ordering::Relaxed);
        let gdrive_err = self.gdrive_api_errors_total.load(Ordering::Relaxed);
        let gdrive_429 = self.gdrive_api_rate_limits_total.load(Ordering::Relaxed);
        let http_req = self.http_requests_total.load(Ordering::Relaxed);
        let rss_bytes = process_resident_memory_bytes();

        format!(
            "\
# HELP active_tenants Number of active in-memory tenant contexts.
# TYPE active_tenants gauge
active_tenants {active_tenants}
# HELP tenant_evictions_total Total number of tenant contexts evicted by LRU or idle TTL.
# TYPE tenant_evictions_total counter
tenant_evictions_total {evictions}
# HELP compile_duration_ms Duration of the most recent graph compilation in milliseconds.
# TYPE compile_duration_ms gauge
compile_duration_ms {compile_last_ms:.3}
# HELP compile_duration_ms_sum Cumulative duration of graph compilations in milliseconds.
# TYPE compile_duration_ms_sum counter
compile_duration_ms_sum {compile_sum_ms:.3}
# HELP compile_count Total number of completed graph compilations.
# TYPE compile_count counter
compile_count {compile_count}
# HELP gdrive_api_requests_total Total number of Google Drive API HTTP requests issued.
# TYPE gdrive_api_requests_total counter
gdrive_api_requests_total {gdrive_req}
# HELP gdrive_api_errors_total Total number of Google Drive API HTTP and network errors.
# TYPE gdrive_api_errors_total counter
gdrive_api_errors_total {gdrive_err}
# HELP gdrive_api_rate_limits_total Total number of Google Drive API HTTP 429 rate-limit responses.
# TYPE gdrive_api_rate_limits_total counter
gdrive_api_rate_limits_total {gdrive_429}
# HELP http_requests_total Total number of HTTP requests handled by the API router.
# TYPE http_requests_total counter
http_requests_total {http_req}
# HELP process_resident_memory_bytes Resident set size (RSS) of the process in bytes.
# TYPE process_resident_memory_bytes gauge
process_resident_memory_bytes {rss_bytes}
"
        )
    }
}

#[inline]
fn round_ms(us: u64) -> f64 {
    ((us as f64) / 1000.0 * 1000.0).round() / 1000.0
}

/// Parse the `VmRSS:` line (in KiB) from Linux `/proc/self/status` and return bytes.
pub fn parse_proc_status_vm_rss_bytes(status: &str) -> u64 {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let Some(kb_str) = rest.split_whitespace().next() else {
                return 0;
            };
            return kb_str
                .parse::<u64>()
                .unwrap_or(0)
                .saturating_mul(1024);
        }
    }
    0
}

/// Read current process resident set size (RSS) in bytes from `/proc/self/status` (`VmRSS:`) on Linux.
/// Returns `0` on non-Linux platforms or if unreadable.
#[cfg(target_os = "linux")]
pub fn process_resident_memory_bytes() -> u64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    parse_proc_status_vm_rss_bytes(&status)
}

#[cfg(not(target_os = "linux"))]
pub fn process_resident_memory_bytes() -> u64 {
    0
}

/// Check `Authorization: Bearer <token>` against `expected` in constant time.
pub fn verify_metrics_bearer(headers: &HeaderMap, expected: &str) -> bool {
    let auth_hdr = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let mut parts = auth_hdr.split_whitespace();
    let Some(scheme) = parts.next() else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return false;
    }
    let Some(provided) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    !provided.is_empty() && bool::from(provided.as_bytes().ct_eq(expected.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn metrics_prometheus_format_and_counters() {
        let m = Metrics::new();
        m.inc_tenant_evictions(2);
        m.record_compile_duration(Duration::from_micros(12_345));
        m.inc_gdrive_request();
        m.inc_gdrive_error();
        m.inc_gdrive_rate_limit();
        m.inc_http_request();
        m.inc_http_request();

        let text = m.render_prometheus(3);
        assert!(text.contains("active_tenants 3"));
        assert!(text.contains("tenant_evictions_total 2"));
        assert!(text.contains("compile_duration_ms 12.345"));
        assert!(text.contains("compile_duration_ms_sum 12.345"));
        assert!(text.contains("compile_count 1"));
        assert!(text.contains("gdrive_api_requests_total 1"));
        assert!(text.contains("gdrive_api_errors_total 1"));
        assert!(text.contains("gdrive_api_rate_limits_total 1"));
        assert!(text.contains("http_requests_total 2"));
        assert!(text.contains("process_resident_memory_bytes "));
    }

    #[test]
    fn verify_metrics_bearer_constant_time() {
        let mut headers = HeaderMap::new();
        assert!(!verify_metrics_bearer(&headers, "secret-token"));

        headers.insert("authorization", HeaderValue::from_static("Bearer wrong"));
        assert!(!verify_metrics_bearer(&headers, "secret-token"));

        headers.insert(
            "authorization",
            HeaderValue::from_static("Bearer secret-token"),
        );
        assert!(verify_metrics_bearer(&headers, "secret-token"));

        headers.insert(
            "authorization",
            HeaderValue::from_static("bearer secret-token"),
        );
        assert!(verify_metrics_bearer(&headers, "secret-token"));
    }

    #[test]
    fn parse_proc_status_vm_rss_bytes_handles_any_page_size() {
        let sample = "Name:\tknowgraph-rs\nVmPeak:\t  120000 kB\nVmSize:\t  100000 kB\nVmRSS:\t   16384 kB\nThreads:\t4\n";
        assert_eq!(parse_proc_status_vm_rss_bytes(sample), 16_384 * 1024);
        assert_eq!(parse_proc_status_vm_rss_bytes("Name:\tempty\n"), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rss_bytes_positive_on_linux() {
        assert!(process_resident_memory_bytes() > 0);
    }
}
