## 1. Episode play retried as its show

- [x] 1.1 Failing tests: episode 403 retried as show + offset, retry refused is one rejected play, no show means no retry, non-restriction 403 not retried (`spotify/playback_episode_fallback_tests.rs`); resolved episodes carry their show (`spotify/episodes.rs`)
- [x] 1.2 Episode `SearchResult` carries the show URI (latest and selector paths); `play_with_context_fallback` retries `Episode` as its show
- [ ] 1.3 After deploy (human, Pi): `POST :8080/mcp/tools/play_spotify` for "hard fork"; expect the "episode play returned 403 … retrying … as its show" log and `event=playing`
