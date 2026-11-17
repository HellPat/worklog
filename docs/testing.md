# Worklog validation

Run the normal gate with `./scripts/check.sh`. It builds the app, runs the shared
Rust tests, and executes the process and real-view Cucumber suites. GUI tests use
GPUI's test platform and actual temporary Unix-socket services. They never open
native windows, capture a device, play audio, or request OS permissions.

Run `./scripts/coverage.sh` for unit/integration LLVM JSON and HTML reports under
`spikes/gpui-recorder/evidence/coverage/`. Install `cargo-llvm-cov` and LLVM tools
matching the compiler first. The script selects Homebrew LLVM when available;
`LLVM_COV` and `LLVM_PROFDATA` can override that selection. Coverage is measured
across the active Worklog package and its shared audio sources. Normal LLVM
reports exclude standard-library macro implementation files, while keeping all
Worklog-owned native adapters in the denominator. Normal LLVM
source coverage includes inline unit-test bodies; test counts are not a coverage
percentage. The coverage profile leaves application code unoptimized so compiler
constant folding cannot discard exercised application paths; dependencies retain
light optimization for background rendering. The earlier root GUI is a separate legacy application.

Unit and integration tests inject dependencies at their boundaries. The recorder
uses CPAL's `HostTrait` with canned F32/I16 devices; callback data and failures
never reach hardware. A controllable clock advances device-check deadlines without
sleeping. Permission probes, inactivity readings, and worker jobs also accept
canned implementations. Tests execute the same capture, conversion, buffering,
retention, device-switch, and shutdown code used by the app. A scripted WebSocket
speech service verifies the complete recorder pipeline deterministically.
Public permission actions and device checks use thread-local/canned dependencies
in unit builds, so the public entry points are covered too. Integration binaries
link the native adapters; the read-only device suite checks their wiring without
opening an input/output stream. Test clocks fail fast on unbounded virtual waits.
The macOS adapter itself is compiled by unit tests; only its FFI symbols and
external command implementation are replaced. Quit-event registration and
consumption use canned UI callbacks while the real subprocess SIGTERM drain test
continues to exercise native signal handling. Bootstrap tests inject readiness
calls and virtual time; process-launch tests run private temporary helper programs.
Owned sensor supervision also accepts a canned child-process poll, clock, and
status/stop RPCs. Its unit tests cover transient poll and RPC errors, recovery on
the next observation, clean/failed exits, capped restart backoff, and preservation
of the other sensor's state. These tests do not spawn or terminate real sensors;
the process acceptance suite checks the native wiring separately.

Run `./scripts/test-e2e.sh` separately for real Nemotron, Whisper, and Parakeet
processes consuming fixture speech through sensor/storage boundaries, plus the
two-source Nemotron idle regression. These results do not contribute to the
unit/integration coverage percentage. Models and runtimes must be installed.
`WORKLOG_MODEL_TESTS=1 ./scripts/coverage.sh` remains a convenience that runs
this separate E2E gate after writing the coverage report.

Run `WORKLOG_MODEL_COVERAGE=1 ./scripts/coverage.sh` to also measure the real-model
tests: two idle Nemotron connections followed by fixture speech, then Nemotron,
Whisper, and Parakeet serially through the sensor, storage, and GUI subscription
client. These tests use installed models and WAV fixtures; they do not open audio
devices or play sound. The normal `coverage.json` and HTML report remain the
unit/integration result, copied to `unit-integration.json`. The combined report is
written separately to `all-tests/coverage.json` and `all-tests/html/`. Its higher
percentage includes E2E execution and must not be presented as unit-only coverage.

Run `./scripts/mutation-test.sh` after installing `cargo-mutants`. It copies the
version-controlled and non-ignored source files to a temporary directory and
mutates that copy. Default scope: `src/context.rs`, with context-session integration
and library tests. Additional cargo-mutants selectors can extend that scope.
Use `WORKLOG_MUTATION_SCOPE=reader` for cursor pagination and scope filtering, or
`WORKLOG_MUTATION_SCOPE=storage` for transcript, annotation, and compressed
activity storage. Set `WORKLOG_MUTATION_REPORT` to keep those reports separately:
`WORKLOG_MUTATION_SCOPE=devices` exercises device checks and permission onboarding
against the canned backends.

```sh
./scripts/coverage.sh
./scripts/test-e2e.sh
WORKLOG_MUTATION_SCOPE=reader \
  WORKLOG_MUTATION_REPORT="$PWD/spikes/gpui-recorder/evidence/mutations-reader" \
  ./scripts/mutation-test.sh
```

