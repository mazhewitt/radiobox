# Dev VM `/tmp` comes up `0755 root:root` after boot; Ansible reports UNREACHABLE

Status: needs-info (triaged 2026-09-13) — reproduced again today and partially characterised, root cause still unknown (see Comments).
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
