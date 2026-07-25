from pathlib import Path

import clips


def test_parse_clip_filename():
    p = Path("20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav")
    info = clips.parse_clip_filename(p)
    assert info is not None
    assert info.turn_id == "911ce25a-5cbe-48e5-ad64-f5c6e0247371"
    assert info.ts == "20260724T175646Z"
    assert info.confidence == 0.9868


def test_parse_clip_filename_rejects_non_matching():
    assert clips.parse_clip_filename(Path("transcripts.json")) is None
    assert clips.parse_clip_filename(Path("not_a_clip.wav")) is None


def test_list_clips_sorted_and_filters_non_matching(tmp_path):
    day_dir = tmp_path / "date=2026-07-24"
    day_dir.mkdir()
    (day_dir / "20260724T175804Z_4daae538-e9ab-4f2d-a7fc-972983513ebf_c0.8559.wav").write_bytes(b"")
    (day_dir / "20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav").write_bytes(b"")
    (day_dir / "eval-manifest.toml").write_text("")
    result = clips.list_clips(day_dir)
    assert [c.ts for c in result] == ["20260724T175646Z", "20260724T175804Z"]


def test_list_clips_missing_dir_returns_empty(tmp_path):
    assert clips.list_clips(tmp_path / "does-not-exist") == []


def test_pull_day_clips_skips_pull_when_sentinel_present(tmp_path, monkeypatch):
    dest = tmp_path / "date=2026-07-24"
    dest.mkdir()
    (dest / clips.PULL_COMPLETE_SENTINEL).touch()

    calls = []
    monkeypatch.setattr(
        clips.nas_transport, "pull_dir",
        lambda **kw: calls.append(kw),
    )

    result = clips.pull_day_clips(date="2026-07-24", local_root=tmp_path)
    assert result == dest
    assert calls == []  # no pull attempted -- sentinel says it's already complete


def test_pull_day_clips_repulls_partial_extraction_missing_sentinel(tmp_path, monkeypatch):
    # A directory with *.wav files but no sentinel represents a partial
    # pull (network drop mid-tar-stream, killed process) -- it must NOT
    # be trusted as complete just because some clips exist.
    dest = tmp_path / "date=2026-07-24"
    dest.mkdir()
    (dest / "20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav").write_bytes(b"")

    calls = []

    def fake_pull_dir(**kw):
        calls.append(kw)

    monkeypatch.setattr(clips.nas_transport, "pull_dir", fake_pull_dir)

    result = clips.pull_day_clips(date="2026-07-24", local_root=tmp_path)
    assert result == dest
    assert len(calls) == 1  # pull WAS attempted despite existing *.wav files
    assert (dest / clips.PULL_COMPLETE_SENTINEL).is_file()  # sentinel written after success


def test_pull_day_clips_writes_sentinel_after_successful_pull(tmp_path, monkeypatch):
    dest = tmp_path / "date=2026-07-24"

    def fake_pull_dir(**kw):
        # Simulate what a real pull does: create the dest dir with clips.
        dest.mkdir(parents=True, exist_ok=True)
        (dest / "20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav").write_bytes(b"")

    monkeypatch.setattr(clips.nas_transport, "pull_dir", fake_pull_dir)

    clips.pull_day_clips(date="2026-07-24", local_root=tmp_path)
    assert (dest / clips.PULL_COMPLETE_SENTINEL).is_file()
