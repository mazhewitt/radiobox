## 1. Confirm the gap on UTM (precondition for the spike)

- [x] 1.1 Reproduce the failing case directly against the deployed orchestrator: `POST /mcp/tools/play_audio { name: "PM", heard_text: "play PM" }` → confirm response is `error.kind: "resolve_failed"` with `selectionunavailable` in the message; capture the chosen `programme_id` from orchestrator log (`rank_path=llm_ranked` line). This is the baseline the spike is improving on.
- [x] 1.2 Confirm that `https://podcasts.files.bbci.co.uk/<chosen_pid>.rss` returns 404 (verifies the no-RSS half of the problem; option A is genuinely insufficient).

## 2. Probe 1 — discover the JS auth surface

- [x] 2.1 With the UTM resolver's browser already navigated to a logged-in BBC Sounds page, `POST /evaluate` with a script that returns `{ localKeys, sessionKeys, cookieLen, localValues, sessionValues }` (truncated to ~80 chars per value to avoid logging entire tokens). Capture the raw response in design.md under "Probe 1 results".
- [x] 2.2 Identify token candidates: any key whose name contains `token`, `auth`, `bearer`, `idcta`, `id_token`; any value matching JWT shape (`/^eyJ[\w-]+\.[\w-]+\.[\w-]+$/`); any value > 100 chars that looks structured. Record the candidate set in design.md.

## 3. Probe 2 — capture the wire-level auth header BBC's player sends

- [x] 3.1 `POST /evaluate` to install a `window.fetch` monkey-patch that records calls whose URL contains `mediaselector` along with the request `headers` object. Have it accumulate to a `window.__msCalls = []` array (visible to subsequent `/evaluate` calls).
- [x] 3.2 `POST /navigate { url: "https://www.bbc.co.uk/sounds/play/<latest-PM-episode-vpid>" }` (find the latest VPID by navigating to `/sounds/brand/b006qskw` first and reading the first episode link). Wait for the page to start playback (or be visibly loading).
- [x] 3.3 `POST /evaluate` returning `window.__msCalls`. Record in design.md: which Authorization-style header(s) the player sent; whether there's also a non-Authorization custom header (e.g. `X-Authentication-Provider`, `X-Forwarded-For`); whether cookies were sent (Playwright's automatic cookie attachment).

## 4. Probe 3 — replay MediaSelector outside the browser

- [x] 4.1 SSH into UTM. From inside the `bbc` netns, `curl` MediaSelector for the same VPID used in 3.2, with the discovered `Authorization` header (or whatever probe 2 surfaced) and **no cookies**: `sudo ip netns exec bbc curl -sS -H "Authorization: Bearer <token>" "https://open.live.bbc.co.uk/mediaselector/6/select/version/2.0/mediaset/apple-ipad-hls/vpid/<vpid>/format/json/cors/1"`. Record the response in design.md.
- [x] 4.2 If the response is `selectionunavailable` or 4xx, retry with alternative mediasets that historically have lower auth requirements (`audio-nondrm-download`, `audio-syndication-dash`). Record which mediasets BBC is willing to serve for the test VPID. This may surface an unauthenticated path that collapses the whole problem. **— Side-quest hit. The `pc/cvid/urn:bbc:pips:pid:` shape (which the BBC web player itself uses) returns HTTP 200 anonymously with signed URLs.**
- [x] 4.3 If any combination returns a successful response, extract the first `media[].connection[].href` HLS URL and record it in design.md.

## 5. Probe 4 — mpv-without-cookies validation

- [x] 5.1 Take the manifest URL from 4.3. From the laptop (root netns, no auth context), run `mpv --no-config --really-quiet --length=5 "<url>"`. Record exit code and any stderr in design.md. **— Laptop fetch is HTTP 403 (Akamai geofence to UK), so the test was repeated inside the resolver container which is in the `bbc` netns; mpv there detected HLS, picked the 320 kbps AAC variant, and played to end without cookies or headers.**
- [x] 5.2 If 5.1 fails, also try with `curl --range 0-1024 "<url>"` (manifest fetch only, no segments) to determine whether the manifest itself is auth-gated or just the segments. This narrows whether the failure is "URL not signed" (cookies needed) vs "URL signature wrong format" (a different bug). **— Skipped: 5.1 succeeded inside the resolver container, no failure to narrow.**

## 6. Decide and document

- [x] 6.1 Walk the decision tree in design.md against probe outcomes; record which gate (1, 2, or 3) was the deciding signal. **— None of the original gates was deciding; the side-quest in probe 4.2 surfaced an unauthenticated mediaset shape (`pc/cvid/urn:bbc:pips:pid:`) that collapses the whole question.**
- [x] 6.2 Pick option B (browser-playback fallback) or option C (header-auth MediaSelector). Record the rationale and the specific evidence supporting it. **— Picked option D ("right MediaSelector shape, anonymously"), distinct from B and C. Rationale and evidence in design.md "Decision" section.**
- [x] 6.3 Update the `content-resolution` delta spec in this change with the chosen rule (a new scenario under "Tier ordering by content type" describing how brand candidates with no RSS get played). **— Added requirement "Resolver MediaSelector shape for on-demand audio is the pc/cvid form" with three scenarios (call shape, mpv plays without cookies, geo gating via netns).**
- [x] 6.4 File a follow-on OpenSpec change name (in design.md) for the implementation. **— Named `audio-mediaselector-pc-cvid-shape` in design.md "What the follow-on change does" section.**

## 7. Bonus: capture data the spike's outcome doesn't change

- [x] 7.1 Regardless of B or C, the RSS-promote-at-merge step (option A) is a clear win for the half of brands that have feeds. Add a note in design.md explicitly tagging it as a "ship in the same follow-on change" item; the spike's outcome doesn't gate it. **— Captured under "Bonus: option A still ships in the same follow-on" in design.md.**
- [x] 7.2 Capture whatever observability gap the spike surfaced (e.g. orchestrator log doesn't show MediaSelector failure reason today; or resolver's `tried` array elides which mediaset was attempted). Mention in design.md so the follow-on includes the missing log fields. **— Captured under "Observability gaps surfaced" in design.md: missing mediaset in failure log; `/health` reporting authenticated-by-file-existence; orchestrator error message obscures cause.**
