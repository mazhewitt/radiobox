## Context

Radiobox is in Phase 2, where Tier 3 browser playback on the Linux VM is the fallback path when Tier 2 access is unavailable or insufficient. The vm-service launches system Chromium (`/usr/bin/chromium`) via Playwright from `vm-service/src/browser.ts`, configured with `headless: false` behind Xvfb. This was a deliberate choice: Playwright's bundled Chromium reports `HeadlessChrome` in the UA and sets `navigator.webdriver = true`, causing BBC to flag it as a bot on some stations.

However, 2026-04-18 voice smoke tests revealed that BBC Sounds live radio fails to decode in this runtime. The page loads, geo-checks pass (UK HLS source appears in the shadow-DOM `<video>`), but `readyState: 0` / `networkState: 3` and BBC shows "This content doesn't seem to be working." The most likely cause: Debian's `chromium` package ships without proprietary AAC/H.264 codecs, which BBC HLS requires.

This creates a tension at the heart of the Tier 3 approach:
- **System Chromium** → normal fingerprint, passes bot detection → **no proprietary codecs**
- **Playwright Chromium** → has codecs → **detected as bot** (HeadlessChrome UA, webdriver flag)

The spike resolves this by diagnosing the codec gap with live evidence, evaluating candidate runtimes, and recording a decision.

## Goals / Non-Goals

**Goals:**

- Confirm that the observed playback failure is caused by missing codecs in system Chromium (not a different issue like DRM, content policy, or network).
- Evaluate candidate runtimes that satisfy both constraints: codec support AND bot-detection avoidance.
- Produce a concrete runtime decision for Tier 3 playback that follow-on changes can depend on.
- Update capability docs so Tier 3 browser playback explicitly depends on a validated runtime.

**Non-Goals:**

