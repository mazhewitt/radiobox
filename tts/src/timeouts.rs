//! Bounds for the two child processes `/speak` shells out to, and the typed
//! error that names which stage stalled.
//!
//! Governing issue: `.scratch/vm-piper-speak-hang/README.md` (decision, mazda
//! 2026-08-05). `run_speak` awaited both children unbounded, so a wedged
//! `pw-play` held the axum handler open forever — the reported symptom was
//! `/speak` accepting the connection and never answering, with curl timing out
//! identically at 10 s, 30 s and 60 s.
//!
//! - synthesis: flat 30 s. Measured piper synthesis is a constant ~1 s, so
//!   there is nothing to scale to.
//! - playback: `wav_duration + 5 s`. `pw-play` blocks for exactly the WAV's
//!   real-time duration, so a constant would either truncate a legitimate
//!   500-char reply (~32 s of audio) or be far too loose for an 18-char smoke.

use std::time::Duration;
use tokio::process::Child;

/// Flat bound on piper synthesis.
pub const SYNTHESIS_TIMEOUT: Duration = Duration::from_secs(30);

/// Slack added to the WAV's real-time duration to get the playback bound.
pub const PLAYBACK_MARGIN: Duration = Duration::from_secs(5);

/// Playback bound used when the WAV header cannot be parsed for a duration.
/// The `/speak` cap is 500 characters ≈ 32 s of audio, so this is that plus
/// the same margin — loose, but only ever reached on an unparseable WAV.
pub const PLAYBACK_FALLBACK: Duration = Duration::from_secs(40);

/// Which stage of `/speak` failed. Serialised into `ErrorResponse.error`, so
/// a Loki line distinguishes a stalled synthesis from a stalled playback
/// instead of collapsing both into `synthesis_failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeakErrorKind {
    SynthesisFailed,
    SynthesisTimeout,
    PlaybackTimeout,
}

impl SpeakErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SpeakErrorKind::SynthesisFailed => "synthesis_failed",
            SpeakErrorKind::SynthesisTimeout => "synthesis_timeout",
            SpeakErrorKind::PlaybackTimeout => "playback_timeout",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SpeakError {
    pub kind: SpeakErrorKind,
    pub message: String,
}

impl SpeakError {
    pub fn new(kind: SpeakErrorKind, message: String) -> Self {
        SpeakError { kind, message }
    }
}

/// Every pre-existing failure path in `run_speak` builds a `String`; those keep
/// the `synthesis_failed` kind they reported before this change.
impl From<String> for SpeakError {
    fn from(message: String) -> Self {
        SpeakError::new(SpeakErrorKind::SynthesisFailed, message)
    }
}

/// Real-time duration of a canonical PCM WAV body, from its `fmt` fields and
/// the `data` chunk length.
pub fn audio_duration(rate: u32, channels: u16, bits: u16, data_len: usize) -> Option<Duration> {
    let byte_rate = rate as u64 * channels as u64 * (bits as u64 / 8);
    if byte_rate == 0 {
        return None;
    }
    Some(Duration::from_secs_f64(data_len as f64 / byte_rate as f64))
}

/// Playback bound: the audio's own duration plus [`PLAYBACK_MARGIN`], falling
/// back to [`PLAYBACK_FALLBACK`] when the duration is unknown.
pub fn playback_bound(audio: Option<Duration>) -> Duration {
    match audio {
        Some(d) => d + PLAYBACK_MARGIN,
        None => PLAYBACK_FALLBACK,
    }
}

/// The typed error for a playback stage that outran its bound. The message is
/// diagnostic on purpose: a Loki line says which stage stalled, the bound, and
/// the audio duration the bound was derived from.
pub fn playback_timeout(stage: &str, bound: Duration, audio: Option<Duration>) -> SpeakError {
    let message = match audio {
        Some(d) => format!(
            "{} did not finish within {:.1}s (bound = {:.1}s of audio + {}s margin)",
            stage,
            bound.as_secs_f64(),
            d.as_secs_f64(),
            PLAYBACK_MARGIN.as_secs()
        ),
        None => format!(
            "{} did not finish within {:.1}s (WAV duration unknown; fallback bound)",
            stage,
            bound.as_secs_f64()
        ),
    };
    SpeakError::new(SpeakErrorKind::PlaybackTimeout, message)
}

