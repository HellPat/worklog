#!/bin/sh
# Rebuild pinned NeMo 0.3.0 with the upstream WebSocket frame parser fix (#72/#73).
set -eu
ROOT=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
PREFIX=${1:-"$HOME/Library/Application Support/team-up/runtime/nemo-speech-0.3.0-worklog1-macos-aarch64-metal"}
WORK=${WORKLOG_RUNTIME_BUILD_DIR:-$(mktemp -d /private/tmp/worklog-speech-runtime.XXXXXX)}
test ! -e "$PREFIX" || { echo "Runtime already exists: $PREFIX" >&2; exit 1; }
mkdir -p "$WORK"
git clone --depth 1 --branch v0.3.0 https://github.com/NVIDIA/NeMo-Speech.cpp.git "$WORK/source"
SOURCE="$WORK/source"
test "$(git -C "$SOURCE" rev-parse HEAD)" = 20999cc921d2b14aa58708f61756a8b2e787ba20
git -C "$SOURCE" submodule update --init --depth 1 llama.cpp third_party/cpp-httplib
git -C "$SOURCE/third_party/cpp-httplib" fetch --depth 1 origin 5bcfea7b90575c80a3e54a6967b11b39afa60d5c
git -C "$SOURCE/third_party/cpp-httplib" checkout --detach 5bcfea7b90575c80a3e54a6967b11b39afa60d5c
git -C "$SOURCE" apply "$ROOT/runtime/nemo-websocket.patch"

# NeMo's pinned static SentencePiece dependency, without requiring Ninja.
git clone --filter=blob:none --no-checkout https://github.com/google/sentencepiece.git "$WORK/sentencepiece"
git -C "$WORK/sentencepiece" fetch --depth 1 origin 31646a467d2051eb904e0b45de3a73e91fe1c1e3
git -C "$WORK/sentencepiece" checkout --detach 31646a467d2051eb904e0b45de3a73e91fe1c1e3
cmake -G 'Unix Makefiles' -S "$WORK/sentencepiece" -B "$WORK/sentencepiece-build" \
    -DCMAKE_BUILD_TYPE=Release -DSPM_BUILD_TEST=OFF -DSPM_ENABLE_SHARED=OFF -DSPM_ENABLE_TCMALLOC=OFF
cmake --build "$WORK/sentencepiece-build" --target sentencepiece-static --parallel 4
DEPS="$SOURCE/.deps/sentencepiece"
mkdir -p "$DEPS/lib" "$DEPS/include" "$DEPS/share/licenses/nemo-speech/third_party/sentencepiece"
cp "$WORK/sentencepiece-build/src/libsentencepiece.a" "$DEPS/lib/"
cp "$WORK/sentencepiece/src/sentencepiece_processor.h" "$DEPS/include/"
cp "$WORK/sentencepiece/LICENSE" "$DEPS/share/licenses/nemo-speech/third_party/sentencepiece/"
for dependency in absl darts_clone protobuf-lite; do
    cp "$WORK/sentencepiece/third_party/$dependency/LICENSE" "$DEPS/share/licenses/nemo-speech/third_party/sentencepiece/$dependency-LICENSE"
done
cd "$SOURCE"
./scripts/configure.sh metal-server -G 'Unix Makefiles' -DNEMO_SPEECH_BUILD_TESTS=ON \
    -DNEMO_SPEECH_BUILD_TTS=OFF -DNEMO_SPEECH_BUILD_NMT=OFF \
    -DNEMO_SPEECH_BUILD_SPEECHLM=OFF -DNEMO_SPEECH_BUILD_DIAR=OFF
cmake --build build/metal-server --parallel 4
ctest --test-dir build/metal-server --output-on-failure
c++ -std=c++17 -O1 -pthread -Ithird_party/cpp-httplib "$ROOT/tests/runtime/websocket_frames.cpp" -o "$WORK/websocket-frames"
"$WORK/websocket-frames"
STAGING="$PREFIX.staging.$$"
cmake --install build/metal-server --prefix "$STAGING"
cp "$ROOT/runtime/speech-runtime.json" "$STAGING/worklog-runtime.json"
mkdir -p "$(dirname "$PREFIX")"
mv "$STAGING" "$PREFIX"
echo "Installed corrected runtime: $PREFIX"
