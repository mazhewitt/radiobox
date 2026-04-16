## Why

Phase 2b of Radiobox builds the Rust orchestrator — the brain that decides how to fulfil a content request and talks to the right backend. Phase 2a delivered the vm-service (browser control), but there's nothing to call it yet. Without the orchestrator, all three content tiers are isolated: RSS feeds exist but nothing fetches them, the BBC API is there but nothing queries it, and the vm-service is running but nothing tells it what to play.

The phase gate is: `radiobox play radio4` → orchestrator selects a tier → content plays in the VM.

## What Changes

- New Cargo workspace at the repo root with two crates: `radiobox-orchestrator` (binary) and `radiobox-common` (library)
- Tier 1 client: fetch BBC podcast RSS feeds, parse to episode list, resolve MP3/AAC URLs
- Tier 2 client: query RMS/MediaSelector APIs via SOCKS5 proxy (SSH tunnel through VM's VPN) to resolve live radio and on-demand HLS stream URLs
- Tier 3 client: HTTP calls to the vm-service for browser-automated playback
- CLI interface for testing: `radiobox play radio4`, `radiobox play podcast in-our-time`
- Station and programme ID mappings (BBC station names → IDs, known podcast slugs → programme IDs)

## Capabilities

### New Capabilities

- `live-radio`: Resolve and play BBC live radio stations via Tier 2 API or Tier 3 browser fallback
- `podcasts`: Resolve and play BBC podcasts via Tier 1 RSS or Tier 3 browser fallback
- `content-resolution`: Tier selection logic — try the simplest tier first, fall back on failure

### Modified Capabilities

(none)

## Impact

- **New directories**: `crates/radiobox-orchestrator/`, `crates/radiobox-common/`
- **New file**: `Cargo.toml` workspace root
- **Deployment target**: Mac Studio (development on laptop, deployment later)
- **Network**: Tier 2 requires SSH SOCKS5 proxy to VM for UK IP; Tier 3 calls vm-service over LAN
- **Dependencies**: Rust (axum not yet needed), reqwest (with socks feature), tokio, serde, clap, quick-xml or feed-rs for RSS parsing
- **Phase**: 2b — parallel track to the completed 2a (vm-service)
- **Content tiers**: Implements all three tiers. Tier 1 and Tier 2 are self-contained in Rust; Tier 3 delegates to the existing vm-service.
