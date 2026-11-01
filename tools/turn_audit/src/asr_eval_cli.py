"""radiobox-asr-eval: build the prod-corpus ASR eval set, draft reference
transcripts, and serve the human labelling page.

    radiobox-asr-eval build --out DIR      # freeze audio + manifest, pick holdout
    radiobox-asr-eval draft --out DIR --labeller large-v3|gemini [--split holdout|all]
    radiobox-asr-eval run --out DIR --name NAME --server URL [--split dev]
    radiobox-asr-eval autogold --out DIR --partners a,b    # dev: Gemini + whisper agreement
    radiobox-asr-eval label --out DIR [--split dev]        # http://127.0.0.1:8765
    radiobox-asr-eval score --out DIR [--split dev]

Design: .scratch/asr-prod-corpus-eval/01-design.md. Every stage is
idempotent and resumable: re-running skips work already on disk.
"""
from __future__ import annotations

import argparse
import base64
import contextlib
import csv
import json
import os
import socket
import subprocess
import sys
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path

import asr_eval
import clips
import span_parse

DEFAULT_TURN_AUDIT_ROOT = Path("/usr/local/var/radiobox/turn-audit")
DEFAULT_LOKI_URL = "http://192.168.1.9:3100"
HOLDOUT_QUOTAS = {"divergence": 40, "short": 25, "entity": 35}
HOLDOUT_SEED = 20261101
MANIFEST_FIELDS = (
    "clip", "turn_id", "date", "split", "stratum", "bucket", "trim_ms", "prod_transcript",
)
DEFAULT_GEMINI_MODEL = "gemini-3.7-flash"

# Transcription, not description: the wake-label prompt asks Gemini to judge
# room-vs-broadcast, which is the wrong task here. The device name is not
# mentioned (same no-priming rule as wake_labels_cli.GEMMA_PROMPT): a primed
# labeller "hears" it in media speech.
GEMINI_TRANSCRIBE_PROMPT = (
    "This audio clip was recorded by a microphone in a home. Transcribe the "
    "words spoken in it verbatim, in English. Do not answer, act on, translate "
    "or comment on what is said. Output only the transcript on one line. If no "
    "words are spoken, output exactly: <none>"
)


def _fetch_capture_spans(loki_url: str, date: str, cache_dir: Path) -> list[span_parse.Span]:
    """wake.capture spans for one UTC day, cached as raw lines.

    Shells out to curl: on the Studio, macOS Local Network privacy blocks the
    uv Python's own LAN sockets ("No route to host") while system curl is
    allowed. The nightly audit runs under launchd and is unaffected.
    """
    cache = cache_dir / f"date={date}.ndjson"
    if not cache.is_file():
        start = datetime.fromisoformat(date).replace(tzinfo=timezone.utc)
        end = start + timedelta(days=1)
        out = subprocess.run(
            [
                "curl", "-sS", "--fail", "-m", "60", "-G",
                f"{loki_url}/loki/api/v1/query_range",
                "--data-urlencode",
                'query={unit="radiobox-wakeword.service"} |= "wake.capture"',
                "--data-urlencode", f"start={int(start.timestamp() * 1e9)}",
                "--data-urlencode", f"end={int(end.timestamp() * 1e9)}",
                "--data-urlencode", "limit=5000",
            ],
            check=True, capture_output=True, text=True,
        ).stdout
        lines = [
            line
            for stream in json.loads(out).get("data", {}).get("result", [])
            for _, line in stream.get("values", [])
        ]
        cache_dir.mkdir(parents=True, exist_ok=True)
        cache.write_text("\n".join(json.dumps(line) for line in lines) + "\n")
    spans = []
    for raw in cache.read_text().splitlines():
        if raw.strip():
            s = span_parse.parse_span_line(json.loads(raw))
            if s is not None:
                spans.append(s)
    return spans


def _load_turns(report_root: Path) -> dict[str, dict]:
    turns: dict[str, dict] = {}
    for f in sorted(report_root.glob("date=*/turns.ndjson")):
        for line in f.read_text().splitlines():
            if line.strip():
                r = json.loads(line)
                turns[r["turn_id"]] = r
    return turns


