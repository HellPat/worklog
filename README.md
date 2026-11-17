# Krumen

![Krumen — Many traces. Your traces.](packaging/branding/krumen-readme.png)

## Use with Codex or Claude

1. Mark a meeting on the minimap. Click **Copy for agent**. Or click **Copy for agent** in the **For Codex / Claude** sidebar to use the selected day.
2. Paste into your local Codex or Claude chat.
3. Ask your question. Example: “What did we decide? List my next steps.”

No selection means the selected calendar day. **Or start from now** copies a context that includes new events. Transcript is included by default. Enable **Activity** on the card and copy again to include computer activity.
The agent reads 50 events at a time. It can fetch more or wait for new saved events. **Pause** excludes the break; **Resume** includes new events again. **Finish** fixes the end time. **Delete** removes this context, keeping your recordings. **Last read** shows when the agent used it. No key or server setup is needed.

The app is called Krumen. The command is still `worklog`.

## App behavior

A native macOS GPUI app for a daily speaking timeline, live local transcription and local context sessions. The main view shows one timeline at a time. **Talk** centers solo speech on the ruler. Conversations with words from both speakers use Them on the left and Me on the right. A five-minute quiet gap starts a separate conversation. Overlapping speech shares a two-column block: a short interruption sits beside the longer utterance, with speaker-colored duration marks and two parallel marks where both speak. Boundaries use recorded start/end times; spacing fits readable text rather than a fixed pixels-per-second scale. **Activity** shows app journeys on their own timeline. Consecutive visits to an app share a parent card, with page navigation and deliberate actions as timestamped children. Switching apps or a five-minute gap starts another visit. Matching page/window headlines form one tree node. Chevron controls reveal timestamped actions, including page-title, focus and value updates; full raw events remain available through Inspect details. Speech timing and minimap marks match the Me and Them bubble colors. Overlap uses both colors side by side; empty time remains visible.

Transcript text, notes and activity titles, times, URLs and descriptions support mouse selection and Command-C, including selections across items. Speech stays plain text rather than being interpreted as Markdown.

The left sidebar starts visible and the app opens on today. Click a calendar day to load its saved transcript and activity. The selected date changes immediately; historical activity loads in the background, with a loading state on the Activity timeline. Two slim minimaps with hour labels stay visible on the right: **Talk** uses the two speech-bubble colors; **Activity** uses teal. The compact speech-bubble / pointer icon buttons switch the main timeline; hover shows Talk / Activity. The minimap rail is 96 px wide. Each timeline keeps its own scroll position. Purple comments appear in both. Longer ticks indicate the visible passage or marked range. Empty time remains neutral. Click to scroll, drag to mark a range (Option-drag to scroll), or hover for a lens showing up to five nearby items from that minimap, plus shared comments. Clicking a preview in the other minimap switches to its timeline and jumps to that item. The compact preview uses the same speech bubbles, purple comments, and activity cards as the timeline. Today extends from midnight to the current time and advances during silence; historical days retain their complete day, including daylight-saving transitions.

Hover the centered transcript ruler for a “+” menu with **Start context here**. A marked minimap range can also become a context session. The sidebar lists sessions with their included intervals, Transcript/Activity choices, last read time, and Copy prompt, Pause/Resume, Finish, and Delete controls. New sessions include transcript only. Pausing excludes new time; resuming opens another interval. Finish keeps the range readable and prevents resume. Delete removes the session, not recordings. Sessions have no expiry. Existing unrevoked access ranges migrate once; expired live ranges become paused at their old expiry. Legacy tables are kept for a non-destructive upgrade; JWTs and old API keys are no longer used.

```sh
worklog sessions list
worklog sessions create --name 'Meeting follow-up'
worklog sessions create --name 'Morning meeting' --from '2026-11-17T09:00:00+01:00' --to '2026-11-17T10:00:00+01:00'
worklog sessions prompt SESSION_ID
worklog --session SESSION_ID timeline
worklog --session SESSION_ID timeline --resume CURSOR --wait 30
worklog --session SESSION_ID timeline --follow --duration 60
worklog --session SESSION_ID activity activity:ID
worklog sessions pause SESSION_ID
worklog sessions resume SESSION_ID
worklog sessions finish SESSION_ID
worklog sessions delete SESSION_ID
```