Reports remain under `spikes/gpui-recorder/evidence/mutations/`. A successful
build, a passing test, a killed mutant, an equivalent mutant, an unviable mutant,
and an untested native integration are distinct results.
Equivalent mutations and their narrow exclusions are documented in
[mutation-equivalents.md](mutation-equivalents.md). `WORKLOG_MUTATION_TIMEOUT`
can override the default 60-second test allowance when investigating startup
delays; a timeout is recorded separately from an assertion catching a mutant.

## Acceptance map

| Surface | Executed background boundary |
| --- | --- |
| Both sensors, audio only, activity only | Real GPUI Start/Starting/Stop controls and separate process statuses |
| Change sensors during capture | Checkbox callbacks and independently running processes |
| Sidebar and Settings | Actual navigation buttons, hidden capture/sidebar, Back |
| Notes | Composer, send, empty rejection, persisted timeline, past-day use |
| Live speech | Voice placeholder, partial text through live IPC, persisted final replaces placeholder |
| Browser activity | Durable app/page events, grouped page tree, expand/collapse |
| Activity inspection | Actual Inspect button reloads the full stored journey, including unknown OS fields, into a private JSON document; a canned editor keeps tests invisible, while OS-launch failure, blocked export folders and deleted stored events leave a retryable error and never open stale/partial data |
| Minimap | Actual pointer hover, entering the rendered lens, and clicking its jump target |
| Minimap marks | Shared paint geometry/color calculation checks real overlap versus adjacent turns, speaker dominance, gaps, legacy transcript/sample fallback, comment priority, activity marks, time boundaries, viewport/selection widths and narrow or empty plots |
| Calendar | Month navigation, actual day counts, disabled future navigation, and past-day filtering |
| Preferences | Engine, own-activity visibility, recording on launch, and inactivity controls persist through UI callbacks |
| Context sessions | Copy, pause/resume, finish/delete, data choices, last read, fixed/live intervals and no expiry |
| Context sessions and local CLI | Intervals, pause/resume/finish/delete, legacy migration, small batches, cursors, late speech, raw activity and local CLI reads |
| Recorded-audio import | Canned recognizer plus real CLI subprocess, WAV/Opus imports and resampling, metadata/filename time detection, interactive prompt boundary, explicit script start, idempotency despite ASR variation, safe backup/replacement, source isolation, timestamp bounds, and owner-only mutation |
| CLI streaming and failures | Canned API replies plus virtual time check cursor advancement, empty pagination, follow/wait deadlines, malformed responses and GCF/JSON framing; real subprocesses check environment-key discovery, corrupt discovery files, closed stdout, invalid dates/types and a permitted API read |
| Storage/protocol | Lost acknowledgements, replay deduplication, cursor resume, framing, Unicode, lossless activity compression |
| Transcript storage errors | Invalid stored UUIDs/timestamps fail cleanly; a failed metadata insert rolls back both speech and feed changes and allows retry; annotation deletion removes links while keeping transcript audio metadata and overlap intact |
| Process recovery | Sensor crashes, storage crashes, host adoption, slow/disconnected GUI, alternate endpoints |
| Supervisor edge cases | Late sensor adoption, configuration forwarding to adopted processes, adopted-process crash recovery, failed config writes with updated settings, idempotent stop, and shutdown of independently started storage; a SIGSTOP-paused test sensor proves the real heartbeat watchdog replaces an unresponsive process without restarting its peer |
| Close | Rendered confirmation/cancel; Rust drain and farewell state tests |
| Audio algorithms | Queue pressure, retries, reconnects, device switching, live-first ordering, AEC fixtures |
| Preprocessing failures | Empty packets, mute-to-silence including retained audio, upstream errors, blocked retention folders, downstream disconnection and processed-byte budgets; failure keeps source Opus audio and rolls back queued-byte reservations, and retention off/on creates independently finalized files |
| Buffered transcription | Exact PCM WAV payloads and engine arguments, timestamp continuity, 12-second chunk boundaries, final drain, empty results, malformed replies, launch errors, and retained audio after failed delivery |
| Speech transport | Rejected/malformed/closed/unconfirmed sessions, nested engine errors, missing consumers, empty completions, timestamp fallbacks, and monotonic audio acknowledgement |
| Parakeet readiness | Canned readiness retries and a virtual 90-second deadline; real curl adapter against a local HTTP fixture without loading a model |
| Canned hardware | F32/I16 input/output callbacks, silent/missing audio, format/device errors, glitches, overflow, callback lifetime, and stream release |
| Split capture controls | All seven nonempty Audio/Transcript/Activity combinations through the headless GUI and real local services; Stop preserves next-start choice; primary Start restores it; switching Transcript leaves the capture process unchanged |
| Independent audio modes | Canned hardware and loopback speech verify audio-only Opus capture without a model/runtime, transcript-only mode without saved audio files, live retention/ASR changes, final speech drain, and continued audio after model-loading failure |
| Default audio routes | Speaker-to-headphones switch reopens only system audio; microphone stays alive, Opus files finalize; explicit output choices stay pinned |
| Capture layout | One primary button above three compact pills, no next-start helper text, avatar wholly inside its speech bubble |
| Complete canned recorder | Two sources, real loopback WebSockets with canned recognition, flush, device switch, startup failure, retries, permission failure, and final drain |
| Recorder lifecycle | Partial source failure, readiness, stale device generations, startup cancellation, dead workers, and final drain |
| Failed speech reconnection | A canned connector fails all three attempts under virtual time; completed audio is rebased while unfinished audio stays available, no recovered event is emitted, and permanent errors or lost event consumers preserve pending audio |
| Audio edge regressions | NaN/Infinity callbacks leave meters finite; a panicked producer is joined and diagnosed; F32/I16 retention failures reach capture and release the stream before forwarding unsaved audio; a readonly audio directory can be retried after repair |
| Streaming finalization | Real local WebSocket fixtures check automatic silence checkpoints, preservation after a failed socket write, fatal finalization errors without retries, ignored binary/ping/pong frames, and exactly-once delivery when the next session rejects initialization |
| Fixture readiness | A fixture Ready event clears startup and produces its on-air cue once, including repeated readiness notifications |
| Native recorder entry | Isolated missing-HOME/missing-model startup attempts resolve asynchronously to Idle, a cancelled attempt suppresses its error, a fresh retry remains usable, and repeated stop while draining preserves the session |
| On-air cue | Fake executable receives the correct volume and PCM WAV, its temporary file is removed, missing players return an error, and both native mute flags suppress playback in isolated subprocesses |
| Session startup | Shared lifecycle with injected runtime/capture/fixture backends; missing models, runtime failure, invalid output folder, device normalization, and fixture completion/errors |
| Native startup adapters | Model/port forwarding and process reaping with isolated fake executables; serverless Whisper selection; empty capture and invalid WAV handling |
| Activity lifecycle | Collector pipe parsing, malformed frames, late cancellation, EOF, permission changes, and capture filtering |
| Disconnected GUI host | Failed starts remain idle, comment creation is absent, unavailable access keeps its selection, and timeline positions clamp to available anchors |
| Desktop lifecycle with canned dependencies | Native-mode constructor and 80ms polling task on GPUI TestPlatform; disconnected devices, failed inventory fallback, tray updates, on-air cue, login status refresh, permission polling, and task exit after window removal |
| Desktop boot | Real window-initialization callback on TestPlatform, quit-guard failure, saved transcript/range loading on a blocking worker, bootstrap/schema errors and worker panic propagation; isolated subprocesses check missing HOME and invalid database/runtime directories before any native application starts |
| Desktop entry boundary | Isolated private HOME and real canned RPC endpoints run the full entry path for default/overridden database locations and absent, empty, or specified transcript bootstrap inputs; the native application loop is replaced with TestPlatform and a rejected quit guard prevents constructing native recorder dependencies |
| Native close requests | Native window-close and queued macOS quit callbacks open confirmation, repeated close does not recapture the modal, and Keep open preserves active capture |
| Failed native window creation | A canned window-creation failure runs the actual launch-error handler, permits exit through the native quit guard, and avoids constructing device/recorder dependencies; the regression fails against the previous cleanup path |
| GUI transition edges | Idle device changes clear old status, starting while browsing a past day returns to today, draining prevents restarting, ready/stopped notifications clear stale progress, duplicate raw collector events cannot bypass the committed feed, and granted microphone checks do not prompt again |
| Calendar and capture state UI | Initial saved word counts populate the calendar after onboarding; Starting, Reconnecting, Needs attention, and device switching appear in the actual controls; context cards show live, paused, and finished ranges in both themes |
| GUI event stream | Live-to-final identity, duplicate final suppression, comment/activity refresh, matching problem recovery, and close acknowledgement through canned channels |
| GUI lifecycle decisions | Canned idle time stops quiet capture while speech and all-day recording keep it running; OS permission state gates one-time auto-start; isolated SIGTERM sends Stop, waits for sensor acknowledgements, sends Close once, and waits for host completion |
| Audio settings interactions | Microphone probes update the meter and finish visibly; failed output tests expose their cause; live capture disables redundant microphone tests; retained utterance comments render in both appearances |
| Host client state | Latest live snapshots replace queued amplitude and text; recovery reports its previous problem once; selection starts only enabled sensors, device changes forward configuration, and disconnected comments return an error |
| Host client worker | Canned Unix endpoints exercise actual framed IPC, command errors, committed transcript/activity projection, deletion filtering, malformed statuses and missing databases; injected time bounds storage startup without a real minute-long wait, and injected launch failure checks recovery while committed changes still arrive |
| Durable close ordering | A successful comment is acknowledged before host shutdown; rejected delivery stays in the on-disk outbox, prevents a false Close acknowledgement, and survives a disconnected GUI |
| SQLite failure recovery | Aborted seed/range/comment writes roll back prior rows and cursor changes; corrupt reply/cursor types return errors; foreign-key violations reject and roll back a planned migration; pre-compression payloads remain readable without upgrading the database |
| Context database failures | Failed finish/delete rolls back interval closure; failed scope/name writes preserve prior settings; failed resume leaves the interval paused; failed last-read updates report an error; failed legacy migration rolls back and can retry |
| Compression fallback | Tiny sample sets skip training; training starts at exactly 512 KiB (with adjacent boundary cases checked), unsuitable samples respect the byte cap and retry delay, and rejected dictionary inserts keep the previous plain compressor usable; each fallback is checked with a lossless payload roundtrip |
| Closed CLI outputs | Resumed timeline reads, bounded waits, follow, updates, activity, days, and unlimited streams return a broken-pipe error when their output consumer closes |
| Collector cleanup | Invalid UTF-8 reports a pipe error; a dropped consumer ends the reader; dropping active capture terminates and reaps its subprocess; repeated focus notifications group while new targets and roles create journey rows |
| Permission watcher cleanup | Dropping the permission update consumer terminates and reaps the watcher after its next status frame |
| GUI failure/retry controls | Rendered startup, engine, activity-visibility and setup controls preserve current values after failed writes and persist a retry; access-copy retries missing/unready API metadata and clears its old error after success; capture details/settings and disconnected sensor selection remain usable |
| Timeline frame behavior | Controlled frame delivery runs the real next-frame callbacks; inserting a late passage preserves the visible anchor, Alt-minimap navigation scrolls without marking, right-click inserts a timed comment, and Back to live restores the bottom |
| Timeline insertion and lens | Pressing the central + does not mark a range before movement; a click uses its direct menu handler while moving still supports central-timeline range dragging. Moving along the minimap updates the lens, moving onto a preview keeps it open, and selecting a real preview navigates to that message |
| Host startup | Argument validation, existing-service reuse, delayed readiness, launch errors, bounded startup deadlines, private log rotation, and stable database identity |
| Adopted storage recovery | Real processes verify replacement of independently started storage without changing either running sensor PID, durable replay after recovery, and successful host shutdown after owned or adopted storage has already failed |
| Accessibility helper | Canned launcher success/failure, permission transitions, missing watcher, malformed frames, nonzero exits, and watcher cleanup on error |
| Native activity bootstrap | An isolated HOME installs and verifies the real ad-hoc-signed helper and reads trust status without requesting access or collecting activity; missing/blocked HOME fails before capture, and the real standalone sensor exits with the root cause and no recorded events |
| Helper installation | Failed signing and retry, unchanged bundle reuse, damaged metadata repair, executable permissions, and changed helper replacement |