def cmd_build(args: argparse.Namespace) -> int:
    out: Path = args.out
    audio_dir = out / "audio"
    audio_dir.mkdir(parents=True, exist_ok=True)
    turns = _load_turns(args.turn_audit_root / "reports")

    rows, excluded, pool = [], [], []
    day_dirs = sorted((args.turn_audit_root / "clips").glob("date=*"))
    for day_dir in day_dirs:
        date = day_dir.name.removeprefix("date=")
        day_clips = clips.list_clips(day_dir)
        if not day_clips:
            continue
        bailed = asr_eval.window1_bailed(
            _fetch_capture_spans(args.loki_url, date, out / "spans")
        )
        for info in day_clips:
            rec = turns.get(info.turn_id)
            reason = (
                "no audit turn record" if rec is None
                else asr_eval.exclusion_reason(rec, date=date, w1_bailed=bailed)
            )
            if reason:
                excluded.append({"clip": info.path.name, "date": date, "reason": reason})
                continue
            trim_ms = asr_eval.prod_input_trim_ms(date)
            dest = audio_dir / info.path.name
            if not dest.is_file():
                dest.write_bytes(asr_eval.trim_wav(info.path.read_bytes(), trim_ms))
            s = asr_eval.stratum(rec)
            rows.append({
                "clip": info.path.name, "turn_id": info.turn_id, "date": date,
                "stratum": s, "bucket": rec.get("bucket"), "trim_ms": trim_ms,
                "prod_transcript": rec.get("prod_raw_transcript"),
            })
            pool.append(asr_eval.EvalItem(info.path.name, info.turn_id, date, s))

    holdout = {i.clip for i in asr_eval.pick_holdout(pool, HOLDOUT_QUOTAS, seed=HOLDOUT_SEED)}
    for r in rows:
        r["split"] = "holdout" if r["clip"] in holdout else "dev"
    with (out / "manifest.csv").open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=MANIFEST_FIELDS)
        w.writeheader()
        w.writerows(rows)
    with (out / "excluded.csv").open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=("clip", "date", "reason"))
        w.writeheader()
        w.writerows(excluded)

    by_reason: dict[str, int] = {}
    for e in excluded:
        by_reason[e["reason"]] = by_reason.get(e["reason"], 0) + 1
    by_split_stratum: dict[tuple[str, str], int] = {}
    for r in rows:
        k = (r["split"], r["stratum"])
        by_split_stratum[k] = by_split_stratum.get(k, 0) + 1
    print(f"eligible clips: {len(rows)}  excluded: {len(excluded)}")
    for k, v in sorted(by_reason.items(), key=lambda kv: -kv[1]):
        print(f"  excluded  {v:5}  {k}")
    for (split, s), v in sorted(by_split_stratum.items()):
        print(f"  {split:8} {s:11} {v}")
    return 0


def cmd_preroll_variant(args: argparse.Namespace) -> int:
    """Rebuild the split's audio as if prod's ASR preroll were --preroll-ms
    instead of 600 ms, from the 2000 ms-preroll clips. Clips saved before the
    clip-preroll cutover only hold 600 ms and are copied unchanged."""
    out: Path = args.out
    dest_dir = out / f"audio-preroll{args.preroll_ms}"
    dest_dir.mkdir(exist_ok=True)
    clip_root = args.turn_audit_root / "clips"
    extended = 0
    for r in _split_rows(out, args.split):
        src = clip_root / f"date={r['date']}" / r["clip"]
        if int(r["trim_ms"]) == 0:
            data = src.read_bytes()
        else:
            data = asr_eval.trim_wav(src.read_bytes(), 2000 - args.preroll_ms)
            extended += 1
        (dest_dir / r["clip"]).write_bytes(data)
    print(f"{dest_dir}: {extended} clips with {args.preroll_ms} ms preroll "
          f"(others predate the 2000 ms clip preroll and are unchanged)")
    return 0


def read_manifest(out: Path) -> list[dict]:
    with (out / "manifest.csv").open(newline="") as f:
        return list(csv.DictReader(f))


