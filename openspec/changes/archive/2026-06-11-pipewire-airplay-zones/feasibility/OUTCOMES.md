# Feasibility gate outcomes — fill in and report back

## Pre-flight (confirmed 2026-06-07, before running the scripts)

- Onkyo `192.168.2.183` is **online** (ping ~7 ms from both laptop and UTM).
- **UTM → Onkyo TCP :7000 (RAOP) is OPEN** — the riskiest premise (UTM can reach
  the receiver's RAOP port) holds. Run gates 1.1–1.3 on UTM.
- PipeWire is **not yet installed** on UTM — that's exactly what `01-install-pipewire.sh` does.
- (Laptop `nc` to :7000 also OPEN; bash `/dev/tcp` gave a false "closed" — use `nc`.)


| Gate | What it proves | Result | Notes (log refs, surprises) |
|---|---|---|---|
| 1.1/1.2 RAOP up + audio | Onkyo accepts PipeWire legacy RAOP; tone audible | ❌ **FAIL** | PipeWire 1.4.2 `module-raop-sink` on UTM. TCP to `:7000` connects; `OPTIONS → 200`; **`ANNOUNCE → 403`**, then disconnect. Tried `encryption.type` RSA/none/auth + transport udp/tcp — **403 every time**. Onkyo TX-NR6100 is **AirPlay-2-only**; legacy RAOP is refused. (Also hit PipeWire's OpenSSL-3 `rsa_encrypt: output buffer too small` bug, but 403 is encryption-independent so that's not the root cause.) No audio. |
| 1.3 RAOP volume | `wpctl set/get-volume` drives the Onkyo (SET_PARAMETER) | ⛔ N/A | Not reachable — no RAOP session establishes. |
| BONUS: eISCP control | Onkyo `:60128` for power + input | ✅ **WORKS** | `PWR01`/`PWR00` power on/standby; `SLIQSTN`→`SLI12`(TV); `SLI2B`→NET input. NET service list includes `NLSU7-AirPlay`. Reliable wake + input-select + restore. |
| **AUDIO PATH: pyatv (AirPlay 2)** | Open-source Linux sender streams audio to the Onkyo | ✅ **WORKS — sound confirmed 2026-06-07** | `pyatv 0.17` (py3.13 venv) on the laptop (on-subnet `192.168.2.54`). `atvremote scan` finds the Onkyo (`Pairing: NotNeeded`). `atvremote --id 00:09:B0:F6:EB:DB stream_file=tone.wav` → **`RTSP 200 OK`** + `hap_channel` encrypted handshake (AirPlay-2 HAP auth — the thing RAOP lacked) + RTP frames + `Audio finished sending in 13.5s`. **User heard the tone.** pyatv runs on Linux → viable on the Pi (same subnet, mDNS works). Onkyo woken via eISCP `PWR01` first; whether AirPlay alone auto-wakes is still untested. |
| pyatv #1 live audio | pyatv streams a live FIFO to the Onkyo | ✅ **PASS** | `RTSP 200` + `Audio finished sending` real-time; sound heard. Library API (`stream_file(fileobj)`), not CLI. |
| pyatv #2 volume | `atv.audio.set_volume` (0–100%) drives Onkyo | ✅ **PASS** | 20%→33%→20% audible. ⚠️ Onkyo is a powerful amp — keep test levels low (≤33%). |
| pyatv #3 on the Pi | pyatv runs + streams from the Pi (arm64, on-subnet) | ✅ **PASS** | venv on Pi (py3.13); `power:01` via eISCP, `RTSP 200`, `VOL 30`, `finished in 19.5s`; sound heard. |
| pyatv #4 input auto-select | AirPlay selects the Onkyo input on stream | ✅ **PASS** | Once powered (eISCP `PWR01`), the Onkyo switches to AirPlay itself. |
| 1.4 XVF owned at 48k | PipeWire owns the XVF cleanly, no xruns, rate pinned | ✅ **PASS** (2026-06-08) | Link active, node `running`, `clock.rate=48000` with the 44.1k pipe-sink loaded, 0 xruns, hw_ptr advanced exactly 48k/s, no USB flap; clean by ear. **Finding:** PipeWire reset XVF `PCM` mixer to a quiet −23 dB → A10 slept; WirePlumber MUST set XVF PCM level on startup (new task 3.7). |
| 1.5 Wakeword/AEC | Detection over music meets today's bar (HALT if fail) | ✅ **PASS** (2026-06-08) | **10/10 detections, peak 0.999** over pink noise (harsh AEC case). Captured XVF PipeWire source (id 61) while music played via PipeWire on XVF sink (id 60), scored with the real baked `hey_jarvis` model. XVF hardware AEC preserved under PipeWire; capture-path swap did NOT regress. Tooling: `pi-08-wakeword-score.sh` + `score_wakeword.py`. |
| 1.6 Live retarget | Content node moves kitchen↔living_room pipe-sink without the player exiting | ✅ **PASS** (2026-06-08) | Verb = **`pw-metadata <stream> target.object <sink>`** (resolver's existing verb; `wpctl set-route` failed first). Player survived both moves; FIFO received exactly 44.1k S16LE stereo (176,400 B/s) → cross-format 48k↔44.1k renegotiation confirmed; kitchen audio before+after. (Onkyo not exercised — no sidecar in the probe; verified by FIFO byte-flow.) |

## 1.7 Decision

- [ ] ~~**Go as designed** — RAOP works → keep `module-raop-sink`~~ — ruled out.
- [x] **Pivot sender** — Onkyo refused legacy RAOP (`ANNOUNCE → 403`, AirPlay-2-only) → switch `living_room` to an **`owntone`** sidecar; revise design Decision 2 + tasks 2.1/2.3. Also confirmed: `SLI2B`(NET)+`NSV18`(activate AirPlay service) pre-selected via eISCP did **not** change the 403.
- [ ] Downgrade retarget — not reached (no RAOP session to retarget).
- [ ] HALT (wakeword) — not reached (Pi gate not run).

**Verdict (2026-06-07):** `module-raop-sink` FAILS (legacy RAOP → 403, AirPlay-2-only). **pyatv WORKS — audio confirmed by ear.** The chosen living-room sender is **pyatv** (pure-Python AirPlay-2 sender, runs on Linux/the Pi), NOT owntone (heavier; pyatv proven now) and NOT PipeWire RAOP. **eISCP (`:60128`)** is folded in for power/input wake + restore (was a non-goal — the "later need" appeared). Root cause of the RAOP failure vs pyatv success: pyatv performs the **AirPlay-2 HAP encrypted handshake**; legacy RAOP does not.

**Architectural consequence (feeds back into design — groups 2–9 need rework):** there is no PipeWire-native AirPlay-2 *sink*. So "the Onkyo is just another PipeWire sink you retarget a node onto" (design Decisions 2 & 5) **does not hold**. `living_room` becomes: pipe the Pi's audio → **pyatv** → AirPlay-2 → Onkyo (a separate sender, not a `wpctl`-movable node). Knock-on: volume via pyatv (not `wpctl`, group 6), reachability via pyatv connection state (not PipeWire node state), and live zone-switch is "start/stop the pyatv pipe" not a node retarget.

**Open questions before committing the redesign (next mini-gates):**
1. ✅ **PASS (2026-06-07)** — pyatv streams **live piped audio**: FIFO (correct finite WAV header) → `pyatv` *library* `atv.stream.stream_file(fileobj)` → AirPlay-2 → Onkyo. Debug: `RTSP 200` + `Audio finished sending in 26.5s` (`ELAPSED 26.8s`, real-time, not instant); **sound heard**. NOTE: the **library API** is required (`BufferedIOBase`/`StreamReader` → `StreamableSource`); the **CLI `stream_file=<path>` rejects a FIFO** (file branch needs a seekable file). Also confirmed: with the receiver powered (eISCP `PWR01`), **the Onkyo auto-selected the AirPlay input** — input-switching likely needs no eISCP, only power.
2. Does pyatv **volume** control work end-to-end (`atv.audio.set_volume`) → Onkyo? (for zone-aware volume)
3. Does pyatv run reliably **on the Pi** (where mDNS to the Onkyo works on-subnet)?
4. ~Auto-wake~ Partially answered: AirPlay auto-selects the **input**; still need to test whether AirPlay alone powers the receiver from full standby, or eISCP `PWR01` is the wake step (eISCP works regardless).

**Validated architecture:** `PipeWire (living_room pipe-sink) → FIFO → pyatv (library, AirPlay-2 HAP) → Onkyo`; eISCP `:60128` `PWR01` to wake; AirPlay selects the input. pyatv 0.17 needs Python ≤3.13.
