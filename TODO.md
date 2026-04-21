# TODO — journey to a laptop-first daily driver

## Goal

All BBC content (live radio, podcasts, on-demand, BBC Sounds exclusives) playable from the laptop via voice, ending with a wake-word loop. The laptop becomes the dev daily-driver; the Pi satellite (Phase 5) inherits the same shape without rework.

## Status (2026-04-19)

- Phase 2 complete: orchestrator Tier 1/2/3 routing, vm-service playback contract, health/status split, VPN-gated routing. See git history for shipped proposals 1–6.
- Phase 3 voice pipeline live: `radiobox listen sounds/play-radio-4.wav` → Ollama/Gemma → `ResolvedCommand` → resolve → playback (on VM).
- Gap: no audio on the laptop. VM mpv audio is silent-by-default to dev. VM Chromium can't decode BBC HLS ([old codec bug](#deferred)) — so Tier 3 in-browser playback is broken anyway.

## Architectural direction

End state is **Pi-as-single-box**: one device hosts mic, speaker, wake word, VPN, and stream fetching. The VM retires. VPN routing uses **Linux network namespace isolation** — a dedicated `bbc` netns whose only route is WireGuard; LAN services (control API, SSH, mDNS) stay in root. See [DESIGN.md](DESIGN.md) "Planned end-state" and the VPN-routing row in *Key technical decisions* for the rationale.

Implication for the slices below: slice 4 (retire VM audio path) is load-bearing for the consolidation, not optional; slice 7 (Pi consolidation) is the final step.

## The path

Seven slices. Each is scoped to a single `/apply`.

```
slice 1 ──── laptop plays Tier 1/2 + CI regression test
    ↓
slice 2 ──── Tier 3 on-demand plays on laptop (URL extraction, not browser audio)
    ↓
slice 3 ──── Tier 3 exclusives spike gate (session cookies only if needed)
    ↓
slice 6 ──── Linux VM on laptop: prove netns/systemd/VPN recipe in Debian
    ↓
slice 4 ──── delete VM audio path; codec bug becomes irrelevant
    ↓
slice 5 ──── wake word + mic on laptop → daily driver
    ↓
slice 7 ──── Pi consolidation: apply proven recipe to hardware, retire VM
```

---

### Slice 1: `laptop-playback-e2e`

**What**: lift the hardcoded `ssh VM → mpv` call in [`playback.rs`](crates/radiobox-orchestrator/src/playback.rs) into a selectable target (`LocalMpv` / `VmMpv` / `DryRun`). Add laptop-local mpv invocation. Add CI regression test: golden WAV → intent → resolved URL → dry-run playback assertion.

**Pre-flight spike** (30 seconds, determines proxy strategy):
```bash
URL=$(cargo run -- play radio4 | grep Stream | awk '{print $2}')
curl -sI "$URL" | head -1
# 200 → LocalMpv hits direct URL
# 403 → LocalMpv routes through existing SOCKS proxy (mpv --http-proxy=…)
```

**Spike findings (2026-04-20):**

*Tier 1 fallback URL:*
- Pattern `https://stream.live.vc.bbcmedia.co.uk/bbc_radio_fourfm` returns **400 Bad Request** from the laptop. The template was stale and had no working callers, so `fallback_live_stream_url` and its resolve.rs branch were deleted rather than repaired. Live radio is now Tier 2 (mediaSelector) or Tier 3 (browser) only.

*Tier 2 mediaSelector:*
- `https://open.live.bbc.co.uk/mediaselector/.../vpid/bbc_radio_fourfm` (the URL `tier2_api.rs` currently builds, v2.0/mobile-phone-main) returns `selectionunavailable` from both the laptop (via SOCKS+UK VPN) and from inside the vm-service browser (with auth cookies + UK IP). v3.0/pc/cvid form is also `selectionunavailable`.
- So the Tier 2 path is broken upstream of slice 1's playback-target seam, regardless of laptop vs. VM.

*Real live-radio stream URL (extracted from BBC Sounds web player after `/playback/play`):*
- BBC web actually plays MPEG-DASH, not HLS, e.g. `https://as-dash-uk.live.cf.md.bbci.co.uk/pool_55057080/live/uk/bbc_radio_fourfm/bbc_radio_fourfm.isml/dash/bbc_radio_fourfm-audio=320000-{seg}.m4s`.
- HEAD on a current segment from the laptop **direct**: `403 Forbidden` (CloudFront geo-block).
- HEAD on the same segment via **SOCKS over the UK-VPN'd VM**: `200 OK`.
- → The design's `LocalMpv` 403-on-direct-then-`--http-proxy` heuristic is **validated empirically** for real live-radio URLs.

*Knock-on implications for slice 1+:*
- LocalMpv heuristic widened to "any non-2xx/3xx → try proxy if available" — cheap insurance given the 400 finding.
- Tier 1 fallback (`fallback_live_stream_url`) deleted; it had no working URL pattern and no other consumers.
- Tier 2 needs a real fix (likely: drop mediaSelector for live radio, derive a DASH manifest URL from the station ID — same pattern the web player uses). That's slice-2 / slice-3 territory, not slice 1.
- vm-service `/health` route already landed in the recent `vm-health-status-split` commit — the spike was run against a stale deploy.

