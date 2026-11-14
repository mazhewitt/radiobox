# Dev VM `/tmp` comes up `0755 root:root` after boot; Ansible reports UNREACHABLE

Status: ready-for-human (root cause found and fixed 2026-11-14: the e2e fixture upload helper reset `/tmp`, not boot; **unit 3 (auditd catch) dropped 2026-11-14, Maz**; self-heal and remote-tmp change stay as defence; only the optional `make deploy-vm` proof of unit 1 with `/tmp` at 0755 is left) — was: ready-for-human (root cause found and fixed 2026-11-14; Maz to confirm that unit 3 is dropped) — was: ready-for-agent — units 1 and 2 landed 2026-11-12; remaining: unit 3 (auditd catch); human VM drill (`sudo chmod 755 /tmp` then `make test-vm`/`make deploy-vm`) outstanding; human `make deploy-vm` proof of unit 1 with /tmp at 0755 outstanding (refined 2026-11-11, Maz — **A + B + C: Ansible remote tmp off `/tmp`; VM-only preflight self-heal (`chmod 1777`, loud + counted); auditd catch on the dev VM**; see "## Refined 2026-11-11") — was: needs-info (triaged 2026-09-13) — reproduced again today and partially characterised, root cause still unknown (see Comments).
Reported: 2026-09-11
Reporter: agent (hit on the first `make deploy-vm` after booting the Fusion VM headless via `vmrun start … nogui`)

## Symptom

```
fatal: [radiobox-vm]: UNREACHABLE! => {"msg": "Task failed: Failed to create temporary directory. ...
  Failed command was: ( umask 77 && mkdir -p "` echo /tmp/.radiobox-ansible-tmp `" && ... ), exited with result 1"}
```

SSH itself works; only Ansible's remote-tmp creation fails. On the guest:

```
$ ls -ld /tmp
drwxr-xr-x 7 root root 140 Sep 11 14:09 /tmp      # mtime == boot time
$ findmnt /tmp
/tmp tmpfs tmpfs rw,nosuid,nodev,size=4061064k,nr_inodes=1048576,inode64
```

`/tmp` is the stock systemd `tmp.mount` tmpfs. Kernel default mode for a fresh
tmpfs is `1777`, and the mount options carry no `mode=`, so something ran
`chmod 0755 /tmp` (or equivalent) after the mount, at or shortly after boot.

This is the "guest /tmp is root-only" landmine already noted in the dev-VM
memory, now observed as a fresh regression on a clean boot rather than a
one-off.

## Ruled out

- Not our Ansible: `grep -rn '/tmp' deploy/ansible` finds no task that sets a
  mode on `/tmp`.
- Not the mount unit: `systemctl cat tmp.mount` is unmodified upstream systemd.
- Not `tmpfiles.d`: no `d /tmp` / `D /tmp` line under `/usr/lib/tmpfiles.d` or
  `/etc/tmpfiles.d`.

## Not yet checked

- Whether it regresses on *every* boot or only headless (`nogui`) boots.
- `journalctl -b -o short-precise | grep -i tmp` around 14:09 for who touched it.
- Whether the VMware guest tools / `open-vm-tools` do anything to `/tmp`.
- Whether `radiobox-ansible-tmp` should simply live under `/var/tmp` or
  `$HOME` (`remote_tmp` in `ansible.cfg`) so the deploy stops depending on
  `/tmp`'s mode at all — that is the cheap durable fix regardless of cause.

## Workaround (applied, does not survive reboot)

`sudo chmod 1777 /tmp` on the guest. After it, the same play ran `unreachable=0`.

- 2026-09-13 (Claude): recurred WITHOUT a reboot: guest uptime since 2026-09-11 21:07 but `/tmp` was 0755 root with mtime 2026-09-13 00:58, so the mode is reset at runtime too (a timer? `systemd-tmpfiles-clean`? a container mount?), not only at boot — the title's boot hypothesis is incomplete; re-applied `chmod 1777 /tmp` by hand before `make deploy-vm` for bbc-episode-topic-and-list 2.4. Third occurrence — worth a `tmpfiles.d`/unit fix in Ansible.

