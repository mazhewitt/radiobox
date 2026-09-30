//! Playback memory: the orchestrator's in-memory, never-persisted record of
//! which content provider owns playback and what each provider last played.
//!
//! Groups the four fields that used to sit as separate top-level locks on
//! `ServerState` (`last_playback`, `current_provider`, `last_bbc`,
//! `last_spotify`). Each field keeps its own lock and every method takes one
//! field lock at a time, exactly as the call sites did before; no method
//! holds a lock across an `.await`. See
//! `.scratch/archive/architecture-debt-survey/06-serverstate-god-struct-and-config-scatter.md`
//! (06-B) and the `playback` / `provider-named-resume` specs.
//!
//! Listen-window / playback-intent state is NOT held here — that stays in
//! [`crate::conversation`] (audio-duck-on-wake spec).

use tokio::sync::{RwLock, RwLockWriteGuard};

use crate::resolve::PlaybackEnvelope;
use crate::server::{LastBbc, LastSpotify, NowPlayingState};
use crate::spotify::Provider;

pub struct PlaybackMemory {
    /// Last playback envelope seen from the resolver (MCP/status surface).
    last_playback: RwLock<NowPlayingState>,
    /// Which content provider most recently took ownership of playback.
    /// Written only by successful content-provider dispatches (and a
    /// successful provider-named resume) — never by pause/stop.
    current_provider: RwLock<Provider>,
    /// Last successful BBC play (`None` at boot).
    last_bbc: RwLock<Option<LastBbc>>,
    /// Last successful Spotify play (`None` at boot).
    last_spotify: RwLock<Option<LastSpotify>>,
}

impl Default for PlaybackMemory {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybackMemory {
    /// Boot state: provider `Bbc`, now-playing `idle`, no per-provider memory.
    pub fn new() -> Self {
        Self {
            last_playback: RwLock::new(NowPlayingState {
                state: "idle".to_string(),
                ..NowPlayingState::default()
            }),
            current_provider: RwLock::new(Provider::Bbc),
            last_bbc: RwLock::new(None),
            last_spotify: RwLock::new(None),
        }
    }

    // ---- current_provider -------------------------------------------------

    /// The provider playback routing should target right now.
    pub async fn current_provider(&self) -> Provider {
        *self.current_provider.read().await
    }

    /// A content provider successfully took ownership of playback (a play
    /// dispatch or provider-named resume succeeded, or librespot reported
    /// `playing`). Never call this from stop / pause / bare resume.
    pub async fn switch_provider(&self, provider: Provider) {
        *self.current_provider.write().await = provider;
    }

    /// Exclusive access to the provider for a check-then-write that must be
    /// atomic with another lock (the conversation's `note_playback_lost`).
    /// Callers must not hold the guard across unrelated `.await`s.
    pub async fn lock_provider_for_update(&self) -> RwLockWriteGuard<'_, Provider> {
        self.current_provider.write().await
    }

    // ---- last_playback ----------------------------------------------------

    /// Snapshot of the last resolver playback envelope.
    pub async fn now_playing(&self) -> NowPlayingState {
        self.last_playback.read().await.clone()
    }

    /// Apply a resolver playback envelope to the now-playing record. The
    /// closure runs synchronously under the write lock.
    pub async fn update_now_playing(&self, f: impl FnOnce(&mut NowPlayingState)) {
        let mut current = self.last_playback.write().await;
        f(&mut current);
    }

    // ---- last_bbc ---------------------------------------------------------

    /// What BBC last played this session, if anything.
    pub async fn last_bbc(&self) -> Option<LastBbc> {
        self.last_bbc.read().await.clone()
    }

    /// Remember a successful BBC play for provider-named resume.
    pub async fn remember_bbc(&self, last: LastBbc) {
        *self.last_bbc.write().await = Some(last);
    }

