#![allow(dead_code, unused_imports, unused_macros)]

use reqwest::Client;
use std::time::Duration;

pub fn vm_service_url() -> String {
    std::env::var("VM_SERVICE_URL").unwrap_or_else(|_| "http://linux:3000".to_string())
}

pub fn socks_proxy() -> Option<String> {
    std::env::var("SOCKS_PROXY").ok()
}

pub fn vm_ssh() -> Option<String> {
    std::env::var("VM_SSH").ok()
}

pub fn vm_client() -> Client {
    Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .expect("failed to build HTTP client")
}

/// Returns true if integration infra appears to be configured.
/// Call `skip_if_no_infra!()` at the top of each test.
pub fn has_infra() -> bool {
    std::env::var("RADIOBOX_ORCHESTRATOR_URL").is_ok() || std::env::var("VM_SERVICE_URL").is_ok()
}

/// Skip the current test if integration infra is not available.
macro_rules! skip_if_no_infra {
    () => {
        if !common::has_infra() {
            eprintln!(
                "SKIPPED (set RADIOBOX_ORCHESTRATOR_URL or VM_SERVICE_URL to enable integration tests)"
            );
            return;
        }
    };
}
pub(crate) use skip_if_no_infra;
