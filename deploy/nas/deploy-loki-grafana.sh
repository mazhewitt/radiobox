#!/usr/bin/env bash
# Ship deploy/nas/loki-grafana/ to the Synology NAS and reload Grafana.
#
# WHY THIS EXISTS
# ---------------
# The NAS stack is a Synology Container Manager project. Its README calls the
# install "a documented click-path rather than an automated deploy", and that is
# true of the FIRST import — creating the project needs DSM. But the routine
# case afterwards is only "copy changed provisioning files, restart Grafana",
# which is scriptable over SSH. This script automates that part and stops, with
# an explanation, wherever it genuinely needs you.
#
# It is deliberately conservative:
#   - shows a dry-run diff and asks before copying anything
#   - never creates the project, never edits compose.yml, never touches Loki data
#   - every privileged or interactive step announces itself first
#
# WHAT IT CANNOT DO, AND WON'T PRETEND TO
#   - create the Container Manager project (first import is DSM-only)
#   - change the Grafana admin password
#   - accept an unknown SSH host key on your behalf — it shows you the
#     fingerprint and waits, because trusting a host key is your decision
#
# Usage:
#   deploy/nas/deploy-loki-grafana.sh              # copy + restart + verify
#   deploy/nas/deploy-loki-grafana.sh --check      # verify only, change nothing
#   deploy/nas/deploy-loki-grafana.sh --fire-drill # + push the synthetic burst
#
# Env overrides:
#   NAS_HOST   (default aduki-nas)      NAS_USER (default $USER)
#   NAS_PATH   (default /volume1/docker/radiobox-loki-grafana)
#   LOKI_URL   (default http://192.168.1.9:3100)
#   GRAFANA_URL(default http://192.168.1.9:3000)
#   NTFY_URL   (default http://192.168.1.9:3300)
set -euo pipefail

# Defaults match the deployed NAS: SSH as adukiman@192.168.1.9, the same host the
# Loki/Grafana ports below live on. `aduki-nas` resolves for some hosts but not
# all, so the IP is the reliable default.
NAS_HOST="${NAS_HOST:-192.168.1.9}"
NAS_USER="${NAS_USER:-adukiman}"
NAS_PATH="${NAS_PATH:-/volume1/docker/radiobox-loki-grafana}"
LOKI_URL="${LOKI_URL:-http://192.168.1.9:3100}"
GRAFANA_URL="${GRAFANA_URL:-http://192.168.1.9:3000}"
NTFY_URL="${NTFY_URL:-http://192.168.1.9:3300}"
SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/loki-grafana" && pwd)"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SSH="ssh -o ConnectTimeout=8 ${NAS_USER}@${NAS_HOST}"
# Synology keeps docker out of a login shell's PATH; verified 2026-07-28 that
# `docker` is not found but /usr/local/bin/docker exists.
DOCKER="${NAS_DOCKER:-/usr/local/bin/docker}"

MODE=deploy
case "${1:-}" in
  --check)      MODE=check ;;
  --fire-drill) MODE=firedrill ;;
  "")           ;;
  *) echo "unknown argument: $1" >&2; exit 64 ;;
esac

bold()  { printf '\033[1m%s\033[0m\n' "$*"; }
info()  { printf '  %s\n' "$*"; }
warn()  { printf '\033[33m  ! %s\033[0m\n' "$*"; }
fail()  { printf '\033[31m  ✗ %s\033[0m\n' "$*" >&2; exit 1; }
ok()    { printf '\033[32m  ✓ %s\033[0m\n' "$*"; }

# Announce anything that needs a password, a trust decision, or DSM, and wait.
# Nothing privileged happens without one of these first.
need_you() {
  printf '\n\033[1;35m>>> NEEDS YOU: %s\033[0m\n' "$1"
  shift
  for line in "$@"; do printf '    %s\n' "$line"; done
  printf '    Press RETURN when done, or Ctrl-C to stop here. '
  read -r _
}

confirm() {
  printf '\n    %s [y/N] ' "$1"
  read -r reply
  [[ "$reply" =~ ^[Yy]$ ]] || fail "stopped at your request"
}

# ── 0. the label this deploy is about ────────────────────────────────────────
# Read the expected rank_path from the orchestrator source rather than hardcoding
# it. A fire drill or an alert regex that has drifted from what the code emits is
# worse than none: it passes against traffic that no longer exists. If this grep
# ever fails, that drift is what it is telling you about.
EXPECTED_LABEL="$(grep -oE '"fallback_no_opinion"' \
  "$REPO_ROOT/crates/radiobox-orchestrator/src/on_demand.rs" | head -1 | tr -d '"' || true)"
if [[ -z "$EXPECTED_LABEL" ]]; then
  fail "on_demand.rs no longer emits 'fallback_no_opinion' — this script, the alert
     regex and the fire-drill fixture are all out of step with the code. Fix that
     before deploying: a rule matching a label nothing emits is silently blind."
