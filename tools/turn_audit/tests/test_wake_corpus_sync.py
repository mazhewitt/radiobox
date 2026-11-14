"""High-water sync of NAS clips + spans into the local wake corpus.

Fake transport only: never the NAS, never the real corpus.
"""
import json

import pytest

import wake_corpus_sync as sync_mod
from wake_corpus_sync import CLIPS_ROOT, SPANS_ROOT, sync

TS = "2026-08-01T10:00:00.000000000Z"


def _span(day, turn_id, speech_ms):
    return json.dumps({
        "ts": f"{day}T10:00:00.000000000Z", "stage": "wake.capture", "turn_id": turn_id,
        "attrs": {"wake_confidence": 0.9, "vad_speech_ms": speech_ms},
    })


class FakeNas:
    """Remote tree: {root: {"date=X": {filename: text}}}. `pull` writes into
    local_dest/remote_subdir like the real tar-over-ssh pull_dir; `list_files`
    reports {subdir: {name: size}} like the real `find | wc -c` listing."""

    def __init__(self):
        self.tree = {CLIPS_ROOT: {}, SPANS_ROOT: {}}
        self.pulls = []
        self.timeouts = []
        self.fail_on = set()

    def add_day(self, day, turn_id="t", speech_ms=400):
        d = f"date={day}"
        self.tree[CLIPS_ROOT].setdefault(d, {})[f"{turn_id}_c0.90.wav"] = "RIFF"
        spans = self.tree[SPANS_ROOT].setdefault(d, {})
        spans["spans.ndjson"] = spans.get("spans.ndjson", "") + _span(day, turn_id, speech_ms) + "\n"

    add_clip = add_day  # same thing: a clip + its span, on any day (late or not)

    def list_files(self, remote_root):
        return {d: {n: len(t.encode()) for n, t in files.items()}
                for d, files in self.tree[remote_root].items()}

    def pull(self, *, remote_root, remote_subdir, local_dest, timeout):
        self.pulls.append((remote_root, remote_subdir))
        self.timeouts.append(timeout)
        if (remote_root, remote_subdir) in self.fail_on:
            raise RuntimeError("ssh exited 255")
        out = local_dest / remote_subdir
        out.mkdir(parents=True, exist_ok=True)
        for name, text in self.tree[remote_root][remote_subdir].items():
            (out / name).write_text(text)


def _run(corpus, nas):
    return sync(corpus, list_files=nas.list_files, pull=nas.pull)


def _state(corpus):
    return json.loads((corpus / sync_mod.STATE_FILE).read_text())


def test_first_run_pulls_everything_and_records_high_water(tmp_path):
    nas = FakeNas()
    nas.add_day("2026-11-01", "a")
    nas.add_day("2026-11-02", "b")
    res = _run(tmp_path, nas)
    assert (tmp_path / "clips/date=2026-11-01/a_c0.90.wav").exists()
    assert (tmp_path / "clips/date=2026-11-02/b_c0.90.wav").exists()
    assert (tmp_path / "spans/date=2026-11-02/spans.ndjson").exists()
    assert _state(tmp_path)["high_water"] == "2026-11-02"
    assert res.new_days == ["2026-11-01", "2026-11-02"]


def test_second_run_with_nothing_new_is_noop_that_says_so(tmp_path, capsys):
    nas = FakeNas()
    nas.add_day("2026-11-01", "a")
    _run(tmp_path, nas)
    before = (tmp_path / sync_mod.STATE_FILE).read_text()
    nas.pulls.clear()
    res = _run(tmp_path, nas)
    assert res.new_days == []
    assert res.new_clips == []
    assert "nothing new" in res.message
    assert nas.pulls == []  # local already matches the NAS listing
    assert (tmp_path / sync_mod.STATE_FILE).read_text() == before


def test_new_days_pull_only_changed_days_and_advance(tmp_path):
    nas = FakeNas()
    nas.add_day("2026-11-01", "a")
    nas.add_day("2026-11-02", "b")
    _run(tmp_path, nas)
    nas.add_day("2026-11-03", "c")
    nas.pulls.clear()
    res = _run(tmp_path, nas)
    assert {s for _, s in nas.pulls} == {"date=2026-11-03"}
    assert res.new_days == ["2026-11-03"]
    assert (tmp_path / "clips/date=2026-11-03/c_c0.90.wav").exists()
    assert _state(tmp_path)["high_water"] == "2026-11-03"