def _gemini_transcribe(path: Path, *, model: str) -> str:
    import urllib.request

    key = os.environ.get("GEMINI_API_KEY", "")
    if not key:
        raise RuntimeError("GEMINI_API_KEY is not set")
    body = json.dumps({
        "contents": [{"parts": [
            {"text": GEMINI_TRANSCRIBE_PROMPT},
            {"inline_data": {"mime_type": "audio/wav",
                             "data": base64.b64encode(path.read_bytes()).decode()}},
        ]}],
        "generationConfig": {"temperature": 0},
    }).encode()
    # Key in a header, never the query string (shell history, proxy logs).
    req = urllib.request.Request(
        f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent",
        body, {"Content-Type": "application/json", "x-goog-api-key": key},
    )
    with urllib.request.urlopen(req, timeout=120) as resp:
        data = json.load(resp)
    parts = ((data.get("candidates") or [{}])[0].get("content") or {}).get("parts") or []
    text = " ".join(str(p.get("text", "")) for p in parts).strip()
    return "" if text == "<none>" else text


def cmd_draft(args: argparse.Namespace) -> int:
    out: Path = args.out
    rows = [r for r in read_manifest(out) if args.split == "all" or r["split"] == args.split]
    paths = [out / "audio" / r["clip"] for r in rows]
    drafts_dir = out / "drafts"
    drafts_dir.mkdir(exist_ok=True)

    if args.labeller == "large-v3":
        import transcribe

        transcribe.transcribe_clips(paths, cache_path=drafts_dir / "large-v3.json")
        print(f"large-v3 drafts: {len(paths)} clips -> {drafts_dir / 'large-v3.json'}")
        return 0

    cache_path = drafts_dir / f"{args.labeller}.json"
    cache = json.loads(cache_path.read_text()) if cache_path.is_file() else {}
    todo = [p for p in paths if p.name not in cache]
    print(f"{args.labeller}: {len(todo)} to transcribe ({len(paths) - len(todo)} cached)")
    for n, p in enumerate(todo, 1):
        try:
            cache[p.name] = _gemini_transcribe(p, model=args.gemini_model)
        except Exception as exc:  # keep going; a rerun retries the gaps
            print(f"  {p.name}: {exc}", file=sys.stderr)
            continue
        if n % 10 == 0 or n == len(todo):
            cache_path.write_text(json.dumps(cache, indent=2, sort_keys=True))
            print(f"  {n}/{len(todo)}")
    cache_path.write_text(json.dumps(cache, indent=2, sort_keys=True))
    return 0


def gold_path(out: Path, split: str) -> Path:
    """The holdout's gold is Maz's hand labels; dev's mixes auto + human."""
    return out / ("gold.csv" if split == "holdout" else f"gold-{split}.csv")


def results_dir(out: Path, split: str) -> Path:
    return out / "results" / split


def _split_rows(out: Path, split: str) -> list[dict]:
    return [r for r in read_manifest(out) if split == "all" or r["split"] == split]


@contextlib.contextmanager
def _asr_server(args: argparse.Namespace):
    """Yield a server URL: --server as given, or a radiobox-asr-server this
    run starts on --port with --model and --prompt-file and stops after."""
    if args.server:
        yield args.server
        return
    env = dict(os.environ, RUST_LOG="warn",
               RADIOBOX_ASR_BIND_ADDR=f"127.0.0.1:{args.port}",
               RADIOBOX_ASR_MODEL_PATH=str(args.model))
    env.pop("RADIOBOX_ASR_INITIAL_PROMPT", None)
    if args.prompt_file:
        prompt = args.prompt_file.read_text().strip()
        if prompt:
            env["RADIOBOX_ASR_INITIAL_PROMPT"] = prompt
    log = (results_dir(args.out, args.split) / f"{args.name}.server.log").open("w")
    proc = subprocess.Popen([str(args.asr_server)], env=env, stdout=log, stderr=log)
    try:
        deadline = time.monotonic() + 300
        while True:
            if proc.poll() is not None:
                raise RuntimeError(f"asr server exited rc={proc.returncode}; see {log.name}")
            with socket.socket() as sock:
                if sock.connect_ex(("127.0.0.1", args.port)) == 0:
                    break
            if time.monotonic() > deadline:
                raise RuntimeError("asr server did not bind within 300 s")
            time.sleep(0.3)
        yield f"http://127.0.0.1:{args.port}"
    finally:
        proc.terminate()
        proc.wait(timeout=30)
        log.close()