fi

bold "Radiobox NAS log stack → ${NAS_USER}@${NAS_HOST}:${NAS_PATH}"
info "source:   $SRC_DIR"
info "expects:  rank_path=\"$EXPECTED_LABEL\" (read from on_demand.rs)"

# ── 1. reachability + host key ───────────────────────────────────────────────
if ! ssh -o ConnectTimeout=6 -o BatchMode=yes "${NAS_USER}@${NAS_HOST}" true 2>/dev/null; then
  warn "cannot SSH to ${NAS_USER}@${NAS_HOST} without interaction."
  keyscan="$(ssh-keyscan -T 5 "$NAS_HOST" 2>/dev/null | head -1 || true)"
  if [[ -n "$keyscan" ]]; then
    fp="$(printf '%s\n' "$keyscan" | ssh-keygen -lf - 2>/dev/null || true)"
    need_you "Trust the NAS host key, or enable SSH on the NAS" \
      "The host answered, but its key is not in your known_hosts." \
      "Fingerprint offered by ${NAS_HOST}:" \
      "    ${fp:-<could not parse>}" \
      "If that matches DSM → Control Panel → Terminal & SNMP, run:" \
      "    ssh-keyscan -H ${NAS_HOST} >> ~/.ssh/known_hosts" \
      "I am not doing that for you — trusting a key is your call."
  else
    need_you "Enable SSH on the NAS (DSM → Control Panel → Terminal & SNMP → Enable SSH)" \
      "${NAS_HOST} is not answering on port 22." \
      "If you would rather not enable SSH at all, stop here and use the DSM" \
      "click-path in deploy/nas/loki-grafana/README.md instead — this script is" \
      "a convenience, not the only way."
  fi
  ssh -o ConnectTimeout=8 "${NAS_USER}@${NAS_HOST}" true \
    || fail "still cannot reach the NAS over SSH; use the DSM click-path instead"
fi
ok "SSH to ${NAS_HOST} works"

$SSH "test -d '$NAS_PATH'" 2>/dev/null \
  || fail "$NAS_PATH does not exist on the NAS.
     That means the Container Manager project has not been imported yet, which is
     the one part that really is DSM-only. Follow 'Import on aduki-nas' in
     deploy/nas/loki-grafana/README.md, then re-run this."
ok "project directory present"

# ── 2. what would change ─────────────────────────────────────────────────────
if [[ "$MODE" != check ]]; then
  bold "Changes that would be copied"
  # -n dry run. --delete is deliberately NOT used: the NAS holds runtime state
  # (Grafana's sqlite, Loki chunks) under this tree in some layouts, and deleting
  # anything the repo does not know about is not this script's business.
  if ! rsync -avzn --exclude '.DS_Store' "$SRC_DIR/" \
       "${NAS_USER}@${NAS_HOST}:${NAS_PATH}/" | sed '1d;/^$/d;/^sent /d;/^total /d' | sed 's/^/    /'; then
    fail "rsync dry-run failed"
  fi
  confirm "Copy these to the NAS?"
  rsync -avz --exclude '.DS_Store' "$SRC_DIR/" "${NAS_USER}@${NAS_HOST}:${NAS_PATH}/" >/dev/null
  ok "files copied"
fi

