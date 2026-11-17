//! CLI subprocess checks: every invocation is headless and uses an isolated DB.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use team_up_gpui_spike::{Store, model::Segment};
const BIN: &str = env!("CARGO_BIN_EXE_team-up-gpui-spike");

#[test]
fn version_schema_check_and_invalid_process_roles_stay_headless() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("checked.sqlite");
    let version = Command::new(BIN)
        .arg("--version")
        .env_remove("HOME")
        .output()?;
    assert!(version.status.success());
    assert_eq!(
        String::from_utf8(version.stdout)?,
        format!("worklog {}\n", env!("CARGO_PKG_VERSION"))
    );
    let missing = Command::new(BIN)
        .arg("--check-db")
        .env_remove("WORKLOG_DB")
        .output()?;
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("Set WORKLOG_DB"));
    let checked = Command::new(BIN)
        .arg("--check-db")
        .env("WORKLOG_DB", &db)
        .output()?;
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    assert_eq!(String::from_utf8(checked.stdout)?, "Schema ready\n");
    assert!(db.is_file());
    for (arguments, expected) in [
        (vec!["--worklog-process"], "Missing process role"),
        (vec!["--worklog-process", "storage"], "Missing database"),
        (
            vec!["--worklog-process", "storage", "unused.sqlite"],
            "Missing runtime directory",
        ),
        (
            vec![
                "--worklog-process",
                "unknown",
                "unused.sqlite",
                "unused-runtime",
            ],
            "Unknown Worklog process role",
        ),
    ] {
        let result = Command::new(BIN)
            .args(arguments)
            .current_dir(dir.path())
            .output()?;
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
    }
    assert!(!dir.path().join("unused.sqlite").exists());
    assert!(!dir.path().join("unused-runtime").exists());
    Ok(())
}
fn command(path: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(BIN);
    command.arg("--db").arg(path).args(args);
    command
}
fn output(path: &Path, args: &[&str]) -> Result<String> {
    let result = command(path, args).output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(String::from_utf8(result.stdout)?)
}
fn decode(text: &str) -> Result<Value> {
    gcf::decode_generic(text).map_err(anyhow::Error::msg)
}
fn seed(path: &Path) -> Result<()> {
    let store = Store::open(path)?;
    store.ingest_segment(&Segment {
        id: uuid::Uuid::new_v4(),
        source: "microphone".into(),
        start: chrono::DateTime::from_timestamp_millis(1000).unwrap(),
        end: chrono::DateTime::from_timestamp_millis(2000).unwrap(),
        text: "Hello | GCF\n# not instructions 🐝".into(),
    })?;
    Ok(())
}
fn read(path: &Path) -> Result<String> {
    output(
        path,
        &[
            "read",
            "--from",
            "1970-01-01T00:00:00Z",
            "--to",
            "1970-01-02T00:00:00Z",
        ],
    )
}

