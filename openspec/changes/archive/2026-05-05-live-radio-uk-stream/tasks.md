## 1. Switch deterministic Tier 2 URL pattern to UK Akamai

- [x] 1.1 [vm] Change the `LIVE_HLS_BASE_URL` default constant in [resolver/src/tiers/tier2MediaSelector.ts](resolver/src/tiers/tier2MediaSelector.ts) from `.../hls/nonuk/pc_hd_abr_v2/cfs` to `.../hls/uk/pc_hd_abr_v2/aks`. Keep the `RADIOBOX_LIVE_HLS_BASE_URL` and `RADIOBOX_LIVE_DASH_BASE_URL` env overrides intact so an operator can still target the WW feed for regression testing without changing code.
- [x] 1.2 [vm] Invert the supplier preference in `pickLiveStreamUrl` so Akamai is preferred over Cloudfront when MediaSelector returns multiple connections. Akamai becomes the canonical UK supplier; Cloudfront WW remains a tied-second-choice for clients without UK eligibility.
- [x] 1.3 [vm] Rewrite the comment block at the top of `tier2MediaSelector.ts` to record the corrected understanding: the segment 403s on `hls/uk/.../aks` are caused by IP ineligibility (`X-Ip_is_uk_combined: "no"`), not by a missing Bearer JWT. Cross-reference [memory: project_nordvpn_bbc_block.md] without naming the memory path (since memory is operator-side, not in repo).
- [x] 1.4 [vm] Update the unit tests in [resolver/tests/unit/](resolver/tests/unit/) that exercise `deterministicLiveDashUrl` and `pickLiveStreamUrl` to assert the UK pattern. Existing assertions referencing `nonuk` need migrating, not preserving — there is no deployed consumer of the old default.

## 2. Verifier-side assertions

- [x] 2.1 [vm] Tighten Probe R2 in [deploy/satellite/verify.sh](deploy/satellite/verify.sh) so it asserts the resolver-returned `stream_url` matches the regex `hls/uk/.+/aks/<stationid>\.m3u8` rather than the looser "deterministic HLS" check. Failure message names the observed URL so a regression to WW or to bbc.com is debuggable without log-diving.
- [x] 2.2 [vm] Add Probe R3 that fetches the master manifest, follows its child manifest, and HEAD's the first segment from inside the bbc netns, asserting all three return 200. Captures the silent-failure mode where the resolver returns a "valid-looking" URL but Akamai is denying segments.

## 3. Capability spec update

- [x] 3.1 Update the `live-radio` capability spec ([openspec/specs/live-radio/spec.md](openspec/specs/live-radio/spec.md)) to make the UK Akamai variant explicit in the Tier 2 happy-path scenario. Add a new scenario asserting that rights-restricted slots (Radio 1 chart, 5 Live cricket) play instead of being silenced on the WW feed.

## 4. Live integration verification

- [x] 4.1 [vm] Add an integration test in [resolver/tests/integration/](resolver/tests/integration/) that resolves `bbc_radio_one` and `bbc_radio_five_live` and asserts both `stream_url` values contain `/hls/uk/` and `/aks/`. Skip outside `RADIOBOX_LIVE_INTEGRATION=1` to keep CI hermetic.
- [x] 4.2 [vm] Run `make test-all` and confirm full green: 18/18 integration tests, 50/50 verify probes including the new R2-tightened and R3-segment-fetch assertions.
- [x] 4.3 [vm] Manual listen check: orchestrator → resolver `/play live_radio bbc_radio_one` during a UK-only window (chart show or a 5 Live cricket session) and confirm UK content audibly plays, not the WW substitute. Note the timestamp and station in the change archive notes.

## 5. Documentation and memory

- [x] 5.1 Update [openspec/specs/live-radio/spec.md](openspec/specs/live-radio/spec.md) per task 3.1 above (this is the ARCHIVED spec, after `openspec archive` is run; the change-local delta is in `specs/live-radio/spec.md` of this change directory).
- [x] 5.2 [operator] Update the `project_nordvpn_bbc_block.md` operator memory with a note that the resolver's deterministic URL is now `/hls/uk/.../aks` and that a future Probe-A regression will surface as live-radio segment 403s rather than silent international substitution.
