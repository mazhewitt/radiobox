## 1. Classification

- [x] 1.1 Red: `episode_selector` unit tests: each resume phrase (with prefix, case and punctuation variants) classifies as `Resume` under `Reject`; "the one about where I was born" stays `Topic`; the phrases stay `Topic` under `Accept`
- [x] 1.2 Add `EpisodeSelector::Resume` and `is_resume_phrase` in `classify_episode_selector`, before the date and topic fallbacks (`Reject` only)

## 2. Planning

- [x] 2.1 Red: `skills/bbc_tests.rs` stub-resolver tests: a cursor resumes the cursor episode with its seek and "from N minutes in"; no cursor is exactly a no-selector turn; Tier 3 plays as no selector; listing failure falls open
- [x] 2.2 `plan_selected_episode`: `Resume` plays the cursor episode (`episode.decision = "resume"`), returns `None` (no selector) with no cursor or on Tier 3
- [x] 2.3 Red then green: a cursor outside the default 50-entry listing is looked up in the whole feed (`limit=2000`) and resumed, not replaced by the newest episode

## 3. Verify

- [x] 3.1 `cargo test -p radiobox-orchestrator --lib` green, Spotify tests unchanged
- [ ] 3.2 `make test-local`, then `make test-all`
