## 1. Cargo workspace scaffolding (laptop)

- [x] 1.1 Create `Cargo.toml` workspace root with members `crates/radiobox-orchestrator` and `crates/radiobox-common`
- [x] 1.2 Scaffold `radiobox-common` library crate with `lib.rs` — station mappings, podcast mappings, content type enum, error types
- [x] 1.3 Scaffold `radiobox-orchestrator` binary crate with `main.rs` — clap CLI with `play` subcommand
- [x] 1.4 Add shared dependencies: reqwest (with socks + json features), tokio, serde, anyhow
- [x] 1.5 Add `.env.example` with `VM_SERVICE_URL`, `SOCKS_PROXY`, `VM_SSH` placeholders
- [x] 1.6 Verify `cargo build` succeeds and `radiobox --help` prints usage

## 2. Station and programme mappings (laptop)

- [x] 2.1 Implement station name resolution in `radiobox-common` — map aliases to BBC station IDs (case-insensitive)
- [x] 2.2 Implement podcast name resolution — map known podcast names/aliases to programme IDs
- [x] 2.3 Add unit tests for name resolution (exact match, alias, case-insensitive, unknown name)

## 3. Tier 1: RSS podcast client (laptop)

- [x] 3.1 Add feed-rs dependency to `radiobox-orchestrator`
- [x] 3.2 Implement RSS fetch and parse — given a programme ID, fetch the RSS feed URL, extract latest episode audio URL
- [x] 3.3 Test with a known podcast (e.g. In Our Time `b006qykl`) — verify it resolves to an MP3/AAC URL
- [x] 3.4 Handle error cases: 404 (no RSS feed), empty feed, no audio enclosure

## 4. Tier 2: BBC API client (laptop, requires SSH tunnel + VPN)

- [x] 4.1 Implement SOCKS5-proxied reqwest client — build client with proxy from `SOCKS_PROXY` env var
- [x] 4.2 Implement MediaSelector API call — given a station ID, resolve to HLS stream URL via `open.live.bbc.co.uk/mediaselector/6/...`
- [x] 4.3 Add BBC Sounds Android user agent spoofing to the proxied client
- [x] 4.4 Test with `bbc_radio_fourfm` — verify HLS URL is returned (requires SSH tunnel + VPN running)
- [x] 4.5 Handle error cases: proxy unreachable (clear error message), geo-block, API error responses

## 5. Tier 3: vm-service client (laptop, requires vm-service running)

- [x] 5.1 Implement HTTP client for vm-service — base URL from `VM_SERVICE_URL` env var
- [x] 5.2 Implement `navigate_and_play` — POST `/navigate` to a BBC Sounds live URL, then POST `/action` to click play
- [x] 5.3 Implement `search` — POST `/search` with a query, return results
- [x] 5.4 Implement `status` check — GET `/status` to verify vm-service is reachable before attempting Tier 3
- [x] 5.5 Test against the running vm-service — navigate to Radio 4 and trigger play

## 6. Tier selection and CLI wiring (laptop)

- [x] 6.1 Implement tier selection logic — given content type, return ordered list of tiers to try
- [x] 6.2 Implement fallback loop — try each tier, distinguish retriable vs terminal failures, log tier transitions
- [x] 6.3 Wire `radiobox play radio4` → Tier 2 → Tier 3 fallback → playback in VM
- [x] 6.4 Wire `radiobox play podcast in-our-time` → Tier 1 → Tier 3 fallback → playback in VM
- [x] 6.5 Implement `radiobox status` — check vm-service health and SOCKS proxy reachability

## 7. Playback trigger (laptop + vm)

- [x] 7.1 Implement mpv-over-SSH for Tier 1/2 resolved URLs — `ssh $VM_SSH mpv <url>` as a subprocess
- [x] 7.2 Handle mpv launch errors (SSH not reachable, mpv not installed)
- [x] 7.3 End-to-end test: `radiobox play radio4` → audio plays in VM (phase gate)

## 8. Integration test ladder (laptop → vm)

- [x] 8.1 Level 0: vm-service reachable, browser ready, navigate, snapshot, click play
- [x] 8.2 Level 1: MediaSelector API via browser fetch, HLS stream extraction, multi-station, cookie requirement
- [x] 8.3 Level 2: Tier 1 RSS (In Our Time), Tier 2 via browser proxy, Tier 3 navigate+play, search
- [x] 8.4 Level 3: CLI help, unknown station error, status command, podcast RSS resolution

## 9. VM hardening (vm)

- [x] 9.1 Switch from Playwright's bundled Chromium to system Chromium (bot detection fix)
- [x] 9.2 Add Xvfb for headed browser mode without display
- [x] 9.3 Update systemd service to use xvfb-run
- [x] 9.4 Document VM requirements in deploy/vm/VM-REQUIREMENTS.md
