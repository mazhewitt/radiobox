# Four high Dependabot alerts on `resolver/package-lock.json` — all transitive, all lockfile-only fixes

Status: code landed 2026-08-02 (scratch-loop, see Comments) — `make test-all`
outstanding as the loop's final gate, and the four GitHub alerts close only
once the commit is pushed to `main`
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