# ── 3. restart Grafana ───────────────────────────────────────────────────────
# Provisioned alert rules and dashboards are read at Grafana startup. A file copy
# on its own changes nothing that is running — this is the step people skip, and
# skipping it leaves an alert that looks deployed and matches nothing.
if [[ "$MODE" != check ]]; then
  # Synology does not put docker on a login shell's PATH, and sudo wants a
  # password on a TTY — so discovery and restart happen inside ONE `ssh -t sudo`
  # rather than a non-TTY `sudo docker ps` that would silently return nothing and
  # look like "no grafana container here".
  need_you "sudo on the NAS, to restart Grafana" \
    "About to run, as root on ${NAS_HOST}:" \
    "    $DOCKER restart \$($DOCKER ps --format '{{.Names}}' | grep -i grafana)" \
    "You will be prompted for the NAS sudo password."
  if $SSH -t "sudo sh -c '
        N=\$($DOCKER ps --format \"{{.Names}}\" | grep -i grafana | head -1)
        if [ -z \"\$N\" ]; then echo \"NO_GRAFANA_CONTAINER\"; exit 1; fi
        echo \"restarting \$N\"
        $DOCKER restart \"\$N\"
     '"; then
    ok "Grafana restarted"
  else
    need_you "Restart Grafana from DSM instead" \
      "The SSH restart did not succeed (wrong password, no sudo rights, or the" \
      "container is managed differently on this NAS)." \
      "DSM → Container Manager → Project → radiobox-loki-grafana → Restart." \
      "Provisioned alert rules load at startup, so the restart IS the deploy —" \
      "the file copy above changed nothing that is currently running."
  fi
fi

# ── 4. verify ────────────────────────────────────────────────────────────────
bold "Verifying"
for i in $(seq 1 30); do
  if curl -fsS --max-time 4 "$GRAFANA_URL/api/health" >/dev/null 2>&1; then break; fi
  [[ $i -eq 30 ]] && warn "Grafana did not answer $GRAFANA_URL/api/health within ~60s"
  sleep 2
done
curl -fsS --max-time 4 "$GRAFANA_URL/api/health" >/dev/null 2>&1 \
  && ok "Grafana is answering" || warn "Grafana not answering (may still be starting)"

curl -fsS --max-time 4 "$LOKI_URL/ready" >/dev/null 2>&1 \
  && ok "Loki is ready" || warn "Loki not ready at $LOKI_URL"

# ntfy is the push hop for every provisioned alert (contact-point-ntfy.yml).
# Probe only: this script never edits compose.yml or creates the service.
curl -fsS --max-time 4 "$NTFY_URL/v1/health" >/dev/null 2>&1 \
  && ok "ntfy is healthy" || warn "ntfy not answering at $NTFY_URL/v1/health"

# The alert file as it now sits on the NAS must name the label the code emits.
remote_rule="$($SSH "cat '$NAS_PATH/grafana/provisioning/alerting/rank-fallback.yml' 2>/dev/null" || true)"
if grep -q "$EXPECTED_LABEL" <<<"$remote_rule"; then
  ok "alert rule on the NAS references $EXPECTED_LABEL"
else
  fail "the alert rule on the NAS does NOT mention $EXPECTED_LABEL.
     It is matching a label the orchestrator no longer emits, which reads exactly
     like a healthy system and is the failure this deploy exists to fix."
fi
if grep -q 'fallback_deterministic' <<<"$remote_rule"; then
  warn "the rule still mentions the retired 'fallback_deterministic' — check it is
     only in a comment explaining the rename, not in the LogQL expression."
fi

# ── 5. fire drill (opt-in) ───────────────────────────────────────────────────
# Fixtures mirror what on_demand.rs emits; see the README section "On-demand
# ranking alert". If they drift from the code the drill passes against traffic
# that no longer exists, so step 0 above checks the label before we get here.
if [[ "$MODE" == firedrill ]]; then
  bold "Fire drill"
  push() {
    curl -fsS -H 'Content-Type: application/json' "$LOKI_URL/loki/api/v1/push" -d @- >/dev/null <<EOF
{"streams":[{"stream":{"job":"systemd-journal","host":"radiobox-pi","unit":"radiobox-orchestrator.service","synthetic":"fire-drill"},"values":[["$(date +%s%N)","$1"]]}]}
EOF
  }
  for n in 1 2 3; do
    push "INFO radiobox_orchestrator::on_demand: on-demand ranked: candidate selected rank_path=\\\"$EXPECTED_LABEL\\\" chosen_programme_id=m001n1q3 chosen_title=PM chosen_index=0 below_min_plausible=false confirm_trigger=\\\"no_opinion\\\" llm_reason=None ollama_err=Some(\\\"connection refused\\\") query=fire drill $n"
    sleep 1
  done
  ok "pushed 3 synthetic failure lines — the rule should fire within one 15-min evaluation"

  push "INFO radiobox_orchestrator::on_demand: on-demand ranked: candidate selected rank_path=\\\"llm_ranked\\\" chosen_programme_id=p02nrss1 chosen_title=More or Less chosen_index=0 below_min_plausible=false confirm_trigger=\\\"phonetic\\\" llm_reason=Some(\\\"closest match\\\") ollama_err=None query=fire drill negative N1"
  ok "pushed N1 (healthy-ranker confirm) — must NOT move the failure count"

  push "INFO radiobox_orchestrator::on_demand: on-demand ranked: candidate selected rank_path=\\\"deterministic_clear\\\" chosen_programme_id=b006qnmr chosen_title=Desert Island Discs chosen_index=0 below_min_plausible=false confirm_trigger=\\\"no_opinion\\\" llm_reason=None ollama_err=None query=fire drill negative N2"
  ok "pushed N2 (bare \"no_opinion\" with no fallback_ prefix) — must NOT match either"

  info "Watch: $GRAFANA_URL → Alerting → Alert rules → 'on-demand ranking fallback'"
  warn "These lines are labelled synthetic=\"fire-drill\". They sit in Loki for the
     retention window and WILL be counted by the real rule — that is the point, but
     do not read the next 24h of alert state as production truth."
fi

bold "Done"
[[ "$MODE" == check ]] && info "check-only: nothing was changed"
info "Task 3.7 in openspec/changes/resolution-verdict-and-confirm/tasks.md closes"
info "once the restart above has happened."
