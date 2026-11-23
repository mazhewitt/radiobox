"""Log-aggregation: the NAS span archive is SQL-queryable and its health
signals stay quiet when it is healthy.

Run (needs duckdb + pyyaml, which the repo python lacks):
  uv run --no-project --with duckdb --with pyyaml --with pytest \
    pytest scripts/tests/test_log_aggregation_archive_health_and_bands.py -q

The exporter tick is RUN (functions + loop body of export-spans.sh, curl
stubbed, sleep a no-op), the same way test_export_spans_heartbeat.sh does, so
the archive and the heartbeat lines below are what the real script writes.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import time
from pathlib import Path

import duckdb
import pytest
import yaml

REPO = Path(__file__).resolve().parents[2]
STACK = REPO / "deploy/nas/loki-grafana"
SCRIPT = STACK / "span-export/export-spans.sh"
BANDS_SQL = STACK / "span-export/confidence-bands.sql"
COMPOSE = STACK / "compose.yml"
RULES = STACK / "grafana/provisioning/alerting/nas-archive-freshness.yml"


def _between(text: str, start: str, stop: str) -> str:
    lines, on = [], False
    for line in text.splitlines():
        if re.match(start, line):
            on = True
        elif on and re.match(stop, line):
            break
        if on:
            lines.append(line)
    return "\n".join(lines)


def run_tick(tmp: Path, query_resp: str) -> tuple[dict, str]:
    """Run one exporter loop tick into tmp/spans; return the pushed heartbeat
    stream as (labels, line), exactly as the script sent it to Loki."""
    text = SCRIPT.read_text()
    funcs = _between(text, r"^window_to_ns\(\)", r'^echo "\[span-export\] starting')
    body = _between(text, r"^while true; do", r"^done")
    body = "\n".join(body.splitlines()[1:])  # drop the `while true; do` line
    hb = tmp / "hb"
    env = dict(
        os.environ,
        QUERY_RESP=query_resp,
        ARCHIVE_DIR=str(tmp / "spans"),
        STATE_FILE=str(tmp / "spans/.export-state"),
        LIVENESS_FILE=str(tmp / "alive"),
        HB_OUT=str(hb),
        LOKI_URL="http://stub",
        EXPORT_WINDOW="10m",
        QUERY_LIMIT="5000",
        RETENTION_DAYS="90",
        EXPORT_INTERVAL_SECONDS="0",
        HEARTBEAT_HOST="test",
        SPAN_SELECTOR='{job="x"}',
        FUNCS=funcs,
        BODY=body,
    )
    prog = r'''
      set -eu; mkdir -p "$ARCHIVE_DIR"
      curl() {
        case "$*" in
          */loki/api/v1/push*) while [ $# -gt 0 ]; do
              [ "$1" = --data ] && printf "%s" "$2" > "$HB_OUT"; shift; done ;;
          *) printf "%s" "$QUERY_RESP" ;;
        esac
      }
      sleep() { :; }
      eval "$FUNCS"; eval "$BODY"
    '''
    subprocess.run(["sh", "-c", prog], env=env, capture_output=True, timeout=60)
    stream = json.loads(hb.read_text())["streams"][0]
    return stream["stream"], stream["values"][0][1]


def span(stage: str, ts_s: float, attrs: dict) -> str:
    iso = time.strftime("%Y-%m-%dT%H:%M:%S.000Z", time.gmtime(ts_s))
    return json.dumps({
        "ts": iso, "schema": "radiobox.span/v1", "turn_id": f"t{ts_s}",
        "component": "satellite", "stage": stage,
        "t_start_unix_ns": int(ts_s * 1e9), "dur_ms": 3, "ok": True,
        "attrs": attrs,
    })


def loki_response(entries: list[tuple[float, str]]) -> str:
    values = [[str(int(ts * 1e9)), line] for ts, line in entries]
    return json.dumps({"status": "success",
                       "data": {"result": [{"stream": {}, "values": values}]}})


# spec: log-aggregation/agent-computes-a-confidence-band-breakdown-with-sql
def test_agent_computes_confidence_bands_over_archive_with_plain_sql(tmp_path):
    now = time.time()
    confs = [0.51, 0.53, 0.74, 0.76, 0.91]
    entries = [(now - 60 + i, span("wake.capture", now - 60 + i,
                                   {"wake_confidence": c, "wake_model": "hey_jarvis"}))
               for i, c in enumerate(confs)]
    # Outside the query's 30-day range: must not be counted.
    entries.insert(0, (now - 40 * 86400, span("wake.capture", now - 40 * 86400,
                                              {"wake_confidence": 0.52, "wake_model": "hey_jarvis"})))
    # Not a wake event: must not be counted.
    entries.append((now - 1, span("asr.transcribe", now - 1, {"chars": 12})))
    # Not a wake event, though it carries a confidence: must not be counted.
    entries.append((now - 2, span("turn.end", now - 2, {"wake_confidence": 0.53})))
    run_tick(tmp_path, loki_response(entries))
    assert list((tmp_path / "spans").glob("date=*/spans.ndjson")), "exporter wrote no archive"

    # getenv() exists only in the duckdb CLI, not the Python binding: put the
    # archive path inline (the recipe's own alternative); the rest is verbatim.
    sql = BANDS_SQL.read_text()
    assert "getenv('RADIOBOX_SPANS')" in sql
    sql = sql.replace("getenv('RADIOBOX_SPANS')", "'" + str(tmp_path / "spans") + "'")
    con = duckdb.connect()
    # The shipped recipe: views + the band group-by (last statement).
    rows = con.execute(sql).fetchall()
    col_type = con.execute(
        "SELECT data_type FROM information_schema.columns "
        "WHERE table_name = 'wake_events' AND column_name = 'wake_confidence'"
    ).fetchone()[0]
    model_type = con.execute(
        "SELECT data_type FROM information_schema.columns "
        "WHERE table_name = 'wake_events' AND column_name = 'wake_model'"
    ).fetchone()[0]

    assert col_type == "DOUBLE"
    assert model_type == "VARCHAR"
    by_band = {r[0]: (r[1], r[2]) for r in rows}
    assert by_band == {
        "0.50–0.55": (2, 0),
        "0.70–0.75": (1, 1),
        "0.75–0.80": (1, 1),
        "0.90–0.95": (1, 1),
    }


def _healthcheck_cmd() -> str:
    compose = yaml.safe_load(COMPOSE.read_text())
    svc = next(s for s in compose["services"].values()
               if "healthcheck" in s and "span-export.alive" in str(s["healthcheck"]["test"]))
    test = svc["healthcheck"]["test"]
    assert test[0] == "CMD-SHELL"
    return test[1].replace("$$", "$")  # compose escape for a literal $


# spec: log-aggregation/exporter-container-reports-unhealthy-when-its-loop-hangs
@pytest.mark.parametrize("age_min,healthy", [(16, False), (60, False), (1, True), (14, True)])
def test_exporter_healthcheck_unhealthy_when_liveness_file_older_than_15_min(tmp_path, age_min, healthy):
    alive = tmp_path / "span-export.alive"
    alive.touch()
    t = time.time() - age_min * 60
    os.utime(alive, (t, t))
    cmd = _healthcheck_cmd().replace("/tmp/span-export.alive", str(alive))
    rc = subprocess.run(["sh", "-c", cmd], capture_output=True, timeout=30).returncode
    assert (rc == 0) == healthy


# spec: log-aggregation/exporter-container-reports-unhealthy-when-its-loop-hangs
def test_exporter_healthcheck_unhealthy_when_liveness_file_missing(tmp_path):
    cmd = _healthcheck_cmd().replace("/tmp/span-export.alive", str(tmp_path / "nope"))
    assert subprocess.run(["sh", "-c", cmd], capture_output=True, timeout=30).returncode != 0


# --- rule evaluation over simulated Loki data --------------------------------

def _eval_rule(rule: dict, a_value):
    """Evaluate a provisioned rule's expression chain given query A's value
    (None = Loki NoData). Returns True when the condition fires."""
    vals = {"A": a_value}
    for node in rule["data"][1:]:
        m = node["model"]
        if m["type"] == "reduce":
            v = vals[m["expression"]]
            s = m.get("settings") or {}
            if v is None and s.get("mode") == "replaceNN":
                v = s["replaceWithValue"]
            vals[m["refId"]] = v
        elif m["type"] == "math":
            expr = m["expression"]
            refs = re.findall(r"\$(\w+)", expr)
            if any(vals[r] is None for r in refs):
                vals[m["refId"]] = None  # NoData propagates
                continue
            py = re.sub(r"\$(\w+)", lambda x: repr(vals[x.group(1)]), expr)
            assert re.fullmatch(r"[-\d.\s]+(==|>|<|>=|<=)[-\d.\s]+", py), py
            vals[m["refId"]] = bool(eval(py))
    out = vals[rule["condition"]]
    if out is None:
        return rule["noDataState"] == "Alerting"
    return bool(out)


# A rule's query is matched against the pushed streams (labels + line), so a
# heartbeat or clip line under the wrong labels is invisible to the rule, as
# it would be in Loki. Only `label="value"` matchers and `|=` filters are
# simulated; any other LogQL in a rule's selector fails the test.
STREAM_SELECTOR = re.compile(r"\{([^}]*)\}")
LABEL_MATCHER = re.compile(r'(\w+)\s*=\s*"([^"]*)"')
LINE_FILTER = re.compile(r'\|=\s*"([^"]*)"')


def _matching_lines(expr: str, streams: list[tuple[dict, str]]) -> list[str]:
    selector = STREAM_SELECTOR.search(expr).group(1)
    want = dict(LABEL_MATCHER.findall(selector))
    assert want and len(want) == selector.count("="), f"unsimulated matcher: {selector}"
    filters = LINE_FILTER.findall(expr)
    return [line for labels, line in streams
            if all(labels.get(k) == v for k, v in want.items())
            and all(f in line for f in filters)]


def _simulate_query(expr: str, streams: list[tuple[dict, str]]):
    """count_over_time = number of selected lines; unwrap age = max age over
    the last three selected heartbeats (the rule's 15 min at 5-min ticks)."""
    lines = _matching_lines(expr, streams)
    if "unwrap newest_span_age_s" in expr:
        ages = [int(re.search(r"newest_span_age_s=(-?\d+)", line).group(1)) for line in lines[-3:]]
        return max(ages) if ages else None
    if "count_over_time" in expr:
        return len(lines) or None
    raise AssertionError(f"unrecognised rule query: {expr}")


def _rules_firing(streams: list[tuple[dict, str]]) -> dict:
    rules = yaml.safe_load(RULES.read_text())["groups"][0]["rules"]
    return {r["uid"]: _eval_rule(r, _simulate_query(r["data"][0]["model"]["expr"], streams))
            for r in rules}


PI_VARS = REPO / "deploy/ansible/inventory/group_vars/pi.yml"
ALLOY_ENV = REPO / "deploy/ansible/roles/env_rendering/templates/alloy.env.j2"
ALLOY = REPO / "deploy/ansible/roles/env_rendering/templates/config.alloy.j2"
WAKEWORD_QUADLET = REPO / "deploy/ansible/roles/quadlet_install/templates/radiobox-wakeword.container.j2"
WAKE_CLIPS = REPO / "satellite/src/wake_clips.py"


def _pi_clip_upload_streams(n: int) -> list[tuple[dict, str]]:
    """n clip-upload lines as the Pi ships them: the line in wake_clips.py's
    own log format, the job label Alloy stamps from pi.yml, and the unit label
    Alloy promotes from the journal (the wakeword quadlet's .service)."""
    assert "LOG_SHIPPING_JOB={{ log_shipping_job" in ALLOY_ENV.read_text()
    alloy = ALLOY.read_text()
    assert 'labels        = { job = sys.env("LOG_SHIPPING_JOB") }' in alloy
    assert re.search(r'source_labels = \["__journal__systemd_unit"\]\s*target_label\s*=\s*"unit"', alloy)
    job = yaml.safe_load(PI_VARS.read_text())["log_shipping_job"]
    unit = WAKEWORD_QUADLET.name.removesuffix(".container.j2") + ".service"
    fmt = re.search(r'LOG\.info\("(wake_clips\.uploaded [^"]*)"', WAKE_CLIPS.read_text()).group(1)
    return [({"job": job, "unit": unit, "host": "radiobox-pi"}, fmt % f"wake-{i}.wav")
            for i in range(n)]


def _age(line: str) -> int:
    return int(re.search(r"newest_span_age_s=(-?\d+)", line).group(1))


# spec: log-aggregation/healthy-archive-does-not-fire
def test_healthy_archive_fires_none_of_the_three_rules(tmp_path):
    now = time.time()
    # One hour of 5-minute ticks before the first export: no state file, so
    # every heartbeat reports age -1.
    pre = [run_tick(tmp_path / f"pre{i}", loki_response([])) for i in range(12)]
    assert all(_age(line) == -1 for _, line in pre)
    # One hour of ticks after exports: spans a minute old land each tick.
    post_dir = tmp_path / "post"
    post = [run_tick(post_dir, loki_response([(now - 60 + i, span("wake.capture", now - 60 + i,
                                                                    {"wake_confidence": 0.8}))]))
            for i in range(12)]
    assert all(0 <= _age(line) < 3600 for _, line in post)
    clips = _pi_clip_upload_streams(32)  # 48 h of ~15-18 uploads a day

    for hbs in (pre, post):
        firing = _rules_firing(hbs + clips)
        assert set(firing) == {"nas-span-export-heartbeat-absent-1h",
                               "nas-span-archive-stale-36h",
                               "wake-clips-uploads-absent-48h"}
        assert not any(firing.values()), firing

    # The evaluator is not blind: each unhealthy input fires its rule,
    # including the right lines under the wrong labels.
    assert _rules_firing(clips)["nas-span-export-heartbeat-absent-1h"]
    for label in ("job", "archive"):
        relabelled = [({**labels, label: "other"}, line) for labels, line in post]
        assert _rules_firing(relabelled + clips)["nas-span-export-heartbeat-absent-1h"]
    stale = [(labels, line.replace(f"newest_span_age_s={_age(line)} ", "newest_span_age_s=200000 "))
             for labels, line in post]
    assert _rules_firing(stale + clips)["nas-span-archive-stale-36h"]
    assert _rules_firing(post)["wake-clips-uploads-absent-48h"]
    for label in ("job", "unit"):
        relabelled = [({**labels, label: "other"}, line) for labels, line in clips]
        assert _rules_firing(post + relabelled)["wake-clips-uploads-absent-48h"]