**Fixtures**: reuse `sounds/*.wav` corpus; pick ~5 for the regression set (one per tier-relevant intent).

**Done when** (revised after spike):
- `PlaybackTarget` seam landed: `LocalMpv` / `VmMpv` / `DryRun` selectable via `RADIOBOX_PLAYBACK_TARGET`.
- Level-4 regression test green and gating CI.
- ~~Audio out of laptop speakers~~ — **re-scoped to slice 2.** The spike revealed Tier 2 mediaSelector returns `selectionunavailable` for live radio and Tier 1 had no working URL, so `LocalMpv` has no URL producer until slice 2 fixes live-radio URL resolution. The seam is still the right seam; it's just dry until slice 2 wires a producer to it.

**Side benefit**: Tier 1 + 2 playback no longer depends on the VM Chromium codec story at all.

---

### Slice 2: `laptop-url-resolution`

**What**: give `LocalMpv` a URL producer. Two related fixes:
1. **Live radio**: replace the currently-broken mediaSelector-for-live-radio path with a DASH manifest URL derived from the station ID (same shape the BBC web player uses — see slice 1 spike findings).
2. **On-demand**: repurpose the Tier 3 browser from *audio player* to *URL resolver* for programmes. Browser navigates the BBC Sounds page, extracts the VPID, orchestrator passes it through a working mediaSelector (or DASH manifest) path.

**Why**: slice 1 landed the `LocalMpv` seam but the producers that feed URLs to it are either broken (Tier 2 live-radio mediaSelector) or wrong shape (Tier 3 browser plays internally). Both need addressing before the laptop can hear *any* BBC audio.

**Scope**:
- Fix or replace live-radio mediaSelector in [`tier2_api.rs`](crates/radiobox-orchestrator/src/tier2_api.rs); likely drop mediaSelector and derive DASH manifest URL from `{station_id}` directly.
- New vm-service endpoint: `GET /resolve/on-demand?query=…` → `{ vpid, title, programme_id }`
- Orchestrator Tier 3 path: browser-resolves-VPID → mediaSelector → HLS URL → LocalMpv
- Keep existing `/playback/*` endpoints for now; slice 4 retires them

**Done when**:
- `RADIOBOX_PLAYBACK_TARGET=local radiobox play radio4` → audio out of laptop speakers.
- `radiobox say "play Desert Island Discs"` plays latest episode on laptop.

---

### Slice 3: `tier3-exclusives-via-session`

**What**: forward BBC ID session cookies from vm-service (`bbc-storage-state.json` via [`auth.ts`](vm-service/src/auth.ts)) to the Tier 2 mediaSelector client so auth-gated exclusives resolve.

**Spike first**: confirm whether BBC Sounds exclusives actually require auth, or whether UK IP alone is enough. Quick test: resolve an exclusive's VPID from a signed-out session and see if mediaSelector returns HLS. If yes, this slice collapses into slice 2 and is dropped.