## Native boundaries

The headless suite does not prove macOS traffic-light visibility, tray rendering,
permission prompts, login registration, actual input/output hardware, Bluetooth
routing, or system appearance changes. The opt-in desktop suite still requires
an interactive Mac; compiling it is not evidence that it ran. A local Nemotron
fixture can be tested without opening a window or audio device:

```sh
cargo test --locked --release --manifest-path spikes/gpui-recorder/Cargo.toml \
  --test sensors real_fixture_crosses_sensor_process_storage_and_gui_subscription -- --ignored
```

Other ignored legacy integration tests can interact with real devices or external
chat apps. Do not enable every ignored test indiscriminately.

Full source, behavior, and mutation coverage remain separate targets. Reports
must retain uncovered files/branches and surviving mutants; exclusions must name
why they exist. The default mutation command is an access-security campaign,
not a claim that the entire app has been mutation tested.

Opus retention tests cover real fixture encoding at 20 kbps VBR, exact sample counts after codec-delay/padding trimming, partial frames, error-unwind finalization, retention off/on, route changes, corrupt/incomplete file rejection, and import identity. Encoding uses bundled libopus and the pure Rust Ogg container.

Spotify exclusion: native bundle-policy tests include the app and its helpers while preserving browser/meeting apps. The shared audio filter blocks system capture on policy failures without blocking microphone capture. Native validation reads back the applied OS tap policy; a live check verified the on-air cue remains captured and a subsequent five-second system-audio interval is digital silence.

Context-session regression checks use isolated databases and actual CLI subprocesses. They cover the copied shell command (including quoted database paths), GCF output, bounded follow, pause/resume gaps, finish/delete, last-read updates, data choices, cursor replay, late final speech, interval-boundary exclusion, and the one-time legacy-range migration. GUI Cucumber scenarios exercise the real sidebar actions and clipboard without opening native windows or audio devices. A layout check keeps the session controls inside the sidebar in both themes. These tests do not restart the user's running capture.