- Switching the VM service to a new browser runtime in this change (that's `vm-browser-runtime-standardization`).
- Redesigning the `/action` playback contract or Rust Tier 3 client (that's `vm-service-playback-action-contract`).
- Adding VPN keepalive or readiness enforcement (that's `vm-vpn-readiness-contract`).
- Implementing final playback verification after button clicks (that's `tier3-playback-verification`).

## Decisions

### The primary hypothesis is a codec gap in system Chromium

Code inspection confirms:
- `vm-service/src/browser.ts` launches `executablePath: process.env.CHROMIUM_PATH ?? '/usr/bin/chromium'` with `headless: false`.
- `deploy/vm/VM-REQUIREMENTS.md` documents that system Chromium was chosen to avoid bot detection.
- Debian's `chromium` package does not include proprietary AAC/H.264 codecs by default.
- The observed failure (`readyState: 0`, `networkState: 3`) is consistent with a codec decode failure, not a network or geo-block issue.

The spike should confirm this with live diagnostics before committing to a runtime change.

### Candidate runtimes to evaluate

1. **Google Chrome** (`channel: 'chrome'` in Playwright, or `executablePath` pointing to `/usr/bin/google-chrome-stable`): ships with proprietary codecs, has a normal browser fingerprint, and Playwright supports it natively. Requires installing Chrome on the VM.
2. **Chromium + `chromium-codecs-ffmpeg-extra`**: Debian/Ubuntu package that adds proprietary codecs to system Chromium. May not be available on all Debian ARM builds. Needs verification.
3. **Playwright Chromium with fingerprint patching**: Use Playwright's bundled Chromium but override the UA and disable webdriver flag. Fragile — BBC detection may check more signals.

The leading candidate is Google Chrome, which solves both constraints cleanly. The spike should verify this.

### Use the deployed VM service as the source of truth

Diagnostics must run against the actual VM environment via `/evaluate`, not local assumptions. The installed packages, Chromium version, and codec availability may differ from what the repo intends.

### Reuse existing diagnostics before adding new tooling

The first pass should use: `/evaluate` for `canPlayType('audio/mp4; codecs="mp4a.40.2"')`, `navigator.mediaCapabilities.decodingInfo(...)`, browser UA string, and direct BBC live page media element state. No new endpoints or diagnostic tools unless these prove insufficient.

### Treat the spike output as a runtime contract decision

The deliverable is a concrete contract: e.g., "Tier 3 requires Google Chrome on the VM" with a deployment recipe in `VM-REQUIREMENTS.md`. Not an informal TODO comment.

## Risks / Trade-offs

- `[Google Chrome ARM may not be available for Debian ARM]` → Verify availability for aarch64/arm64. If unavailable, `chromium-codecs-ffmpeg-extra` becomes the primary option.
- `[Codec package may not cover all BBC formats]` → Test against actual BBC live pages, not just API probes.
- `[The deployed VM may have drifted from repo assumptions]` → Compare both repo config and live VM state before deciding.
- `[Browser APIs may report support that still fails]` → Treat actual BBC live playback as the deciding evidence when probes and behavior disagree.

## Findings (2026-04-18 live VM diagnostics)

The spike ran against the deployed VM (Debian 13 trixie, aarch64, UK VPN on). Two of the three candidate assumptions in this document turned out to be wrong; the surviving candidate is unambiguous.

### What's actually installed on the VM

- System Chromium: `/usr/bin/chromium` (Debian `chromium` package, version `147.0.7727.55-1~deb13u1`) — a shell wrapper around `/usr/lib/chromium/chromium`.
- Playwright's cache contains two builds of Chromium 147.0.7727.0: `chromium-1217/chrome-linux/chrome` (full) and `chromium_headless_shell-1217/chrome-linux/headless_shell`.
- Firefox ESR 140 is present but out of scope.

### Codec support per binary (direct `canPlayType` probe under xvfb)

| Binary | AAC-LC | H.264 | HLS | `navigator.webdriver` | UA family |
|---|---|---|---|---|---|
| `/usr/bin/chromium` (Debian 147.0.7727.55) | `probably` | `probably` | `maybe` | `false` | `Chrome/147.0.0.0` |
| Playwright full `chromium-1217/chrome` | `""` | `""` | `""` | `false` | `HeadlessChrome/147.0.0.0` |
| Playwright `headless_shell-1217` | `""` | `""` | `""` | `true` | `HeadlessChrome/147.0.7727.0` |

**The design document's assumption that "Playwright Chromium has codecs but gets flagged as a bot" is false on this platform.** Current Playwright builds for Linux arm64 ship without proprietary codecs *and* with a detectable fingerprint. Debian's system Chromium for arm64, by contrast, ships with AAC/H.264/HLS *and* has a normal Chrome fingerprint. The "tension" described above collapses: one candidate satisfies both constraints.

### End-to-end BBC Sounds live verification

With the service freshly launched against `/usr/bin/chromium`, navigating to `https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm` and clicking the Play button produced:

- `readyState: 4` (HAVE_ENOUGH_DATA)
- `networkState: 2` (NETWORK_LOADING)
- `error: null`
- `currentSrc: blob:https://www.bbc.co.uk/...` (MSE source buffer attached)
- `paused: false`, `currentTime` advancing

Under the broken runtime (Playwright headless_shell), the same page produced `readyState: 0`, `networkState: 3`, and `error.code: 4` (MEDIA_ERR_SRC_NOT_SUPPORTED) with a populated `currentSrc` pointing at the UK HLS manifest — the textbook codec-decode-failure signature, ruling out geo-block, DRM, or network causes.

### Google Chrome availability

`https://dl.google.com/linux/direct/google-chrome-stable_current_arm64.deb` → HTTP 404. Google does not ship Chrome for Linux arm64. The amd64 build is available but irrelevant on this target. `chromium-codecs-ffmpeg-extra` is not in Debian's arm64 repositories (it is an Ubuntu package and is not needed anyway, since Debian's `chromium` already bundles the codecs we need).

### A deployment quirk surfaced by the spike

During the diagnostic session, an old vm-service process (node + Playwright headless_shell) remained alive after an earlier deploy/restart cycle and continued to hold ports 3000 and 9222. The currently-running systemd unit's fresh launch of `/usr/bin/chromium` failed to bind port 9222 (`Address already in use`) and timed out, leaving the orphan to serve requests. This is how a codec-capable runtime gets silently replaced by a codec-less one in production-looking conditions.

This is not a codec issue and does not change the runtime decision, but it is a real reliability gap that the follow-on change (`vm-browser-runtime-standardization`) needs to address: process-cleanup discipline on stop/restart and refusal to fall back when `executablePath` can't launch.

## Decision

**Tier 3 browser playback on the VM uses Debian 13 (trixie) system Chromium: package `chromium`, binary `/usr/bin/chromium`, on aarch64.**

Why this satisfies both constraints:

- Codec support: AAC-LC (`mp4a.40.2`), H.264 (`avc1.42E01E`), and HLS all report supported via `HTMLMediaElement.canPlayType`, and BBC Sounds live radio decodes end-to-end.
- Bot-detection avoidance: UA is `Chrome/147.x` (no `HeadlessChrome`), `navigator.webdriver` is `false`, headed operation via Xvfb, `--disable-blink-features=AutomationControlled` for defence-in-depth.
- Availability: the package is in `trixie-security` and tracks security updates without extra repos.
- Architecture: Google Chrome for Linux arm64 does not exist; system Chromium is the only native option on this VM.

Install recipe (already present, will be clarified in `deploy/vm/VM-REQUIREMENTS.md`):

```
sudo apt-get update
sudo apt-get install -y chromium
# Binary: /usr/bin/chromium   Version: 147.0.7727.55-1~deb13u1 or later
```

Follow-on changes (`vm-browser-runtime-standardization`, etc.) can treat this runtime as fixed and should not reopen the codec question unless the Debian package's codec coverage changes.