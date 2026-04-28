//! Integration tests for the Radiobox orchestrator.
//!
//! These tests require live infrastructure:
//! - VM running with resolver on RESOLVER_URL (default http://linux:3000)
//! - VPN active in the VM (UK IP)
//! - SSH SOCKS tunnel for Tier 2 tests: ssh -D 1080 -N user@vm
//!
//! Run with:
//!   RESOLVER_URL=http://linux:3000 SOCKS_PROXY=socks5h://127.0.0.1:1080 \
//!     cargo test --test integration -- --nocapture --test-threads=1
//!
//! Skipped automatically when RESOLVER_URL is not set (plain `cargo test`).

mod level0_resolver;
mod level3_cli;