def cmd_run(args: argparse.Namespace) -> int:
    """Transcribe the split through radiobox-asr-server, via the Rust
    eval-asr harness: same gRPC client and server-measured latency as the
    2026-11-01 latency runs, so numbers are comparable to prod."""
    if not args.server and not args.model:
        raise SystemExit("run: give --server URL, or --model PATH [--prompt-file FILE]")
    out: Path = args.out
    rows = _split_rows(out, args.split)
    rdir = results_dir(out, args.split)
    rdir.mkdir(parents=True, exist_ok=True)
    manifest = rdir / f"{args.name}.eval-asr.toml"
    manifest.write_text("".join(
        f'[[entry]]\nfile = "{(out / args.audio_dir / r["clip"]).resolve()}"\ntranscript = "-"\n\n'
        for r in rows
    ))
    with _asr_server(args) as server:
        proc = subprocess.run(
            [str(args.eval_asr), "--manifest", str(manifest), "--server", server,
             "--timeout-ms", str(args.timeout_ms)],
            capture_output=True, text=True,
        )
    if proc.returncode not in (0, 1):  # 1 = harness gate FAIL, still has rows
        print(proc.stderr[-2000:], file=sys.stderr)
        return proc.returncode
    results = [
        {"clip": r["file"], "transcript": r["actual"], "server_ms": r["server_dur_ms"],
         "error": r["error"]}
        for r in csv.DictReader(proc.stdout.splitlines())
    ]
    (rdir / f"{args.name}.jsonl").write_text(
        "".join(json.dumps(r) + "\n" for r in results)
    )
    errors = sum(bool(r["error"]) for r in results)
    print(f"{args.name}: {len(results)} transcripts ({errors} errors) -> {rdir / args.name}.jsonl")
    return 0


def cmd_run_mlx(args: argparse.Namespace) -> int:
    """Transcribe the split in-process with an mlx-audio STT model (Parakeet,
    Granite Speech, Moonshine, SenseVoice, ...). Latency is in-process wall
    time after one warm-up call: indicative only, not comparable to the
    gRPC server numbers until the model has a serving path.

    Needs mlx-audio, which is not a package dependency:
      uv run --with mlx-audio --with jinja2 radiobox-asr-eval run-mlx ...
    """
    from mlx_audio.stt.utils import load_model

    out: Path = args.out
    rows = _split_rows(out, args.split)
    rdir = results_dir(out, args.split)
    rdir.mkdir(parents=True, exist_ok=True)
    kwargs: dict = {}
    if args.hotwords_file:
        kwargs["hotwords"] = [
            w.strip() for w in args.hotwords_file.read_text().split(",") if w.strip()
        ]
    if args.language:
        kwargs["language"] = args.language

    model = load_model(args.hf_model)
    paths = [out / args.audio_dir / r["clip"] for r in rows]
    model.generate(str(paths[0]), **kwargs)  # warm-up: compile + caches

    results = []
    for p in paths:
        t0 = time.monotonic()
        try:
            text = str(getattr(model.generate(str(p), **kwargs), "text", "")).strip()
            err = ""
        except Exception as exc:  # one bad clip must not sink the run
            text, err = "", str(exc)
        results.append({"clip": p.name, "transcript": text,
                        "server_ms": int((time.monotonic() - t0) * 1000), "error": err})
    (rdir / f"{args.name}.jsonl").write_text("".join(json.dumps(r) + "\n" for r in results))
    errors = sum(bool(r["error"]) for r in results)
    print(f"{args.name}: {len(results)} transcripts ({errors} errors) -> {rdir / args.name}.jsonl")
    return 0


def _load_results(out: Path, split: str, name: str) -> dict[str, str]:
    p = results_dir(out, split) / f"{name}.jsonl"
    return {r["clip"]: r["transcript"] for r in map(json.loads, p.read_text().splitlines())
            if not r["error"]}


def _load_hypotheses(out: Path, split: str) -> dict[str, tuple[dict[str, str], list[int]]]:
    """name -> ({clip: transcript}, [latency ms]). Includes prod's live
    transcript and the labeller drafts as comparison rows."""
    models: dict[str, tuple[dict[str, str], list[int]]] = {
        "prod (live medium.en)": ({r["clip"]: r["prod_transcript"] for r in read_manifest(out)}, []),
    }
    for name in ("large-v3", "gemini"):
        p = out / "drafts" / f"{name}.json"
        if p.is_file():
            models[f"{name} (labeller draft)"] = (json.loads(p.read_text()), [])
    for p in sorted(results_dir(out, split).glob("*.jsonl")):
        hyps, lat = {}, []
        for line in p.read_text().splitlines():
            r = json.loads(line)
            if r["error"]:
                continue
            hyps[r["clip"]] = r["transcript"]
            if r["server_ms"]:
                lat.append(int(r["server_ms"]))
        models[p.stem] = (hyps, lat)
    return models


