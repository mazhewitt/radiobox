## 1. Resolver — switch on-demand MediaSelector URL shape

- [x] 1.1 In `resolver/src/tiers/tier2MediaSelector.ts`, update `resolveOnDemand` (and any helper that builds the on-demand URL) to call `https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:<vpid>/format/json/cors/1`. Remove the legacy `MEDIA_SELECTOR_BASE_URL` constant if it was for the old `apple-ipad-hls` shape.
- [x] 1.2 Confirm the response shape is unchanged: `media[].connection[].href` continues to drive `pickLiveStreamUrl`/`firstPlayableHlsUrl`. No selector changes expected; if `pickLiveStreamUrl`'s scoring still favours `akamai_nonbidi` + `https` + `hls` it will pick the correct connection from the new response unchanged.
- [x] 1.3 Remove the `selectionunavailable → handleLoginRedirect → retry` branch in `resolver/src/resolveRoute.ts::resolveChosenCandidate` (or wherever it lives). The cookie-refresh retry was a workaround for the legacy shape's auth ceiling; the new shape doesn't need it.
- [x] 1.4 Update or delete the comment block in `tier2MediaSelector.ts` that explained the legacy `apple-ipad-hls`/Bearer-JWT theory. Replace with a short comment naming the `pc/cvid` shape and pointing at this change as the rationale.

## 2. Resolver — RSS-promote-at-merge for Tier 3 brand candidates

- [x] 2.1 In `resolver/src/mergedSearch.ts` (or extracted helper), add a `probeBrandRssFeeds(candidates: Candidate[]): Promise<Candidate[]>` step that runs after the Tier 3 search returns. For each candidate whose `href` matches `/^/sounds/brand/([a-zA-Z0-9]+)$/`, issue a parallel `HEAD https://podcasts.files.bbci.co.uk/<id>.rss` with a 5-second timeout. Promote 200-responding candidates' `source` to `'tier1'`.
- [x] 2.2 The probe runs only for Tier 3 brand candidates whose `programme_id` is NOT already in the Tier 1 leg's results — avoid double-promoting catalog hits (which short-circuit anyway).
- [x] 2.3 Probes are fire-and-forget on failure: a non-200 response (404, timeout, network error) leaves the candidate as `tier3` so the new MediaSelector path serves it. No retries.
- [x] 2.4 Probe count is metered into the `kind: "audio"` log line: add `tier3_brands_probed: <int>` and `tier3_brands_promoted: <int>` fields next to the existing `tier1_count` / `tier3_count` / `merged_count`.

## 3. Resolver — observability for MediaSelector failures

- [x] 3.1 In `resolver/src/tiers/tier2MediaSelector.ts`, when MediaSelector returns a body containing `result: <something>` instead of `media: [...]`, log at `warn` level with structured fields: `mediaset`, `vpid`, `bbc_result` (the BBC `result` value), `request_url`, `duration_ms`.
- [x] 3.2 Propagate the same fields into the `tried` array's reason text on a `tier_exhausted` error response, so the orchestrator's error message and downstream callers can see the cause without spelunking journal logs. Format: `"MediaSelector(mediaset=pc,result=selectionunavailable) for vpid=m002vycq"`.
- [x] 3.3 The orchestrator's voice error TTS should not be regenerated to mention these fields — they're for the operator/log, not the user.

## 4. Resolver — tier1Rss graceful empty-feed handling (housekeeping)

- [x] 4.1 Audit `resolver/src/tiers/tier1Rss.ts` for the case where `<id>.rss` returns 200 but the body has no `<item>` entries (rare but possible for a brand with no current episodes). Return a typed "no items" error rather than throwing; the merged path's RSS-promote step already won't promote on a 404, but a 200-with-empty-feed should not crash the merge.
- [x] 4.2 If the existing behaviour is already graceful, leave a comment confirming the contract; do not refactor unnecessarily.

## 5. Tests — resolver

