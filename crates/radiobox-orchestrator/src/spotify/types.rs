use thiserror::Error;

/// Which content provider the orchestrator is currently treating as
/// "playing". Read by `playback_control` and `now_playing` to route the
/// request to the right backend. See `design.md` D1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Bbc,
    Spotify,
}

#[derive(Debug, Error)]
pub enum SpotifyError {
    /// Token file missing/unreadable, or refresh failed at boot.
    /// Skill maps to "Sorry, Spotify isn't authorised right now."
    #[error("spotify degraded: {reason}")]
    Degraded { reason: String },

    /// Search returned no albums or playlists.
    #[error("spotify search returned no results for {query:?}")]
    NoResults { query: String },

    /// `/v1/me/player/devices` did not contain the named device, or a
    /// player call returned 404 (no active device).
    #[error("spotify device {name:?} not found")]
    DeviceNotFound { name: String },

    /// 5xx, transport error, timeout.
    #[error("spotify unreachable: {0}")]
    Unreachable(String),

    /// The transfer step of a play (`PUT /v1/me/player`) returned 5xx while
    /// the device was listed — the listed-but-drifted librespot signature
    /// (spotify-connect-drift-recovery). Distinct from [`Self::Unreachable`]
    /// so a user-initiated play can route it to restart-and-retry recovery;
    /// non-exhaustive matchers elsewhere fall through to the same spoken
    /// unreachable error as before.
    #[error("spotify transfer failed: HTTP {status} — {body}")]
    TransferFailed { status: u16, body: String },

    /// The play step of a play (`PUT /v1/me/player/play` in `play_context`)
    /// returned 5xx. Distinct from [`Self::Unreachable`] so the MCP surface
    /// can answer 502 `spotify_play_failed` rather than 503; the voice path
    /// speaks the same unreachable error as before.
    #[error("spotify play failed: HTTP {status} — {body}")]
    PlayFailed { status: u16, body: String },

    /// Caller-provided input was invalid (e.g. empty query).
    #[error("validation: {0}")]
    Validation(String),

    /// 4xx that wasn't 401 (e.g. malformed body, 403 scope issue).
    #[error("spotify rejected request: HTTP {status} — {body}")]
    Rejected { status: u16, body: String },

    /// Player endpoint returned 404 — no active device / no active session.
    /// Distinct from `DeviceNotFound` (device list lookup); this covers
    /// commands sent to a device that exists in the list but has no active
    /// session (e.g. next/previous when nothing is queued).
    #[error("spotify: no active playback session")]
    NoActiveSession,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextKind {
    Album,
    Playlist,
    /// `spotify:artist:<id>` context — plays the artist's top tracks
    /// in Spotify's popularity order. Returned by the
    /// `SearchOutcome::Artist` exact-match shortcut.
    Artist,
    /// `spotify:track:<id>` — single-track playback via `uris=[...]`
    /// on `PUT /v1/me/player/play` (not `context_uri`).
    Track,
    /// `spotify:show:<id>` context — plays a podcast show via
    /// Spotify Connect's built-in resume behaviour (most recent
    /// episode on first listen; last position on subsequent listens).
    Show,
    /// `spotify:episode:<id>` — single-episode playback via
    /// `uris=[...]` on `PUT /v1/me/player/play` (not `context_uri`).
    /// Spotify Connect does not auto-advance to the next episode when
    /// dispatched this way; use `Show` for resume-aware show play.
    Episode,
}

impl ContextKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ContextKind::Album => "album",
            ContextKind::Playlist => "playlist",
            ContextKind::Artist => "artist",
            ContextKind::Track => "track",
            ContextKind::Show => "show",
            ContextKind::Episode => "episode",
        }
    }
}

/// Structured-field search input. The scoped LLM populates whichever
/// fields it can extract; the search builder serialises filled fields
/// into Spotify's `q=field:"value"` syntax and picks `type=` to match
/// the dominant field. Missing-all-fields is the freeform-fallback
/// case — caller passes only `query`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StructuredQuery {
    pub track: Option<String>,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub playlist: Option<String>,
    /// Spotify show (podcast) name. Maps to `type=show` and a bare
    /// freeform `q=<X>` (Spotify's search syntax has no `show:` filter).
    pub show: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    /// Episode selector for a resolved show: a positional/ordinal token
    /// ("previous", "next", "second", "5") or a relative-date token
    /// ("yesterday", "Monday", "last week"). Classified deterministically
    /// orchestrator-side. Only meaningful alongside `show`; ignored for
    /// non-show picks. See `add-spotify-episode-selector` design D1.
    pub episode: Option<String>,
    /// Freeform fallback. Used when no structured fields are set, OR
    /// as the human-readable label in error messages.
    pub query: Option<String>,
}

