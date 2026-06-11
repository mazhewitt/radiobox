# Feasibility gate — `pipewire-airplay-zones` (tasks group 1)

These scripts prove the PipeWire topology on real hardware **before** we commit the
container/Quadlet changes or cut over the audio-tee daemon (group 2 is a one-way
door). Run them yourself — they need the real Onkyo (`192.168.2.183`) and, for the
Pi-only gates, the XVF3800.

**Decision gate 1.7 already fired (2026-06-07):** the Onkyo refused legacy RAOP
(403, AirPlay-2-only) and `pyatv` works — so the `living_room` sender is a `pyatv`
sidecar reading a PipeWire **pipe-sink** FIFO, not `module-raop-sink`. The UTM
scripts `01`–`04` are kept as the record of that RAOP probe. The Pi gates below
were pivoted to the pipe-sink model. Remaining outcomes to record:

| Outcome | Consequence |
|---|---|
| Wakeword-over-music regresses (1.5) | **halt** — investigate before committing (load-bearing) |
| Live retarget kills the player (1.6) | downgrade the "no restart" guarantee to "short-gap restart" in the spec |
| XVF rate flap with the 44.1k pipe-sink (1.4) | tune quantum/rtprio before committing the topology |

## What runs where

- **UTM** (laptop LAN, reaches the Onkyo): `1.1`, `1.2`, `1.3` — the RAOP path.
- **Scratch Pi / the real Pi out of hours**: `1.4`, `1.5`, `1.6` — PipeWire owning the
  XVF, wakeword/AEC over music, live retarget. These touch the live audio device, so
  run them when the kitchen isn't in use.

> ⚠️ These install PipeWire on the host **outside** the container model on purpose —
> this is a throwaway probe, not the deployment. Don't leave it installed on the Pi;
> the real path is the `radiobox-pipewire` Quadlet (group 2). UTM is disposable, so
> installing there is fine.

## Order

```sh
# --- on UTM (DONE — RAOP refused, recorded in OUTCOMES.md) ---
./01-install-pipewire.sh          # pipewire + wireplumber + raop + tools
./02-raop-sink-up.sh              # bring up module-raop-sink → Onkyo (static IP)
./03-raop-play-test.sh            # play a tone to the Onkyo; capture handshake log → 403
./04-raop-volume-test.sh          # (n/a — RAOP never connected)

# --- on the Pi out of hours (pivoted to the pipe-sink model) ---
./pi-00-setup.sh                  # install PipeWire + pin clock + load living_room PIPE-SINK
./05-xvf-owns-card.sh             # PipeWire owns hw:CARD=Array; 10-min xrun watch (vs 44.1k pipe-sink)
./06-wakeword-aec-gate.sh         # capture node + music; confirm detection bar (LOAD-BEARING)
./07-live-retarget.sh             # move a playing stream kitchen↔living_room pipe-sink live
```

Stop the raw-ALSA producers before the Pi gates so PipeWire can own the XVF
(the audio-tee is already inactive on `direct-48k`):

```sh
sudo systemctl stop radiobox-resolver radiobox-librespot radiobox-piper radiobox-wakeword
# ... run pi-00-setup.sh + 05/06/07 ...
# restore the kitchen afterwards:
sudo systemctl start radiobox-resolver radiobox-librespot radiobox-piper radiobox-wakeword
```

Each script prints a clear PASS/FAIL line and leaves logs under `./logs/`.
After the run, fill in `OUTCOMES.md` and tell me the verdict so I can either proceed
with the committed implementation (groups 2–9) or pivot the sender to owntone.

## Config knobs

- `ONKYO_IP` (default `192.168.2.183`), `ONKYO_PORT` (default `7000`).
- `XVF_CARD` (default `Array`) — `aplay -l` to confirm.
