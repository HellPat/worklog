#!/bin/sh
# Background-safe acceptance and Rust coverage; never opens native windows.
set -eu
cd "$(dirname "$0")/.."
if test -x /opt/homebrew/opt/llvm/bin/llvm-cov; then
  export LLVM_COV="${LLVM_COV:-/opt/homebrew/opt/llvm/bin/llvm-cov}"
  export LLVM_PROFDATA="${LLVM_PROFDATA:-/opt/homebrew/opt/llvm/bin/llvm-profdata}"
fi
manifest=spikes/gpui-recorder/Cargo.toml
report=spikes/gpui-recorder/evidence/coverage
mkdir -p "$report"
features=test-support
# Old instrumented package binaries can contain different source mappings after
# edits. Remove package artifacts (keeping dependencies) before a fresh campaign.
coverage_target="${CARGO_LLVM_COV_TARGET_DIR:-$PWD/spikes/gpui-recorder/target/llvm-cov-target}"
export CARGO_LLVM_COV_TARGET_DIR="$coverage_target"
cargo llvm-cov clean --manifest-path "$manifest" --profraw-only
cargo clean --manifest-path "$manifest" --target-dir "$coverage_target" --profile coverage --package team-up-gpui-spike
cargo llvm-cov --locked --manifest-path "$manifest" --profile coverage --features "$features" --no-report \
  --lib --bin team-up-gpui-spike --test core --test reader --test cli --test compression --test protocol \
  --test context --test sensors --test sensor_contract --test gui_contract --test device_inventory
# Rust's thread_local macro can attribute regions to standard-library source.
# Dependency implementation is outside the Worklog denominator; owned adapters stay in.
ignore_dependencies='/rustlib/src/rust/library/'
cargo llvm-cov report --manifest-path "$manifest" --profile coverage --ignore-filename-regex "$ignore_dependencies" --json --output-path "$report/coverage.json"
cargo llvm-cov report --manifest-path "$manifest" --profile coverage --ignore-filename-regex "$ignore_dependencies" --html --output-dir "$report/html"
cargo llvm-cov report --manifest-path "$manifest" --profile coverage --ignore-filename-regex "$ignore_dependencies"
if test "${WORKLOG_MODEL_COVERAGE:-0}" = 1; then
  # Keep unit/integration results separate from combined real-model coverage.
  cp "$report/coverage.json" "$report/unit-integration.json"
  cargo llvm-cov --locked --manifest-path "$manifest" --profile coverage --features "$features" --no-report \
    --lib -- local_audio::queue_tests::real_nemotron_two_idle_connections_then_fixture_transcription --ignored --exact
  cargo llvm-cov --locked --manifest-path "$manifest" --profile coverage --features "$features" --no-report \
    --test sensors -- real_fixture_crosses_sensor_process_storage_and_gui_subscription --ignored --exact
  mkdir -p "$report/all-tests"
  cargo llvm-cov report --manifest-path "$manifest" --profile coverage --ignore-filename-regex "$ignore_dependencies" --json --output-path "$report/all-tests/coverage.json"
  cargo llvm-cov report --manifest-path "$manifest" --profile coverage --ignore-filename-regex "$ignore_dependencies" --html --output-dir "$report/all-tests/html"
  printf '%s\n' 'Combined coverage (unit/integration + real-model E2E):'
  cargo llvm-cov report --manifest-path "$manifest" --profile coverage --ignore-filename-regex "$ignore_dependencies"
fi
if test "${WORKLOG_MODEL_TESTS:-0}" = 1; then
  # Compatibility with the old opt-in. E2E results do not change the unit/
  # integration coverage percentage above.
  ./scripts/test-e2e.sh
fi
