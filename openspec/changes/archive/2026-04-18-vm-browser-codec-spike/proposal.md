## Why

Phase 2 Tier 3 playback is blocked: BBC Sounds live radio passes geo-checks in the VM but fails to decode. Code inspection shows the vm-service launches system Chromium (`/usr/bin/chromium`) because Playwright's bundled Chromium gets flagged as a bot (HeadlessChrome UA, `navigator.webdriver = true`). But Debian's system Chromium ships without proprietary AAC/H.264 codecs — exactly what BBC HLS requires.

Observed evidence (2026-04-18 voice smoke tests):
- Shadow-DOM `<video>` loads a UK HLS source — geo-check passes.
- `readyState: 0` (HAVE_NOTHING), `networkState: 3` (NO_SOURCE) — decode fails.
- BBC shows "This content doesn't seem to be working."

This spike confirms the codec limitation via live diagnostics, evaluates the available options (Google Chrome, codec packages, Playwright channel override), and records a runtime decision so follow-on changes can implement against a stable target.

## What Changes

- Confirm the codec limitation by probing the deployed VM browser via `/evaluate` (canPlayType, mediaCapabilities, BBC live page media state).
- Evaluate candidate runtimes: Google Chrome (`channel: 'chrome'`), Chromium + chromium-codecs-ffmpeg-extra, or other options.
- Decide and document the supported browser runtime for Tier 3 on the Linux VM.
- Update capability specs so Tier 3 browser fallback explicitly depends on a validated codec-capable runtime.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `browser-control`: make the VM browser runtime choice explicit — the service depends on a codec-capable browser, not just any Chromium-family binary.
- `live-radio`: Tier 3 browser fallback depends on a runtime that can decode BBC live HLS (AAC/H.264), not just load the page behind UK VPN.

## Impact

- **Deployment target**: Linux VM (Debian ARM, UTM on Mac Studio).
- **Content tiers**: Tier 3 directly; Tier 2 fallback planning when Tier 3 is the recovery path.
- **Code and docs**: `vm-service/src/browser.ts` (launch config), `deploy/vm/VM-REQUIREMENTS.md`, OpenSpec capability specs for browser-control and live-radio.
- **Decision output**: a written runtime choice and deployment recipe that later changes (`vm-browser-runtime-standardization`) can implement without reopening the codec question.
- **Known tension**: system Chromium avoids bot detection but lacks codecs; Playwright Chromium has codecs but gets flagged. The spike must find a path that satisfies both constraints.