/// Await `child` for at most `bound`, returning `None` if it did not exit in
/// time. The child is spawned with `kill_on_drop(true)` by every caller, so
/// dropping the wait future here kills it rather than leaving it holding the
/// PipeWire stream.
async fn wait_bounded(
    child: Child,
    bound: Duration,
) -> Option<std::io::Result<std::process::Output>> {
    match tokio::time::timeout(bound, child.wait_with_output()).await {
        Ok(result) => Some(result),
        Err(_) => None,
    }
}

/// The bounded synthesis step: write `text` to the already-spawned piper's
/// stdin, wait at most [`SYNTHESIS_TIMEOUT`], and on expiry kill the child,
/// run `cleanup` (the half-written WAV) and report `synthesis_timeout`.
///
/// The child is passed in rather than spawned here because the caller owns the
/// model/output arguments; the BOUND is owned here, so there is no bound
/// argument at the call site to weaken and no bare `wait_with_output()` shape
/// for the wiring to regress to.
pub async fn run_bounded_synthesis(
    child: Child,
    text: &str,
    cleanup: impl FnOnce(),
) -> Result<std::process::Output, SpeakError> {
    run_bounded_synthesis_with(child, text, SYNTHESIS_TIMEOUT, cleanup).await
}

async fn run_bounded_synthesis_with(
    mut child: Child,
    text: &str,
    bound: Duration,
    cleanup: impl FnOnce(),
) -> Result<std::process::Output, SpeakError> {
    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        stdin
            .write_all(text.as_bytes())
            .await
            .map_err(|e| format!("failed to write text to piper stdin: {}", e))?;
        stdin.shutdown().await.ok();
    }

    match wait_bounded(child, bound).await {
        Some(Ok(output)) => Ok(output),
        Some(Err(e)) => Err(format!("piper wait failed: {}", e).into()),
        None => {
            cleanup();
            Err(SpeakError::new(
                SpeakErrorKind::SynthesisTimeout,
                format!(
                    "piper synthesis did not finish within {}s",
                    bound.as_secs()
                ),
            ))
        }
    }
}

/// One bounded playback step, shared by the `aplay` and `pw-play` branches of
/// `run_speak`: spawn, wait at most `bound`, kill the child if it outruns it,
/// run `cleanup` (the temp-WAV removal) on every exit path, and report a
/// `playback_timeout` naming the stage. Extracting it is what makes the bound
/// observable — before this, both branches inlined the wait and a reverted
/// bound at either call site was invisible to the suite.
pub async fn run_bounded_playback(
    program: &str,
    args: &[String],
    play_path: &str,
    cleanup: impl FnOnce(),
) -> Result<std::process::Output, SpeakError> {
    // The bound is derived HERE, from the file that is actually played, rather
    // than being passed in: a caller has no bound argument it could weaken, so
    // the wiring cannot silently lose the bound the way an inlined wait did.
    let (audio, bound) = playback_bound_for_path(play_path);
    run_bounded_playback_with(program, args, bound, audio, cleanup).await
}

/// Real-time duration of the WAV at `play_path` (if it parses) and the bound
/// derived from it.
pub fn playback_bound_for_path(play_path: &str) -> (Option<Duration>, Duration) {
    let audio = std::fs::read(play_path).ok().and_then(|bytes| {
        crate::parse_pcm_wav(&bytes)
            .ok()
            .and_then(|(rate, ch, bits, data)| audio_duration(rate, ch, bits, data.len()))
    });
    (audio, playback_bound(audio))
}

