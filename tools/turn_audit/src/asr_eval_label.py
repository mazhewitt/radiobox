"""Local labelling page for the ASR eval (holdout, or the dev review queue).

Served from the Studio, never published: the clips are family voices.
Writes the split's gold file (asr_eval_cli.gold_path) on every save. For dev,
only clips without an auto label are shown.
"""
from __future__ import annotations

import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote

import asr_eval

DRAFT_LABELLERS = ("large-v3", "gemini")


def _items(out: Path, split: str) -> list[dict]:
    import asr_eval_cli

    drafts = {}
    for name in DRAFT_LABELLERS:
        p = out / "drafts" / f"{name}.json"
        drafts[name] = json.loads(p.read_text()) if p.is_file() else {}
    gold = {r["clip"]: r for r in asr_eval.read_gold(asr_eval_cli.gold_path(out, split))}
    return [
        {
            "clip": r["clip"],
            "turn_id": r["turn_id"],
            "date": r["date"],
            "stratum": r["stratum"],
            "prod": r["prod_transcript"],
            "drafts": {n: drafts[n].get(r["clip"]) for n in DRAFT_LABELLERS},
            "gold": gold.get(r["clip"]),
        }
        for r in asr_eval_cli.read_manifest(out)
        if r["split"] == split and (gold.get(r["clip"]) or {}).get("source") != "auto"
    ]


PAGE = """<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>ASR Gold Labelling</title>
<style>
:root { --bg:#fafaf8; --fg:#1d1d1b; --mute:#6b6b66; --line:#deddd7; --card:#fff;
        --accent:#2f5bd3; --ok:#2e7d4f; --warn:#a15c00; }
@media (prefers-color-scheme: dark) { :root { --bg:#161615; --fg:#ecebe6; --mute:#9b9a94;
        --line:#33332f; --card:#1f1f1d; --accent:#7d9cf0; --ok:#6cc08f; --warn:#e0a24f; } }
* { box-sizing:border-box } body { margin:0; background:var(--bg); color:var(--fg);
  font:16px/1.45 system-ui, -apple-system, sans-serif }
main { max-width:760px; margin:0 auto; padding:24px 16px 64px }
h1 { font-size:18px; margin:0 0 4px } .mute { color:var(--mute); font-size:14px }
.bar { height:6px; background:var(--line); border-radius:3px; margin:12px 0 20px; overflow:hidden }
.bar > div { height:100%; background:var(--ok); width:0 }
.card { background:var(--card); border:1px solid var(--line); border-radius:10px; padding:18px }
audio { width:100%; margin:8px 0 14px }
.draft { display:flex; gap:10px; align-items:baseline; padding:6px 0; border-top:1px solid var(--line) }
.draft b { width:76px; flex:none; font-size:13px; color:var(--mute); font-weight:600 }
.draft span { flex:1 } .draft button { flex:none }
textarea { width:100%; font:inherit; padding:10px; margin:14px 0 10px; border-radius:8px;
  border:1px solid var(--line); background:var(--bg); color:var(--fg); resize:vertical }
button { font:inherit; font-size:14px; padding:7px 12px; border-radius:7px; cursor:pointer;
  border:1px solid var(--line); background:var(--card); color:var(--fg) }
button.primary { background:var(--accent); border-color:var(--accent); color:#fff }
.row { display:flex; flex-wrap:wrap; gap:8px; align-items:center }
.saved { color:var(--ok); font-size:14px } .tag { font-size:12px; padding:2px 7px;
  border-radius:10px; border:1px solid var(--line); color:var(--mute) }
details { margin-top:22px } details li { margin:4px 0 }
kbd { font-size:12px; border:1px solid var(--line); border-radius:4px; padding:0 4px }
</style></head><body><main>
<h1>ASR gold labelling</h1>
<div class="mute" id="progress"></div>
<div class="bar"><div id="bar"></div></div>
<div class="card" id="card"></div>
<details><summary class="mute">Labelling rules</summary><ul class="mute">
<li>Write what was <b>said</b>, including the wake phrase as spoken ("hey jarvis, ...").</li>
<li>The options are machine drafts in random order. Any of them can be wrong; trust your ears.</li>
<li>House spellings: "radio 4", "6 music", "1xtra", "Charli XCX", "world service".</li>
<li>Speech from the TV or radio, not aimed at the box: <b>Media</b>.</li>
<li>No intelligible words at all: <b>No speech</b>.</li>
<li>A stretch you can't make out: write <code>[inaudible]</code> for it.</li>
<li>Case and punctuation don't matter.</li></ul>
<p class="mute"><kbd>Enter</kbd> save &amp; next · <kbd>Shift</kbd>+<kbd>Enter</kbd> newline ·
<kbd>Ctrl</kbd>+<kbd>Space</kbd> replay · <kbd>Alt</kbd>+<kbd>←/→</kbd> previous/next</p></details>
</main>
<script>
let items = [], i = 0;
const $ = (id) => document.getElementById(id);
const esc = (s) => (s ?? "").replace(/[&<>"]/g, (c) => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c]));

async function load() {
  items = await (await fetch("api/items")).json();
  const first = items.findIndex((x) => !x.gold);
  i = first < 0 ? 0 : first;
  render();
}
function progress() {
  const done = items.filter((x) => x.gold).length;
  $("progress").textContent = `${done} / ${items.length} labelled · clip ${i + 1}`;
  $("bar").style.width = `${(100 * done) / Math.max(1, items.length)}%`;
}
function render() {
  progress();
  const it = items[i];
  if (!it) { $("card").innerHTML = "<p>No clips to label here.</p>"; return; }
  // Blind: the gold set judges prod (medium.en) and the whisper family, so
  // the labeller must not know which text came from which model. Drafts are
  // deduplicated, unnamed, and shuffled per clip; nothing is prefilled.
  const initial = it.gold ? it.gold.gold : "";
  const values = shuffled([...new Set([it.drafts["large-v3"], it.drafts["gemini"], it.prod]
    .map((v) => (v ?? "").trim()).filter((v) => v))], it.clip);
  const rows = values.map((v, n) => `<div class="draft"><b>option ${"ABC"[n]}</b><span>${esc(v)}</span>`
      + `<button data-use="${n}">use</button></div>`).join("");
  $("card").innerHTML = `
    <div class="row"><span class="tag">${esc(it.stratum)}</span><span class="tag">${esc(it.date)}</span>
      ${it.gold ? `<span class="saved">saved as ${esc(it.gold.flag)}</span>` : ""}</div>
    <audio id="audio" controls autoplay src="audio/${encodeURIComponent(it.clip)}"></audio>
    ${rows}
    <textarea id="text" rows="2">${esc(initial)}</textarea>
    <div class="row">
      <button class="primary" id="save">Save &amp; next</button>
      <button id="media">Media</button><button id="none">No speech</button>
      <span style="flex:1"></span>
      <button id="prev">← Prev</button><button id="next">Next →</button>
    </div>`;
  $("card").querySelectorAll("[data-use]").forEach((b) =>
    b.onclick = () => { $("text").value = values[+b.dataset.use]; $("text").focus(); });
  $("save").onclick = () => save("ok");
  $("media").onclick = () => save("media");
  $("none").onclick = () => save("none");
  $("prev").onclick = () => go(-1);
  $("next").onclick = () => go(1);
  const t = $("text"); t.focus(); t.setSelectionRange(t.value.length, t.value.length);
}
function shuffled(arr, seedText) {
  // Stable per clip (revisiting shows the same order), random across clips.
  let h = 2166136261;
  for (const c of seedText) h = Math.imul(h ^ c.charCodeAt(0), 16777619) >>> 0;
  for (let k = arr.length - 1; k > 0; k--) {
    h = Math.imul(h ^ (h >>> 15), 2246822507) >>> 0;
    const j = h % (k + 1); [arr[k], arr[j]] = [arr[j], arr[k]];
  }
  return arr;
}
function go(d) { i = Math.min(items.length - 1, Math.max(0, i + d)); render(); }
async function save(flag) {
  const it = items[i];
  const gold = flag === "ok" ? $("text").value.trim() : "";
  if (flag === "ok" && !gold) { $("text").focus(); return; }
  const r = await fetch("api/label", { method: "POST", headers: {"Content-Type": "application/json"},
    body: JSON.stringify({ clip: it.clip, turn_id: it.turn_id, gold, flag }) });
  if (!r.ok) { alert("save failed: " + (await r.text())); return; }
  it.gold = { gold, flag };
  const next = items.findIndex((x, n) => n > i && !x.gold);
  i = next < 0 ? Math.min(items.length - 1, i + 1) : next;
  render();
}
document.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !e.shiftKey && document.activeElement?.id === "text") { e.preventDefault(); save("ok"); }
  else if (e.key === " " && e.ctrlKey) { e.preventDefault(); const a = $("audio"); a.currentTime = 0; a.play(); }
  else if (e.altKey && e.key === "ArrowLeft") { e.preventDefault(); go(-1); }
  else if (e.altKey && e.key === "ArrowRight") { e.preventDefault(); go(1); }
});
load();
</script></body></html>
"""


