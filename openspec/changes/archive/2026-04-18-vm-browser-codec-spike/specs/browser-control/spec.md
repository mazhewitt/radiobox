## ADDED Requirements

### Requirement: Browser runtime diagnostics are evidence-based
The browser-control capability SHALL support Phase 2 diagnostics that confirm the VM browser runtime's codec support via live probes, not repo-level assumptions alone.

#### Scenario: Diagnose codec support in the deployed runtime
- **WHEN** a developer runs codec-capability checks through the VM service `/evaluate` endpoint
- **THEN** they can collect evidence including: browser identity (UA string), `canPlayType` results for AAC/HLS, `mediaCapabilities.decodingInfo` output, and observed BBC live page media-element state
- **AND** the evidence is gathered from the actual deployed VM browser process, not from configuration review alone

#### Scenario: Diagnose BBC live playback behavior
- **WHEN** a developer navigates to a BBC Sounds live page via `/navigate` and evaluates the shadow-DOM media element
- **THEN** they can observe `readyState`, `networkState`, `error`, and source URL
- **AND** determine whether playback failure is caused by a codec limitation vs. a geo-block, DRM, or network issue

### Requirement: Supported Tier 3 browser runtime is explicit and codec-capable
The browser-control capability SHALL declare the VM browser runtime used for Tier 3 playback by package and binary path, and that runtime SHALL decode BBC HLS streams (AAC-LC and H.264) with a non-automation browser fingerprint.

#### Scenario: Runtime decision is captured for follow-on changes
- **WHEN** the browser-runtime spike completes
- **THEN** `deploy/vm/VM-REQUIREMENTS.md` names the supported runtime as Debian's `chromium` package at `/usr/bin/chromium` on the VM (Debian 13 trixie, aarch64), with install recipe and rationale
- **AND** the runtime's `HTMLMediaElement.canPlayType` reports at least `"probably"` for `audio/mp4; codecs="mp4a.40.2"` and `video/mp4; codecs="avc1.42E01E"`
- **AND** the runtime reports a Chrome-family UA without `HeadlessChrome` and `navigator.webdriver === false`
- **AND** later implementation changes can rely on that runtime as fixed without reopening the codec question