## Comments

**2026-09-13 (Claude, triage sweep):** Checked on the VM today: `/tmp` is back to `0755 root` (the 2026-09-11 hand
`chmod 1777` did not survive). Facts that narrow it:

- `/tmp` is a tmpfs from the stock `tmp.mount` (static, Debian trixie default);
  tmpfs mounts default to `1777`, and `systemd-tmpfiles --cat-config` carries
  `q /tmp 1777 root root 10d` — so **both** boot-time mechanisms want `1777`.
  Something chmods it *after* boot.
- Nothing in this repo touches `/tmp`'s mode: no Ansible task, no Quadlet
  `Volume=/tmp`, and `ansible.cfg` only uses `/tmp/ansible-facts` for fact
  caching. `xvf3800_init` only `cd`s into it.
- `uptime -s` (2026-09-11 21:07) and `tmp.mount`'s `ActiveEnterTimestamp`
  (13:44 the same day) disagree, so the guest clock jumped — worth knowing
  before trusting journal timestamps for this.

Next step, if anyone wants the culprit: `sudo auditctl -w /tmp -p a -k tmpmode`
(or an `inotifywait -e attrib /tmp` loop) and wait for the next flip; the
suspects are VMware guest tools and a Podman/crun path, in that order.
Workaround meanwhile stays `sudo chmod 1777 /tmp` before `make deploy-vm`.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

- **A: take the deploy off `/tmp`.** Ansible's remote temp moves to `~/.ansible/tmp`.
- **B: add a VM-only preflight self-heal.** If `/tmp` isn't `1777`, the preflight runs
  `chmod 1777`, prints a loud `⚠ HEALED`, and adds a line to the heal log. Same pattern as
  `vm-test-suite-gaps/02` and `03`.
- **C: arm the catch.** Install auditd on the dev VM with a watch rule on `/tmp`'s attributes, so
  the next flip names the process.
- Nothing touches the Pi.

### Facts checked 2026-11-11

- **It is flipped right now**, a fourth sighting: `/tmp` on radiobox-vm is `755 root`, with
  mtime **2026-11-11 08:29 UTC**. The VM has been up since 2026-11-05, so this was another
  runtime flip, now on the Studio-hosted VM.
- `deploy/fusion/deploy.sh:87` sets `ANSIBLE_REMOTE_TEMP` to `/tmp/.radiobox-ansible-tmp`. This
  is a default from the UTM era (`fa33e32a`, 2026-05-04), not a deliberate choice.
  `ANSIBLE_LOCAL_TEMP` and the control path are host-side, under `/private/tmp`, which is fine.
- `ansible.cfg` only uses `/tmp/ansible-facts` for the host-side fact cache.
- `auditctl` is not installed on the VM. `open-vm-tools` 2:12.5.0-2+deb13u1 is installed and is
  the first suspect.
- The dev-VM-only Ansible group is `laptop_vms` (`deploy/ansible/inventory/group_vars/laptop_vms.yml`).

### Unit 1 — remote tmp off `/tmp` (A)

- `deploy/fusion/deploy.sh:87`: change the default to `~/.ansible/tmp`, which is Ansible's own
  default, so the line can simply be removed. Keep the env override.
- If any other entry point (`test-all.sh`, the Makefile, `ci_vms`) sets the same variable to
  `/tmp`, change it too: `grep -rn ANSIBLE_REMOTE_TEMP`.
- **Proof:**
  - with the VM's `/tmp` left at `0755 root`, before the self-heal from unit 2 exists,
    `make deploy-vm` gets past Gathering Facts and the first `become` task;
  - write the result in Comments.

### Unit 2 — VM-only preflight self-heal (B)

- Add one helper, shared with the gate helper from `vm-test-suite-gaps/02` and `03` if they have
  landed, run at the start of `deploy/fusion/deploy.sh` and of `deploy/test-all.sh`'s VM stage:
  - if `stat -c %a /tmp` on the VM isn't `1777`, run `sudo chmod 1777 /tmp`;
  - print `⚠ HEALED: VM /tmp was <mode> <owner> (changed <mtime>) — reset to 1777`;
  - append a timestamped line with the same facts to `/var/lib/radiobox/tmp-mode-heals.log`;
  - then print the audit hit from unit 3 if there is one.