def make_handler(out: Path, split: str):
    import asr_eval_cli

    audio_dir = (out / "audio").resolve()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, fmt, *args):  # quiet: one line per save only
            pass

        def _send(self, code: int, body: bytes, ctype: str) -> None:
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            if self.path in ("/", "/index.html"):
                self._send(200, PAGE.encode(), "text/html; charset=utf-8")
            elif self.path == "/api/items":
                self._send(200, json.dumps(_items(out, split)).encode(), "application/json")
            elif self.path.startswith("/audio/"):
                p = (audio_dir / unquote(self.path[len("/audio/"):])).resolve()
                if p.parent != audio_dir or not p.is_file():
                    self._send(404, b"not found", "text/plain")
                else:
                    self._send(200, p.read_bytes(), "audio/wav")
            else:
                self._send(404, b"not found", "text/plain")

        def do_POST(self):
            if self.path != "/api/label":
                self._send(404, b"not found", "text/plain")
                return
            try:
                body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))))
                queue = {it["clip"] for it in _items(out, split)}
                if body["clip"] not in queue:
                    raise ValueError(f"clip is not in the {split} labelling queue")
                asr_eval.upsert_gold(asr_eval_cli.gold_path(out, split), clip=body["clip"],
                                     turn_id=body["turn_id"], gold=body["gold"], flag=body["flag"])
            except (KeyError, ValueError, json.JSONDecodeError) as exc:
                self._send(400, str(exc).encode(), "text/plain")
                return
            print(f"saved {body['clip']} [{body['flag']}] {body['gold']!r}", flush=True)
            self._send(200, b"ok", "text/plain")

    return Handler


def serve(out: Path, *, split: str, host: str, port: int) -> None:
    import asr_eval_cli

    server = ThreadingHTTPServer((host, port), make_handler(out, split))
    print(f"labelling page ({split}): http://{host}:{port}/  "
          f"(gold -> {asr_eval_cli.gold_path(out, split)})", flush=True)
    server.serve_forever()
