#!/usr/bin/env bash
# Runs a command beside Ruvi's side of a service's sandboxes, so the tests
# that need a real sandbox get one. Only Ruvi makes sandboxes (decision 0083).
#
# It builds Ruvi from the commit pinned in Cargo.toml. Linux only: needs a
# bubblewrap that Ruvi accepts, and unprivileged user namespaces.
#
# Usage: ./scripts/with-ruvi-service.sh COMMAND [ARGS]
#        ./scripts/with-ruvi-service.sh --source   Say where that Ruvi is
#   Example: ./scripts/with-ruvi-service.sh cargo test --workspace --locked

set -euo pipefail

if [ "$#" -eq 0 ]; then
  echo "usage: with-ruvi-service.sh COMMAND [ARGS]" >&2
  exit 2
fi
cd "$(dirname "$0")/.."
target="${CARGO_TARGET_DIR:-$PWD/target}"

ruvi="$(cargo metadata --format-version 1 --locked |
  sed -n 's|.*"manifest_path":"\([^"]*\)/crates/ruvi-plugin-sdk/Cargo.toml".*|\1|p')"
if [ "$1" = "--source" ]; then
  printf '%s\n' "$ruvi"
  exit 0
fi
# A directory for each commit: in a shared one, Cargo looks at the files of the
# commit before, and takes that Ruvi for this one.
commit="$(basename "$ruvi")"
built="$target/ruvi/$commit"
mkdir -p "$built"
find "$target/ruvi" -mindepth 1 -maxdepth 1 ! -name "$commit" -exec rm -rf {} +
cargo build --manifest-path "$ruvi/Cargo.toml" --target-dir "$built" --locked \
  -p ruvi --bin ruvi --example service_sandboxes
# The service has to find it when it starts.
mkdir -p "$target"

# Not in /tmp: a command has a /tmp of its own, and a real service's data is
# never there.
work="$(mktemp -d /var/tmp/rh.XXXXXX)"
service=""
finish() {
  if [ -n "$service" ]; then kill "$service" 2>/dev/null || true; fi
  chmod -R u+w "$work" 2>/dev/null || true
  # Some tests leave folders that are too deep or closed for it, and that says
  # nothing about the command.
  rm -rf "$work" 2>/dev/null || true
}
trap finish EXIT
# No sandbox gets the folder of the socket. The tests' own folders stand for
# the project's data, which the harness may change and run.
mkdir -m 700 "$work/socket" "$work/tmp"
export TMPDIR="$work/tmp"

# The same places as in the sandbox of a real service with `project-read` and
# `exec`, for this repository.
places=(--write /dev/null --write "$TMPDIR" --listen-local "$TMPDIR")
give() {
  local option="$1" place
  shift
  for place; do
    places+=("$option" "$place")
  done
}
give --read /usr /lib /lib32 /lib64 /bin /sbin /etc /opt /nix/store \
  /dev/urandom /dev/random /dev/zero /proc/self "$PWD"
IFS=: read -ra path <<< "$PATH"
runs=(/usr /lib /lib32 /lib64 /bin /sbin /opt /nix/store "$target" "$TMPDIR"
  "$HOME"/.cargo/{bin,registry,git} "$HOME/.rustup" "${path[@]}")
give --read "${runs[@]}"
give --execute "${runs[@]}"

socket="$work/socket/ruvi.sock"
(
  # A sandbox can't take back a file that whoever runs this left open, so
  # Ruvi starts none while one is.
  for open in /proc/self/fd/*; do
    file="${open##*/}"
    if [ "$file" -gt 2 ]; then exec {file}>&-; fi
  done
  exec "$built/debug/examples/service_sandboxes" "${places[@]}" \
    -- "$built/debug/ruvi" "$socket" > "$work/said"
) &
service=$!
until grep -q '^ready$' "$work/said"; do
  if ! kill -0 "$service" 2>/dev/null; then
    echo "error: Ruvi's service did not start" >&2
    exit 1
  fi
  sleep 0.1
done

RUVI_SERVICES="$socket" RUVI_HARNESS_TEST_RUVI="$built/debug/ruvi" "$@"