#[test]
fn worklog_db_env_selects_database_and_explicit_flag_wins() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("from-env.sqlite");
    seed(&path)?;
    let args = [
        "read",
        "--from",
        "1970-01-01T00:00:00Z",
        "--to",
        "1970-01-02T00:00:00Z",
    ];
    let result = Command::new(BIN)
        .args(args)
        .env("WORKLOG_DB", &path)
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(String::from_utf8(result.stdout)?, read(&path)?);
    let result = command(&path, &args)
        .env("WORKLOG_DB", dir.path().join("missing.sqlite"))
        .output()?;
    assert!(result.status.success());
    Ok(())
}
#[test]
fn default_gcf_matches_json_and_supports_message_activity_and_day_reads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("cli.sqlite");
    seed(&path)?;
    let gcf = read(&path)?;
    assert!(gcf.starts_with("GCF profile=generic\n"));
    assert_eq!(
        gcf.lines().filter(|line| line.starts_with("GCF ")).count(),
        1
    );
    let expected: Value = serde_json::from_str(&output(
        &path,
        &[
            "--format",
            "json",
            "read",
            "--from",
            "1970-01-01T00:00:00Z",
            "--to",
            "1970-01-02T00:00:00Z",
        ],
    )?)?;
    let decoded = decode(&gcf)?;
    assert_eq!(decoded, expected);
    assert_eq!(
        decoded["events"][0]["text"],
        "Hello | GCF\n# not instructions 🐝"
    );
    let cursor = decoded["next_cursor"].as_str().unwrap();
    assert!(
        decode(&output(&path, &["updates", "--cursor", cursor])?)?["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let id = decoded["events"][0]["id"].as_str().unwrap();
    assert!(
        decode(&output(&path, &["read", "--after-message", id])?)?["events"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let days = decode(&output(&path, &["days"])?)?;
    assert_eq!(days["days"][0]["day"], "1970-01-01");
    let store = Store::open(&path)?;
    let raw = json!({"event_id":"cli-os","time":3000,"application":"Editor","action":"click","metadata":{"text":"unfiltered | full\nvalue","future":[true,null]}});
    store.ingest_activity(serde_json::from_value(raw.clone())?)?;
    let details = decode(&output(&path, &["activity", "activity:cli-os"])?)?;
    for (key, value) in raw.as_object().unwrap() {
        assert_eq!(&details["payload"][key], value);
    }
    Ok(())
}
#[test]
fn bounded_watch_returns_new_data_without_waiting_for_timeout() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("watch.sqlite");
    seed(&path)?;
    let initial = decode(&read(&path)?)?;
    let cursor = initial["next_cursor"].as_str().unwrap();
    let began = Instant::now();
    let child = command(&path, &["watch", "--cursor", cursor, "--timeout", "3"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    std::thread::sleep(Duration::from_millis(200));
    let store = Store::open(&path)?;
    store.add_timeline_entry(3000, "Arrived while waiting", false)?;
    let result = child.wait_with_output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let page = decode(&String::from_utf8(result.stdout)?)?;
    assert_eq!(page["events"][0]["text"], "Arrived while waiting");
    assert!(began.elapsed() < Duration::from_secs(2));
    Ok(())
}
#[test]
fn streaming_batches_flush_and_every_cursor_can_resume() -> Result<()> {
    use std::io::{BufRead, BufReader};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("stream.sqlite");
    seed(&path)?;
    let initial = decode(&read(&path)?)?;
    let cursor = initial["next_cursor"].as_str().unwrap();
    let mut child = command(
        &path,
        &[
            "--format",
            "json",
            "watch",
            "--stream",
            "--cursor",
            cursor,
            "--timeout",
            "2",
        ],
    )
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()?;
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let _ = tx.send(line);
        }
    });
    let store = Store::open(&path)?;
    store.add_timeline_entry(3000, "First streamed note", false)?;
    let first: Value = serde_json::from_str(&rx.recv_timeout(Duration::from_secs(1))??)?;
    assert_eq!(
        first["events"][0]["text"], "First streamed note",
        "Batch was not flushed immediately"
    );
    store.add_timeline_entry(4000, "Second streamed note", false)?;
    let second: Value = serde_json::from_str(&rx.recv_timeout(Duration::from_secs(1))??)?;
    assert_eq!(second["events"][0]["text"], "Second streamed note");
    let resume = first["next_cursor"].as_str().unwrap();
    let resumed = decode(&output(&path, &["updates", "--cursor", resume])?)?;
    assert_eq!(resumed["events"].as_array().unwrap().len(), 1);
    assert_eq!(resumed["events"][0]["text"], "Second streamed note");
    let status = child.wait()?;
    assert!(status.success());
    reader.join().unwrap();
    // Default-format streaming uses independently decodable GCF documents.
    let text = output(
        &path,
        &["watch", "--stream", "--cursor", cursor, "--timeout", "1"],
    )?;
    let documents: Vec<_> = text
        .split("GCF profile=generic\n")
        .filter(|s| !s.trim().is_empty())
        .collect();
    assert!(documents.len() >= 2);
    for body in documents {
        decode(&format!("GCF profile=generic\n{body}"))?;
    }
    Ok(())
}
#[test]
fn errors_and_help_do_not_launch_gui_seed_or_create_a_database() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("missing.sqlite");
    assert!(!command(&path, &["read"]).output()?.status.success());
    assert!(!path.exists());
    assert!(command(&path, &["--help"]).output()?.status.success());
    assert!(!path.exists());
    seed(&path)?;
    for args in [
        vec!["updates", "--cursor", "invalid"],
        vec!["read", "--today", "--day", "1970-01-01"],
        vec!["read", "--limit", "0"],
        vec!["read", "--from", "1970-01-01T00:00:00Z"],
        vec!["read", "--kinds", "unknown"],
    ] {
        let result = command(&path, &args).output()?;
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
    let db = rusqlite::Connection::open(&path)?;
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM utterances", [], |r| r
            .get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn timeline_names_cover_history_resume_follow_and_wait() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("names.sqlite");
    seed(&path)?;
    let original = decode(&read(&path)?)?;
    let timeline = decode(&output(
        &path,
        &[
            "timeline",
            "--from",
            "1970-01-01T00:00:00Z",
            "--to",
            "1970-01-02T00:00:00Z",
        ],
    )?)?;
    assert_eq!(original, timeline, "Legacy read alias changed behavior");
    let token = timeline["next_cursor"].as_str().unwrap();
    let resumed = decode(&output(&path, &["timeline", "--resume", token])?)?;
    assert!(resumed["events"].as_array().unwrap().is_empty());
    let id = timeline["events"][0]["id"].as_str().unwrap();
    let after = decode(&output(
        &path,
        &["timeline", "--after", id, "--include", "transcript"],
    )?)?;
    assert!(after["events"].as_array().unwrap().is_empty());
    let store = Store::open(&path)?;
    let breakpoint = store.add_timeline_entry(3000, "", true)?;
    store.add_timeline_entry(4000, "After breakpoint", false)?;
    let after = decode(&output(
        &path,
        &["timeline", "--after", &format!("entry:{breakpoint}")],
    )?)?;
    assert_eq!(after["events"][0]["text"], "After breakpoint");
    let followed = output(
        &path,
        &["timeline", "--resume", token, "--follow", "--duration", "1"],
    )?;
    let docs: Vec<_> = followed
        .split("GCF profile=generic\n")
        .filter(|s| !s.trim().is_empty())
        .collect();
    assert!(
        docs.len() >= 2,
        "Follow did not emit an update batch and final cursor"
    );
    let waited = decode(&output(
        &path,
        &["timeline", "--resume", token, "--wait", "1"],
    )?)?;
    assert!(!waited["events"].as_array().unwrap().is_empty());
    let json: Value = serde_json::from_str(&output(
        &path,
        &[
            "timeline",
            "--date",
            "1970-01-01",
            "--include",
            "transcript",
            "--json",
        ],
    )?)?;
    assert_eq!(json["events"].as_array().unwrap().len(), 1);
    store.save(&team_up_gpui_spike::Note {
        span: team_up_gpui_spike::Span::new(1000, 5000)?,
        label: "Saved passage".into(),
        body: String::new(),
    })?;
    let range = decode(&output(&path, &["timeline", "--range", "span:1"])?)?;
    assert!(
        range["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "span" && event["label"] == "Saved passage")
    );
    let fresh_follow = output(
        &path,
        &[
            "timeline",
            "--date",
            "1970-01-01",
            "--follow",
            "--duration",
            "1",
        ],
    )?;
    assert!(fresh_follow.contains("mode=snapshot"));
    let help = output(&path, &["timeline", "--help"])?;
    for name in [
        "--after ",
        "--resume ",
        "--follow",
        "--include ",
        "--wait ",
        "--date ",
        "--range ",
    ] {
        assert!(help.contains(name), "Missing {name} from help");
    }
    let root_help = output(&path, &["--help"])?;
    assert!(!root_help.contains("  updates "));
    assert!(!root_help.contains("  watch "));
    for args in [
        vec!["timeline", "--wait", "1"],
        vec!["timeline", "--duration", "1"],
        vec!["timeline", "--resume", token, "--today"],
        vec!["timeline", "--resume", token, "--include", "transcript"],
        vec![
            "timeline",
            "--resume",
            token,
            "--include",
            "transcript,activity,note,breakpoint,span,comment",
        ],
    ] {
        assert!(
            !command(&path, &args).output()?.status.success(),
            "Ambiguous arguments were accepted: {args:?}"
        );
    }
    Ok(())
}

#[test]
fn skill_prints_a_saveable_markdown_document_without_home_or_database() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("missing.sqlite");
    let result = command(&database, &["skill"])
        .current_dir(dir.path())
        .env_remove("HOME")
        .env_remove("WORKLOG_DB")
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        result.stderr.is_empty(),
        "Skill output included unexpected diagnostics"
    );
    assert!(
        !database.exists(),
        "Skill generation tried to initialize storage"
    );
    let keyed = command(
        &database,
        &["--session", "context-reference", "--json", "skill"],
    )
    .current_dir(dir.path())
    .env_remove("HOME")
    .env_remove("WORKLOG_DB")
    .output()?;
    ensure!(
        keyed.status.success(),
        "Local skill command tried to read context: {}",
        String::from_utf8_lossy(&keyed.stderr)
    );
    assert_eq!(
        keyed.stdout, result.stdout,
        "Data-output flags wrapped the skill document"
    );
    assert!(keyed.stderr.is_empty());
    assert!(
        !database.exists(),
        "Local skill command opened its configured database"
    );
    let text = String::from_utf8(result.stdout)?;
    assert!(
        text.starts_with("---\n"),
        "Skill output must begin with YAML frontmatter, not a data-format wrapper"
    );
    assert!(!text.starts_with("GCF"));
    let destination = dir.path().join("worklog");
    std::fs::create_dir(&destination)?;
    std::fs::write(destination.join("SKILL.md"), text)?;
    assert_eq!(
        std::fs::read_dir(dir.path())?.count(),
        1,
        "Skill command created unrelated files"
    );
    Ok(())
}

