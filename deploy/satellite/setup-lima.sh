#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

export ENV_FILE="${ENV_FILE:-$REPO_ROOT/resolver/.env.lima}"
export VM_PROVIDER="${VM_PROVIDER:-lima}"
export RADIOBOX_OLLAMA_DIRECT="${RADIOBOX_OLLAMA_DIRECT:-1}"

exec bash "$SCRIPT_DIR/setup.sh"
