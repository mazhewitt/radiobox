#!/usr/bin/env python3
"""Orchestrator-targeted eval runner.

Walks `sounds/manifest.toml`, POSTs each WAV to `/listen` on the configured
orchestrator, and compares the response envelope against the manifest's
expected tool/entity. Sleeps 10s after any turn that started playback (and
sends a `stop.wav` first) so we don't hammer the BBC.

Unlike `crates/radiobox-voice/tests/eval_corpus.rs`, this hits the deployed
orchestrator and therefore exercises whichever dispatch path is currently
configured (ASR fast-path or audio→gemma fallback). That makes it the
right harness to gate task 8.3 — verifying the ASR rollout against UTM
end-to-end.

Usage:
  ORCH_URL=http://192.168.64.5:8080 python3 scripts/eval-orchestrator.py

Optional env:
  PLAY_GAP_SECS=10   sleep between turns that started playback (default 10)
  STOP_WAV=sounds/stop.wav  WAV to send to release playback after a play
"""
from __future__ import annotations

import os
import sys
import time
import tomllib
import uuid
import urllib.request
from pathlib import Path
from urllib.error import HTTPError, URLError

ORCH_URL = os.environ.get("ORCH_URL", "http://192.168.64.5:8080")
PLAY_GAP_SECS = int(os.environ.get("PLAY_GAP_SECS", "10"))
SOUNDS_DIR = Path(__file__).resolve().parent.parent / "sounds"
MANIFEST_PATH = SOUNDS_DIR / "manifest.toml"
STOP_WAV = Path(os.environ.get("STOP_WAV", str(SOUNDS_DIR / "stop.wav")))
TIMEOUT_S = 30

# Tools that mean the resolver started (or attempted) playback. We send a
# stop+sleep after these to avoid back-to-back BBC requests.
PLAYBACK_TOOLS = {"play_live_radio", "play_audio", "search_bbc_sounds"}


def post_listen(wav_path: Path, turn_id: str) -> dict:
    """Multipart POST a WAV to /listen, return parsed JSON body."""
    boundary = "----eval-" + uuid.uuid4().hex
    body = []
    # file part
    body.append(f"--{boundary}\r\n".encode())
    body.append(
        f'Content-Disposition: form-data; name="file"; filename="{wav_path.name}"\r\n'.encode()
    )
    body.append(b"Content-Type: audio/wav\r\n\r\n")
    body.append(wav_path.read_bytes())
    body.append(b"\r\n")
    # source part
    body.append(f"--{boundary}\r\n".encode())
    body.append(b'Content-Disposition: form-data; name="source"\r\n\r\ncli\r\n')
    body.append(f"--{boundary}--\r\n".encode())
    payload = b"".join(body)

    req = urllib.request.Request(
        f"{ORCH_URL}/listen",
        data=payload,
        method="POST",
        headers={
            "Content-Type": f"multipart/form-data; boundary={boundary}",
            "X-Radiobox-Turn": turn_id,
        },
    )
    with urllib.request.urlopen(req, timeout=TIMEOUT_S) as resp:
        import json

        return json.loads(resp.read().decode())


def actual_entity(envelope: dict) -> str | None:
    """Extract the entity-equivalent value from a /listen response, mirroring
    `crates/radiobox-voice/src/eval.rs::describe`."""
    tool = envelope.get("tool")
    result = envelope.get("result") or {}
    if tool == "play_live_radio":
        return result.get("station_id")
    if tool == "play_audio":
        # Resolver returns canonical programme_id (or echoes the heard name on tier3 miss)
        return result.get("programme_id") or result.get("programme") or result.get("heard_text")
    if tool == "playback_control":
        return result.get("action")
    if tool == "search_bbc_sounds":
        return result.get("query")
    if tool == "now_playing":
        return None
    if tool == "add_to_shopping_list":
        return result.get("item")
    if tool == "start_timer":
        v = result.get("duration_secs")
        return str(v) if v is not None else None
    if tool == "extend_timer":
        v = result.get("delta_secs")
        return str(v) if v is not None else None
    if tool in {"cancel_timer", "pause_timer", "resume_timer", "query_timer", "stop_everything"}:
        return None
    return None