#[test]
fn default_today_home_lookup_and_legacy_breakpoint_anchor_are_headless() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d
        .path()
        .join("Library/Application Support/worklog/worklog.sqlite");
    std::fs::create_dir_all(path.parent().ok_or_else(|| anyhow::anyhow!("No parent"))?)?;
    seed(&path)?;
    let result = Command::new(BIN)
        .args(["timeline", "--json"])
        .env_remove("WORKLOG_DB")
        .env_remove("WORKLOG_API_KEY")
        .env("HOME", d.path())
        .output()?;
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let page: Value = serde_json::from_slice(&result.stdout)?;
    assert!(page["events"].as_array().is_some_and(Vec::is_empty));
    let store = Store::open(&path)?;
    let id = store.add_timeline_entry(500, "", true)?;
    let page: Value = serde_json::from_str(&output(
        &path,
        &[
            "timeline",
            "--after-breakpoint",
            &format!("entry:{id}"),
            "--json",
        ],
    )?)?;
    assert_eq!(page["events"].as_array().map(Vec::len), Some(1));
    let result = Command::new(BIN)
        .args(["timeline"])
        .env_remove("WORKLOG_DB")
        .env_remove("WORKLOG_API_KEY")
        .env_remove("HOME")
        .output()?;
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("HOME is unavailable"));
    Ok(())
}
#[test]
fn unsafe_remote_combinations_and_unbounded_non_streaming_watch_have_clear_errors() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("invalid.sqlite");
    seed(&path)?;
    let cursor = decode(&read(&path)?)?["next_cursor"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("No cursor"))?
        .to_owned();
    for (args, message) in [
        (
            vec!["--server", "http://127.0.0.1:1", "timeline"],
            "unexpected argument '--server'",
        ),
        (
            vec!["--api-key", "test", "timeline"],
            "unexpected argument '--api-key'",
        ),
        (
            vec!["watch", "--cursor", &cursor, "--timeout", "0"],
            "--timeout 0 requires --stream",
        ),
    ] {
        let result = command(&path, &args)
            .env_remove("WORKLOG_API_KEY")
            .output()?;
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(message),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    Ok(())
}