A session ID is a plain reference, not a secret. The CLI reads local storage directly; no running GUI, API server, key, or network setup is needed. Its time intervals and data choices apply on every read. Context batches default to 50 events, with a maximum of 200. Responses include the context name, status, types and intervals, plus a resumable cursor. An utterance crossing an interval boundary is excluded. Raw activity is fetched by ID only when useful. Audio files and live drafts are not exposed by this reader. Separate agents keep separate cursors. If data choices change, begin a fresh snapshot for newly included historical content. The copy action includes the exact executable/database, session ID, and bounded reading instructions. These are context boundaries, not OS isolation; unrestricted local reads remain possible.

Capture controls sit at the bottom: one primary button above three small status pills. **Audio** saves the microphone and system-audio Ogg Opus recordings (20 kbps VBR, mono 16 kHz). **Transcript** creates live text; it can run without saving audio. **Activity** logs computer activity. The Audio file, Transcript, and Activity chips show an on-air symbol while running and a square stop symbol; inactive chips show Off and a play symbol. Click each chip to start or stop that part directly. The primary Start button defaults to all three, then uses the last nonempty choice. Stop drains running capture without erasing that choice. Preferences survive app restarts beside the database in `.capture.json`.

Parakeet is the default transcription engine and appears first in Settings, followed by Nemotron and Whisper. Saved engine choices survive upgrades.

Audio capture and transcription share one audio sensor, with independent retention and recognition switches. Audio-only capture does not need an installed speech model or start a speech runtime. Enabling transcription later loads its model in the background without reopening the audio devices or interrupting activity. Disabling it finalizes current text; previously paused audio is not transcribed when it resumes. A model-loading failure is shown on Transcript while audio recording continues.

Spotify is excluded from the system-audio tap before recording and transcription. Browser calls and other apps remain included. The native policy is applied before capture starts and refreshed for Spotify process changes. macOS 26 also keeps the exclusion by bundle ID across Spotify restarts. This does not remove music heard by the microphone through room speakers.

New audio recordings use Opus at 20 kbps VBR per source. Encoding is local and built into the binary; FFmpeg is not required. The recorder flushes compressed pages every second and finalizes the last partial frame on stop, device changes, or capture errors. Existing WAV recordings stay unchanged. Live transcription still receives uncompressed PCM; only retained audio is lossy. A forced process kill may lose the unfinished final page.

The conversation stays centered. Two minimaps sit at the right edge with one shared hour scale to the left of both. The chat hides empty clock rows; pauses of five minutes or more show one compact elapsed-time marker. Speech timestamps show a clock time and duration; hover for the exact start and end. Your macOS account photo appears inside the speech bubble beside its timestamp, with an initial as fallback. The photo stays local.

When microphone and system audio are both selected, Sonora 0.3.0 removes playback echo from the microphone before recognition. The cleaned microphone also drives the voice meter; system audio remains the Them track. Capture preprocessing runs independently of inference, synchronizes device timestamps, and flushes the final partial frame. Raw source recordings remain separate from cleaned recognition input. Microphone-only capture bypasses echo cancellation.

Background echo regression checks use known speech fixtures mixed with a delayed playback copy and a room reflection. They test echo suppression, microphone-only preservation, double talk, frame boundaries, raw retention, and an explicitly invoked local ASR comparison. They do not establish live-device performance for every speaker/microphone combination.

