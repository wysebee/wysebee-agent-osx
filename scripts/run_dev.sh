#!/usr/bin/env bash
# Run Wysebee Agent from source, against Wysebee Cloud or a cloud on this Mac, for development.
#
#   ./scripts/run_dev.sh                    # Wysebee Cloud (https://app.wysebee.com)
#   ./scripts/run_dev.sh --local-selfhost   # the self-hosted cloud on this Mac (http://localhost:8001)
#   ./scripts/run_dev.sh --local-dev        # the cloud's development server (http://localhost:8000)
#   ./scripts/run_dev.sh --release          # an optimized build
#
# Pair with a Wysebee that talks to the same cloud. To start over, sign out in the window
# (Account > Sign out): it forgets the pairing, its secret, approvals, folders and switches.
#
# The cloud is compiled in (agent-app's features dev, local-selfhost, local-dev): the app
# reads no environment for it. Each cloud keeps its own state folder, apart from an
# installed copy: ~/Library/Application Support/Wysebee Agent Dev/<prod|local-selfhost|local-dev>/
# One instance runs per state folder, so this can run beside the installed app.
#
# The Keychain item follows the state folder: the installed app's is account link-secret,
# each folder here has its own (link-secret <hash of the folder>), so pairing here leaves
# the installed copy paired. macOS may ask before a development build reads its item.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"   # Homebrew's rustup is keg-only

FEATURE="dev"
URL="https://app.wysebee.com"
STATE_NAME="prod"
PROFILE_ARGS=()

usage() { sed -n '2,19p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; }

while [[ $# -gt 0 ]]; do
  case "$1" in
    --local-selfhost) FEATURE="local-selfhost"; URL="http://localhost:8001"; STATE_NAME="local-selfhost"; shift ;;
    --local-dev) FEATURE="local-dev"; URL="http://localhost:8000"; STATE_NAME="local-dev"; shift ;;
    --release) PROFILE_ARGS=(--release); shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

# Printed only: the build names the same ones (crates/agent-app/src/main.rs, BUILD).
echo "Cloud:  $URL"
echo "State:  $HOME/Library/Application Support/Wysebee Agent Dev/$STATE_NAME"

cd "$REPO_ROOT"
exec cargo run ${PROFILE_ARGS[@]+"${PROFILE_ARGS[@]}"} -p agent-app --features "$FEATURE"
