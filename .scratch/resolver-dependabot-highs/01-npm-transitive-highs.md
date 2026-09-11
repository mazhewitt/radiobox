# Dependabot alerts on `resolver/package-lock.json` — transitive/dev-only, lockfile-only fixes (round one closed, round two open)

Status: round two code done (2026-09-11, see Comments) — lockfile-only bump
landed locally, `make test-all` green AND the VM e2e re-run against a resolver
container actually carrying the bump (`fastify` 5.12.4 / `fast-uri` 3.1.7).
The 8 open alerts (#22–#29) close once the commit is pushed to `main`.
Round one (#15–#18) closed 2026-09-11 on verification.
Reported: 2026-08-02
Reporter: claude (surfaced by GitHub on the `main` push of 6d057aa9)

## What

GitHub reports 4 open high-severity Dependabot alerts on the default branch.
All four are npm **transitive** dependencies in `resolver/package-lock.json` —
nothing in `package.json` is directly affected, and every one has a patched
version inside the existing semver range. `npm audit fix` (plain, **no
`--force`**) resolves all of them; it reports them as "3 high" because the two
`fast-uri` advisories collapse onto one package.

| Alert | Package | Path | Installed | Fixed in | Advisory |
|---|---|---|---|---|---|
| #18 | `postcss` | `vitest@4.1.8 → vite@8.0.16` | 8.5.15 | 8.5.18 | [GHSA-r28c-9q8g-f849](https://github.com/advisories/GHSA-r28c-9q8g-f849) — path traversal in sourceMappingURL auto-loading, arbitrary `.map` disclosure |
| #17 | `find-my-way` | `fastify@5.8.5` | 9.5.0 | 9.7.0 | [GHSA-c96f-x56v-gq3h](https://github.com/advisories/GHSA-c96f-x56v-gq3h) — DDoS with HTTP/2 |
| #16 | `fast-uri` | `fastify@5.8.5` (`@fastify/ajv-compiler`, `fast-json-stringify`) | 3.1.2 | 3.1.4 | [GHSA-v2hh-gcrm-f6hx](https://github.com/advisories/GHSA-v2hh-gcrm-f6hx) — host confusion via literal backslash authority delimiter |
| #15 | `fast-uri` | as above | 3.1.2 | 3.1.3 | [GHSA-4c8g-83qw-93j6](https://github.com/advisories/GHSA-4c8g-83qw-93j6) — host confusion via failed IDN canonicalization |

All four alerts were raised **2026-07-25**. They are *not* the ones the stale
`deps/dependabot-bumps-2026-05-12@origin` branch was opened for (that branch
predates them by two months) — don't assume rebasing it clears these.

## Actual exposure (why this is not urgent, but is cheap)

- **`postcss` never ships.** It arrives via `vitest → vite`, i.e. devDependencies
  only, and `resolver/Containerfile:48` builds the runtime layer with
  `npm ci --omit=dev`. It is a build/test-host concern, not a deployed one.
- **`find-my-way`'s HTTP/2 DDoS needs HTTP/2.** `resolver/src/index.ts:30`
  constructs `Fastify({ logger: true })` with no `http2: true`, so the server is
  HTTP/1.1. Confirm that is still true before writing off the severity — but do
  bump it regardless.
- **`fast-uri` host confusion** is the one worth taking seriously: it sits under
  `fastify`'s ajv/serialiser path and does ship in the runtime image.

The resolver is not internet-exposed (it listens inside the Podman network,
reached by the orchestrator), which is the main reason this is a routine bump
rather than an incident.

## Fix

In `resolver/`:

1. `npm audit fix` — plain, no `--force`. Expect changes confined to
   `package-lock.json`; `package.json` should be untouched. If npm proposes a
   `package.json` change or a major bump, **stop** and re-triage: that is a
   different job from this one.
2. `npm ls postcss find-my-way fast-uri` to confirm the resolved versions are at
   or above the "Fixed in" column, and `npm audit` to confirm 0 high.
3. `make test-local` (covers the resolver's vitest suites), then `make test-all`
   before calling it done — the fastify bump touches the request path, so the VM
   e2e is the one that matters.

## Done when

- `npm audit` in `resolver/` reports no high-severity advisories
- `package.json` is unchanged; only `package-lock.json` moved
- `make test-all` green
- The four alerts auto-close on GitHub once the push lands on `main`

## Notes for whoever picks this up

- `npm audit fix` also emits `npm warn allow-scripts` noise about `esbuild` and
  `fsevents` install scripts. That is pre-existing and unrelated — the
  Containerfile installs with `--ignore-scripts` on both layers. Do not
  "fix" it as part of this.
- Re-run `gh api repos/mazhewitt/radiobox/dependabot/alerts --paginate` to see
  the live list rather than trusting this table if time has passed.

## Comments

### 2026-08-02 — scratch-loop: `npm audit fix` applied, local suite green

Re-checked the live alert list first (`gh api … /dependabot/alerts`); all four
were still open and matched the table above exactly, so no re-triage was needed.

`npm audit fix` (plain, no `--force`) in `resolver/`, as specified. Result is
lockfile-only — `package.json` is byte-identical (diffed against a pre-run copy,
not just eyeballed). 13 insertions / 13 deletions in `package-lock.json`,
four packages moved:

| Package | Was | Now | Required |
|---|---|---|---|
| `postcss` | 8.5.15 | **8.5.25** | ≥ 8.5.18 ✓ |
| `find-my-way` | 9.5.0 | **9.7.0** | ≥ 9.7.0 ✓ |
| `fast-uri` | 3.1.2 | **3.1.5** | ≥ 3.1.4 ✓ (covers both advisories) |
| `nanoid` | 3.3.12 | 3.3.16 | collateral in-range bump under `postcss` |

`npm audit` now reports **0 vulnerabilities**. No `package.json` change and no
major bump was proposed, so the "stop and re-triage" escape hatch in the Fix
section did not trigger.

Confirmed the `find-my-way` HTTP/2 severity write-off still holds rather than
taking it on trust: `resolver/src/index.ts:30` is `Fastify({ logger: true })`
and `grep -rn http2 resolver/src/` is empty, so the server is HTTP/1.1 and the
DDoS vector is not reachable. Bumped regardless, per the issue.

`make test-local` green (exit 0, unpiped): resolver vitest **43 files / 590
tests passed**, plus the Rust workspace and satellite suites. The fastify bump
is the one that touches the request path, and the resolver's own tier/route
suites are the closest local proxy for it.

The `npm warn allow-scripts` noise about `esbuild`/`fsevents` appeared exactly
as the issue predicted and was left alone.

**Not yet done:** `make test-all` (the VM e2e the issue names as the one that
matters) runs as the scratch-loop's final gate after the queue drains, and the
four alerts stay open on GitHub until this commit is pushed — neither is
something the loop does. Issue stays open until both land.

### 2026-09-11 — round one is closed; a second round of 8 alerts is now open

Prompted by GitHub's "8 vulnerabilities (4 high, 4 moderate)" banner on a `main`
push. Checked the live list (`gh api … /dependabot/alerts`) rather than trusting
the table above, as the issue's own notes instruct.

**Round one is done.** Alerts #15–#18 (`postcss`, `find-my-way`, two `fast-uri`)
are all closed — the 2026-08-02 `npm audit fix` commit reached `main` and GitHub
auto-closed them. Nothing from the original table is outstanding. The
`make test-all` gate named in "Done when" was never recorded as run for that
commit; it has since been overtaken by a month of unrelated merges, so re-running
it now would prove nothing about that bump specifically. Fold it into the round-two
gate instead of chasing it separately.

**Round two: 8 new alerts, none of them a repeat.** Raised 2026-09-02 → 09-11,
i.e. after the round-one fix, against newly-published advisories rather than
regressions:

| Alert | Sev | Package | Installed | Fixed in | Advisory |
|---|---|---|---|---|---|
| #27 | high | `fast-uri` | 3.1.5 | 3.1.6 | [GHSA-jqff-g426-hqxp](https://github.com/advisories/GHSA-jqff-g426-hqxp) — host confusion via percent-encoded scheme normalization |
| #26 | high | `fast-uri` | 3.1.5 | 3.1.6 | [GHSA-f65p-4m7j-42xc](https://github.com/advisories/GHSA-f65p-4m7j-42xc) — SSRF via malformed IPv6 |
| #25 | high | `fast-uri` | 3.1.5 | 3.1.6 | [GHSA-fph4-wmhf-6fwf](https://github.com/advisories/GHSA-fph4-wmhf-6fwf) — SSRF via repeated hostname |
| #24 | high | `fast-uri` | 3.1.5 | 3.1.6 | [GHSA-5jgf-p345-68v8](https://github.com/advisories/GHSA-5jgf-p345-68v8) — host confusion via skipped IDN canonicalization |
| #23 | med | `fastify` | 5.8.5 | 5.12.1 | [GHSA-w2qp-rph6-63g4](https://github.com/advisories/GHSA-w2qp-rph6-63g4) — schema validation bypass via root primitive coercion |
| #22 | med | `fastify` | 5.8.5 | 5.12.1 | [GHSA-3m5p-2c4r-xxw2](https://github.com/advisories/GHSA-3m5p-2c4r-xxw2) — X-Forwarded-* spoofing under `trustProxy` hop-count |
| #29 | med | `vitest` | 4.1.8 | 4.1.11 | [GHSA-82fw-gwwq-j7x9](https://github.com/advisories/GHSA-82fw-gwwq-j7x9) — path traversal / arbitrary file read via `@vitest/mocker` redirect |
| #28 | med | `@vitest/mocker` | 4.1.8 | 4.1.11 | same advisory as #29 |

All three packages are patched inside the declared ranges — `fastify: ^5.3.2`
admits 5.12.1, `vitest: ^4.1.8` admits 4.1.11, and `fast-uri` is transitive under
`fastify`'s `@fastify/ajv-compiler` / `ajv` / `fast-json-stringify` on `^3.x`. So
the round-one Fix procedure applies verbatim: plain `npm audit fix`, **no
`--force`**, expect `package-lock.json` only. The same "stop and re-triage if
`package.json` moves or a major is proposed" escape hatch stands.

**Exposure, checked rather than assumed:**

- **The four `fast-uri` highs are the ones that matter.** `fast-uri` ships in the
  runtime image (it is under `fastify`'s ajv/serialiser path, not a devDependency),
  and two of the four are SSRF rather than the host-confusion class round one saw.
  Still bounded by the resolver not being internet-exposed — it listens inside the
  Podman network and is reached by the orchestrator — so this is a routine bump,
  not an incident.
- **`fastify` #22 is not reachable.** It requires `trustProxy`, and
  `resolver/src/index.ts:30` is `Fastify({ logger: true })` with `trustProxy`
  unset — a fact the code already documents at `src/index.ts:265-266` ("req.ip
  resolves to the socket peer and cannot be spoofed via X-Forwarded-For"). Bump
  anyway; #23 rides the same version.
- **`vitest` / `@vitest/mocker` never ship.** devDependencies only, and
  `resolver/Containerfile:48` builds the runtime layer with `npm ci --omit=dev`.
  Build/test-host concern, same standing as round one's `postcss`.

**Gate for this round:** `npm audit` clean, `package.json` byte-identical,
`make test-local`, then `make test-all` — the fastify 5.8 → 5.12 jump is four
minor versions on the request path, which is a wider move than round one's
`find-my-way` bump and is exactly what the VM e2e leg is for.

### 2026-09-11 (later) — round two applied and gated end to end

`npm audit fix` in `resolver/`, plain, no `--force`. `package.json` is
byte-identical (diffed against a pre-run copy). `npm audit`: **0 vulnerabilities**.

| Package | Was | Now | Required |
|---|---|---|---|
| `fast-uri` | 3.1.5 | **3.1.7** | ≥ 3.1.6 ✓ (covers all four highs) |
| `fastify` | 5.8.5 | **5.12.4** | ≥ 5.12.1 ✓ (covers both mediums) |
| `vitest` / `@vitest/mocker` | 4.1.8 | **4.1.11** | ≥ 4.1.11 ✓ |

Lockfile churn is much larger than round one (249+/283− vs 13/13) but nearly all
of it is dev-only: `vite` 8.0.16 → 8.3.0 dragged `rolldown` 1.0.3 → 1.2.8 and
`lightningcss` 1.32 → 1.33, both of which are per-platform binary packages. The
only runtime-image moves are `fastify`, `fast-uri` (plus the nested
`fastify/fast-uri` and `fastify/fast-json-stringify` copies) and
`process-warning` 5.0.0 → 5.1.0.

**Gate — and a correction to what "gate" means for this issue.** `make test-local`
green (resolver vitest 42 files / 595 tests) and `make test-all` green. But
neither of those exercises the fastify bump: `Fastify(` is constructed only in
`resolver/src/index.ts`, no test boots the HTTP layer, and `deploy/test-all.sh`'s
VM stage verifies and drives the resolver image that is *already deployed* on the
VM — it does not build or deploy. The first `test-all` run therefore passed
against the pre-bump image (`debian-trixie-6f453ee`, fastify 5.8.5). Round one's
"the VM e2e is the one that matters" reasoning was right, but the procedure as
written never delivered it — for a runtime dependency bump the sequence has to be
`make deploy-vm` **then** the VM leg. Done that way here: deployed
`debian-trixie-7e5e182-dirty-*`, confirmed in-container `fastify 5.12.4` /
`fast-uri 3.1.7`, then `make test-vm` green (wake round-trip, play/stop, live
radio, both podcasts, follow-up clarify with real Gemma, Tier 1 RSS integration
over the tunnel 9/9).

Two unrelated breakages got in the way of that deploy and are filed separately:
`.scratch/dev-vm-tmp-perms-regress-on-boot/` (guest `/tmp` came up `0755`, Ansible
UNREACHABLE) and `.scratch/whatsapp-bridge-stability/05-upstream-pin-orphaned-by-history-rewrite.md`
(pinned upstream commit no longer on any branch; fixed by fetching by SHA in
`deploy/whatsapp/Containerfile`).

**Not yet done:** push to `main` — the 8 alerts stay open on GitHub until then.