**Prototype limits:** live recording requires the installed local speech runtime/model described in [the capture documentation](packaging/LEGACY-TEAM-UP.md). The initial sample conversation and its activity chart remain fixtures; actual captured speech is stored independently and drives its own activity intervals. Computer activity capture runs locally alongside recording: app/window changes, clicks, browser navigation, and accessibility notifications appear in the Me lane. Settings provides an explicit Accessibility permission action, opening macOS Privacy & Security for the signed `Worklog Activity.app` helper. Enable Worklog Activity there; status updates automatically. The helper keeps a stable identifier across rebuilds. Available native attributes, full URLs, unknown fields, and OS error codes are retained in separate `activity_events` rows without truncation; only the timeline display groups events. Details opens each source payload. Fixture-audio mode does not start desktop activity capture.

To build a local macOS app bundle that can be opened from Finder:

```sh
./scripts/build-app.sh
open spikes/gpui-recorder/target/Worklog.app
```

## Import recorded audio

```sh
worklog import-audio /path/to/recording.opus
worklog import-audio /path/to/meeting.wav --start '2026-11-16T16:00:00+01:00' --speaker me
worklog import-audio /path/to/recording.wav --from '2026-11-16T16:00:00+01:00' --to '2026-11-16T18:30:00+01:00'
```

Recognition runs locally with the installed Whisper model. WAV and finalized Ogg Opus files are supported. Audio is resampled to mono 16 kHz. Use `--language en`, `de`, or another Whisper language code; the default is `auto`. Worklog detects a timezone-bearing WAV ICRD timestamp or the UTC timestamp in its own microphone/system-audio filenames. It never treats file modification time as the recording start. If the start is unknown, an interactive terminal asks; scripts must pass `--start`.

The database records the audio fingerprint, source, absolute interval, recognition engine, and import time. Repeating the same file/interval/source does not rerun recognition or create duplicate speech, even if ASR could produce different wording. Existing speech requires explicit `--replace`. Replacement creates a database backup and refuses messages with linked comments/spans or messages crossing the chosen interval. Empty/failed recognition leaves existing speech intact. `--transcript-json FILE` imports reviewed absolute `from_ms`, `to_ms`, and `text` passages. Original audio remains unchanged. Import is separate from context-session reads. `WORKLOG_WHISPER_BIN` and `WORKLOG_WHISPER_MODEL` can select an installed compatible executable/model.

## First-run setup

On first launch, Worklog guides you through Microphone access (your speech), System Audio Recording (calls and other audio), and Accessibility (app, window, browser, and control activity). Each row explains its purpose and links to the relevant macOS permission action. Microphone and Accessibility status refresh automatically. The system-audio check listens for up to eight seconds without saving audio or running transcription; play some sound to verify the selected output. Its green check applies to this session. Setup can be reviewed in Settings.

When launched from a terminal, macOS may list the terminal as the responsible app. Enable the entry macOS displays, plus Worklog Activity for Accessibility. Restart Worklog if macOS asks you to. Setup completion is stored beside the database in a `.setup.json` file; permission grants are always read from macOS.

For Bluetooth headphones, select the Mac’s built-in microphone (or a wired/USB microphone) as input and keep the headphones as output. Using the headphones’ microphone can switch Bluetooth into a lower-quality audio mode. Stop and restart recording after changing devices.

Settings groups input selection under Your voice and output selection under Other speakers. Microphone tests show an input level; the output test plays a short, quiet tone through the selected device. These tests run only when explicitly requested. Permission actions use consistent Enable/Check and Open settings buttons. Engine choices are a radio group with use-case descriptions. Settings has no sidebar and caps its content at 760 logical pixels.

Model cards show published **Word Error Rate (WER; lower is better)** for English, German, Spanish and French, and Worklog's live/chunked delivery behavior. Each language percentage is labeled “word errors”: 11% means about 11 substitutions, omissions or additions per 100 reference words. Scores are a bundled snapshot of the [Open ASR Leaderboard v1.15.1](https://huggingface.co/spaces/hf-audio/open_asr_leaderboard?version=1.15.1), published November 10, 2026 and retrieved November 11. English uses the default short-form average (including private evaluations); the other languages use the multilingual per-language averages across Common Voice, FLEURS and MLS where available. Compare models within a language, since the language columns use different datasets. WER counts substitutions, deletions and insertions; it is not an accuracy percentage.

