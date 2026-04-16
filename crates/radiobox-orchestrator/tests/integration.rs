//! Integration tests for the Radiobox orchestrator.
//!
//! These tests require live infrastructure:
//! - VM running with vm-service on VM_SERVICE_URL (default http://linux:3000)
//! - VPN active in the VM (UK IP)
//! - SSH SOCKS tunnel for Tier 2 tests: ssh -D 1080 -N user@vm
//!
//! Run with:
//!   VM_SERVICE_URL=http://linux:3000 SOCKS_PROXY=socks5h://127.0.0.1:1080 \
//!     cargo test --test integration -- --nocapture --test-threads=1
//!
//! Skipped automatically when VM_SERVICE_URL is not set (plain `cargo test`).

mod level0_vm_service;
mod level1_browser_mediaselector;
mod level2_tier_clients;
mod level3_cli;
