# Spike: VPID Extraction Reliability

## Objective
Determine whether the `id` extracted from BBC Sounds search result URLs (PID) is sufficient for Tier 2 MediaSelector resolution, or if a second-step VPID extraction is required.

## Observations
- **Search Result URL**: Typically contains a PID (e.g., `m00...`).
- **MediaSelector Requirements**: Often requires a VPID which can differ from the PID found in the URL, especially for episodes within a series or specific versions (e.g., edited vs. original).
- **Page Metadata**: The canonical VPID is embedded in the page source, usually within a `window.__INITIAL_DATA__` or JSON-LD block.
- **Live Radio**: Station IDs (e.g., `bbc_radio_fourfm`) are stable and work directly with MediaSelector, but the deterministic HLS URL approach is even more robust and bypasses MediaSelector's frequent `selectionunavailable` errors.

## Conclusion
- **Decision**: Implement a two-step resolution for on-demand content.
- **Step 1**: Search for the programme and get the URL.
- **Step 2**: Navigate to the URL and extract the explicit `vpid` from the page metadata.
- **Outcome**: The `vm-service` resolver now returns a mandatory `vpid` field, ensuring the orchestrator has the correct identifier for Tier 2 media resolution.

## Evidence
- `resolver.ts` updated to perform navigation and script-based extraction.
- Orchestrator `resolve.rs` updated to fail if `vpid` is missing.
- Integration tests expanded to verify `vpid` presence in success responses.