def cmd_score(args: argparse.Namespace) -> int:
    import asr_eval_score as sc

    gold = asr_eval.read_gold(gold_path(args.out, args.split))
    if not gold:
        print(f"no {gold_path(args.out, args.split).name} labels yet", file=sys.stderr)
        return 1
    strata = {r["clip"]: r["stratum"] for r in read_manifest(args.out)}
    names = sorted({strata[g["clip"]] for g in gold})
    pct = lambda a, b: f"{100 * a / b:.0f}%" if b else "–"
    header = ("| model | command match | " + " | ".join(names)
              + " | empty | WER | media → command | p50 / p95 ms |")
    lines = [header, "|" + "---|" * (header.count("|") - 1)]
    for name, (hyps, lat) in _load_hypotheses(args.out, args.split).items():
        s = sc.score_model(gold, hyps)
        per = []
        for st in names:
            sub = sc.score_model([g for g in gold if strata[g["clip"]] == st], hyps)
            per.append(f"{sub.command_match}/{sub.n_commands}")
        lat = sorted(lat)
        lat_txt = f"{lat[len(lat) // 2]} / {lat[int(len(lat) * 0.95)]}" if lat else "–"
        miss = f" ({s.missing} missing)" if s.missing else ""
        lines.append(
            f"| {name}{miss} | **{s.command_match}/{s.n_commands}** ({pct(s.command_match, s.n_commands)}) | "
            + " | ".join(per)
            + f" | {s.empty} | {s.mean_wer:.2f} | {s.media_nonempty}/{s.n_media} | {lat_txt} |"
        )
    report = "\n".join(lines) + "\n"
    print(report)
    if args.diffs:
        for name, (hyps, _) in _load_hypotheses(args.out, args.split).items():
            if name != args.diffs:
                continue
            for g in gold:
                if g["flag"] == "ok" and g["clip"] in hyps:
                    ref, hyp = sc.command(g["gold"]), sc.command(hyps[g["clip"]])
                    if ref != hyp:
                        print(f"[{strata[g['clip']]}] gold={ref!r}  got={hyp!r}")
    (args.out / f"report-{args.split}.md").write_text(report)
    return 0


def cmd_autogold(args: argparse.Namespace) -> int:
    """Auto-label a split where Gemini agrees with a whisper partner (see
    asr_eval_score.auto_label); everything else is left for `label`."""
    import asr_eval_score as sc

    out: Path = args.out
    gemini = json.loads((out / "drafts" / "gemini.json").read_text())
    partners = [_load_results(out, args.split, n) for n in args.partners.split(",")]
    gpath = gold_path(out, args.split)
    labelled = {r["clip"] for r in asr_eval.read_gold(gpath)}
    rows = _split_rows(out, args.split)
    accepted = queued = 0
    for r in rows:
        if r["clip"] in labelled:
            continue
        if r["clip"] not in gemini or any(r["clip"] not in p for p in partners):
            print(f"  {r['clip']}: missing a draft or partner result; queued", file=sys.stderr)
            queued += 1
            continue
        text = sc.auto_label(gemini[r["clip"]], [p[r["clip"]] for p in partners])
        if text is None:
            queued += 1
            continue
        asr_eval.upsert_gold(gpath, clip=r["clip"], turn_id=r["turn_id"], gold=text,
                             flag="ok", source="auto")
        accepted += 1
    print(f"{args.split}: auto-labelled {accepted}, human queue {queued}, "
          f"already labelled {len(labelled)} -> {gpath.name}")
    return 0


