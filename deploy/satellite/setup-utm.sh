#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

export ENV_FILE="${ENV_FILE:-$REPO_ROOT/resolver/.env}"
export VM_PROVIDER="${VM_PROVIDER:-ssh}"

exec bash "$SCRIPT_DIR/setup.sh"