- It is gated to the dev VM. It never runs against the Pi.
- Tests: a shell test with stubbed `run_remote`/`stat` (exported bash functions; memory
  `macos-fresh-exec-stall-breaks-stub-tests`):
  - `1777` → no-op;
  - `755` → heal, then a log line;
  - a Pi target → nothing.
  - Mutation check: dropping the mode comparison reds the test.

### Unit 3 — auditd catch on the dev VM (C)

> **Dropped 2026-11-14 (Maz):** "drop unit 3 and remove the preflight chmod line". The culprit this unit was meant to catch is found and fixed (see Comments, 2026-11-14). Do not implement.

- In Ansible, for the `laptop_vms` group only:
  - install `auditd`;
  - add a persistent rule `-w /tmp -p a -k tmpmode` in `/etc/audit/rules.d/radiobox-tmpmode.rules`;
  - load it with `augenrules --load`.

  This belongs in an existing VM-only role, or a small new one. Adding a package is a
  bootstrap-class change for the VM, so prove it with `make deploy-vm` plus a reboot of the VM.
- A plain `-w /tmp -p a` watch may not catch a `chmod` on the mount point of a tmpfs. If
  `ausearch -k tmpmode` shows nothing after a deliberate `sudo chmod 755 /tmp`, use a syscall
  rule instead: `-a always,exit -F arch=b64 -S chmod,fchmod,fchmodat -F path=/tmp -k tmpmode`.
  Prove whichever rule you ship with that deliberate chmod.
- The unit 2 heal step prints the most recent hit: `ausearch -k tmpmode -i | tail` (`exe=`,
  `comm=`, `pid=`, parent).

### Acceptance

- `make test-all` on the Studio is green.
- Drill: run `sudo chmod 755 /tmp` on the VM, then run `make test-vm`. The output shows the
  following, in order:
  - `⚠ HEALED`;
  - the audit line naming `chmod`/`sudo`;
  - a heal-log line;
  - a green run.
- `make deploy-vm` succeeds with `/tmp` at `0755`. This is unit 1's proof.
- Next real flip: paste the `ausearch` hit into Comments. That names the culprit, and this
  issue's root-cause question can then be fixed or closed.

## Comments (scratch-loop)

**2026-11-12 (scratch-loop, opus-implementer + adversarial-critic):** Unit 1 (A) is done. Removed the `ANSIBLE_REMOTE_TEMP=/tmp/.radiobox-ansible-tmp` default at deploy/fusion/deploy.sh:87 and left a comment, so Ansible's own default `~/.ansible/tmp` now applies. An exported ANSIBLE_REMOTE_TEMP still overrides it. grep found no other setter (deploy/, scripts/, Makefile, ansible.cfg, any .yml; no `remote_tmp`).

New guard test: scripts/tests/test_ansible_remote_tmp_off_tmp.sh, 3 checks: (1) static scan of .sh/Makefile/.cfg/.yml under Makefile, deploy/, scripts/; (2) runs deploy.sh's `export ANSIBLE_*` block with the variable unset, expects empty or `~/.ansible/tmp`; (3) same with `ANSIBLE_REMOTE_TEMP=/custom`, which must survive. Before the fix 1 and 2 failed, 3 passed; after, all pass. Wired into deploy/test-all.sh local stage after test_e2e_supersede_cause.sh. Mutation test: 3 mutations inside the diff, all red. Gate: `make test-local` exit 0.

Outstanding (human step, not run here): `make deploy-vm` proof with the VM's /tmp left at 0755 root; record the result here. Units 2 and 3 not touched.

