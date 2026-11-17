# Third-party components

This source repository is MIT licensed; dependencies retain their original licenses.

- GPUI Kit / gpui-kit-assets 0.9.1: Apache-2.0, https://github.com/longbridge/gpui-kit and published crate licensing.
- sqldef/sqlite3def: MIT for main code, Apache-2.0 for its parser. Installed separately via the sqldef Homebrew tap, not redistributed inside this executable. https://github.com/sqldef/sqldef/blob/master/LICENSE
- NVIDIA Parakeet TDT 0.6B v3 model: CC-BY-4.0, https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3 (NVIDIA). The optional Q8_0 GGUF is a converted/quantized model, downloaded separately and not bundled in the executable.
- Sonora 0.3.0 and its audio-processing crates: BSD-3-Clause, https://github.com/dignifiedquire/sonora. Pure Rust WebRTC AEC3 processing; no additional runtime service.
- GCF Rust encoder/decoder (`gcf` 3.0.1): MIT, copyright 2026 Dayna Blackwell. https://crates.io/crates/gcf/3.0.1 (the pinned crate includes its MIT LICENSE).
- Zstandard Rust bindings (`zstd` 0.13.3 / `zstd-safe`): MIT; bundled Zstandard native library (`zstd-sys`): BSD-3-Clause. https://github.com/gyscos/zstd-rs and https://github.com/facebook/zstd
- SQLite: public domain, https://sqlite.org/copyright.html
- Opus Rust bindings 0.4.0: MIT or Apache-2.0 (distributed here under MIT); bundled libopus through opusic-sys 0.7.7: BSD-3-Clause. Ogg container 0.9.2: BSD-3-Clause. Encoding/decoding is built into the executable. Full notices are in `licenses/opus-and-ogg.txt`. https://github.com/SpaceManiac/opus-rs and https://github.com/RustAudio/ogg
- Optional corrected speech runtime: NeMo Speech 0.3.0 (Apache-2.0), cpp-httplib 0.63.0 (MIT), and pinned SentencePiece (Apache-2.0). The runtime build installs its dependency license files. https://github.com/NVIDIA/NeMo-Speech.cpp and https://github.com/yhirose/cpp-httplib
- agent-desktop: Apache-2.0; development/test dependency only, https://github.com/vercel-labs/agent-desktop

Cargo.lock files identify the resolved Rust dependencies. This list is an overview, not a complete binary redistribution license inventory. Any future bundled release must include all notices required by its resolved dependencies. Speech models and the nemo-speech runtime are not included in the Homebrew package.