def test_failed_pull_does_not_advance_mark(tmp_path):
    nas = FakeNas()
    nas.add_day("2026-11-01", "a")
    _run(tmp_path, nas)
    before = (tmp_path / sync_mod.STATE_FILE).read_text()
    nas.add_day("2026-11-02", "b")
    nas.fail_on.add((SPANS_ROOT, "date=2026-11-02"))
    with pytest.raises(RuntimeError):
        _run(tmp_path, nas)
    assert (tmp_path / sync_mod.STATE_FILE).read_text() == before


def test_late_clip_for_a_day_before_the_mark_is_pulled(tmp_path):
    # Satellite spool retries / span-export backfill land in OLD date= dirs.
    nas = FakeNas()
    nas.add_day("2026-11-01", "a")
    nas.add_day("2026-11-05", "b")
    _run(tmp_path, nas)
    nas.add_clip("2026-11-01", "late", speech_ms=0)
    res = _run(tmp_path, nas)
    assert (tmp_path / "clips/date=2026-11-01/late_c0.90.wav").exists()
    assert res.new_clips == ["date=2026-11-01/late_c0.90.wav"]
    assert "nothing new" not in res.message
    assert _state(tmp_path)["high_water"] == "2026-11-05"  # mark never regresses
    labels = json.loads((tmp_path / sync_mod.SPAN_LABELS_FILE).read_text())
    assert labels["late"] is False


def test_new_clip_on_the_boundary_day_is_reported_as_new(tmp_path):
    nas = FakeNas()
    nas.add_day("2026-11-15", "morning")
    _run(tmp_path, nas)
    nas.add_clip("2026-11-15", "evening")
    res = _run(tmp_path, nas)
    assert (tmp_path / "clips/date=2026-11-15/evening_c0.90.wav").exists()
    assert "nothing new" not in res.message
    assert res.new_clips == ["date=2026-11-15/evening_c0.90.wav"]
    assert res.new_days == ["2026-11-15"]


def test_partial_local_day_is_repulled(tmp_path):
    nas = FakeNas()
    nas.add_day("2026-11-01", "a")
    _run(tmp_path, nas)
    (tmp_path / "clips/date=2026-11-01/a_c0.90.wav").write_text("RI")  # truncated
    nas.pulls.clear()
    _run(tmp_path, nas)
    assert nas.pulls == [(CLIPS_ROOT, "date=2026-11-01")]
    assert (tmp_path / "clips/date=2026-11-01/a_c0.90.wav").read_text() == "RIFF"


def test_every_pull_is_bounded_by_a_timeout(tmp_path):
    nas = FakeNas()
    nas.add_day("2026-11-01", "a")
    _run(tmp_path, nas)
    assert nas.timeouts and all(t and t > 0 for t in nas.timeouts)


def test_parse_remote_listing_from_find_wc():
    out = (
        "   4 ./date=2026-11-01/a_c0.90.wav\n"
        " 123 ./date=2026-11-01/spans.ndjson\n"
        "   9 ./date=2026-11-02/b_c0.90.wav\n"
        " 136 total\n"
    )
    assert sync_mod.parse_remote_listing(out) == {
        "date=2026-11-01": {"a_c0.90.wav": 4, "spans.ndjson": 123},
        "date=2026-11-02": {"b_c0.90.wav": 9},
    }


def test_corrupt_state_falls_back_to_full_pull(tmp_path):
    nas = FakeNas()
    nas.add_day("2026-11-01", "a")
    nas.add_day("2026-11-02", "b")
    (tmp_path / sync_mod.STATE_FILE).write_text("{not json")
    _run(tmp_path, nas)
    assert {s for _, s in nas.pulls} == {"date=2026-11-01", "date=2026-11-02"}
    assert _state(tmp_path)["high_water"] == "2026-11-02"


def test_label_join_written_from_pulled_spans(tmp_path):
    nas = FakeNas()
    nas.add_day("2026-11-01", "spoke", speech_ms=400)
    nas.add_day("2026-11-05", "silent", speech_ms=0)
    _run(tmp_path, nas)
    labels = json.loads((tmp_path / sync_mod.SPAN_LABELS_FILE).read_text())
    assert labels == {"spoke": True, "silent": False}