impl StructuredQuery {
    /// True when no field carries content (all `None` or empty).
    ///
    /// `episode` is deliberately excluded: it is a *selector* over a
    /// resolved show, not a play target on its own. "play the previous"
    /// with no show is still empty → the handler prompts for a target.
    pub fn is_empty(&self) -> bool {
        let any = [
            self.track.as_deref(),
            self.album.as_deref(),
            self.artist.as_deref(),
            self.playlist.as_deref(),
            self.show.as_deref(),
            self.genre.as_deref(),
            self.year.as_deref(),
            self.query.as_deref(),
        ]
        .iter()
        .any(|f| f.map(|s| !s.trim().is_empty()).unwrap_or(false));
        !any
    }

    /// Convenience constructor for the freeform-only path (callers
    /// that haven't migrated to structured fields).
    pub fn from_query(q: impl Into<String>) -> Self {
        Self {
            query: Some(q.into()),
            ..Self::default()
        }
    }

    /// Human-readable label for error messages ("I couldn't find …").
    /// Prefer the most specific structured field; fall back to `query`.
    pub fn display_label(&self) -> String {
        for (a, b) in [
            (self.track.as_deref(), self.artist.as_deref()),
            (self.album.as_deref(), self.artist.as_deref()),
        ] {
            if let (Some(x), Some(y)) = (
                a.map(str::trim).filter(|s| !s.is_empty()),
                b.map(str::trim).filter(|s| !s.is_empty()),
            ) {
                return format!("{x} by {y}");
            }
        }
        for f in [
            self.track.as_deref(),
            self.album.as_deref(),
            self.playlist.as_deref(),
            self.show.as_deref(),
            self.artist.as_deref(),
            self.genre.as_deref(),
            self.year.as_deref(),
            self.query.as_deref(),
        ] {
            if let Some(s) = f.map(str::trim).filter(|s| !s.is_empty()) {
                return s.to_string();
            }
        }
        String::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub uri: String,
    pub name: String,
    pub kind: ContextKind,
    /// The context a single-item play falls back to when Spotify refuses
    /// the item's own `uris` play (`SpotifyClient::play_with_context_fallback`):
    /// a track pick's album, from the search result, or an episode's show,
    /// from the show it was resolved from. `None` for every other kind, and
    /// for an item known only by its URI (a remembered item).
    pub fallback_context_uri: Option<String>,
}

impl SearchResult {
    /// A pick with no fallback album.
    pub fn new(uri: String, name: String, kind: ContextKind) -> Self {
        Self {
            uri,
            name,
            kind,
            fallback_context_uri: None,
        }
    }
}

/// Pure-heuristic search result. Spotify's relevance ranking is the
/// source of truth; we just pick the right kind based on three
/// signals visible in the response:
///
/// 1. Top artist's name normalises to match the query → artist
///    context (`spotify:artist:<id>` — plays top tracks).
/// 2. Top playlist is owned by Spotify (`owner.id == "spotify"`,
///    i.e. an official curated playlist like Release Radar / Daily
///    Mix / This is X) → that playlist.
/// 3. Top album exists → that album (Spotify's relevance order on
///    albums is reliable for album-shaped queries; "park life"
///    returns Blur's Parklife at the top).
/// 4. Fallback: top playlist regardless of owner.
/// 5. Nothing → `Empty`.
///
/// No LLM rerank: Spotify's own ranking + the owner signal does the
/// disambiguation. Verified empirically 2026-05-15 on UTM — the
/// LLM-rerank approach struggled because the LLM didn't see artist
/// or owner metadata in the prompt; these heuristics use that
/// metadata directly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchOutcome {
    /// A definitive pick was made from the search response.
    Pick(SearchResult),
    /// Artist-only fallback path: no returned artist matched the query
    /// exactly, but one matched it phonetically (Double Metaphone), e.g.
    /// ASR's "love cat" for Luvcat. Plays like a `Pick`; the caller names
    /// the artist aloud so a wrong guess costs one "stop"
    /// (`.scratch/search-improvements/16-spotify-soundalike-artist-names.md`).
    PhoneticArtist(SearchResult),
    /// Spotify returned nothing for the query.
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NowPlaying {
    Idle,
    Playing {
        title: String,
        artist: Option<String>,
        position_ms: u64,
        duration_ms: Option<u64>,
    },
}