Worklog runs quantized Q8/Q5 variants in different runtimes, so actual quality and speed can differ. The Live badge describes Nemotron's partial transcript; Whisper and Parakeet deliver roughly twelve-second completed chunks. The snapshot in `spikes/gpui-recorder/data/asr-benchmarks.json` matches the exact upstream model IDs, excluding alternate optimized-runtime submissions. Updating it requires checking both the English and multilingual tables and preserving the version, date and source link. Settings reads this bundled data without a network request.

Device changes during recording reconnect only the affected capture source. Previously captured audio drains before recognition switches its time base to the new device, and the other source continues. Nemotron uses 1.5-second endpointing and a two-second local pause before committing, with a 24-second passage cap; other engines transcribe twelve-second chunks. Stop still finalizes the remaining audio.

Closing the window or choosing Quit opens a centered confirmation dialog with a dimmed, blurred backdrop. Keep open cancels without stopping capture. Stop and close switches the dialog to a non-dismissible progress state while pending recognition and activity events are saved, then exits automatically. SIGTERM and SIGINT still drain directly without an interactive prompt. Repeated close requests reuse the existing confirmation or finishing state. This applies to the GUI process; CLI commands retain their usual signal behavior. Background tests cover confirmation/cancellation and SIGTERM with delayed transcript persistence.

System-default capture checks the current input/output route every 500 ms. A changed route reopens only that source, preserving queued speech and keeping its peer running. Explicit device choices stay pinned. New route changes are recorded in the capture diagnostics. Transient device-busy, unavailable, host-unavailable and invalidated-stream errors reconnect only the affected source, with retry delays capped at 16 seconds. Permission failures and processing/storage failures are reported without retry loops. Shutdown joins the capture driver before reporting the original transcription error, preventing follow-on closed-channel errors from hiding it. Rotating local diagnostics live in `audio/capture-diagnostics.jsonl` beside the database (one previous log retained); no audio is sent elsewhere.

Nemotron transport disconnects trigger bounded reconnection and replay of unfinished audio. Capture keeps writing independently during recovery; replay starts after the last completed word so saved text is not repeated and timestamps retain their original time base. Idle sockets send a keepalive every five seconds. Socket closure is not treated as a final-audio acknowledgement. Runtime stderr is saved to `audio/speech-runtime.log` for diagnosis.