**Scope (if needed)**:
- vm-service: `GET /auth/session-cookies` → the cookies mediaSelector actually checks (narrow the set; don't ship the whole storage state)
- [`tier2_api.rs`](crates/radiobox-orchestrator/src/tier2_api.rs): accept optional cookies, attach to mediaSelector request
- Config plumbing to fetch cookies lazily on first exclusive resolve

**Done when**: `radiobox say "play <some BBC Sounds exclusive>"` plays on laptop. OR: the spike shows this slice isn't needed and it gets deleted.

---

### Slice 4: `deprecate-vm-audio-playback`

**What**: delete the `ssh VM → mpv` path and the in-browser audio-triggering logic. VM browser is now purely a URL/session resolver.

**Why**: once slices 1–3 land, nothing depends on audio coming out of the VM. Deleting it kills the codec bug as a concern *and* cuts the VM's responsibilities down to "VPN + browser," which is exactly the surface the Pi will inherit in slice 6.

**Scope**:
- Remove `play_via_mpv` from [`playback.rs`](crates/radiobox-orchestrator/src/playback.rs)
- Retire or simplify `/playback/*` in vm-service (audio-state surface area no longer needed)
- Deploy change: stop installing mpv and configuring PulseAudio on the VM
- Update DESIGN.md architecture diagram to reflect laptop-as-audio-sink (current dev) and Pi-as-audio-sink (end state)

**Done when**: single playback target (LocalMpv) for all tiers. VM codec bug formally out of scope.

---

### Slice 5: `laptop-satellite-mode`

**What**: OpenWakeWord + mic capture + continuous loop on the laptop. Turns the collection of pieces into a daily driver.

**Scope**:
- Reuse [`satellite/src/wakeword.py`](satellite/src/wakeword.py) on macOS (Python venv, same OpenWakeWord model)
- Mic capture: pick simplest — `cpal` in Rust, or shell out to `sox`/`ffmpeg`
- Loop: wake detected → record N seconds → feed into `voice_bridge::run(Input::Audio(…))` → LocalMpv plays
- Push-to-talk fallback (keyboard trigger) if wake word proves noisy on the laptop

**Out of scope**: Piper TTS voice responses. The BBC audio *is* the acoustic confirmation — fine for MVP. Add later.

**Done when**: say "Hey Radiobox, play Radio 4" out loud → hear Radio 4. Say "pause" → pauses. Left running as daily driver.

**Becomes**: the reference implementation for slice 6; same code, different host.

---

### Slice 6: `linux-satellite-staging`

**What**: stand up a Debian Linux VM on the laptop and prove the netns/systemd/WireGuard recipe there *before* committing to Pi hardware. Output is a [`deploy/satellite/setup.sh`](deploy/satellite/setup.sh) that runs unchanged on the Pi. Prefer an arm64 VM (Apple Virtualization.framework via UTM/OrbStack) to match the Pi 5's architecture.

**Why**: slices 1 and 5 were macOS-native and skipped network namespaces entirely — macOS has no `ip netns`. Debugging netns + systemd + WireGuard + SOCKS-bridge plumbing for the first time on a fresh Pi, simultaneously with mic/speaker config, is a lot. This slice isolates the infra work from the hardware work so slice 7 can focus on what only hardware can prove.

**Scope**:
- Provision a Debian VM on the laptop; document base steps in `deploy/satellite/provision.md`
- Write [`deploy/satellite/setup.sh`](deploy/satellite/setup.sh): install WireGuard, create `bbc` netns with only `wg0` routable, keep LAN in root netns
- Systemd units for BBC-touching services (mpv, headless Chromium) with `NetworkNamespacePath=/var/run/netns/bbc`
- SOCKS bridge: root-netns listener forwarding into `bbc` netns — replaces today's VM-hosted SOCKS, tested from the laptop host orchestrator
- Integration check: orchestrator on laptop host → staging VM over LAN → UK VPN → HLS stream fetched and decoded by mpv inside the VM

**Out of scope**:
- Physical audio out — the VM's emulated audio device isn't worth fighting; slice 7's real speaker proves this
- Mic capture and wake word — only meaningful on real hardware

**Done when**:
- `ip netns exec bbc curl https://ifconfig.me` returns a UK IP; same command in root netns returns the home IP
- Headless Chromium launched inside `bbc` netns loads a BBC Sounds page
- `mpv --length=5 --ao=null $RADIO4_URL` inside the VM exits 0, with network I/O confirmed as going through the namespace
- `curl --socks5 <vm-ip>:1080 https://ifconfig.me` from the laptop host returns a UK IP
- `deploy/satellite/setup.sh` is idempotent and ready to run on Pi hardware

**Side benefit**: slice 7 becomes "plug in hardware, run the script, debug audio" instead of "debug systemd units at 11pm on a fresh SD card."

---

### Slice 7: `pi-satellite-consolidation`

**What**: take the proven [`deploy/satellite/setup.sh`](deploy/satellite/setup.sh) from slice 6 and apply it to real Pi 5 hardware. One box hosts everything: mic, speaker, wake word, VPN, stream fetch, browser for URL extraction. Mac Studio VM retires.

**Scope**:
- Buy and flash the Pi 5
- Run the slice-6 setup script unchanged; fold any Pi-specific tweaks back into the script
- Port `satellite/src/wakeword.py` + mic capture from the dev-laptop loop (no code change, new deploy target)
- Real audio out: configure ALSA/PulseAudio for the attached speaker/DAC
- Replace the Mac Studio VM's SOCKS proxy role with the Pi's (slice 6's bridge proves the pattern)
- Retire the VM: stop deploying [`vm-service/`](vm-service/), remove VM from deploy docs, archive `deploy/vm/`

**Done when**: from Mac Studio, `radiobox play radio4` → Pi → UK VPN → Radio 4 audio from Pi speaker. No VM. "Hey Radiobox, play Radio 4" spoken at the Pi works end-to-end.

---

## Deferred

- **VM Chromium codec fix** (old TODO item 1) — sidestepped by slice 2's URL extraction; formally retired by slice 4.
- **VM VPN keepalive on boot** (old TODO item 3) — moot once slice 6 retires the VM.
- **Piper TTS voice responses** — deferred; the audio is the feedback for MVP.
- **Multi-room / Snapcast** — if ever needed, the Pi becomes the source and additional satellites become clients. Not on the near-term path.

## Recommended order

1. **Slice 1** — unblocks hearing anything on laptop; establishes the playback-target seam everything else reuses.
2. **Slice 2** — unblocks on-demand (largest content volume).
3. **Slice 3** — run as a spike gate first; if exclusives do not need auth cookies, collapse this slice into slice 2.
4. **Slice 6** — bring Linux netns/systemd/VPN staging forward to de-risk the eventual Pi consolidation earlier.
5. **Slice 4** — delete VM audio path after slice 6 validates the Linux-side plumbing. Required for slice 7.
6. **Slice 5** — prove the wake-word loop on laptop (cheap to iterate on) after the infra risk is burned down.
7. **Slice 7** — consolidate onto the Pi. End state.