    /// A BBC play dispatch succeeded: apply the resolver's play envelope to
    /// the now-playing record, then remember what BBC played. Two separate
    /// lock acquisitions (now-playing, then BBC memory), never nested — the
    /// same order and granularity as the call sites had before 06-B. The
    /// provider switch to `Bbc` is NOT part of this: every BBC call site does
    /// it later, after the spoken confirmation, and still does.
    pub async fn record_bbc_play(&self, tool: &str, envelope: &PlaybackEnvelope, last: LastBbc) {
        self.update_now_playing(|current| {
            current.state = envelope.state.clone();
            current.source = envelope.source.clone();
            current.tool = Some(tool.to_string());
            current.title = envelope.title.clone();
            current.tier = envelope.tier.clone();
            current.playback_target = None;
            current.media_time = envelope.position_s;
            current.duration = envelope.duration_s;
        })
        .await;
        self.remember_bbc(last).await;
    }

    // ---- last_spotify -----------------------------------------------------

    /// What Spotify last played this session, if anything.
    pub async fn last_spotify(&self) -> Option<LastSpotify> {
        self.last_spotify.read().await.clone()
    }

    /// Remember a Spotify play for provider-named resume, without switching
    /// the provider (test / seeding use).
    pub async fn remember_spotify(&self, last: LastSpotify) {
        *self.last_spotify.write().await = Some(last);
    }

    /// A Spotify play dispatch succeeded: switch the provider to Spotify,
    /// then remember what was played. Two separate lock acquisitions, in
    /// the same order as the call site had before (provider, then memory);
    /// the pair is NOT atomic — see the 06-B race note.
    pub async fn record_spotify_play(&self, last: LastSpotify) {
        self.switch_provider(Provider::Spotify).await;
        self.remember_spotify(last).await;
    }

    // ---- test seeding -----------------------------------------------------

    /// Seed the provider on a fixture that is not yet shared (no await).
    /// Mutates in place so every holder of this memory (e.g. `SpotifySkill`)
    /// sees the same value.
    #[doc(hidden)]
    pub fn seed_provider_for_test(&self, provider: Provider) {
        *self
            .current_provider
            .try_write()
            .expect("seed_provider_for_test: provider lock contended") = provider;
    }

