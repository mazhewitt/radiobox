# Dependabot alerts 2026-11: 48 open across five lockfiles, lockfile-only bumps

Status: done (2026-11-15: 0 open Dependabot alerts after the push of e1a76bca; Pi and Studio deployed and checked) — was: code landed 2026-11-15 (turn_audit floor raised to Python 3.11 and re-locked, Maz's call); remaining: push `main`, then re-list the alerts (expect 0 open) and close this issue — was: ready-for-human (pushed and deployed to the Pi and the Studio 2026-11-15; 48 alerts → 17, all `filelock` on the Python 3.10 branch of `tools/turn_audit/uv.lock`; Maz's call: raise turn_audit's `requires-python` to >=3.11, or dismiss them) — was: code landed 2026-11-14 (all three units), Pi/Studio deploys and alert re-list outstanding (Maz)
Reported: 2026-11-14
Reporter: claude (surfaced by GitHub on the `main` push of 59bdf3c3)

## What

GitHub reports 48 open Dependabot alerts on `main` (3 critical, 6 high, 26 moderate, 13 low).
They fall on 11 packages in 5 lockfiles. Every one has a patched version. Precedent:
`.scratch/archive/resolver-dependabot-highs/01-npm-transitive-highs.md` (two rounds, both
lockfile-only).

List them again at run time; do not trust this table for the alert set:

```
gh api --paginate 'repos/{owner}/{repo}/dependabot/alerts?state=open&per_page=100' \
  --jq '.[] | [.number, .security_advisory.severity, .dependency.package.name, .dependency.manifest_path, (.security_vulnerability.first_patched_version.identifier // "none")] | @tsv'
```

| Lockfile | Package | Locked 2026-11-14 | Needs at least | Alerts | Worst | Ships? |
|---|---|---|---|---|---|---|
| `resolver/package-lock.json` | `fast-uri` (top level) | 3.1.8 | 3.1.9 | 4 | medium | yes, under fastify |
| | `fast-uri` (under `fastify`) | 4.2.1 | 4.2.3 | 4 | medium | yes |
| | `fastify` | 5.12.5 | 5.12.6 | 1 | low | yes, direct `^5.3.2` |
| | `fast-xml-parser` | 5.7.2 | 5.12.0 | 1 | low | yes, direct `^5.7.2` |
| | `vite` | 8.3.0 | 8.3.3 | 6 | high | no, dev only (via vitest) |
| | `@vitest/mocker` | 4.1.11 | 4.1.12 | 2 | medium | no, dev only |
| | `source-map-js` | 1.2.1 | 1.2.2 | 1 | high | no, dev only |
| `Cargo.lock` | `rustls` | 0.23.40 | 0.23.46 | 4 | medium | yes, via `reqwest` `rustls-tls` (orchestrator, voice) |
| `airplay/uv.lock` | `aiohttp` | 3.14.3 | 3.14.4 | 8 | high | see note |
| | `certifi` | 2026.7.22 | 2026.10.18 | 1 | critical | see note |
| `satellite/uv.lock` | `certifi` | 2026.4.22 | 2026.10.18 | 1 | critical | see note |
| | `Werkzeug` | 3.1.8 | 3.1.9 | 1 | medium | see note |
| `tools/turn_audit/uv.lock` | `certifi` | 2026.7.22 | 2026.10.18 | 1 | critical | yes, `uv sync` on the Studio |
| | `filelock` | 3.32.0 | 4.2.1 | 12 | high | yes (via `huggingface-hub`, `torch`, extra `transcribe`) |
| | `setuptools` | 83.0.0 | 84.1.0 | 1 | low | yes |

Note on the two container lockfiles: `satellite/Containerfile:38-39` and
`airplay/Containerfile:22-23` run `pip install .`, not `uv sync`. The image gets whatever pip
resolves at build time, so these `uv.lock` files do not pin what ships. Bumping them closes the
alerts and fixes local dev environments. Whether the images should install from the lock is a
separate question: do not change the Containerfiles here.

## Rules for every unit

- **Lockfile only.** No manifest moves: `package.json`, any `Cargo.toml`, any `pyproject.toml`
  stay byte-identical. If a fix needs a manifest change, a `--force`, an override/resolution, or
  a major bump of a **direct** dependency, stop: leave that package alone, record why in
  Comments, and carry on with the rest of the unit.
- **Bump only what the alerts name**, plus whatever the resolver must move with them. No blanket
  `npm update`, `cargo update` or `uv lock --upgrade`.
- **No new test.** A dependency bump has no failing test to write first. The proof for each unit
  is the audit output named in the unit, the lockfile diff confined to the expected packages,
  and a green `make test-local`. There is nothing to mutation-test.
- These are version numbers from after my training data. Read the real resolved versions from
  the tools; do not reason about which versions exist.
- Nothing here is deployed by the loop. See "Deploys owed afterwards".

## Unit 1 — resolver npm (`resolver/package-lock.json`, 19 alerts)

1. In `resolver/`: `npm audit fix` (plain, no `--force`). If that leaves a named package below
   its "needs at least" version, use `npm update <package>` for that package only.
2. Proof:
   - `npm ls fast-uri fastify fast-xml-parser vite @vitest/mocker source-map-js` shows every
     copy at or above the table's version (there are two `fast-uri` copies);
   - `npm audit` output recorded in Comments (count by severity before and after);
   - `git diff --stat` shows `resolver/package-lock.json` only.
3. `fast-xml-parser` 5.7.2 → 5.12.x is a direct runtime dependency that parses BBC RSS feeds
   and moves five minor versions. `fastify` is the request path. So:
   - `make test-contracts` must be green **with no diff under `contracts/resolver/`**. A diff
     there means a response shape moved: stop and record it, do not regenerate to make it pass;
   - `make test-local` green.
4. `npm warn allow-scripts` noise about `esbuild`/`fsevents` is pre-existing; leave it.

## Unit 2 — Rust (`Cargo.lock`, 4 alerts)

1. `cargo update -p rustls` (add `--precise <version>` only if the plain form picks something
   below 0.23.46). `rustls-webpki` or `ring`/`aws-lc-*` may move with it; nothing else should.
2. Proof:
   - `cargo tree -i rustls` shows one `rustls` at or above 0.23.46;
   - `git diff --stat` shows `Cargo.lock` only, and the diff lists only rustls and the crates it
     dragged;
   - `make test-local` green.
3. Do not touch the `reqwest` version or features.

## Unit 3 — Python uv locks (three files, 25 alerts)

1. One lockfile at a time, named packages only:
   - `airplay/`: `uv lock --upgrade-package aiohttp --upgrade-package certifi`
   - `satellite/`: `uv lock --upgrade-package certifi --upgrade-package werkzeug`
   - `tools/turn_audit/`: `uv lock --upgrade-package certifi --upgrade-package filelock --upgrade-package setuptools`
2. `filelock` 3.32.0 → 4.2.1 is a **major** bump of a transitive dependency. Its parents are
   `huggingface-hub` 1.24.0 and `torch` 2.13.0 (both under `mlx-whisper`, extra `transcribe`).
   If their constraints do not admit 4.2.1, uv will keep 3.x. In that case:
   - do not force it and do not bump `torch` or `mlx-whisper` to get there;
   - try `--upgrade-package huggingface-hub` only if that alone unblocks it, and say so;
   - otherwise record the blocking constraint in Comments and leave the `filelock` alerts open
     for Maz (12 alerts, one high).
3. Proof:
   - the locked versions, read back from each `uv.lock`, at or above the table;
   - `git diff --stat` shows the three `uv.lock` files only;
   - `make test-local` green (it runs the satellite, airplay and turn-audit pytest suites);
   - for `tools/turn_audit`: `uv sync --frozen --extra transcribe` in a scratch copy outside
     the repo resolves and `python -c "import mlx_whisper, huggingface_hub"` imports, because
     the nightly audit on the Studio is the one consumer that installs from this lock.

## Done when

- Every alert is either fixed by a landed lockfile bump or named in Comments with the reason it
  could not be fixed lockfile-only.
- No manifest and no file under `contracts/` changed.
- `make test-all` green (the run's final gate).
- The alerts close on GitHub after Maz pushes `main`. Record the remaining count then.

## Deploys owed afterwards (Maz)

- **Pi** (`make update-pi`): the resolver image (fastify, fast-uri, fast-xml-parser) and the
  orchestrator (rustls). The satellite and airplay images pick up new Python packages only when
  their image is rebuilt, whatever the lock says.
- **Studio** (`make deploy-macstudio`): the turn audit (`uv sync` from the new lock).

## Comments

### 2026-11-14 (scratch-loop, opus-implementer + adversarial-critic): unit 1 landed

Ran a plain `npm audit fix` in resolver/ with no `--force`; no `npm update` needed. `npm audit` went from 7 vulnerabilities (2 low, 3 moderate, 2 high) to 0. Every named package is now at or above its minimum: fast-xml-parser 5.12.1, fastify 5.12.8, fast-uri 3.1.9 top level and 4.2.3 under fast-json-stringify, vite 8.3.8, @vitest/mocker 4.1.12, source-map-js 1.2.2.
- Files: resolver/package-lock.json only (+308/-214). package.json and contracts/ unchanged.
- Tests added: none (lockfile-only).
- Mutation test: 0 mutations inside the diff, all red.
- Gate: `make test-local` exit 0 (includes test-contracts).
- Deferred: did not re-list alerts with `gh api`. Residual risk: fast-xml-parser 5.7.2 to 5.12.1 is checked only by the canned-XML tests, no before/after parse of a real BBC feed. Units 2 and 3 remain.

### 2026-11-14 (scratch-loop, opus-implementer + adversarial-critic): unit 2 landed

Ran `cargo update -p rustls`; it moved rustls 0.23.40 to 0.23.46, so `--precise` was not needed. The only other crate that moved was rustls-webpki, 0.103.13 to 0.103.17. `cargo tree -i rustls` now shows a single rustls 0.23.46, reached through hyper-rustls 0.27.9 and reqwest 0.12.28.
- Files: Cargo.lock only (+4/-4). No Cargo.toml touched, so reqwest's version and features are unchanged.
- Tests added: none (lockfile-only).
- Mutation test: 0 mutations inside the diff, all red.
- Gate: `make test-local` exit 0.
- Deferred: offline tests never do a real TLS handshake, so green shows build and tests pass, not that TLS behaves the same. Unit 3 remains; Pi and Studio deploys owed.

### 2026-11-14 (scratch-loop, opus-implementer + adversarial-critic): unit 3 landed

Unit 3 (Python uv locks) is done, apart from the filelock alerts on the Python 3.10 branch. Only airplay/uv.lock, satellite/uv.lock and tools/turn_audit/uv.lock changed; no pyproject.toml or Containerfile touched.
- Locked: airplay aiohttp 3.14.5, certifi 2026.10.23; satellite certifi 2026.10.23, Werkzeug 3.1.9; tools/turn_audit certifi 2026.10.23, setuptools 84.2.1, filelock 4.2.10 (Python >=3.11) and 4.1.0 (Python <3.11).
- tools/turn_audit filelock: the >=3.11 branch is locked at 4.2.10. The py<3.11 branch is held at 4.1.0 because filelock 4.2.x itself requires Python >=3.11 (PyPI), against turn_audit's requires-python >=3.10 in pyproject.toml. Raising that floor is a manifest change, so it was not done. The 3.x to 4.1.0 major move on the 3.10 branch was accepted deliberately: it is what the uv lock run moved, and it carries no security fix. Expected result: alert 99 (<=4.0.8) closes. Alerts 83 (high), 84, 95, 97, 98 and 100-105 (<=4.2.0, patched in 4.2.1) probably stay open, because Dependabot sees the 4.1.0 entry. They stay with Maz until turn_audit drops 3.10. Studio `uv sync --extra transcribe` has no --python and no .python-version, so it uses the first Python it finds that is >=3.10; it gets 4.2.10 unless that is 3.10 (not checked on the Studio). After the push, re-list alerts and check which filelock alerts are still open.
- Proof: frozen sync in a scratch copy on Python 3.13.14 exited 0; `import mlx_whisper, huggingface_hub, filelock` worked (filelock 4.2.10). Focused satellite test passed.
- Tests added: none (lockfile-only). Mutation test: 0 mutations inside the diff, all red.
- Gate: `make test-local` exit 0.
- Critic finding on filelock 3.10 branch accepted; no lockfile remedy exists under the lockfile-only rule, so recorded here.
- Deferred: Pi and Studio deploys; alert re-list after push.

### 2026-11-15 (claude, session): pushed, deployed, alerts re-listed

Maz: "push main and deploy pi", then "deploy the studio too".

- **Push:** `main` 59bdf3c3 → 62805683.
- **Alerts after GitHub's rescan:** 48 open → 17 open, 37 closed as fixed. All 17 are `filelock` in
  `tools/turn_audit/uv.lock`, "needs 4.2.1": 83 (high), 84, 95, 97, 98, 100–105 from the old set, plus six
  new numbers (107–112) raised against the 4.1.0 entry. Alert 99 closed. They come from the
  Python <3.11 branch of the lock only (filelock 4.1.0). The Studio's venv runs Python 3.12.11 and
  has filelock 4.2.10, so the one machine that installs from this lock is on the fixed version.
- **To clear the 17:** raise `requires-python` in `tools/turn_audit/pyproject.toml` from `>=3.10`
  to `>=3.11` and re-lock (a manifest change, so not done here), or dismiss them on GitHub as
  "not used". Maz's call.
- **Pi** (`make update-pi`, exit 0, failed=0): running `radiobox-resolver:debian-trixie-465e35c`,
  `radiobox-orchestrator:debian-bookworm-665ebf2`, wakeword and airplay `c11cb75`. In the resolver
  container: fastify 5.12.8, fast-uri 3.1.9 and 4.2.3, fast-xml-parser 5.12.1.
  - Real feeds parse on the new `fast-xml-parser`: `GET /programmes/b006qshd/episodes` 200 with
    this month's episodes; `POST /resolve` (`kind: audio`) returns tier1 stream URLs for More or
    Less and Desert Island Discs; `kind: live_radio` returns Radio 4. Orchestrator
    `POST /mcp/tools/list_episodes` returns the same list through the resolver. Nothing was played
    (05:00 local).
  - rustls 0.23.46: the orchestrator's Hue bridge refresh at start-up succeeded ("groups=10").
    That client skips certificate checks, so it proves the handshake, not public-CA validation.
    The first weather or Spotify request is the check for that; not exercised, because it would
    speak in the house at night.
  - `make verify-pi`: 75 ok, 1 failed: the span check, the known false red on a freshly restarted,
    idle orchestrator (`.scratch/verify-pi-idle-span-check-false-red/01`). The tasks after it were
    run with `--start-at-task` (ranker probe ok); the XVF single-owner checks skip in that mode, so
    they were run by hand: five host PipeWire units masked, only the container's root-owned
    pipewire and wireplumber hold card 2. `make verify-pi-asr` ok.
- **Studio** (`make deploy-macstudio`, exit 0, failed=0): turn audit re-synced from the new lock
  (certifi 2026.10.23, filelock 4.2.10, setuptools 84.2.1; `uv.lock` matches main) and
  `radiobox-wake-verifier` is installed. The installed `radiobox-turn-audit` re-ran 2026-11-13 from
  an empty transcript cache into a scratch report dir with no pushes: exit 0, model fetched through
  huggingface-hub, report identical to the nightly one. The Studio venv has no scikit-learn, so
  `radiobox-wake-verifier train` there needs `uv sync --extra train` first.

### 2026-11-15 (claude, session): turn_audit floor raised to Python 3.11

Maz: "raise the turn_audit python floor to 3.11 and re-lock".

- `tools/turn_audit/pyproject.toml`: `requires-python` `>=3.10` → `>=3.11`. Plain `uv lock`, no
  `--upgrade`.
- Lock diff: nothing added and no version moved. Seven entries removed, all from the Python <3.11
  branch: filelock 4.1.0, numpy 2.2.6, scipy 1.15.3, scikit-learn 1.7.2, networkx 3.4.2,
  exceptiongroup 1.3.1, tomli 2.4.1. The only `filelock` left is 4.2.10 (73 → 66 packages).
- Gate: `make test-local` exit 0.
- No deploy needed: the Studio venv runs Python 3.12.11 and its resolved set is unchanged. The
  next `make deploy-macstudio` carries the new `pyproject.toml` and lock along.
- The 17 open alerts should close once this is pushed; not yet re-listed.

### 2026-11-15 (claude, session): closed, 0 alerts open

Maz: "push main". `main` e1a76bca pushed; GitHub's rescan then listed 0 open Dependabot alerts
(48 at filing). Nothing left on this issue.
