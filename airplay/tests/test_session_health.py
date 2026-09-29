"""Pure stale-session predicate: (last-audio, session-start, now, latch) -> stale?"""
import pytest

import session_health as sh  # plain import: a broken move must FAIL, not skip

W = 30.0


@pytest.mark.parametrize(
    "state, now, expected",
    [
        # never started: no reference stamp -> not stale
        (sh.SessionHealth(), 1000.0, False),
        # within window since session start
        (sh.SessionHealth(started=100.0), 110.0, False),
        # exactly at window: strict '>' -> not stale
        (sh.SessionHealth(started=100.0), 130.0, False),
        # past window, no audio ever -> stale (session-start reference)
        (sh.SessionHealth(started=100.0), 130.5, True),
        # recent audio overrides an old session start
        (sh.SessionHealth(started=0.5, last_audio=990.0), 1000.0, False),
        # old audio past the window -> stale
        (sh.SessionHealth(started=1.0, last_audio=900.0), 1000.0, True),
        # latched -> stale even with fresh audio
        (sh.SessionHealth(started=999.0, last_audio=1000.0, latched=True), 1000.0, True),
    ],
)
def test_is_stale_table(state, now, expected):
    assert sh.is_stale(state, now, W) is expected


def test_note_audio_stamps_but_does_not_clear_latch():
    s = sh.note_audio(sh.mark_stale(sh.SessionHealth(started=0.0)), now=50.0)
    assert s.last_audio == 50.0
    assert s.latched is True
    assert sh.is_stale(s, 50.0, W) is True


def test_mark_stale_latches():
    assert sh.mark_stale(sh.SessionHealth()).latched is True


def test_reset_clears_all_three():
    s = sh.reset(now=500.0)
    assert s == sh.SessionHealth(started=500.0, last_audio=None, latched=False)
    assert sh.is_stale(s, 500.0 + W, W) is False
