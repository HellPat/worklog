#!/bin/sh
# Real local speech runtimes + process/storage boundaries. No capture or playback.
set -eu
cd "$(dirname "$0")/.."
manifest=spikes/gpui-recorder/Cargo.toml
cargo test --locked --release --manifest-path "$manifest" --features model-tests --test model_contract
cargo test --locked --release --manifest-path "$manifest" --lib \
  local_audio::queue_tests::real_nemotron_two_idle_connections_then_fixture_transcription \
  -- --ignored --exact
if test "${WORKLOG_DESKTOP_TESTS:-0}" = 1; then
  ./scripts/test-desktop.sh
fi