NeMo Speech 0.3.0 bundles cpp-httplib 0.50.1, which has an [upstream WebSocket frame-read defect](https://github.com/NVIDIA/NeMo-Speech.cpp/issues/72). Build the corrected local runtime with Xcode command-line tools, CMake and Git:

```sh
./scripts/build-speech-runtime.sh
```

This pins NeMo 0.3.0 and cpp-httplib 0.63.0, applies the timeout compatibility patch, builds the ASR-only Metal server, runs its tests and the 648-alignment frame regression, and installs alongside the original runtime. Commit IDs are recorded in `runtime/speech-runtime.json` and copied into the package. Worklog prefers the corrected `nemo-speech-0.3.0-worklog1-macos-aarch64-metal` directory. `WORKLOG_SPEECH_RUNTIME` can select another executable. Models are reused and stay local; the original runtime is kept intact. The optional real-model regression idles two connections before transcribing the WAV fixture through both, without opening audio devices:

```sh
cargo test --locked --release --manifest-path spikes/gpui-recorder/Cargo.toml \
  --lib local_audio::queue_tests::real_nemotron_two_idle_connections_then_fixture_transcription \
  -- --ignored --exact
```

Computer activity includes a three-position control for **Worklog’s own activity**: Off (do not record new Worklog events), Hidden (default: record them for CLI reads, hide them from the timeline and minimap), and Visible (record and display them). Other applications are unaffected. Changes apply immediately; historical events are kept. **Inspect details** writes the full event group to a private JSON file beside the database and opens it with macOS's default application for JSON, such as Zed.

Transcription backlog keeps up to 4 MiB of audio in memory per source, then spills to a private temporary file. Processed backlog no longer stops raw capture merely because inference or a reconnect takes longer than 35 seconds. Temporary disk space is reclaimed when the backlog drains. A slow recognizer can still delay the transcript, and capture/storage failures are reported separately.

Startup options are independent: launch Worklog at macOS login (through the native Login Items service), and start recording on app launch. Both are off by default. Automatic recording waits until setup is complete and uses the saved devices/engine. Inactivity stopping defaults to Never for all-day recording, with optional 15-, 30-, and 60-minute limits. Both keyboard/mouse inactivity and quiet audio on both sources must last that long before recording stops. Startup preferences are stored beside the database in `.startup.json`; login-item status comes from macOS. Native login registration requires the Worklog.app bundle.

## Homebrew

```sh
brew tap hellpat/worklog https://github.com/HellPat/worklog
brew install hellpat/worklog/worklog
worklog
```

This is a custom tap in the source repository, so its explicit URL is required. Homebrew installs `sqldef/sqldef/sqlite3def` as a runtime dependency and builds the GPUI app from the pinned source revision. No Go toolchain is required by users. The initial distribution is a command that opens the native app, not a notarized `.app` bundle. Apple silicon macOS is the currently validated platform.

The default database is `~/Library/Application Support/worklog/worklog.sqlite`. Set `WORKLOG_DB` for an isolated database. Existing spike fixture databases are not moved or removed.

Full computer-activity payloads are stored losslessly with Zstandard level 6. After enough activity accumulates, a 64 KB dictionary is trained and stored in the same SQLite database. Timestamps, app names, actions, and the small cursor summary remain directly queryable; the app and `worklog activity ID` restore the full original payload automatically. Older uncompressed rows are converted and verified when the app opens. Existing free database pages are reused for future writes; conversion does not automatically shrink the file or run `VACUUM`. Audio files are separate and are not affected.

## Agent CLI

`worklog skill` prints a self-contained `SKILL.md` with command examples, cursor handling, streaming, and output interpretation. Its source is [skills/worklog/SKILL.md](skills/worklog/SKILL.md), embedded in the executable; printing it does not require a database. Redirect stdout to a skill folder's `SKILL.md` to use it with an agent.

Install the skill for both Codex and Claude Code (all projects), using the latest `worklog` on your PATH:

```sh
mkdir -p "$HOME/.agents/skills/worklog" "$HOME/.claude/skills/worklog" &&
worklog skill > "$HOME/.agents/skills/worklog/SKILL.md" &&
cp "$HOME/.agents/skills/worklog/SKILL.md" "$HOME/.claude/skills/worklog/SKILL.md"
```

These are the personal skill locations documented by [Codex](https://learn.chatgpt.com/docs/build-skills#where-codex-loads-local-skills) and [Claude Code](https://code.claude.com/docs/en/skills#choose-where-skills-load).

For the latest source build, run this from the repository root instead:

```sh
cargo build --locked --release --manifest-path spikes/gpui-recorder/Cargo.toml &&
mkdir -p "$HOME/.agents/skills/worklog" "$HOME/.claude/skills/worklog" &&
./spikes/gpui-recorder/target/release/team-up-gpui-spike skill > "$HOME/.agents/skills/worklog/SKILL.md" &&
cp "$HOME/.agents/skills/worklog/SKILL.md" "$HOME/.claude/skills/worklog/SKILL.md"
```

Start a new chat and supply the absolute executable path if `worklog` is not on the agent's PATH. For example:

- Codex: `$worklog Summarize what happened after the breakpoint labeled "since then".`
- Claude Code: `/worklog Summarize what happened after the breakpoint labeled "since then".`

For subsequent reads, ask for changes since the last read; the skill explains how to resume with a cursor. For a bounded live read, ask it to follow for two minutes and summarize afterward. Read transcript and notes first, group activity by app/window/URL, and request full raw activity details only when needed to keep agent context manageable.

Quick check:

```sh
worklog timeline --today --limit 5
worklog timeline --today --follow --duration 30
```

Create a context session in the app, copy its prompt, and pass it to Codex or Claude. Ask it to summarize that session, then read changes with the returned cursor. The prompt provides the exact executable and database path. The embedded skill explains small batches, context intervals, details on demand, and bounded follow commands.

The same binary provides headless, read-only access for coding agents. `worklog` opens the UI when given no arguments. In a source checkout, use `spikes/gpui-recorder/target/release/team-up-gpui-spike` in place of `worklog`.

```sh
worklog timeline --today
worklog timeline --date 2026-11-10 --include transcript,activity
worklog timeline --after message:42
worklog timeline --after entry:7
worklog timeline --range span:3
worklog timeline --from 2026-11-10T09:00:00+01:00 --to 2026-11-10T10:00:00+01:00
worklog days
worklog activity 'activity:EVENT_UUID'
```

GCF generic format is the default, encoded with the official pinned Rust `gcf` crate. `--json` (or `--format json`) provides the same data as JSON. `activity` returns the complete raw OS payload; ordinary timeline reads return compact app/action/window/URL summaries with an ID for fetching details. Values are not truncated. GCF rejects integers outside its signed 64-bit domain; JSON remains available for such raw payloads.

`timeline` is the main command: `--after` chooses a starting message/breakpoint, `--resume` continues a previous read, `--follow` keeps printing updates, and `--wait SECONDS` waits for one new batch. `--follow` works both with a fresh timeline query and with a resume token. `--date`, `--range`, and `--include` select the initial scope; a resume token retains that scope.

Every timeline batch returns `next_cursor`, `has_more`, and stable namespaced IDs. A first `timeline` query is a consistent snapshot of finalized, persisted data. If `has_more` is true, call `timeline --resume TOKEN` with its cursor to continue that snapshot. Once complete, the same cursor API returns only subsequent changes. Upserts replace the cached object with the same `id`; deletes remove it. Changes for one object are coalesced within a batch, though subsequent pages may update that object again. Streaming drafts are not persisted or exposed by this reader.

```sh
worklog timeline --resume 'CURSOR_FROM_PREVIOUS_BATCH'
# Agent-friendly long poll: returns the next batch or an empty batch on timeout.
worklog timeline --resume 'CURSOR_FROM_PREVIOUS_BATCH' --wait 30
# Continuous, resumable output; Ctrl-C stops it.
worklog timeline --resume 'CURSOR_FROM_PREVIOUS_BATCH' --follow
# Or a bounded stream:
worklog timeline --resume 'CURSOR_FROM_PREVIOUS_BATCH' --follow --duration 60
```

Each streamed GCF document starts with `GCF profile=generic`, includes its own cursor, and is flushed immediately. JSON streaming emits one compact JSON object per line. Save the last fully received cursor to reconnect with `timeline --resume TOKEN`, adding `--follow` for streaming; retrying a cursor replays the same changes rather than consuming a shared queue. Background command support lets an agent read or poll the output; a running stream alone does not guarantee that a client automatically wakes the model for each batch. See [Codex terminal tools](https://developers.openai.com/cookbook/examples/gpt-5/codex_prompting_guide) and [Claude Code background commands](https://code.claude.com/docs/en/interactive-mode#background-bash-commands).

Cursors retain the database identity, selected kinds, and time scope. A `--today` cursor remains scoped to that Berlin calendar day; start a new read for a new day. `--after message:ID` and `--after entry:ID` continue chronologically from that anchor without an upper day limit. Timestamp ranges use an inclusive `--from` and exclusive `--to`; output timestamps are UTC RFC3339. The limit is 50 by default, at most 2000 for explicit owner reads or 200 for context sessions.

The SQLite change feed records writes transactionally in ingestion order, so late finalized speech is delivered even if its speech timestamp predates the last read. Snapshots remain stable while new recording data arrives. Edits and deletions—including entries moved outside the selected range—are delivered explicitly. The cursor survives app/CLI restarts; a cursor from another database or from ahead of a restored backup is rejected.

CLI queries open the database read-only and never start the GUI, audio capture, or sample-data seeding. Open the latest app once to initialize the feed on an older database. Alternatively, explicitly reconcile its schema without opening a window:

```sh
WORKLOG_DB="$HOME/Library/Application Support/worklog/worklog.sqlite" worklog --check-db
```

`--database PATH` or `WORKLOG_DB` selects an isolated database. Missing databases are errors rather than new empty files.

The previous `read`, `updates --cursor`, `watch --stream`, `--day`, `--span`, `--kinds`, and `--after-message` spellings remain accepted as compatibility aliases; help shows the simpler names.

## Schema and storage

`spikes/gpui-recorder/schema.sql` is the desired schema, embedded in the executable. On opening a database, `sqlite3def` plans the difference; Rust applies it transactionally and checks foreign keys before committing. Destructive changes are not enabled. Planning failures stop startup with an error. `WORKLOG_SQLITE3DEF` can specify the tool; packaged builds compile in Homebrew's stable dependency path so launching outside a shell also works.

Transcript messages, ranges, replies, and timeline notes/breakpoints are stored in distinct tables. `span_breakpoints` connects each range to its endpoint records; existing saved spans are backfilled transactionally without removing their content. `span_messages` explicitly couples spans to their included transcript messages, without making transcript lifetime depend on spans. Native activity payloads are stored independently in `activity_events`, ordered by timestamp.

## Development and hooks

```sh
brew install sqldef/sqldef/sqlite3def
./scripts/install-hooks.sh
./scripts/check.sh
```

Tracked `hooks/pre-commit` runs formatting checks, a release build of the GPUI app, the legacy package's automated tests, and the GPUI core/storage, reader, and headless CLI tests. `.envrc` configures `core.hooksPath=hooks` when enabled with `direnv allow`; direnv is optional. `.git/hooks` itself cannot be tracked. New clones need either the installer or direnv because Git intentionally does not automatically enable repository-supplied hooks.

Background build, state, storage, protocol, and fixture-audio tests do not require desktop automation. Interactive desktop Cucumber tests take focus and move the pointer; keep them paused while using the computer. They require a logged-in macOS desktop, Accessibility/Screen Recording permissions for agent-desktop, Node/npm, and the installed local Nemotron runtime/model described in the legacy documentation. Close other `team-up-gpui-spike` processes first.

```sh
./scripts/test-desktop.sh
# Or include those checks in the pre-commit gate:
WORKLOG_DESKTOP_TESTS=1 ./scripts/check.sh
```

Desktop tests use isolated fixture databases and preserve evidence under the ignored `spikes/gpui-recorder/evidence/` directory. They use the existing agent-desktop driver, without an LLM in the test loop. This supplemental native suite retains older scenarios and is not the full coverage gate. The normal gate executes the current background process and GPUI Cucumber contracts; see the acceptance map in [docs/testing.md](docs/testing.md). Real live-device tests in the legacy package remain explicitly ignored unless individually invoked.

## Licensing

Worklog source is MIT licensed. GPUI Kit is Apache-2.0. SQLdef's main code is MIT and its parser is Apache-2.0; SQLdef is installed separately by Homebrew. Preserve upstream notices if redistributing it. Third-party Rust dependencies retain their licenses; see Cargo.lock and [third-party notices](THIRD_PARTY_NOTICES.md). Model/runtime downloads are separate and governed by their own licenses.

## Sensor architecture

Worklog ships bundled Audio and Computer Activity slices, each with its own GUI components and independently managed sensor process. Use the arrow beside Start/Stop to select sensors; both are selected by default. See [sensor architecture and protocol](docs/sensors.md) for process ownership, discovery, delivery guarantees, and background tests.

Background tests and measured coverage: see [docs/testing.md](docs/testing.md). Run `./scripts/coverage.sh` for unit/integration LLVM reports with canned dependencies, `./scripts/test-e2e.sh` for real local speech engines, and `./scripts/mutation-test.sh` for the isolated access/context-session mutation campaign.