    /// Seed Spotify memory on a fixture that is not yet shared (no await).
    #[doc(hidden)]
    pub fn seed_last_spotify_for_test(&self, last: Option<LastSpotify>) {
        *self
            .last_spotify
            .try_write()
            .expect("seed_last_spotify_for_test: lock contended") = last;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::BbcContentKind;

    fn spotify_last() -> LastSpotify {
        LastSpotify {
            uri: "spotify:album:x".to_string(),
            kind: crate::spotify::ContextKind::Album,
            name: "Kind of Blue".to_string(),
            position_ms: Some(1234),
        }
    }

    fn bbc_last() -> LastBbc {
        LastBbc {
            kind: BbcContentKind::OnDemand,
            station_or_title: "In Our Time".to_string(),
            programme_id: Some("b006qykl".to_string()),
            episode_pid: Some("m000abcd".to_string()),
            programme_title: Some("in our time".to_string()),
        }
    }

    #[tokio::test]
    async fn boot_defaults_are_bbc_idle_and_empty_memory() {
        let m = PlaybackMemory::new();
        assert_eq!(m.current_provider().await, Provider::Bbc);
        assert_eq!(m.now_playing().await.state, "idle");
        assert!(m.last_bbc().await.is_none());
        assert!(m.last_spotify().await.is_none());
    }

    #[tokio::test]
    async fn record_spotify_play_switches_provider_and_remembers_position() {
        let m = PlaybackMemory::new();
        m.record_spotify_play(spotify_last()).await;
        assert_eq!(m.current_provider().await, Provider::Spotify);
        let last = m.last_spotify().await.expect("recorded");
        assert_eq!(last.uri, "spotify:album:x");
        assert_eq!(last.position_ms, Some(1234));
        assert!(m.last_bbc().await.is_none(), "BBC memory untouched");
    }

    #[tokio::test]
    async fn remember_bbc_does_not_switch_provider() {
        let m = PlaybackMemory::new();
        m.switch_provider(Provider::Spotify).await;
        m.remember_bbc(bbc_last()).await;
        assert_eq!(m.current_provider().await, Provider::Spotify);
        let last = m.last_bbc().await.expect("recorded");
        assert_eq!(last.kind, BbcContentKind::OnDemand);
        assert_eq!(last.episode_pid.as_deref(), Some("m000abcd"));
    }

    #[tokio::test]
    async fn record_bbc_play_sets_now_playing_and_bbc_memory_without_switching() {
        let m = PlaybackMemory::new();
        m.switch_provider(Provider::Spotify).await;
        use crate::resolve::contracts::{contract, ContractExt};
        let envelope: crate::resolve::PlaybackEnvelope = serde_json::from_value(
            contract("play/tier1")
                .adding_field("position_s", serde_json::json!(12.5))
                .adding_field("duration_s", serde_json::json!(2400.0)),
        )
        .expect("a contract body is a PlaybackEnvelope");
        m.record_bbc_play("play_audio", &envelope, bbc_last()).await;

        let now = m.now_playing().await;
        assert_eq!(now.state, "playing");
        assert_eq!(now.tool.as_deref(), Some("play_audio"));
        assert_eq!(
            now.title.as_deref(),
            Some("More or Less — Radio 4 episode 0")
        );
        assert_eq!(now.source.as_deref(), Some("tier1"));
        assert_eq!(now.media_time, Some(12.5));
        assert_eq!(now.duration, Some(2400.0));
        let last = m.last_bbc().await.expect("BBC play remembered");
        assert_eq!(last.episode_pid.as_deref(), Some("m000abcd"));
        // The provider switch stays a separate, later step at the call sites
        // (after TTS confirmation), exactly as before 06-B.
        assert_eq!(m.current_provider().await, Provider::Spotify);
        assert!(m.last_spotify().await.is_none());
    }

    #[tokio::test]
    async fn switch_provider_touches_only_the_provider() {
        let m = PlaybackMemory::new();
        m.switch_provider(Provider::Spotify).await;
        assert_eq!(m.current_provider().await, Provider::Spotify);
        m.switch_provider(Provider::Bbc).await;
        assert_eq!(m.current_provider().await, Provider::Bbc);
        assert!(m.last_bbc().await.is_none());
        assert!(m.last_spotify().await.is_none());
    }

    #[tokio::test]
    async fn remember_spotify_does_not_switch_provider() {
        let m = PlaybackMemory::new();
        m.remember_spotify(spotify_last()).await;
        assert_eq!(m.current_provider().await, Provider::Bbc);
        assert!(m.last_spotify().await.is_some());
    }

    #[tokio::test]
    async fn update_now_playing_applies_under_lock() {
        let m = PlaybackMemory::new();
        m.update_now_playing(|s| {
            s.state = "playing".to_string();
            s.title = Some("Radio 4".to_string());
        })
        .await;
        let now = m.now_playing().await;
        assert_eq!(now.state, "playing");
        assert_eq!(now.title.as_deref(), Some("Radio 4"));
    }

    #[tokio::test]
    async fn lock_provider_for_update_writes_through() {
        let m = PlaybackMemory::new();
        {
            let mut p = m.lock_provider_for_update().await;
            *p = Provider::Spotify;
        }
        assert_eq!(m.current_provider().await, Provider::Spotify);
    }

    #[test]
    fn seeds_mutate_in_place() {
        let m = std::sync::Arc::new(PlaybackMemory::new());
        let other = m.clone();
        m.seed_provider_for_test(Provider::Spotify);
        m.seed_last_spotify_for_test(Some(spotify_last()));
        assert_eq!(
            *other.current_provider.try_read().unwrap(),
            Provider::Spotify
        );
        assert!(other.last_spotify.try_read().unwrap().is_some());
    }
}
