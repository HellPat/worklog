# Bundled vertical slices

Worklog remains one install. Its executable has headless internal process roles;
none of them initializes GPUI, creates a window, or installs a tray icon.

```text
spikes/gpui-recorder/
  src/host/
    protocol.rs          JSON-RPC 2.0, JSON Lines, private Unix sockets, typed messages
    orchestrator.rs      Independent lifecycle supervisor for each sensor
    storage.rs           Durable publishing/outboxes, one capture-data writer
    client.rs            Nonblocking GUI adapter, committed cursor subscriber
    sensor.rs            Shared process harness; capture implementations belong to slices
  src/slices/audio/
    sensor.rs            Both audio sources, AEC, model worker, readiness, recovery
    runtime.rs           Standalone audio sensor implementation
    contract.rs          Transcript and live-bubble types
    storage.rs           Transcript SQL mapping
    settings.rs          Audio configuration
    device_test.rs       Input/output checks
    benchmarks.rs        Model information
    ui.rs                Speech bubbles, meter, device/model GUI
  src/slices/activity/
    mod.rs               Native collector, activity contract, app/page grouping
    queries.rs           Activity SQL mapping and lightweight GUI projection
    runtime.rs           Standalone activity sensor implementation
    storage.rs           Lossless raw-event compression
    ui.rs                Activity trees, detail inspector, feature settings
  protocol/worklog-v1.openrpc.json
```

Compatibility exports retain existing Rust import paths. The root `src/` also
contains the earlier recorder implementation and shared capture code; it is not
another running copy of the Worklog GUI.

## Process ownership

The orchestrator starts audio and activity separately. Each supervisor tracks
its own child, desired state, health, stop/drain, and reconnect backoff. Audio
keeps microphone and system audio together for echo cancellation. Speech
inference remains a separate worker process. Payloads go directly from sensors
to storage/live endpoints, bypassing orchestration and GUI rendering.

The storage process owns capture writes and comment commands. SQLite triggers
provide the persisted change cursor; acknowledgements follow commit. Scoped
agent-access metadata has its existing independent transactional manager. The
GUI uses a read-only Store, follows changes, and renders slice-owned components.

A frozen GUI does not stop sensors. A stopped sensor leaves its GUI module
available to render history. A native renderer bug can still freeze the entire
window; compiled GUI modules do not have process isolation.

## Protocol and discovery

Messages are JSON-RPC 2.0 objects, one UTF-8 JSON object per newline. Maximum
frame size is 32 MiB. Embedded newlines are JSON-escaped. `initialize` negotiates
Worklog protocol version 1. `sensors.list` returns the bundled registry and live
states. `rpc.discover` returns the shipped OpenRPC description. Audio and
Activity have matching compiled GUI contributions; arbitrary executable plugin
loading is deliberately not part of this version.

Durable `events.publish` messages carry `kind` and typed `data`. Transcript UUIDs,
activity event IDs, and comment command IDs deduplicate retry after an ambiguous
or lost acknowledgement. A private disk outbox retains unacknowledged data over
process crashes and storage restarts. Invalid events remain pending rather than
being silently discarded. Original audio is retained independently.

`events.subscribe` starts from a committed SQLite cursor. Live amplitude and
partial text use `live.update` and `live.snapshot`: latest state replaces old
state and never enters SQLite. GUI live snapshots occupy one mailbox and durable
notifications have a bounded queue. Voice detection creates a placeholder before
inference; its UUID carries through to the persisted utterance.

Runtime sockets live in a per-database, private directory under
`~/Library/Caches/worklog/`. Internal processes can also be launched against an
explicit runtime directory using `--worklog-process ROLE DATABASE RUNTIME_DIR`.
Roles are `orchestrator`, `storage`, `audio`, and `activity`. A sensor reads its
`ROLE-config.json` feature configuration there. Use `--events-socket /absolute/path` and `--live-socket /absolute/path`
to publish a standalone sensor to other compatible endpoints. These internal
commands do not open windows. The GUI starts everything required automatically.

## Default-screen controls

Start/Stop has an arrow menu listing Audio and Computer activity. Both are
selected initially. While stopped, checkboxes choose the next capture. While
running, they independently start or stop a sensor. Stop stops all running
sensors, including reconnecting ones. Initialization and draining remain visible;
audio voice feedback only comes from active audio capture. Closing explicitly
stops and drains sensors before the farewell and application exit.

## Background validation

`./scripts/check.sh` runs formatting, builds, regression tests, and the headless
Cucumber process-contract suite (ten scenarios). Process tests use temporary databases and simulated
capture, real executables, Unix sockets, intentional crashes, and storage replay;
they never open windows or request permissions. The existing desktop Cucumber
suite is opt-in via `WORKLOG_DESKTOP_TESTS=1` because it interacts with macOS.
Real local ASR tests can feed fixture WAV files without opening audio devices.

Run only the headless process contracts:

```sh
cargo test --locked --release --manifest-path spikes/gpui-recorder/Cargo.toml --test sensor_contract
```

Run the real local Nemotron fixture through the bundled sensor, storage, and GUI
subscriber, without any audio hardware or window:

```sh
cargo test --locked --release --manifest-path spikes/gpui-recorder/Cargo.toml --test sensors real_fixture_crosses_sensor_process_storage_and_gui_subscription -- --ignored
```

This model-dependent fixture is opt-in on machines without the installed model.
It was exercised during the process-boundary migration. Other legacy ignored
integration tests may interact with actual audio devices or external chat apps;
they are not part of the background check script.
