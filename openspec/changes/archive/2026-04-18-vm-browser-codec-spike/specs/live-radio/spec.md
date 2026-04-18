## ADDED Requirements

### Requirement: Tier 3 browser fallback depends on a validated codec-capable runtime
The live-radio capability SHALL treat Tier 3 browser fallback as dependent on the VM browser runtime named in `deploy/vm/VM-REQUIREMENTS.md` (Debian `chromium` at `/usr/bin/chromium`), whose BBC live HLS playback (AAC-LC + H.264 decode) has been validated end-to-end.

#### Scenario: Tier 3 fallback assumption is explicit
- **WHEN** Phase 2 live-radio fallback behavior is specified
- **THEN** the capability documentation states that loading a BBC Sounds page behind the UK VPN is necessary but not sufficient — the runtime must also decode BBC HLS streams
- **AND** the supported runtime is named in `deploy/vm/VM-REQUIREMENTS.md` as Debian's `chromium` package (`/usr/bin/chromium`), with install steps

#### Scenario: Runtime validation is evidence-based
- **WHEN** the runtime is validated for Tier 3
- **THEN** navigating to a BBC Sounds live page and triggering the Play button results in the shadow-DOM media element reaching `readyState: 4` (HAVE_ENOUGH_DATA), `error: null`, and advancing `currentTime` — with a `blob:` MSE source attached
- **AND** the same navigation under a non-codec-capable runtime produces `readyState: 0`, `networkState: 3`, `error.code: 4` (MEDIA_ERR_SRC_NOT_SUPPORTED) with a populated UK HLS `currentSrc`

#### Scenario: Runtime validation informs follow-on playback work
- **WHEN** the browser-runtime spike produces a runtime decision
- **THEN** subsequent changes (`vm-browser-runtime-standardization`, `vm-service-playback-action-contract`, `tier3-playback-verification`) use that decision as their baseline assumption
- **AND** they do not need to re-scope the browser/codec question unless the runtime changes again