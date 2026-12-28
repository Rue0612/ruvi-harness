#!/bin/sh
# Local CI parity check runner for ruvi-harness.
# Mirrors all local-capable jobs from .github/workflows/ci.yml.
#
# Usage:
#   ./scripts/check.sh                       Run full CI parity checks (strict mode)
#   ./scripts/check.sh --fast                Run fast checks (fmt, file-size, clippy)
#   ./scripts/check.sh --full                Run full CI parity checks (default)
#   ./scripts/check.sh --strict              Exit non-zero if optional tools are missing (default)
#   ./scripts/check.sh --allow-missing-tools Warn instead of failing when optional tools are missing

set -eu

repo_root="$(git rev-parse --show-toplevel)"
cd "$repo_root"

mode="full"
strict=1
missing_tools=""

usage() {
  cat <<'EOF'
Usage: ./scripts/check.sh [OPTIONS]

Options:
  --fast                 Run fast checks only (fmt, 500-line file-size, clippy)
  --full                 Run all local-capable CI checks (default)
  --strict               Fail if optional tools (bwrap, Rust MSRV, cargo-deny) are missing (default)
  --allow-missing-tools  Warn and continue when optional tools are missing
  -h, --help             Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --fast|fast)
      mode="fast"
      ;;
    --full|full)
      mode="full"
      ;;
    --strict)
      strict=1
      ;;
    --allow-missing-tools)
      strict=0
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      printf 'error: unknown argument: %s\n' "$1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

step() {
  printf '\n==> %s\n' "$1"
}

record_missing_tool() {
  if [ -z "$missing_tools" ]; then
    missing_tools="$1"
  else
    missing_tools="$missing_tools, $1"
  fi
}

note_missing_tool() {
  tool_name="$1"
  install_hint="$2"
  printf 'warning: %s is not installed.\n' "$tool_name" >&2
  printf '  Install hint: %s\n' "$install_hint" >&2
  record_missing_tool "$tool_name"
}

# The tests, with real sandboxes where this system can have them.
workspace_tests() {
  if [ "$(uname -s)" = "Linux" ]; then
    if ! command -v bwrap >/dev/null 2>&1; then
      note_missing_tool \
        "bwrap" \
        "Install bubblewrap 0.12 or newer; without it sandbox tests are skipped"
    elif ! bwrap --unshare-all --ro-bind / / true >/dev/null 2>&1; then
      printf 'warning: bwrap cannot create unprivileged user namespaces; sandbox tests will be skipped.\n' >&2
      printf '  Hint: on Ubuntu 24.04+, run: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0\n' >&2
      record_missing_tool "bwrap (unprivileged user namespaces)"
    else
      ./scripts/with-ruvi-service.sh cargo test --workspace --locked
      return
    fi
  fi
  cargo test --workspace --locked
}

check_file_sizes() {
  git ls-files '*.rs' | (
    status=0
    while IFS= read -r file; do
      [ -f "$file" ] || continue
      lines="$(wc -l < "$file" | tr -d '[:space:]')"
      if [ "$lines" -gt 500 ]; then
        printf 'error: %s: %s lines (limit 500; AGENTS.md rule 9)\n' "$file" "$lines" >&2
        status=1
      fi
    done
    exit "$status"
  )
}

step "Rustfmt"
cargo fmt --all --check

step "File size limits (<= 500 lines, AGENTS.md rule 9)"
check_file_sizes

step "Clippy"
cargo clippy --workspace --all-targets --locked -- -D warnings

if [ "$mode" = "fast" ]; then
  printf '\nFast checks passed.\n'
  exit 0
fi

step "Rustdoc"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked --document-private-items

step "Parser isolation (ruvi-harnessd never links syn or ruvi-harness-indexer)"
linked="$(cargo tree -p ruvi-harnessd -e normal,no-proc-macro --target all --locked --prefix none)"
if printf '%s\n' "$linked" | grep -E '^(syn|ruvi-harness-indexer) '; then
  printf 'error: ruvi-harnessd links syn or ruvi-harness-indexer (decision 0009)\n' >&2
  exit 1
fi

step "Workspace tests"
workspace_tests

step "Standalone collective tests"
cargo test -p collective --locked

step "MSRV check"
msrv="$(sed -n 's/^rust-version *= *"\(.*\)"/\1/p' Cargo.toml)"
if [ -z "$msrv" ]; then
  printf 'error: could not read rust-version from Cargo.toml\n' >&2
  exit 1
fi
if command -v rustup >/dev/null 2>&1 && rustup run "$msrv" rustc --version >/dev/null 2>&1; then
  RUSTUP_TOOLCHAIN="$msrv" cargo check --workspace --locked
else
  note_missing_tool \
    "Rust $msrv" \
    "rustup toolchain install $msrv --profile minimal --no-self-update"
fi

step "cargo-deny"
if cargo deny --version >/dev/null 2>&1; then
  cargo deny --locked check licenses bans sources
  cargo deny --locked check advisories
else
  note_missing_tool \
    "cargo-deny" \
    "cargo install --locked cargo-deny"
fi

step "Release build and smoke tests"
cargo build --workspace --release --locked
./target/release/ruvi-harness --version
./target/release/ruvi-harness --help
./target/release/ruvi-harnessd --version
./target/release/ruvi-harnessd --help
./target/release/collective --version
./target/release/collective --help
./target/release/ruvi-harness-indexer --version
./target/release/ruvi-harness-indexer --help

if [ -n "$missing_tools" ]; then
  if [ "$strict" -eq 1 ]; then
    printf '\nerror: strict mode failed because optional CI tools are missing: %s\n' "$missing_tools" >&2
    printf 'Install the missing tools above, or re-run with --allow-missing-tools for partial local checks.\n' >&2
    exit 1
  fi
  printf '\nCompleted with warnings (missing optional tools: %s).\n' "$missing_tools" >&2
  exit 0
fi

printf '\nAll CI parity checks passed.\n'