def classify(entry: dict, envelope: dict) -> tuple[str, str]:
    """Return (outcome, detail). Outcome is one of pass / tool_mismatch /
    entity_mismatch / expected_unresolved_but_resolved / error."""
    err = envelope.get("error")
    expect_unresolved = entry.get("expect_unresolved", False)

    if err:
        if expect_unresolved:
            return ("pass", f"errored as expected: {err.get('kind')}")
        return ("error", f"{err.get('kind')}: {err.get('message')}")

    actual_tool = envelope.get("tool")
    if expect_unresolved:
        return (
            "expected_unresolved_but_resolved",
            f"expected unresolved, got {actual_tool}",
        )

    expected_tool = entry["tool"]
    if actual_tool != expected_tool:
        return ("tool_mismatch", f"want {expected_tool}, got {actual_tool}")

    a_ent = actual_entity(envelope)
    if expected_tool == "playback_control":
        want = entry.get("action")
        if a_ent != want:
            return ("entity_mismatch", f"want action {want!r}, got {a_ent!r}")
    else:
        want = entry.get("entity")
        if want is not None:
            if a_ent is None:
                return ("entity_mismatch", f"want {want!r}, got None")
            if want.lower() != a_ent.lower():
                return ("entity_mismatch", f"want {want!r}, got {a_ent!r}")
    return ("pass", "")


def main() -> int:
    if not MANIFEST_PATH.exists():
        print(f"manifest not found: {MANIFEST_PATH}", file=sys.stderr)
        return 2
    if not STOP_WAV.exists():
        print(f"stop wav not found: {STOP_WAV}", file=sys.stderr)
        return 2

    manifest = tomllib.loads(MANIFEST_PATH.read_text())
    entries = manifest.get("entry", [])
    if not entries:
        print("manifest has no entries", file=sys.stderr)
        return 2

    print(f"orchestrator={ORCH_URL}  entries={len(entries)}  play_gap={PLAY_GAP_SECS}s")
    print()

    results: list[tuple[dict, str, str, dict | None]] = []
    started_at = time.time()

    for i, entry in enumerate(entries, 1):
        wav = SOUNDS_DIR / entry["file"]
        turn_id = str(uuid.uuid4())
        print(f"[{i:2d}/{len(entries)}] {entry['file']:<48s} turn={turn_id[:8]} ", end="", flush=True)
        if not wav.exists():
            print(f"SKIP (file missing)")
            results.append((entry, "error", "file missing", None))
            continue
        try:
            env = post_listen(wav, turn_id)
        except (HTTPError, URLError, TimeoutError, OSError) as e:
            print(f"ERROR (transport): {e}")
            results.append((entry, "error", f"transport: {e}", None))
            continue

        outcome, detail = classify(entry, env)
        print(f"{outcome.upper():<6s}  {detail}")
        results.append((entry, outcome, detail, env))

        # If this turn started playback, let it play for PLAY_GAP_SECS so the
        # audio is actually audible (not a few-ms blip), THEN send stop to
        # release the resolver before the next turn. Order matters: sleep
        # first while the stream is live, stop second.
        actual_tool = env.get("tool")
        if (
            outcome != "error"
            and actual_tool in PLAYBACK_TOOLS
            and (env.get("result") or {}).get("state") in ("playing", "starting", None)
        ):
            print(f"   (playing — sleep {PLAY_GAP_SECS}s before stop)")
            time.sleep(PLAY_GAP_SECS)
            try:
                stop_env = post_listen(STOP_WAV, str(uuid.uuid4()))
                _ = stop_env  # ignore body; we just want to release the resolver
            except Exception as e:
                print(f"   (stop failed: {e})")

    elapsed = time.time() - started_at
    print()
    print("=" * 72)
    print(f"completed in {elapsed:.1f}s ({len(entries)} entries)")

    # Summary
    by_outcome: dict[str, int] = {}
    for (_, outcome, _, _) in results:
        by_outcome[outcome] = by_outcome.get(outcome, 0) + 1
    total = len(results)
    passed = by_outcome.get("pass", 0)
    pct = 100.0 * passed / total if total else 0.0
    print(f"Total: {total}, Passed: {passed} ({pct:.1f}%)")
    for outcome, count in sorted(by_outcome.items()):
        print(f"  {outcome:<40s} {count}")

    # Per-tool breakdown
    print()
    print("Per expected tool:")
    by_tool: dict[str, tuple[int, int]] = {}
    for (entry, outcome, _, _) in results:
        t = entry["tool"]
        p, total_t = by_tool.get(t, (0, 0))
        if outcome == "pass":
            p += 1
        total_t += 1
        by_tool[t] = (p, total_t)
    for tool in sorted(by_tool):
        p, total_t = by_tool[tool]
        pct = 100.0 * p / total_t if total_t else 0.0
        print(f"  {tool:<24s} {p}/{total_t} ({pct:.1f}%)")

    # Failure detail
    failures = [(e, o, d, env) for (e, o, d, env) in results if o != "pass"]
    if failures:
        print()
        print("Failures:")
        for (entry, outcome, detail, env) in failures:
            heard = (env or {}).get("result", {}).get("heard_text") if env else None
            print(f"  {entry['file']:<48s} {outcome:<32s} {detail}")
            if heard:
                print(f"      heard: {heard!r}")

    return 0 if passed == total else 1


if __name__ == "__main__":
    sys.exit(main())
