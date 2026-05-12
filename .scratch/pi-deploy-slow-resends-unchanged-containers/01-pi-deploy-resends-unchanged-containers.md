# Pi deploy is slow, and ships unchanged containers when stale

Status: closed (resolved 2026-05-12 by `pi-deploy-per-service-tags`,
archived under `openspec/changes/archive/2026-05-12-pi-deploy-per-service-tags/`)

## Resolution

Root cause was the monorepo-wide `radiobox_source_rev` (`<git-short-sha>{-dirty-<epoch>}`)
that fed every service's image tag. Any commit anywhere in the repo bumped
all six tags, the `.cache/.../*.tar` `creates:` guards missed for every
service, and every tarball was re-exported and re-copied to the Pi.

Fix: per-service revs derived from `git log -1 --format=%h -- <paths>` (with
per-service dirty detection appended via `lookup('pipe', 'date +%s')`, which
sidesteps the cached `ansible_date_time.epoch` issue). Path map lives at
`deploy/ansible/roles/image_delivery/vars/main.yml`. End-of-deploy summary
prints one line per service with the resolved tag and `action=<built|reused>`.

Pi validation: first deploy after the change rebuilt 5 services (one-time
invalidation from the tag-scheme switch) and reused whatsapp (its tag layout
was preserved). Second deploy against unchanged source: all six `reused`,
PLAY RECAP `changed=0` for the entire play. The "everything redeploys after
a long gap" symptom is gone.

Sibling change `pi-image-cache-retention` (2026-05-12) bounds
`/var/cache/radiobox/images/` to 2 tarballs per service but does **not**
address this issue — that change is about retention after-the-fact, not
about whether the transfer should fire in the first place. The
"everything redeploys after a long gap" symptom is a tag-stability /
transfer-gating question: whether the `copy:` task in `image_delivery`
gates on local digest vs. target digest vs. just the tag string. The
related memory entry "Ansible fact cache stales image rev tag" suggests
the dirty-epoch in `<sha>-dirty-<epoch>` may be the culprit on at least
one side of this.

Reported: 2026-05-11
Reporter: mazda

## Symptom

`make deploy-pi` is slow in the steady state. The pathological case is when we haven't released recently: in that case it re-ships **every** container image to the Pi, even containers whose source hasn't changed since the last deploy.

## Why this matters

- Slow inner loop on the Pi — every "just push that one fix" turns into a multi-image transfer over LAN.
- Bandwidth/disk churn on the Pi for no behavioural change.
- Obscures real diffs: if everything redeploys every time, we lose the signal of "what actually changed in this push".

## Suspected area (not verified)

The image-rev tagging / change-detection logic in the deploy role. There is a related-but-distinct issue already captured in memory ("Ansible fact cache stales image rev tag" — `ansible_date_time.epoch` cached 1h causes the *opposite* failure mode: reused tag → skipped rebuild). Worth checking whether the same tag-computation path is also responsible for the "everything looks new" case after a long gap.

Candidates to look at on triage:

- How `deploy/ansible/**` decides which images to (re)build vs (re)transfer
- Whether transfer is gated on local image digest vs Pi-side digest, or just on tag string
- Whether the tag includes a timestamp/epoch that drifts when the fact cache expires, making every image look "new" relative to whatever's on the Pi

## Asks

- Confirm root cause (is it the same tag-drift mechanism, or a separate "always rsync" path?)
- Make the steady-state deploy only transfer images whose content actually changed
- Bonus: surface a one-line summary at the end of `make deploy-pi` of which images were rebuilt vs reused vs skipped