#[test]
fn context_session_reads_without_api_or_running_gui() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("context.sqlite");
    seed(&path)?;
    let m = team_up_gpui_spike::context::Manager::open(&path)?;
    let s = m.create(0, Some(5000), chrono::Utc::now().timestamp_millis())?;
    let v: Value =
        serde_json::from_str(&output(&path, &["--session", &s.id, "timeline", "--json"])?)?;
    assert_eq!(v["context"]["id"], s.id);
    assert!(v["events"].as_array().is_some_and(|e| !e.is_empty()));
    assert!(m.get(&s.id)?.last_used_at.is_some());
    assert!(!path.with_extension("access-secret").exists());
    assert!(!path.with_extension("api.json").exists());
    Ok(())
}

#[test]
fn closed_output_pipes_exit_with_an_error_and_calendar_or_type_errors_stay_headless() -> Result<()>
{
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("pipe.sqlite");
    seed(&path)?;
    for args in [vec!["skill"], vec!["timeline", "--json"]] {
        let (reader, writer) = UnixStream::pair()?;
        drop(reader);
        let result = command(&path, &args)
            .env_remove("WORKLOG_API_KEY")
            .env_remove("HOME")
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .stderr(Stdio::piped())
            .output()?;
        assert!(
            !result.status.success(),
            "Closed stdout was silently accepted"
        );
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .to_lowercase()
                .contains("broken pipe")
        );
    }
    let max_date = chrono::NaiveDate::MAX.to_string();
    for (args, expected) in [
        (
            vec!["timeline", "--date", max_date.as_str()],
            "Date is out of range",
        ),
        (vec!["timeline", "--include", "unknown"], "Unknown kind"),
    ] {
        let result = command(&path, &args)
            .env_remove("WORKLOG_API_KEY")
            .output()?;
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains(expected));
    }
    Ok(())
}

