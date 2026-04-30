# UTM Satellite Runbook

This is the short operator flow for running the satellite stack on a UTM guest.
Use [VM-REQUIREMENTS.md](./VM-REQUIREMENTS.md) for full prerequisites and VM setup.

## Deploy

From the laptop:

```bash
VM_PROVIDER=ssh \
VM_HOST=<utm-guest-ip-or-hostname> \
VM_USER=<guest-login> \
deploy/satellite/setup.sh
```

Expected services: Gluetun, Chromium, resolver, orchestrator, Piper, wakeword.

## Fixture vs live wakeword

On the guest, edit `/etc/radiobox/wakeword.env`.

Fixture mode:

```dotenv
RADIOBOX_WAKE_ENABLED=true
RADIOBOX_WAKE_INPUT=fixture
RADIOBOX_WAKE_FIXTURE_PATH=/opt/radiobox/fixtures/wake-play-radio4.wav
RADIOBOX_WAKE_CONFIDENCE=0.5
```

Live mic mode:

```dotenv
RADIOBOX_WAKE_ENABLED=true
RADIOBOX_WAKE_INPUT=alsa
RADIOBOX_WAKE_CAPTURE_DEVICE=hw:0,0
RADIOBOX_WAKE_CONFIDENCE=0.5
```

Apply changes:

```bash
sudo systemctl restart radiobox-wakeword.service
journalctl -u radiobox-wakeword -f
```

## Validation

From the laptop:

```bash
curl http://<guest>:8080/health
radiobox listen sounds/wake-play-radio4.wav
deploy/satellite/tests/wakeword-fixture-e2e.sh
deploy/satellite/verify.sh
```

Live path check: say "Hey Radiobox, play Radio 4" and verify wakeword logs, orchestrator `/listen` span, Piper confirmation, and resolver `/state` reporting `playing` for `bbc_radio_fourfm`.