def cmd_label(args: argparse.Namespace) -> int:
    import asr_eval_label

    asr_eval_label.serve(args.out, split=args.split, host=args.host, port=args.port)
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="radiobox-asr-eval", description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)

    b = sub.add_parser("build", help="freeze audio + manifest from the turn-audit cache")
    b.add_argument("--out", type=Path, required=True)
    b.add_argument("--turn-audit-root", type=Path, default=DEFAULT_TURN_AUDIT_ROOT)
    b.add_argument("--loki-url", default=DEFAULT_LOKI_URL)
    b.set_defaults(fn=cmd_build)

    d = sub.add_parser("draft", help="draft reference transcripts with a labeller model")
    d.add_argument("--out", type=Path, required=True)
    d.add_argument("--labeller", choices=("large-v3", "gemini"), required=True)
    d.add_argument("--split", choices=("holdout", "dev", "all"), default="holdout")
    d.add_argument("--gemini-model", default=DEFAULT_GEMINI_MODEL,
                   help="sends clip audio off-LAN (needs GEMINI_API_KEY)")
    d.set_defaults(fn=cmd_draft)

    r = sub.add_parser("run", help="transcribe a split through radiobox-asr-server")
    r.add_argument("--out", type=Path, required=True)
    r.add_argument("--name", required=True, help="results name, e.g. medium.en__sentence")
    r.add_argument("--server", help="an already-running server, e.g. http://127.0.0.1:8647")
    r.add_argument("--model", type=Path, help="ggml weights: start a server for this run")
    r.add_argument("--prompt-file", type=Path, help="initial prompt for --model (default none)")
    r.add_argument("--port", type=int, default=8648)
    r.add_argument("--asr-server", type=Path,
                   default=Path("../../target/release/radiobox-asr-server"))
    r.add_argument("--split", choices=("holdout", "dev", "all"), default="holdout")
    r.add_argument("--eval-asr", type=Path, default=Path("../../target/release/eval-asr"))
    r.add_argument("--timeout-ms", type=int, default=10000)
    r.add_argument("--audio-dir", default="audio",
                   help="audio folder under --out, e.g. audio-preroll1400")
    r.set_defaults(fn=cmd_run)

    rm = sub.add_parser("run-mlx", help="transcribe a split in-process with an mlx-audio model")
    rm.add_argument("--out", type=Path, required=True)
    rm.add_argument("--name", required=True, help="results name, e.g. parakeet-v2")
    rm.add_argument("--hf-model", required=True, help="e.g. mlx-community/parakeet-tdt-0.6b-v2")
    rm.add_argument("--split", choices=("holdout", "dev", "all"), default="holdout")
    rm.add_argument("--audio-dir", default="audio")
    rm.add_argument("--hotwords-file", type=Path,
                    help="comma-separated keywords (Granite Speech keyword biasing)")
    rm.add_argument("--language", help="pin the language, for models that take one")
    rm.set_defaults(fn=cmd_run_mlx)

    pv = sub.add_parser("preroll-variant", help="rebuild audio with a longer ASR preroll")
    pv.add_argument("--out", type=Path, required=True)
    pv.add_argument("--preroll-ms", type=int, required=True, choices=range(600, 2001),
                    metavar="600..2000")
    pv.add_argument("--split", choices=("holdout", "dev", "all"), default="holdout")
    pv.add_argument("--turn-audit-root", type=Path, default=DEFAULT_TURN_AUDIT_ROOT)
    pv.set_defaults(fn=cmd_preroll_variant)

    sc = sub.add_parser("score", help="score every model against gold.csv")
    sc.add_argument("--out", type=Path, required=True)
    sc.add_argument("--diffs", help="also list gold/model mismatches for this model name")
    sc.add_argument("--split", choices=("holdout", "dev"), default="holdout")
    sc.set_defaults(fn=cmd_score)

    ag = sub.add_parser("autogold", help="auto-label clips where Gemini agrees with a partner")
    ag.add_argument("--out", type=Path, required=True)
    ag.add_argument("--split", choices=("dev",), default="dev")
    ag.add_argument("--partners", required=True,
                    help="comma-separated results names in results/<split>/")
    ag.set_defaults(fn=cmd_autogold)

    lab = sub.add_parser("label", help="serve the human labelling page")
    lab.add_argument("--out", type=Path, required=True)
    lab.add_argument("--host", default="127.0.0.1")
    lab.add_argument("--port", type=int, default=8765)
    lab.add_argument("--split", choices=("holdout", "dev"), default="holdout",
                     help="dev shows only clips autogold left for a human")
    lab.set_defaults(fn=cmd_label)

    args = p.parse_args(argv)
    return args.fn(args)


if __name__ == "__main__":
    sys.exit(main())