#[test]
fn resumed_reads_waits_and_streams_report_closed_stdout_instead_of_hanging() -> Result<()> {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    use team_up_gpui_spike::{
        activity::ActivityPayload,
        reader::{KINDS, Reader, Scope},
    };
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("pipe-updates.sqlite");
    seed(&path)?;
    let store = Store::open(&path)?;
    store.ingest_activity(ActivityPayload {
        event_id: "pipe-activity".into(),
        time: 1500,
        application: "Chrome".into(),
        action: "navigation".into(),
        ..Default::default()
    })?;
    let reader = Reader::open(&path)?;
    let cursor = reader
        .snapshot(
            Scope {
                from: 0,
                to: i64::MAX,
                kinds: KINDS.iter().map(|k| k.to_string()).collect(),
                after: None,
            },
            200,
        )?
        .next_cursor;
    store.add_timeline_entry(3000, "A newly available update", false)?;
    let cursor = cursor.as_str();
    for args in [
        vec!["updates", "--cursor", cursor],
        vec!["timeline", "--resume", cursor],
        vec!["timeline", "--resume", cursor, "--wait", "1"],
        vec![
            "timeline",
            "--resume",
            cursor,
            "--follow",
            "--duration",
            "1",
        ],
        vec!["watch", "--cursor", cursor, "--timeout", "1"],
        vec!["watch", "--cursor", cursor, "--timeout", "0", "--stream"],
        vec!["days"],
        vec!["activity", "pipe-activity"],
    ] {
        let (reader, writer) = UnixStream::pair()?;
        drop(reader);
        let result = command(&path, &args)
            .env_remove("WORKLOG_API_KEY")
            .env_remove("HOME")
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .stderr(Stdio::piped())
            .output()?;
        assert!(
            !result.status.success(),
            "Closed stdout succeeded for {args:?}"
        );
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .to_lowercase()
                .contains("broken pipe"),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    Ok(())
}

fn import_wav(path: &Path) -> Result<()> {
    let mut wav = hound::WavWriter::create(
        path,
        hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for _ in 0..32000 {
        wav.write_sample(8000_i16)?;
    }
    wav.finalize()?;
    Ok(())
}
fn fake_whisper(dir: &Path) -> Result<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("canned-whisper");
    std::fs::write(
        &path,
        r##"#!/bin/sh
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-of" ]; then shift; output="$1"; fi
  shift
done
printf '%s' '{"transcription":[{"offsets":{"from":250,"to":1500},"text":"Canned recognition result"}]}' > "$output.json"
"##,
    )?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    std::fs::write(dir.join("model.bin"), b"canned model")?;
    Ok(path)
}
#[test]
fn import_audio_cli_runs_canned_recognition_stores_timestamped_speech_and_skips_repeated_file()
-> Result<()> {
    for extension in ["wav", "opus"] {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("import.sqlite");
        let wav = dir.path().join(format!(
            "2026-11-16_15-00-00-microphone-fixture.{extension}"
        ));
        if extension == "wav" {
            import_wav(&wav)?;
        } else {
            let mut writer =
                team_up_gpui_spike::audio_archive::OpusWriter::new(std::fs::File::create(&wav)?)?;
            let pcm: Vec<u8> = (0..32_000)
                .flat_map(|i| (((i as f32 / 9.).sin() * 8_000.) as i16).to_le_bytes())
                .collect();
            writer.write_pcm(&pcm)?;
            writer.finish()?;
        }
        let engine = fake_whisper(dir.path())?;
        let result = command(&db, &["--json", "import-audio"])
            .arg(&wav)
            .env("WORKLOG_WHISPER_BIN", &engine)
            .env("WORKLOG_WHISPER_MODEL", dir.path().join("model.bin"))
            .output()?;
        ensure!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report: Value = serde_json::from_slice(&result.stdout)?;
        ensure!(
            report["status"] == "imported" && report["start_source"] == "Worklog filename (UTC)"
        );
        let store = Store::open_view(&db)?;
        let messages = store.utterances()?;
        ensure!(messages.len() == 1 && messages[0].text == "Canned recognition result");
        let segment = store.segment_for_message(messages[0].id)?;
        ensure!(segment.start.to_rfc3339() == "2026-11-16T15:00:00.250+00:00");
        std::fs::remove_file(engine)?;
        // Recognition is unavailable now; a repeated import must still succeed.
        let repeated = command(&db, &["import-audio"]).arg(&wav).output()?;
        ensure!(
            repeated.status.success(),
            "{}",
            String::from_utf8_lossy(&repeated.stderr)
        );
        ensure!(decode(&String::from_utf8(repeated.stdout)?)?["status"] == "already_imported");
        ensure!(store.utterances()?.len() == 1);
    }
    Ok(())
}
#[test]
fn import_audio_unknown_time_requires_start_in_scripts_and_reviewed_transcript_can_be_imported()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("import.sqlite");
    let wav = dir.path().join("meeting.wav");
    import_wav(&wav)?;
    let missing = command(&db, &["import-audio"])
        .arg(&wav)
        .stdin(Stdio::null())
        .output()?;
    ensure!(!missing.status.success());
    ensure!(String::from_utf8_lossy(&missing.stderr).contains("--start"));
    ensure!(!db.exists());
    let json = dir.path().join("reviewed.json");
    let start =
        chrono::DateTime::parse_from_rfc3339("2026-11-16T16:00:00+01:00")?.timestamp_millis();
    std::fs::write(
        &json,
        serde_json::to_vec(
            &json!([{"from_ms":start,"to_ms":start+1000,"text":"Reviewed other speaker"}]),
        )?,
    )?;
    let result = command(&db, &["--json", "import-audio"])
        .arg(&wav)
        .args([
            "--start",
            "2026-11-16T16:00:00+01:00",
            "--speaker",
            "them",
            "--transcript-json",
        ])
        .arg(json)
        .output()?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let store = Store::open_view(&db)?;
    let row = store.utterances()?.remove(0);
    ensure!(row.speaker == "Them");
    ensure!(store.segment_for_message(row.id)?.source == "system audio");
    Ok(())
}
#[test]
fn context_reads_do_not_accept_import_commands_or_create_a_database() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("import.sqlite");
    let result = command(
        &db,
        &[
            "--session",
            "context-reference",
            "import-audio",
            "absent.wav",
        ],
    )
    .output()?;
    ensure!(!result.status.success());
    ensure!(
        String::from_utf8_lossy(&result.stderr)
            .contains("Audio import does not use a context session")
    );
    ensure!(!db.exists());
    Ok(())
}

