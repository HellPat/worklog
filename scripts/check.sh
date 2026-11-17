#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export CLANG_MODULE_CACHE_PATH="${CLANG_MODULE_CACHE_PATH:-${TMPDIR:-/tmp}/worklog-clang-cache}"
sh -n scripts/build-speech-runtime.sh
sh -n scripts/coverage.sh scripts/mutation-test.sh scripts/test-e2e.sh
for formula in Formula/*.rb; do
  test ! -f "$formula" || ruby -c "$formula"
done
cargo fmt --all --check
cargo fmt --manifest-path spikes/gpui-recorder/Cargo.toml --all --check
cargo build --locked --release --manifest-path spikes/gpui-recorder/Cargo.toml
cargo test --locked --all-targets
cargo test --locked --release --features test-support --manifest-path spikes/gpui-recorder/Cargo.toml --lib --bin team-up-gpui-spike --test core --test reader --test cli --test compression --test protocol --test context --test sensors --test sensor_contract --test gui_contract --test device_inventory
if test "${WORKLOG_DESKTOP_TESTS:-0}" = 1; then
  ./scripts/test-desktop.sh
fi
