## 1. Confirm the codec gap via live VM diagnostics

- [x] 1.1 Connect to the VM (VPN on) and use vm-service `/evaluate` to collect: browser UA string, `document.createElement('video').canPlayType('audio/mp4; codecs="mp4a.40.2"')`, `canPlayType('application/vnd.apple.mpegurl')`, and `navigator.mediaCapabilities.decodingInfo(...)` for AAC audio — to confirm system Chromium lacks proprietary codec support.
- [x] 1.2 Navigate to a BBC Sounds live page via `/navigate` and evaluate the shadow-DOM `<video>` element's `readyState`, `networkState`, `error`, and `src` — to confirm the failure matches the expected codec-gap symptoms (`readyState: 0`, `networkState: 3`).

## 2. Evaluate candidate runtimes

- [x] 2.1 Check whether Google Chrome is available for Debian ARM64 (`apt-cache search google-chrome` or download availability) and whether `chromium-codecs-ffmpeg-extra` is available for the VM's Debian version — to determine which candidate runtimes are viable on the vm target.
- [x] 2.2 If a candidate is installable, install it on the VM and repeat the codec probes from 1.1 and 1.2 against the candidate runtime — to confirm it resolves the playback failure.

## 3. Record the runtime decision

- [x] 3.1 Capture the runtime decision (which browser/package, deployment recipe, and rationale) in this change's design artifacts. The decision must address both constraints: codec support AND bot-detection avoidance.
- [x] 3.2 Update `deploy/vm/VM-REQUIREMENTS.md` with the chosen runtime's install steps and the rationale for the change from system Chromium.
- [x] 3.3 Update the delta specs for `browser-control` and `live-radio` to reflect the explicit runtime dependency.