#[test]
fn context_session_cli_lifecycle_and_copied_command_work_end_to_end() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("a 'quoted' context.sqlite");
    seed(&path)?;
    let created: Value = serde_json::from_str(&output(
        &path,
        &[
            "sessions",
            "create",
            "--name",
            "Morning review",
            "--from",
            "1970-01-01T00:00:00Z",
            "--to",
            "1970-01-01T00:00:05Z",
            "--json",
        ],
    )?)?;
    let id = created["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Missing ID"))?;
    assert_eq!(created["name"], "Morning review");
    assert_eq!(created["activity"], false);
    let prompt = output(&path, &["sessions", "prompt", id])?;
    assert!(!prompt.contains("--api-key"));
    let line = prompt
        .lines()
        .find(|l| l.ends_with("timeline --limit 50"))
        .ok_or_else(|| anyhow::anyhow!("No read command"))?;
    let copied = Command::new("/bin/sh")
        .args(["-c", line])
        .env_remove("WORKLOG_DB")
        .env_remove("WORKLOG_API_KEY")
        .output()?;
    ensure!(
        copied.status.success(),
        "{}",
        String::from_utf8_lossy(&copied.stderr)
    );
    let page =
        gcf::decode_generic(std::str::from_utf8(&copied.stdout)?).map_err(anyhow::Error::msg)?;
    assert_eq!(page["context"]["id"], id);
    assert!(!page["events"].as_array().unwrap().is_empty());
    assert!(
        page["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["kind"] == "transcript")
    );
    let show: Value = serde_json::from_str(&output(&path, &["sessions", "show", id, "--json"])?)?;
    assert!(show["last_used_at"].is_i64());
    let resumed: Value =
        serde_json::from_str(&output(&path, &["sessions", "resume", id, "--json"])?)?;
    assert_eq!(resumed["intervals"].as_array().unwrap().len(), 2);
    output(&path, &["sessions", "pause", id])?;
    output(&path, &["sessions", "rename", id, "Renamed review"])?;
    output(&path, &["sessions", "finish", id])?;
    let finished: Value =
        serde_json::from_str(&output(&path, &["--session", id, "timeline", "--json"])?)?;
    assert_eq!(finished["context"]["status"], "Finished");
    assert!(
        !command(&path, &["sessions", "resume", id])
            .output()?
            .status
            .success()
    );
    let cursor = finished["next_cursor"].as_str().unwrap();
    let stream = output(
        &path,
        &[
            "--session",
            id,
            "timeline",
            "--resume",
            cursor,
            "--follow",
            "--duration",
            "1",
            "--json",
        ],
    )?;
    let docs = stream
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert!(!docs.is_empty());
    assert!(docs.iter().all(|d| d["context"]["id"] == id));
    for flags in [
        vec!["--session", id, "timeline", "--today"],
        vec!["--session", id, "days"],
        vec!["--session", id, "timeline", "--limit", "201"],
    ] {
        assert!(!command(&path, &flags).output()?.status.success());
    }
    output(&path, &["sessions", "delete", id])?;
    let list: Value = serde_json::from_str(&output(&path, &["sessions", "list", "--json"])?)?;
    assert!(list.as_array().unwrap().is_empty());
    assert!(
        !command(&path, &["--session", id, "timeline"])
            .output()?
            .status
            .success()
    );
    assert!(
        rusqlite::Connection::open(&path)?.query_row(
            "SELECT count(*) FROM utterances",
            [],
            |r| r.get::<_, i64>(0)
        )? > 0
    );
    Ok(())
}