async fn run_bounded_playback_with(
    program: &str,
    args: &[String],
    bound: Duration,
    audio: Option<Duration>,
    cleanup: impl FnOnce(),
) -> Result<std::process::Output, SpeakError> {
    let child = match tokio::process::Command::new(program)
        .args(args)
        // `Command::output()` (used before the bound was added) closed stdin;
        // `spawn()` would inherit it. Keep the child's stdin identical.
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            cleanup();
            return Err(format!("failed to spawn {}: {}", program, e).into());
        }
    };

    let waited = wait_bounded(child, bound).await;
    cleanup();
    match waited {
        Some(Ok(output)) => Ok(output),
        Some(Err(e)) => Err(format!("{} wait failed: {}", program, e).into()),
        None => Err(playback_timeout(
            &format!("{} playback", program),
            bound,
            audio,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use tokio::process::Command;

    #[test]
    fn playback_bound_is_audio_duration_plus_five_seconds() {
        // The measured case from the issue: 250 chars -> 13.56 s of audio at
        // 22050 Hz mono 16-bit -> an 18.56 s bound.
        let rate = 22050u32;
        let data_len = (rate as f64 * 13.56) as usize * 2;
        let audio = audio_duration(rate, 1, 16, data_len).unwrap();
        assert!((audio.as_secs_f64() - 13.56).abs() < 0.01, "audio was {audio:?}");
        let bound = playback_bound(Some(audio));
        assert!(
            (bound.as_secs_f64() - 18.56).abs() < 0.01,
            "bound must be duration + 5 s, got {bound:?}"
        );
    }

    #[test]
    fn playback_bound_scales_with_the_text_at_both_ends() {
        // Z7's 18-char smoke (~1.5 s of audio) and the 500-char cap (~27 s).
        let rate = 22050u32;
        let short = audio_duration(rate, 1, 16, (rate as usize) * 2 * 3 / 2);
        assert_eq!(playback_bound(short).as_secs(), 6);
        let long = audio_duration(rate, 1, 16, (rate as usize) * 2 * 27);
        assert_eq!(playback_bound(long).as_secs(), 32);
    }

    #[test]
    fn playback_bound_falls_back_when_duration_is_unknown() {
        assert_eq!(audio_duration(0, 1, 16, 100), None);
        assert_eq!(playback_bound(None), PLAYBACK_FALLBACK);
    }

    /// The defect this module exists for: a child that never exits must not
    /// hold the await forever. `sleep 30` is a genuinely non-returning child
    /// on the timescale of the bound.
    #[tokio::test]
    async fn wait_bounded_gives_up_on_a_child_that_never_exits() {
        let child = Command::new("sleep")
            .arg("30")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("sleep must be spawnable");
        let pid = child.id().expect("child has a pid");

        // The outer bound is what makes deleting the timeout show up as RED
        // rather than as a hung test run.
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            wait_bounded(child, Duration::from_millis(200)),
        )
        .await
        .expect("wait_bounded must return well inside the outer guard");

        assert!(outcome.is_none(), "a wedged child must report as a timeout");

        // ...and the child must actually be dead, not left holding the stream.
        let mut alive = true;
        for _ in 0..50 {
            let status = std::process::Command::new("kill")
                .args(["-0", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            if !status.success() {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!alive, "the stalled child (pid {pid}) must be killed on expiry");
    }

    #[tokio::test]
    async fn wait_bounded_returns_the_output_of_a_child_that_finishes_in_time() {
        let child = Command::new("true")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("true must be spawnable");
        let out = wait_bounded(child, Duration::from_secs(5))
            .await
            .expect("a prompt child must not report a timeout")
            .expect("wait must succeed");
        assert!(out.status.success());
    }

    #[test]
    fn playback_timeout_message_names_the_stage_bound_and_audio_duration() {
        let audio = Duration::from_secs_f64(13.56);
        let e = playback_timeout("pw-play playback", playback_bound(Some(audio)), Some(audio));
        assert_eq!(e.kind, SpeakErrorKind::PlaybackTimeout);
        assert!(e.message.contains("pw-play playback"), "{}", e.message);
        assert!(e.message.contains("18.6s"), "bound must appear: {}", e.message);
        assert!(e.message.contains("13.6s of audio"), "duration must appear: {}", e.message);
        let e = playback_timeout("aplay playback", playback_bound(None), None);
        assert!(e.message.contains("40.0s"), "{}", e.message);
        assert!(e.message.contains("unknown"), "{}", e.message);
    }

    /// The wiring-level defect: a playback child that never returns must be
    /// bounded, killed, and must not strand its temp WAV. Asserts all three.
    #[tokio::test]
    async fn run_bounded_playback_times_out_kills_the_child_and_cleans_up() {
        // A duration unique enough to find with pgrep and not shared with any
        // other test's child.
        let marker = "31.418";
        let wav = std::env::temp_dir().join("radiobox-tts-bounded-playback-test.wav");
        std::fs::write(&wav, b"pretend WAV").unwrap();
        let wav_for_cleanup = wav.clone();
        let cleanup = move || {
            let _ = std::fs::remove_file(&wav_for_cleanup);
        };

        let audio = Duration::from_secs_f64(13.56);
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            run_bounded_playback_with(
                "sleep",
                &[marker.to_string()],
                Duration::from_millis(200),
                Some(audio),
                cleanup,
            ),
        )
        .await
        .expect("run_bounded_playback must return well inside the outer guard");

        // 1. typed as a playback timeout, naming the stage and the bound.
        let err = result.expect_err("a wedged player must not report success");
        assert_eq!(err.kind, SpeakErrorKind::PlaybackTimeout);
        assert!(err.message.contains("sleep playback"), "{}", err.message);
        assert!(err.message.contains("13.6s of audio"), "{}", err.message);

        // 2. the child is dead, not left holding the stream.
        let mut alive = true;
        for _ in 0..50 {
            let found = std::process::Command::new("pgrep")
                .args(["-f", &format!("sleep {marker}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            if !found.success() {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!alive, "the stalled player must be killed on expiry");

        // 3. cleanup ran — the temp WAV does not leak on a stall.
        assert!(!wav.exists(), "cleanup must run on the timeout path: {wav:?} leaked");
    }

    /// End-to-end over the public entry point the playback branches call:
    /// path in, bound derived from that path, child killed on expiry. This is
    /// the only test that observes the derivation actually being APPLIED, so
    /// it accepts ~5.5 s of wall clock (the margin is 5 s by decision, so no
    /// derived bound can be shorter).
    #[tokio::test]
    async fn run_bounded_playback_applies_the_bound_derived_from_the_played_file() {
        let rate = 22050u32;
        // 0.5 s of audio -> a 5.5 s bound.
        let wav = crate::build_pcm_wav(rate, 1, 16, &vec![0u8; rate as usize]);
        let path = std::env::temp_dir().join("radiobox-tts-applied-bound.wav");
        std::fs::write(&path, &wav).unwrap();
        let path_for_cleanup = path.clone();

        let started = std::time::Instant::now();
        let err = tokio::time::timeout(
            Duration::from_secs(20),
            run_bounded_playback("sleep", &["29.417".to_string()], path.to_str().unwrap(), move || {
                let _ = std::fs::remove_file(&path_for_cleanup);
            }),
        )
        .await
        .expect("the derived bound must fire well inside the outer guard")
        .expect_err("a wedged player must not report success");

        assert_eq!(err.kind, SpeakErrorKind::PlaybackTimeout);
        assert!(err.message.contains("sleep playback"), "{}", err.message);
        assert!(err.message.contains("0.5s of audio"), "{}", err.message);
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_secs(5) && elapsed < Duration::from_secs(8),
            "must wait the derived 5.5 s bound, not a constant; waited {elapsed:?}"
        );
        assert!(!path.exists(), "cleanup must run on the timeout path");
    }

    #[tokio::test]
    async fn run_bounded_playback_returns_output_and_cleans_up_on_success() {
        let wav = std::env::temp_dir().join("radiobox-tts-bounded-playback-ok.wav");
        std::fs::write(&wav, b"pretend WAV").unwrap();
        let wav_for_cleanup = wav.clone();
        let out = run_bounded_playback_with(
            "true",
            &[],
            Duration::from_secs(5),
            None,
            move || {
                let _ = std::fs::remove_file(&wav_for_cleanup);
            },
        )
        .await
        .expect("a prompt player must succeed");
        assert!(out.status.success());
        assert!(!wav.exists(), "cleanup must run on the success path too");
    }

    /// The derivation the playback branches actually rely on: read the WAV
    /// that will be played and turn it into a bound. Covers the composition
    /// `run_bounded_playback` performs, which has no numbers at its call sites.
    #[test]
    fn playback_bound_for_path_derives_the_bound_from_the_file_on_disk() {
        let rate = 22050u32;
        // 0.5 s of silence at 22050 Hz mono 16-bit.
        let wav = crate::build_pcm_wav(rate, 1, 16, &vec![0u8; rate as usize]);
        let path = std::env::temp_dir().join("radiobox-tts-bound-for-path.wav");
        std::fs::write(&path, &wav).unwrap();
        let (audio, bound) = playback_bound_for_path(path.to_str().unwrap());
        assert!(
            (audio.unwrap().as_secs_f64() - 0.5).abs() < 0.01,
            "audio was {audio:?}"
        );
        assert!(
            (bound.as_secs_f64() - 5.5).abs() < 0.01,
            "bound must be the file's duration + 5 s, got {bound:?}"
        );
        std::fs::remove_file(&path).unwrap();

        // A missing/unparseable file falls back rather than failing the speak.
        let (audio, bound) = playback_bound_for_path("/nonexistent/nope.wav");
        assert_eq!(audio, None);
        assert_eq!(bound, PLAYBACK_FALLBACK);
    }

    /// The synthesis wiring defect, mirroring the playback one: a piper that
    /// never exits must be bounded, killed, and must not strand its WAV.
    /// `start_paused` lets the real 30 s bound fire instantly — the runtime
    /// auto-advances its clock while the child wait is the only pending work,
    /// so this exercises the PRODUCTION bound, not an injected short one.
    #[tokio::test(start_paused = true)]
    async fn run_bounded_synthesis_applies_the_production_bound_and_cleans_up() {
        let marker = "28.319";
        let wav = std::env::temp_dir().join("radiobox-tts-synthesis-timeout.wav");
        std::fs::write(&wav, b"half-written WAV").unwrap();
        let wav_for_cleanup = wav.clone();

        let child = Command::new("sleep")
            .arg(marker)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("sleep must be spawnable");

        let err = tokio::time::timeout(
            Duration::from_secs(600),
            run_bounded_synthesis(child, "hello", move || {
                let _ = std::fs::remove_file(&wav_for_cleanup);
            }),
        )
        .await
        .expect("the owned bound must fire")
        .expect_err("a wedged piper must not report success");

        assert_eq!(err.kind, SpeakErrorKind::SynthesisTimeout);
        assert!(
            err.message.contains(&format!("{}s", SYNTHESIS_TIMEOUT.as_secs())),
            "the message must name the bound it applied: {}",
            err.message
        );
        assert!(!wav.exists(), "cleanup must run on the synthesis timeout path");

        // The stalled child is killed, not left running.
        let mut alive = true;
        for _ in 0..50 {
            let found = std::process::Command::new("pgrep")
                .args(["-f", &format!("sleep {marker}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            if !found.success() {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!alive, "the stalled piper must be killed on expiry");
    }

    #[tokio::test]
    async fn run_bounded_synthesis_pipes_text_and_returns_output_in_time() {
        // `cat` echoes stdin to stdout, proving the text actually reached the
        // child before the wait (the step this helper absorbed from run_speak).
        let child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("cat must be spawnable");
        let out = run_bounded_synthesis(child, "hello piper", || {
            panic!("cleanup must not run on the success path")
        })
        .await
        .expect("a prompt synthesis must succeed");
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout), "hello piper");
    }

    /// The spawn-failure leak: before the shared helper, `run_speak` returned
    /// via `?` on a failed spawn and stranded the temp WAV in /tmp for the life
    /// of the container.
    #[tokio::test]
    async fn run_bounded_playback_cleans_up_when_the_player_cannot_be_spawned() {
        let wav = std::env::temp_dir().join("radiobox-tts-spawn-failure.wav");
        std::fs::write(&wav, b"pretend WAV").unwrap();
        let wav_for_cleanup = wav.clone();

        let err = run_bounded_playback_with(
            "radiobox-no-such-player",
            &[],
            Duration::from_millis(200),
            None,
            move || {
                let _ = std::fs::remove_file(&wav_for_cleanup);
            },
        )
        .await
        .expect_err("an unspawnable player must fail");

        assert_eq!(err.kind, SpeakErrorKind::SynthesisFailed);
        assert!(
            err.message.contains("failed to spawn radiobox-no-such-player"),
            "{}",
            err.message
        );
        assert!(!wav.exists(), "cleanup must run when the player cannot be spawned");
    }

    #[test]
    fn error_kinds_name_the_stalled_stage() {
        assert_eq!(SpeakErrorKind::SynthesisFailed.as_str(), "synthesis_failed");
        assert_eq!(SpeakErrorKind::SynthesisTimeout.as_str(), "synthesis_timeout");
        assert_eq!(SpeakErrorKind::PlaybackTimeout.as_str(), "playback_timeout");
        // The pre-existing String failure paths keep their old kind.
        let e: SpeakError = "boom".to_string().into();
        assert_eq!(e.kind, SpeakErrorKind::SynthesisFailed);
        assert_eq!(e.message, "boom");
    }
}