**2026-11-12 (scratch-loop, opus-implementer + adversarial-critic):** Unit 2 (B) is done. The VM-only /tmp preflight self-heal is `heal_vm_tmp_mode` in deploy/lib/vm_selfheal.sh (reuses `is_dev_vm_host`, `selfheal_run_root`, `selfheal_record`, `_selfheal_rc_cause`). On the dev VM it probes /tmp (`stat -c '%a %U:%G %y'`; failed or malformed probe is red with cause), does nothing at 1777, else `chmod 1777 /tmp`, re-probes, prints `HEALED: VM /tmp was <mode> <owner> (changed <mtime>) - reset to 1777` only after confirmation, appends to /var/lib/radiobox/tmp-mode-heals.log, and prints the `ausearch -k tmpmode` hit if available (never fails the heal). No guest command on the Pi or any non-dev-VM host. Called from deploy/test-all.sh (VM stage, before the wakeword.env heal, `|| die`) and deploy/fusion/deploy.sh (before the playbook case, `if ! ... die`; deploy.sh defines its own selfheal_run_root with host-key-tolerant bounded ssh). Test: scripts/tests/test_vm_selfheal_tmp_mode.sh; 10 mutants killed; `make test-local` exit 0. Critic items (malformed probe, `|| true` under set -e/pipefail, deploy.sh host-key) all fixed. Outstanding: human drill (stubs cannot prove real Debian stat output, sudo chmod over ssh, /var/lib/radiobox writability), unit 3 (auditd), unit 1's deploy-vm proof.

### 2026-11-14 (Claude) — root cause found and fixed: the test suite itself resets `/tmp`

- **It is not boot.** `copy_guest_env_file` (`deploy/lib/remote.sh`) ran
  `install -d -m 755 -o root -g root "$(dirname <dest>)"` before installing a file. The VM e2e
  scripts upload their fixture WAVs to `/tmp/radiobox-*.wav` with owner `root`, so every upload
  ran `install -d -m 755 -o root -g root /tmp`. `install -d` on an existing directory resets its
  mode and owner. Every `make test-all` VM stage therefore left `/tmp` at `0755 root:root`.
- Evidence (dev VM journal, 2026-11-14 21:31 UTC, during a `make test-all` VM stage): the
  self-heal printed `HEALED: VM /tmp was 755 root:root … reset to 1777` at the start of the
  stage; the journal then shows `sudo … install -d -m 755 -o 'root' -g 'root' "$destination_dir"`
  for `/tmp/radiobox-play-desert-island-discs.wav` and the other fixtures; `/tmp` was 755 again
  at the end of the run.
- Why it looked like a boot problem: `/tmp` is on disk here, so the mode set by the last test
  run survives a reboot. The directory's change time only shows the last file added or removed,
  not the chmod, so the "changed" time in the HEALED banner is not the time of the regression.
- Fix: the helper creates the destination directory only when it is missing
  (`[ -d "$destination_dir" ] || install -d …`). Guard test
  `scripts/tests/test_remote_copy_keeps_dir_mode.sh` (red first on "existing directory keeps mode
  1777" and "existing directory is never passed to install -d"), wired into `deploy/test-all.sh`.
- Proof on the real VM: `make test-all` with the fix, exit 0. The self-heal reset `/tmp` to 1777
  at the start of the VM stage and `/tmp` was still `1777 root:root` after the whole run.
  This run was also the first real exercise of unit 2's self-heal (twice, both HEALED).
- Consequences:
  - Unit 3 (auditd catch) was there to find the culprit. It is found. Recommendation (Claude's,
    not decided): drop unit 3.
  - Units 1 and 2 stay as defence in depth.
  - The human VM drills listed in Status are covered by the two real HEALED runs above, except
    the `make deploy-vm` proof of unit 1 with `/tmp` at 0755, which was not run.
  - `.claude/workflows/scratch-loop.js` still has a preflight line that runs
    `ssh radiobox-vm sudo chmod 1777 /tmp`; it is no longer needed.

### 2026-11-14 (Claude) — unit 3 dropped, workflow preflight chmod removed

- Maz: "drop unit 3 and remove the preflight chmod line". Unit 3 is marked dropped above.
- `.claude/workflows/scratch-loop.js`: the final-gate preflight no longer runs
  `ssh radiobox-vm sudo chmod 1777 /tmp`. If `/tmp` is ever wrong again, the VM stage's own
  self-heal (unit 2) resets it and prints HEALED, which is then a real signal.
