## 1. Watcher

- [x] 1.1 Report runs of refused audio keys, separately from drift signatures
- [x] 1.2 POST `keys_refused`; never restart; ignore replayed history

## 2. Orchestrator

- [x] 2.1 Speak on `keys_refused`, after any open listen window
- [x] 2.2 Request the speaker warm-up although the state says playing

## 3. Verify

- [x] 3.1 Replay the Pi's journal through the matcher with the Pi's own awk
- [ ] 3.2 `make test-all` on the Fusion VM
- [ ] 3.3 Deploy to the Pi, then POST `keys_refused` by hand and hear the phrase
