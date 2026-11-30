#!/usr/bin/env python3
"""Replay November's logged Spotify searches through the search-only tool on the Pi.

Input: orchestrator log lines (one per line, any prefix) containing
"spotify search attempt" and "post-ASR transcript ready", e.g. a Loki export.
Output: one JSON line per distinct structured query, with the shortlists the
`search_spotify` tool returns today. Nothing is played.

The tool arguments are rebuilt from the logged `q` and `types`, because the
logs did not keep the extracted fields. A plain query searched as
"artist,album,playlist" is replayed as `artist`; a free `query` builds the
same search, so the shortlist is the same, but `picked` may differ from what
the turn did on the day. `was_picked` is what the log says was played.

Usage: replay_november_queries.py <orchestrator-log-file> <out.jsonl>
"""
import json
import re
import subprocess
import sys
import time

FIELD = re.compile(r'(track|album|artist|genre|year):(?:"((?:[^"\\]|\\.)*)"|(\S+))')


def unescape(s):
    return s.replace('\\"', '"')


def args_from(q, types):
    q = unescape(q)
    if types == "show":
        return {"show": q}
    fields = {m.group(1): (m.group(2) if m.group(2) is not None else m.group(3)) for m in FIELD.finditer(q)}
    if fields:
        return fields
    return {"artist": q}


def main():
    log_path, out_path = sys.argv[1], sys.argv[2]
    heard, queries = [], {}
    for line in open(log_path, errors="replace"):
        ts = re.search(r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)", line)
        if not ts:
            continue
        ts = ts.group(1)
        m = re.search(r"post-ASR transcript ready.*?stripped_transcript=(.*?) stripped=", line)
        if m:
            heard.append((ts, m.group(1).strip()))
            continue
        if "spotify search attempt" not in line or 'rung="structured"' not in line:
            continue
        q = re.search(r' q="((?:[^"\\]|\\.)*)"', line).group(1)
        types = re.search(r'types="([^"]*)"', line).group(1)
        pk = re.search(r'picked_kind="([^"]*)"', line)
        pn = re.search(r'picked_name="([^"]*)"', line)
        said = next((h for t, h in reversed(heard) if t <= ts and t[:13] == ts[:13]), "")
        entry = queries.setdefault((q, types), {"q": unescape(q), "types": types, "turns": []})
        entry["turns"].append({
            "ts": ts, "heard": said,
            "was_picked": {"kind": pk.group(1), "name": pn.group(1)} if pk else None,
        })

    with open(out_path, "w") as out:
        for (q, types), entry in queries.items():
            args = args_from(q, types)
            args["heard_text"] = entry["turns"][0]["heard"] or entry["q"]
            body = json.dumps(args)
            cmd = ["ssh", "-o", "BatchMode=yes", "radiobox-pi",
                   "curl -s -m 25 -X POST -H content-type:application/json "
                   "http://localhost:8080/mcp/tools/search_spotify -d @-"]
            res = subprocess.run(cmd, input=body, capture_output=True, text=True, timeout=60)
            try:
                reply = json.loads(res.stdout)
            except Exception:
                reply = {"ok": False, "raw": res.stdout[:400], "stderr": res.stderr[:200]}
            entry["args"] = args
            entry["reply"] = reply
            out.write(json.dumps(entry, ensure_ascii=False) + "\n")
            rungs = (reply.get("result") or {}).get("rungs", []) if isinstance(reply, dict) else []
            print(f"{entry['q'][:50]:50} {types:22} rungs={len(rungs)} "
                  f"items={sum(len(r.get('shortlist', [])) for r in rungs)} ok={reply.get('ok')}")
            time.sleep(0.5)


if __name__ == "__main__":
    main()