- [x] 5.1 Unit: assert `resolveOnDemand` builds the URL `https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:<vpid>/format/json/cors/1` for an arbitrary VPID input. No `Authorization` header set; no `Cookie` header set.
- [x] 5.2 Unit: assert the merge step promotes a `/sounds/brand/<id>` Tier 3 candidate whose probe returns 200 (mocked HTTP) to `source: 'tier1'`; assert it does NOT promote `/sounds/play/<id>` or `/sounds/series/<id>` candidates regardless of any RSS response; assert it does NOT issue a probe for a candidate whose `programme_id` is already in the Tier 1 leg.
- [x] 5.3 Unit: assert the failure-log fields (`mediaset`, `vpid`, `bbc_result`, `request_url`) are emitted when MediaSelector returns `selectionunavailable` (mocked HTTP).
- [x] 5.4 Update existing offline tests that pinned the legacy `apple-ipad-hls`/vpid URL — replace with the new shape; remove the `selectionunavailable retry with login` test if its scenario is no longer reachable.
- [x] 5.5 Resolver live integration (`resolver/tests/integration/`): add cases for `{ kind: "audio", name: "PM" }`, `{ name: "today" }`, `{ name: "more or less" }`, `{ name: "the kitchen cabinet" }`. Each must return HTTP 200 with `state: "playing"`. The first three should report `tier: "tier3"` (no RSS); Kitchen Cabinet should report `tier: "tier1"` (RSS-promoted).
- [x] 5.6 Confirm existing live integration cases for "in our time" and "desert island discs" still pass unchanged (catalog short-circuit unaffected).

## 6. Tests — orchestrator (regression + voice eval)

- [x] 6.1 In `crates/radiobox-orchestrator/tests/level4_http_e2e.rs` (or equivalent), add or update fixtures so the resolver-side request shape sent by `play_audio` matches the new resolver expectation (no change needed if the orchestrator's resolver client already only posts `{ kind, name }` to `/play` — verify, don't refactor).
- [x] 6.2 In `crates/radiobox-voice/tests/eval_corpus.rs`, ensure the cases for "play PM", "play today", "play more or less", "play the kitchen cabinet" assert `tool: "play_audio"` with the heard name (no resolver-tier assertion at this layer).

## 7. Deploy + verify on UTM

- [x] 7.1 `make deploy-utm` (resolver gets rebuilt with the new code). Confirm the running container reports the expected new code via `sudo podman exec radiobox-resolver grep -E "pc/cvid|pc_hd_abr_v2" /app/dist/tiers/tier2MediaSelector.js`.
- [x] 7.2 Run the resolver live integration tests against the deployed UTM instance (`RESOLVER_URL=http://127.0.0.1:13002 npm run test:integration:live` with the SSH tunnel up). All four new cases pass; existing cases still pass.
- [ ] 7.3 Voice end-to-end smoke test: from the satellite/desk, say "hey Jarvis, play PM" — audio plays from speakers. Repeat with "play today", "play more or less", "play the kitchen cabinet". Each should reach `[listen] voice intent resolved tool=play_audio` followed by `on-demand ranked: ...` and audible playback.
- [ ] 7.4 Tail orchestrator + resolver logs during 7.3; capture one full request's structured fields to confirm the new mediaset / brand-probe metrics appear as designed.

## 8. Documentation

- [x] 8.1 Update `design/DESIGN.md` Tier 3 row in the "Content tiers" table: replace any remaining mention of `apple-ipad-hls`/`vpid` with `pc/cvid/urn:bbc:pips:pid:`. The "no Bearer JWT" comment can stay; add a sentence noting the spike's finding that the previous theory was wrong.
- [x] 8.2 Update `CATALOG_SLICES.md` to mark the previously-open thread "non-RSS brand playback" as resolved by this change; link the OpenSpec change. The thread sat under Slice 4-adjacent space; if it has its own header, mark shipped.
- [x] 8.3 If the spike's archived design.md needs a small note ("the follow-on `audio-mediaselector-pc-cvid-shape` shipped"), add it. (Archived docs are typically left alone, but a single closing line is fine.)

## 9. Cleanup

- [x] 9.1 Grep for lingering references to `apple-ipad-hls` outside the archived spike and outside this change's design.md; remove/update where they describe live behaviour.
- [x] 9.2 If the resolver's `auth.ts` `loginWithEnvCredentials` flow now has no consumer (because no path needs auth), file a separate change to demote/remove it. Do NOT do that work in this change — it's a session-lifecycle concern (B/C from the explore session) and deserves its own scoping.
