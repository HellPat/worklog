#![deny(clippy::unwrap_used, clippy::expect_used)]
use anyhow::{Context, Result, ensure};
use cucumber::{World, given, then, when};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
    process::{Child, Command, Stdio},
};

const APP: &str = match option_env!("WORKLOG_UI_APP") {
    Some(name) => name,
    None => "team-up-gpui-spike",
};
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}
#[derive(Debug, Default, World)]
struct Desktop {
    child: Option<Child>,
    folder: PathBuf,
    label: String,
}
fn stop_test_child(child: &mut Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("/bin/kill")
            .arg("-TERM")
            .arg(format!("-{}", child.id()))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}
impl Drop for Desktop {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            stop_test_child(&mut child);
        }
    }
}
impl Desktop {
    // Ordinary CLI invocation/JSON handling; the existing tool owns all OS input and locators.
    fn command(&self, args: &[&str]) -> Result<Value> {
        let output = Command::new(root().join("tools/node_modules/.bin/agent-desktop"))
            .env(
                "AGENT_DESKTOP_HOME",
                root().join("evidence/agent-desktop-state"),
            )
            .args(args)
            .output()?;
        let body = String::from_utf8(output.stdout)?;
        if !self.folder.as_os_str().is_empty() {
            let mut log = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.folder.join("commands.jsonl"))?;
            writeln!(
                log,
                "{}",
                serde_json::json!({"args":args,"response":body,"stderr":String::from_utf8_lossy(&output.stderr)})
            )?;
        }
        let response: Value = serde_json::from_str(&body).context("CLI did not return JSON")?;
        ensure!(
            output.status.success() && response["ok"] == true,
            "agent-desktop refused or failed: {response}"
        );
        Ok(response["data"].clone())
    }
    fn snapshot(&self) -> Result<Value> {
        let data = self.command(&["snapshot", "--app", APP, "--include-bounds"])?;
        ensure!(data["complete"] == true, "Incomplete accessibility tree");
        Ok(data)
    }
    fn named(&self, name: &str) -> Result<Value> {
        fn walk(v: &Value, name: &str, out: &mut Vec<Value>) {
            if v["name"].as_str() == Some(name) {
                out.push(v.clone());
            }
            if let Some(children) = v["children"].as_array() {
                for c in children {
                    walk(c, name, out);
                }
            }
        }
        let tree = self.snapshot()?;
        let mut matches = vec![];
        walk(&tree["tree"], name, &mut matches);
        ensure!(
            matches.len() == 1,
            "Expected exactly one {name}, got {}",
            matches.len()
        );
        matches.pop().context("Missing element")
    }
    fn reference(&self, name: &str) -> Result<String> {
        self.named(name)?["ref_id"]
            .as_str()
            .map(String::from)
            .context("Element is not addressable")
    }
    fn click(&self, name: &str) -> Result<()> {
        let reference = self.reference(name)?;
        self.command(&["--headed", "click", &reference])?;
        Ok(())
    }
    fn wait(&self, text: &str) -> Result<()> {
        self.command(&["wait", "--app", APP, "--text", text, "--timeout", "10000"])?;
        Ok(())
    }
    fn set_field(&self, name: &str, text: &str) -> Result<()> {
        let reference = self.reference(name)?;
        // AXValue is delivered asynchronously. Observe its result without replaying
        // a mutation when the driver's immediate verification races the UI thread.
        let delivery = self.command(&["set-value", &reference, text]);
        self.command(&["--headed", "focus-window", "--app", APP])?;
        let current = self.reference(name)?;
        let observed = self.command(&[
            "wait",
            "--element",
            &current,
            "--predicate",
            "value",
            "--value",
            text,
            "--timeout",
            "10000",
        ]);
        if observed.is_err() {
            delivery?;
        }
        observed?;
        Ok(())
    }
    fn launch(&mut self) -> Result<()> {
        let log = File::create(self.folder.join("app.log"))?;
        let audio_path = root().join("evidence/audio-transcript.json");
        if self.folder.ends_with("audio") {
            ensure!(
                audio_path.exists(),
                "Run the real audio fixture preparation first"
            );
        }
        team_up_gpui_spike::setup::complete(&self.folder.join("fixture.setup.json"))?;
        let mut command = Command::new(
            std::env::var_os("WORKLOG_UI_BINARY")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_team-up-gpui-spike"))),
        );
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        self.child = Some(
            command
                .env("WORKLOG_DB", self.folder.join("fixture.sqlite"))
                .env(
                    "TEAM_UP_SPIKE_TRANSCRIPT",
                    if self.folder.ends_with("audio") {
                        audio_path
                    } else {
                        PathBuf::new()
                    },
                )
                .stdout(Stdio::from(log.try_clone()?))
                .stderr(Stdio::from(log))
                .spawn()?,
        );
        self.command(&[
            "wait",
            "--app",
            APP,
            "--window",
            "Worklog — sample data",
            "--timeout",
            "10000",
        ])?;
        self.wait("Hide sidebar")?;
        self.command(&["--headed", "focus-window", "--app", APP])?;
        Ok(())
    }
}
#[given(expr = "a fresh launched fixture for {string}")]
fn launched(world: &mut Desktop, case: String) -> Result<()> {
    let run = std::env::var("SPIKE_RUN").unwrap_or_else(|_| "run-1".into());
    world.folder = root().join("evidence").join(run).join(&case);
    ensure!(
        !world.folder.exists(),
        "Use a new SPIKE_RUN name; preserving earlier evidence"
    );
    fs::create_dir_all(&world.folder)?;
    world.label = format!("Planning {case}");
    world.launch()
}
#[when("I start and stop the recording simulation")]
fn toggle(world: &mut Desktop) -> Result<()> {
    semantic(world, "2026-11-10 · 0 spoken words")?;
    world.wait("Start recording")?;
    world.click("Start recording")?;
    world.wait("Stop recording")?;
    world.click("Stop recording")?;
    world.wait("Start recording")?;
    {
        let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
        let mut statement = db.prepare("SELECT text FROM utterances")?;
        let words = statement
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .iter()
            .map(|s| s.split_whitespace().count())
            .sum::<usize>();
        semantic(world, &format!("2026-11-09 · {words} spoken words"))?;
    }
    Ok(())
}
#[when("I open and close Settings")]
fn settings(world: &mut Desktop) -> Result<()> {
    world.click("Settings")?;
    world.wait("Nemotron")?;
    world.click("Back")?;
    world.wait("Conversation transcript")?;
    Ok(())
}
#[when(expr = "I drag a range on the {string}")]
fn select(world: &mut Desktop, region: String) -> Result<()> {
    world.command(&["--headed", "focus-window", "--app", APP])?;
    let node = world.named(&region)?;
    let b = &node["bounds"];
    let x = b["x"].as_f64().context("No x")?;
    let y = b["y"].as_f64().context("No y")?;
    let w = b["width"].as_f64().context("No width")?;
    let (from, to) = if region == "Voice activity chart" {
        (
            format!("{},{}", (x + w * 0.86).round(), y + 50.),
            format!("{},{}", (x + w * 0.96).round(), y + 50.),
        )
    } else {
        (
            format!("{},{}", x + w / 2., y + 15.),
            format!("{},{}", x + w / 2., y + 220.),
        )
    };
    world.command(&[
        "--headed",
        "drag",
        "--from-xy",
        &from,
        "--to-xy",
        &to,
        "--duration",
        "600",
        "--drop-delay",
        "200",
    ])?;
    world.wait("Save annotation")?;
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("popup.png")
            .to_str()
            .context("Path encoding")?,
    ])?;
    Ok(())
}
#[when("I enter and save an annotation")]
fn save(world: &mut Desktop) -> Result<()> {
    for (name, text) in [
        ("Annotation label", world.label.as_str()),
        ("Annotation note", "Keep this passage local"),
    ] {
        let reference = world.reference(name)?;
        world.command(&["set-value", &reference, text])?;
        let fresh = world.reference(name)?;
        world.command(&[
            "wait",
            "--element",
            &fresh,
            "--predicate",
            "value",
            "--value",
            text,
            "--timeout",
            "5000",
        ])?;
    }
    world.click("Save annotation")?;
    world.wait("◇ Label span")?;
    Ok(())
}
#[then("the note is displayed and stored in SQLite")]
fn persisted(world: &mut Desktop) -> Result<()> {
    world.wait(&world.label)?;
    let db = rusqlite::Connection::open_with_flags(
        world.folder.join("fixture.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let (label, body, start, end): (String, String, i64, i64) =
        db.query_row("SELECT label,body,start,end FROM notes", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
    ensure!(
        label == world.label && body == "Keep this passage local" && start < end,
        "Incorrect persisted annotation"
    );

    let count: i64 = db.query_row("SELECT count(*) FROM notes", [], |r| r.get(0))?;
    ensure!(count == 1, "Duplicate annotation");
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("saved.png")
            .to_str()
            .context("Path encoding")?,
    ])?;
    Ok(())
}
#[then("the note remains displayed after reopening the app")]
fn reopen(world: &mut Desktop) -> Result<()> {
    if let Some(mut child) = world.child.take() {
        child.kill()?;
        child.wait()?;
    }
    world.launch()?;
    world.wait(&world.label)?;
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("reopened.png")
            .to_str()
            .context("Path encoding")?,
    ])?;
    Ok(())
}
fn main() -> Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(
        Desktop::cucumber()
            .max_concurrent_scenarios(1)
            .after(|_, _, _, _, world| {
                Box::pin(async move {
                    if let Some(world) = world {
                        if let Some(mut child) = world.child.take() {
                            stop_test_child(&mut child);
                        }
                    }
                })
            })
            .fail_on_skipped()
            .run_and_exit(root().join("features")),
    );
    Ok(())
}

#[when("I adjust the span using the timeline")]
fn refine(world: &mut Desktop) -> Result<()> {
    world.wait("Annotation label")?;
    select(world, "Voice activity chart".into())?;
    ensure!(
        world.reference("Start at message 4").is_err(),
        "Removed transcript controls returned"
    );
    world.wait("Annotation label")?;
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("refined.png")
            .to_str()
            .context("Path encoding")?,
    ])?;
    Ok(())
}

#[when("I start and end a span without details")]
fn start_blank(world: &mut Desktop) -> Result<()> {
    world.click("＋ Start span")?;
    world.wait("New span label")?;
    world.wait("New span description")?;
    world.click("Start without details")?;
    world.wait("■ End span")?;
    world.click("■ End span")?;
    world.wait("Annotation label")?;
    Ok(())
}
#[then("the unnamed span requires a label before saving")]
fn blank_saved(world: &mut Desktop) -> Result<()> {
    let db = rusqlite::Connection::open_with_flags(
        world.folder.join("fixture.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let count: i64 = db.query_row("SELECT count(*) FROM notes", [], |r| r.get(0))?;
    ensure!(count == 0, "Unnamed span was saved");
    ensure!(
        world.named("Annotation label")?["value"]
            .as_str()
            .unwrap_or("")
            .is_empty(),
        "A fallback label was prefilled"
    );
    let button = world.named("Save annotation")?;
    ensure!(
        button["enabled"] == false
            || !button["available_actions"]
                .as_array()
                .is_some_and(|xs| xs.iter().any(|x| x == "Click")),
        "Unnamed save is actionable"
    );
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("footer.png")
            .to_str()
            .context("Path encoding")?,
    ])?;
    Ok(())
}

#[when("I comment on the first message")]
fn comment(world: &mut Desktop) -> Result<()> {
    world.click("Comment on message 1")?;
    let reference = world.reference("Reply")?;
    world.command(&["set-value", &reference, "Useful context"])?;
    world.click("Add comment")?;
    world.wait("Useful context")?;
    Ok(())
}
#[then("the comment survives reopening")]
fn comment_reopen(world: &mut Desktop) -> Result<()> {
    if let Some(mut child) = world.child.take() {
        child.kill()?;
        child.wait()?;
    }
    world.launch()?;
    world.click("Comment on message 1")?;
    world.wait("Useful context")?;
    let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
    let count: i64 = db.query_row(
        "SELECT count(*) FROM replies WHERE utterance=0 AND body='Useful context'",
        [],
        |r| r.get(0),
    )?;
    ensure!(count == 1, "Comment did not persist");
    Ok(())
}
#[when("I label the imported audio transcript")]
fn label_audio(world: &mut Desktop) -> Result<()> {
    world.click("◇ Label span")?;
    world.wait("Annotation label")?;
    world.named("Voice activity chart")?;
    Ok(())
}
#[then("the audio transcript and span are independently stored and linked")]
fn audio_linked(world: &mut Desktop) -> Result<()> {
    let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
    let transcript: Vec<(i64, String)> = db
        .prepare("SELECT time,text FROM utterances ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let original: Value =
        serde_json::from_slice(&fs::read(root().join("evidence/audio-transcript.json"))?)?;
    ensure!(
        transcript.len() == original.as_array().context("Audio array")?.len(),
        "Transcript changed"
    );
    for (i, (time, text)) in transcript.iter().enumerate() {
        ensure!(
            original[i]["time"] == *time && original[i]["text"] == *text,
            "ASR transcript changed"
        );
    }
    let links: i64 = db.query_row("SELECT count(*) FROM span_messages", [], |r| r.get(0))?;
    ensure!(links > 0, "Span missing explicit transcript links");
    db.execute_batch("PRAGMA foreign_keys=ON; SAVEPOINT independence; DELETE FROM notes;")?;
    let count: i64 = db.query_row("SELECT count(*) FROM utterances", [], |r| r.get(0))?;
    ensure!(
        count == transcript.len() as i64,
        "Deleting span removed transcript"
    );
    db.execute_batch("ROLLBACK TO independence; RELEASE independence;")?;
    Ok(())
}

#[when("I start and end a named span")]
fn named_span(world: &mut Desktop) -> Result<()> {
    world.click("＋ Start span")?;
    for (field, value) in [
        ("New span label", "Planning"),
        ("New span description", "Agree next steps"),
    ] {
        let reference = world.reference(field)?;
        world.command(&["set-value", &reference, value])?;
    }
    world.click("Start span")?;
    world.wait("■ End span")?;
    world.click("■ End span")?;
    world.wait("Open span Planning")?;
    Ok(())
}
#[then("the running span details are stored")]
fn named_stored(world: &mut Desktop) -> Result<()> {
    let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
    let (label, body): (String, String) =
        db.query_row("SELECT label,body FROM notes", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    ensure!(
        label == "Planning" && body == "Agree next steps",
        "Running span details lost"
    );
    Ok(())
}
#[when("I keep my draft through Settings and adjust the timeline")]
fn draft_navigation(world: &mut Desktop) -> Result<()> {
    let reference = world.reference("Annotation label")?;
    world.command(&["set-value", &reference, "Draft"])?;
    world.click("Settings")?;
    world.click("Back")?;
    world.wait("Annotation label")?;
    let reference = world.reference("Annotation label")?;
    world.command(&[
        "wait",
        "--element",
        &reference,
        "--predicate",
        "value",
        "--value",
        "Draft",
        "--timeout",
        "5000",
    ])?;
    select(world, "Voice activity chart".into())?;
    world.wait("Annotation label")?;
    Ok(())
}

fn semantic(world: &Desktop, name: &str) -> Result<()> {
    let reference = world.reference(name)?;
    world.command(&["click", &reference])?;
    Ok(())
}
#[when("I collapse and reopen the sidebar and choose an empty date")]
fn sidebar_navigation(world: &mut Desktop) -> Result<()> {
    semantic(world, "Hide sidebar")?;
    world.wait("Show sidebar")?;
    semantic(world, "Show sidebar")?;
    world.wait("Hide sidebar")?;
    semantic(world, "2026-11-10 · 0 spoken words")?;
    Ok(())
}
#[then("the selected date contains no transcript messages")]
fn empty_date(world: &mut Desktop) -> Result<()> {
    world.wait("No transcript for this day")?;
    ensure!(
        world.reference("Comment on message 1").is_err(),
        "Another day's transcript remained visible"
    );
    Ok(())
}
#[when("I reset a marked span")]
fn reset_span(world: &mut Desktop) -> Result<()> {
    semantic(world, "◇ Label span")?;
    world.wait("Reset")?;
    let reference = world.reference("Annotation note")?;
    world.command(&["set-value", &reference, "Keep my draft"])?;
    semantic(world, "Reset")?;
    let reference = world.reference("Annotation note")?;
    world.command(&[
        "wait",
        "--element",
        &reference,
        "--predicate",
        "value",
        "--value",
        "Keep my draft",
        "--timeout",
        "5000",
    ])?;
    Ok(())
}
#[then("saving the cleared span is disabled")]
fn reset_disabled(world: &mut Desktop) -> Result<()> {
    ensure!(
        world.reference("Reset").is_err(),
        "Reset remains visible without a selection"
    );
    world.wait("＋ Start span")?;
    world.wait("No messages in this span")?;
    world.wait("Included messages: 0")?;
    let button = world.named("Save annotation")?;
    let click = button["available_actions"]
        .as_array()
        .is_some_and(|xs| xs.iter().any(|x| x == "Click"));
    ensure!(
        button["enabled"] == false || !click,
        "Save is still actionable after reset"
    );
    Ok(())
}

#[when("I browse saved spans across days")]
fn span_tree(world: &mut Desktop) -> Result<()> {
    let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
    let time: i64 = db.query_row("SELECT MIN(time) FROM utterances", [], |r| r.get(0))?;
    db.execute(
        "INSERT INTO notes (start,end,label,body) VALUES (?1,?2,'Earlier span','')",
        [time - 86400000, time - 86400000 + 1000],
    )?;
    db.execute(
        "INSERT INTO notes (start,end,label,body) VALUES (?1,?2,'Recent span','')",
        [time, time + 1000],
    )?;
    semantic(world, "Hide sidebar")?;
    world.wait("Show sidebar")?;
    semantic(world, "Show sidebar")?;
    world.wait("Hide sidebar")?;
    world.wait("Open span Recent span")?;
    ensure!(
        world.reference("Open span Earlier span").is_err(),
        "Other day's span is visible"
    );
    ensure!(
        world.reference("Start recording").is_err(),
        "Record is available on a past day"
    );
    semantic(world, "2026-11-08 · 0 spoken words")?;
    world.wait("Open span Earlier span")?;
    ensure!(
        world.reference("Open span Recent span").is_err(),
        "Previous day's span remains visible"
    );
    ensure!(
        world.reference("＋ Start span").is_err(),
        "Start span available without activity"
    );
    ensure!(
        world.reference("◇ Label span").is_err(),
        "Label span available without activity"
    );
    semantic(world, "2026-11-10 · 0 spoken words")?;
    world.wait("Open whole day span")?;
    world.wait("Start recording")?;
    ensure!(
        world.reference("＋ Start span").is_err(),
        "Start span available on empty today"
    );
    ensure!(
        world.reference("◇ Label span").is_err(),
        "Label span available on empty today"
    );
    semantic(world, "Settings")?;
    world.wait("Microphone input device")?;
    world.wait("System audio output device")?;
    ensure!(
        world.reference("Start recording").is_err(),
        "Recording button is visible in Settings"
    );
    semantic(world, "Back")?;
    world.wait("Start recording")?;
    semantic(world, "Start recording")?;
    world.wait("Stop recording")?;
    world.wait("Microphone level")?;
    semantic(world, "Stop recording")?;
    world.wait("Start recording")?;
    semantic(world, "Open whole day span")?;
    world.wait("No messages in this span")?;
    ensure!(
        world.reference("Save annotation").is_err(),
        "Empty day has span save action"
    );
    Ok(())
}

#[when("I add a labeled span through the conversation popover")]
fn conversation_popover(world: &mut Desktop) -> Result<()> {
    let action = world.named("◇ Label span")?["bounds"].clone();
    let frame = world.snapshot()?["tree"]["bounds"].clone();
    let right = frame["x"].as_f64().unwrap_or(0.) + frame["width"].as_f64().unwrap_or(0.);
    ensure!(
        action["x"].as_f64().unwrap_or(0.) >= right - 224.,
        "Span action is outside right sidebar"
    );
    popup_action(world, "◇ Label span")?;
    world.wait("Annotation label")?;
    let bounds = world.named("Span form")?["bounds"].clone();
    let window = world.snapshot()?["tree"]["bounds"].clone();
    let center = bounds["x"].as_f64().unwrap_or(0.) + bounds["width"].as_f64().unwrap_or(0.) / 2.;
    let window_center =
        window["x"].as_f64().unwrap_or(0.) + window["width"].as_f64().unwrap_or(0.) / 2.;
    ensure!(
        (center - window_center).abs() < 3.,
        "Span form is not centered"
    );
    for value in ["", "Untitled span", "Untitles Span"] {
        world.set_field("Annotation label", value)?;
        let save = world.named("Save annotation")?;
        ensure!(
            save["enabled"] == false
                || !save["available_actions"]
                    .as_array()
                    .is_some_and(|xs| xs.iter().any(|x| x == "Click")),
            "Blank/default span is savable"
        );
    }
    world.set_field("Annotation label", "Draft decision")?;
    popup_action(world, "Cancel")?;
    let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
    let count: i64 = db.query_row("SELECT count(*) FROM notes", [], |r| r.get(0))?;
    ensure!(count == 0, "Cancel saved a span");
    popup_action(world, "◇ Label span")?;
    world.wait("Annotation label")?;
    let draft = world.reference("Annotation label")?;
    world.command(&[
        "wait",
        "--element",
        &draft,
        "--predicate",
        "value",
        "--value",
        "Draft decision",
        "--timeout",
        "10000",
    ])?;
    for (name, text) in [
        ("Annotation label", world.label.as_str()),
        ("Annotation note", "Keep this passage local"),
    ] {
        world.set_field(name, text)?;
    }
    popup_action(world, "Save annotation")?;
    world.wait(&format!("Open span {}", world.label))?;
    persisted(world)?;
    Ok(())
}

fn popup_action(world: &Desktop, name: &str) -> Result<()> {
    semantic(world, name)?;
    world.command(&["--headed", "focus-window", "--app", APP])?;
    Ok(())
}

#[when("I save a span after switching to the next fixture day")]
fn save_on_selected_day(world: &mut Desktop) -> Result<()> {
    let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
    db.execute("UPDATE utterances SET time=time+86400000", [])?;
    popup_action(world, "Hide sidebar")?;
    world.wait("Show sidebar")?;
    popup_action(world, "Show sidebar")?;
    world.wait("Hide sidebar")?;
    popup_action(world, "2026-11-10 · 48 spoken words")?;
    world.wait("◇ Label span")?;
    popup_action(world, "◇ Label span")?;
    world.wait("Annotation label")?;
    world.set_field("Annotation label", "Next-day decision")?;
    popup_action(world, "Save annotation")?;
    world.wait("Open span Next-day decision")?;
    let (from, to): (i64, i64) = db.query_row("SELECT start,end FROM notes", [], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    let first: i64 = db.query_row(
        "SELECT time FROM utterances ORDER BY time DESC LIMIT 1 OFFSET 1",
        [],
        |r| r.get(0),
    )?;
    let last: i64 = db.query_row("SELECT MAX(time) FROM utterances", [], |r| r.get(0))?;
    ensure!(
        from == first && to == last + 1,
        "Saved range lost its selected date or precision"
    );
    let future = world.named("2026-11-11 · 0 spoken words")?;
    ensure!(
        future["enabled"] == false
            || !future["available_actions"]
                .as_array()
                .is_some_and(|xs| xs.iter().any(|x| x == "Click")),
        "Future date remains selectable"
    );
    Ok(())
}

#[when("I browse previous months and return to today's empty transcript")]
fn previous_months(world: &mut Desktop) -> Result<()> {
    popup_action(world, "Previous month")?;
    world.wait("2026-10-14 · 0 spoken words")?;
    popup_action(world, "2026-10-14 · 0 spoken words")?;
    world.wait("No transcript for this day")?;
    ensure!(
        world.reference("↓ Back to live").is_err(),
        "Empty history shows Back to live"
    );
    popup_action(world, "Next month")?;
    popup_action(world, "2026-11-10 · 0 spoken words")?;
    world.wait("Start recording in transcript")?;
    ensure!(
        world.reference("↓ Back to live").is_err(),
        "Empty today shows Back to live"
    );
    ensure!(
        world.reference("Start recording").is_ok(),
        "Sidebar recording action is absent"
    );
    Ok(())
}
#[when("I record the real fixture audio from the empty transcript")]
fn record_real_fixture(world: &mut Desktop) -> Result<()> {
    ensure!(
        std::env::var_os("WORKLOG_AUDIO_FIXTURE").is_some(),
        "Set WORKLOG_AUDIO_FIXTURE to run this local ASR test"
    );
    popup_action(world, "2026-11-10 · 0 spoken words")?;
    popup_action(world, "Hide sidebar")?;
    world.wait("Start recording in transcript")?;
    ensure!(
        world.reference("↓ Back to live").is_err(),
        "Empty transcript shows Back to live"
    );
    popup_action(world, "Start recording in transcript")?;
    world.command(&[
        "wait",
        "--app",
        APP,
        "--text",
        "Live transcript Me:",
        "--timeout",
        "120000",
    ])?;
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("streaming-draft.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    world.command(&[
        "wait",
        "--app",
        APP,
        "--text",
        "meeting",
        "--timeout",
        "120000",
    ])?;
    world.command(&[
        "wait",
        "--app",
        APP,
        "--text",
        "Start recording",
        "--timeout",
        "60000",
    ])?;
    ensure!(
        world.reference("↓ Back to live").is_err(),
        "Already-live transcript shows Back to live"
    );
    ensure!(
        !world
            .snapshot()?
            .to_string()
            .contains("Live transcript Me:"),
        "Finalized speech retains its draft bubble"
    );
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("streaming-final.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    ensure!(
        world.reference("No transcript for this day").is_err(),
        "Empty state remains after live speech"
    );
    let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
    let count: i64 = db.query_row("SELECT count(*) FROM transcript_audio", [], |r| r.get(0))?;
    ensure!(count > 0, "No actual ASR segments were persisted");
    let content: String = db.query_row("SELECT group_concat(u.text,' ') FROM utterances u JOIN transcript_audio a ON a.utterance_id=u.id", [], |r| r.get(0))?;
    ensure!(
        content.to_lowercase().contains("meeting"),
        "Fixture audio did not reach the actual transcript"
    );
    if let Some(mut child) = world.child.take() {
        stop_test_child(&mut child);
    }
    world.launch()?;
    world.wait("meeting")?;
    Ok(())
}

#[when("I use the live conversation notes composer")]
fn live_composer(world: &mut Desktop) -> Result<()> {
    let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
    db.execute("UPDATE utterances SET time=time+86400000", [])?;
    popup_action(world, "Hide sidebar")?;
    popup_action(world, "Show sidebar")?;
    popup_action(world, "2026-11-10 · 48 spoken words")?;
    world.wait("Comment or take a note")?;
    for removed in [
        "Transcript",
        "Latest passage",
        "Reset",
        "Add span",
        "＋ Start span",
        "Comment on message 1",
        "↓ Back to live",
    ] {
        ensure!(
            world.reference(removed).is_err(),
            "Unexpected control: {removed}"
        );
    }
    let transcript = world.named("Conversation transcript")?["bounds"].clone();
    let chart = world.named("Voice activity chart")?["bounds"].clone();
    let ratio = transcript["width"].as_f64().context("Transcript width")?
        / chart["width"].as_f64().context("Chart width")?;
    ensure!(
        (0.47..0.56).contains(&ratio),
        "Conversation width is not half the main area: {ratio}"
    );
    world.wait("Minute 15:26")?;
    let (time, speaker, text): (i64, String, String) = db.query_row(
        "SELECT time,speaker,text FROM utterances ORDER BY time DESC LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let last = world.named(&format!(
        "{}, {}: {}",
        speaker,
        team_up_gpui_spike::local(time, false),
        text
    ))?["bounds"]
        .clone();
    let bottom = |b: &Value| b["y"].as_f64().unwrap_or(0.) + b["height"].as_f64().unwrap_or(0.);
    let transcript = world.named("Conversation transcript")?["bounds"].clone();
    ensure!(
        (bottom(&last) - bottom(&transcript)).abs() < 4.,
        "Conversation is not aligned to the bottom"
    );
    let x = transcript["x"].as_f64().context("Transcript x")? + 100.;
    let y = transcript["y"].as_f64().context("Transcript y")? + 100.;
    world.command(&["--headed", "hover", "--xy", &format!("{x},{y}")])?;
    world.command(&[
        "--headed",
        "mouse-wheel",
        "--x",
        &x.to_string(),
        "--y",
        &y.to_string(),
        "--dy",
        "5",
    ])?;
    world.wait("↓ Back to live")?;
    popup_action(world, "↓ Back to live")?;
    ensure!(
        world.reference("↓ Back to live").is_err(),
        "Back to live remains at the latest message"
    );
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("live.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    let tick = world.named("Minute 15:26")?["bounds"].clone();
    let x = tick["x"].as_f64().context("Tick x")? + 10.;
    let y = tick["y"].as_f64().context("Tick y")? + 8.;
    world.command(&["--headed", "hover", "--xy", &format!("{x},{y}")])?;
    world.command(&["wait", "700"])?;
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("minute-hover.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    world.set_field("Comment or take a note", "Remember to follow up tomorrow")?;
    popup_action(world, "Add comment or note")?;
    world.wait("Remember to follow up tomorrow")?;
    world.set_field("Comment or take a note", "Next topic begins here")?;
    popup_action(world, "Add comment or note")?;
    world.wait("Next topic begins here")?;
    let (notes, breaks): (i64, i64) = db.query_row(
        "SELECT count(*),sum(breakpoint) FROM timeline_entries",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        notes == 2 && breaks == 0,
        "Composer did not save comments without breakpoints"
    );
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("comments.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    popup_action(world, "Open whole day span")?;
    world.wait("Add span")?;
    ensure!(
        world.reference("Annotation label").is_err(),
        "Marking immediately opened the form"
    );
    ensure!(world.reference("Reset").is_err(), "Reset is still visible");
    popup_action(world, "Add span")?;
    world.wait("Annotation label")?;
    world.set_field("Annotation label", "Marked discussion")?;
    popup_action(world, "Save annotation")?;
    world.wait("Open span Marked discussion")?;
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("conversation.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    if let Some(mut child) = world.child.take() {
        stop_test_child(&mut child);
    }
    world.launch()?;
    world.wait("Next topic begins here")?;
    world.wait("Remember to follow up tomorrow")?;
    Ok(())
}

#[when("I use the centered timeline and create comments without recording")]
fn driver_timeline(world: &mut Desktop) -> Result<()> {
    fn pick<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
        if node["name"].as_str() == Some(name) {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| pick(child, name))
    }
    world.wait("Hide sidebar")?;
    ensure!(
        world.reference("Show sidebar").is_err(),
        "Sidebar is collapsed by default"
    );
    ensure!(
        world.reference("↓ Back to live").is_err(),
        "Live edge shows Back to live"
    );
    let layout = world.snapshot()?;
    let transcript = pick(&layout["tree"], "Conversation transcript")
        .context("Missing transcript")?["bounds"]
        .clone();
    let composer =
        pick(&layout["tree"], "Capture controls").context("Missing composer")?["bounds"].clone();
    let minimap =
        pick(&layout["tree"], "Day minimap").context("Missing minimap")?["bounds"].clone();
    let left = |b: &Value| b["x"].as_f64().unwrap_or(0.);
    let right = |b: &Value| left(b) + b["width"].as_f64().unwrap_or(0.);
    ensure!(
        left(&composer) >= left(&transcript) - 1. && right(&composer) <= right(&transcript) + 1.,
        "Composer overlaps the sidebar or exceeds the transcript column"
    );
    ensure!(
        right(&composer) < left(&minimap),
        "Composer overlaps the minimap"
    );
    let axis =
        pick(&layout["tree"], "Transcript range selector").context("Missing ruler")?["bounds"]
            .clone();
    let center = |b: &Value| b["x"].as_f64().unwrap_or(0.) + b["width"].as_f64().unwrap_or(0.) / 2.;
    ensure!(
        (center(&transcript) - center(&axis)).abs() < 2.,
        "Time scale is not centered"
    );
    let db = rusqlite::Connection::open(world.folder.join("fixture.sqlite"))?;
    for speaker in ["Me", "Them"] {
        let (time, text): (i64, String) = db.query_row(
            "SELECT time,text FROM utterances WHERE speaker=?1 ORDER BY time DESC LIMIT 1",
            [speaker],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let name = format!(
            "{}, {}: {}",
            speaker,
            team_up_gpui_spike::local(time, false),
            text
        );
        let bubble =
            pick(&layout["tree"], &name).context("Missing speech bubble")?["bounds"].clone();
        let x = bubble["x"].as_f64().context("Bubble x")?;
        let right = x + bubble["width"].as_f64().context("Bubble width")?;
        if speaker == "Me" {
            ensure!(
                (x - center(&axis) - 16.).abs() < 3.,
                "Me bubble is not anchored just right of the ruler"
            );
        } else {
            ensure!(
                (center(&axis) - right - 16.).abs() < 3.,
                "Them bubble is not anchored just left of the ruler"
            );
        }
    }
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("centered-ruler.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    let x = center(&minimap);
    let y = minimap["y"].as_f64().context("Minimap y")?
        + minimap["height"].as_f64().context("Minimap height")? / 2.;
    world.command(&["--headed", "hover", "--xy", &format!("{x},{y}")])?;
    world.wait("Timeline preview at")?;
    ensure!(
        world.reference("Breakpoint").is_err(),
        "Retired breakpoint control returned"
    );
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("minimap-lens.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    popup_action(world, "2026-11-10 · 0 spoken words")?;
    popup_action(world, "Hide sidebar")?;
    world.wait("Start recording in transcript")?;
    let controls = world.snapshot()?;
    ensure!(
        world.reference("Breakpoint").is_err(),
        "Removed breakpoint control is still visible"
    );
    let record =
        pick(&controls["tree"], "Start recording").context("Missing record")?["bounds"].clone();
    let field = pick(&controls["tree"], "Comment or take a note")
        .context("Missing composer field")?["bounds"]
        .clone();
    let composer =
        pick(&controls["tree"], "Capture controls").context("Missing composer")?["bounds"].clone();
    ensure!(
        (center(&record) - center(&composer)).abs() < 2.,
        "Record is not centered"
    );
    let y = |b: &Value| b["y"].as_f64().unwrap_or(0.);
    ensure!(
        y(&record) + record["height"].as_f64().unwrap_or(0.) <= y(&field),
        "Actions are not above the comment field"
    );
    world.set_field("Comment or take a note", "A note before recording")?;
    popup_action(world, "Add comment or note")?;
    world.wait("A note before recording")?;
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("independent-comment.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    if let Some(mut child) = world.child.take() {
        stop_test_child(&mut child);
    }
    world.launch()?;
    world.wait("A note before recording")?;
    ensure!(
        world.reference("Hide sidebar").is_ok(),
        "Sidebar is collapsed after restart"
    );
    Ok(())
}

#[when("I review the grouped capture settings")]
fn grouped_capture_settings(world: &mut Desktop) -> Result<()> {
    world.click("Settings")?;
    world.wait("Microphone input device")?;
    ensure!(
        world.reference("Hide sidebar").is_err(),
        "Settings still has a sidebar"
    );
    for name in [
        "Your voice",
        "Other speakers",
        "Computer activity",
        "Worklog’s own activity",
        "Hidden",
        "Visible",
        "Test microphone",
        "Play test sound",
        "Nemotron",
        "Whisper",
        "Parakeet",
        "Start Worklog when I log in",
        "Start recording when Worklog opens",
        "Never · record all day",
        "Word errors · lower is better",
        "11% means about 11 word errors per 100 words in the reference transcript. This is Word Error Rate (WER): words misheard, missed or added.",
        "Open ASR Leaderboard · v1.15.1 · 2026-11-10",
    ] {
        world.named(name)?;
    }
    world.click("Whisper")?;
    let path = world.folder.join("fixture.audio.json");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while team_up_gpui_spike::audio_settings::AudioSettings::load(&path).model
        != team_up_gpui_spike::local_audio::ModelChoice::Whisper
    {
        ensure!(
            std::time::Instant::now() < end,
            "Engine choice was not saved"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    world.click("Review setup")?;
    world.wait("Start using Worklog")?;
    world.wait("Open Settings")?;
    world.click("Open Settings")?;
    world.wait("Whisper")?;
    ensure!(
        world.reference("Hide sidebar").is_err(),
        "Setup returned to an unbounded Settings layout"
    );
    world.click("Back")?;
    world.wait("Conversation transcript")?;
    Ok(())
}

#[when("I manage a context session from the timeline")]
fn scoped_agent_range(world: &mut Desktop) -> Result<()> {
    world.wait("For Codex / Claude")?;
    for removed in [
        "Label range",
        "Annotation label",
        "Open whole day span",
        "Show details",
        "Show less",
    ] {
        ensure!(
            world.reference(removed).is_err(),
            "Removed feature remains visible: {removed}"
        );
    }
    let axis = world.named("Transcript range selector")?["bounds"].clone();
    let x =
        axis["x"].as_f64().context("Axis x")? + axis["width"].as_f64().context("Axis width")? / 2.;
    let y = axis["y"].as_f64().context("Axis y")?
        + axis["height"].as_f64().context("Axis height")? / 2.;
    world.command(&["--headed", "hover", "--xy", &format!("{x},{y}")])?;
    world.wait("Actions at")?;
    fn action_name(node: &Value) -> Option<String> {
        if let Some(name) = node["name"]
            .as_str()
            .filter(|name| name.starts_with("Actions at "))
        {
            return Some(name.into());
        }
        node["children"].as_array()?.iter().find_map(action_name)
    }
    let name = action_name(&world.snapshot()?["tree"]).context("Missing insertion button")?;
    popup_action(world, &name)?;
    popup_action(world, "Start context here")?;
    world.wait("Context session Live")?;
    let path = world.folder.join("fixture.sqlite");
    let manager = team_up_gpui_spike::context::Manager::open(&path)?;
    let sessions = manager.list()?;
    ensure!(
        sessions.len() == 1,
        "Opening one range created more than one session"
    );
    let id = &sessions[0].id;
    popup_action(world, "Pause context session")?;
    world.wait("Context session Paused")?;
    popup_action(world, "Resume context session")?;
    world.wait("Context session Live")?;
    let range = manager.get(id)?;
    ensure!(
        range.intervals.len() == 2 && range.intervals[0].1.is_some(),
        "Restart did not exclude paused time"
    );
    popup_action(world, "Include Activity")?;
    ensure!(
        manager.get(id)?.activity,
        "Activity permission was not saved"
    );
    let _ = manager.read(
        id,
        &Default::default(),
        chrono::Utc::now().timestamp_millis(),
    )?;
    world.wait("Last read")?;
    let prompt = manager.prompt(id)?;
    ensure!(
        prompt.contains(id) && prompt.contains("--wait 30") && !prompt.contains("--api-key"),
        "Incomplete context prompt"
    );
    popup_action(world, "Finish context session")?;
    ensure!(
        manager.get(id)?.finished_at.is_some(),
        "Session did not finish"
    );
    manager.read(
        id,
        &Default::default(),
        chrono::Utc::now().timestamp_millis(),
    )?;
    popup_action(world, "Delete context session")?;
    ensure!(manager.get(id).is_err(), "Deleted context still exists");
    Ok(())
}
#[when("I inspect repeated activity headlines and minimap hours")]
fn page_tree_and_hours(world: &mut Desktop) -> Result<()> {
    let store = team_up_gpui_spike::Store::open(&world.folder.join("fixture.sqlite"))?;
    let now = chrono::Utc::now();
    for (i, action) in ["application", "click", "accessibility"].iter().enumerate() {
        store.ingest_activity(team_up_gpui_spike::activity::ActivityPayload {
            event_id: format!("page-tree-{i}"),
            time: now.timestamp_millis() + i as i64,
            application: "Chrome".into(),
            window: "Shared page headline".into(),
            action: (*action).into(),
            metadata: serde_json::json!({"event":{"notification":"AXTitleChanged"}}),
            ..Default::default()
        })?;
    }
    popup_action(
        world,
        &format!(
            "{} · 0 spoken words",
            now.with_timezone(&chrono_tz::Europe::Berlin).date_naive()
        ),
    )?;
    world.wait("Expand page Shared page headline")?;
    ensure!(
        world.reference("Show details").is_err() && world.reference("Show less").is_err(),
        "Old expansion controls remain"
    );
    popup_action(world, "Expand page Shared page headline")?;
    world.wait("Collapse page Shared page headline")?;
    world.wait("Page title updated")?;
    world.wait("00:00")?;
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("page-tree-hours.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    Ok(())
}

#[when("I inspect utterance ranges and middle timeline marks")]
fn utterance_ranges_and_scale(world: &mut Desktop) -> Result<()> {
    use chrono::TimeZone;
    let day = chrono::Utc::now()
        .with_timezone(&chrono_tz::Europe::Berlin)
        .date_naive()
        .pred_opt()
        .context("No previous day")?;
    let start = chrono_tz::Europe::Berlin
        .from_local_datetime(
            &day.and_hms_opt(10, 30, 2)
                .context("Invalid fixture clock")?,
        )
        .single()
        .context("Ambiguous fixture clock")?
        .with_timezone(&chrono::Utc);
    let store = team_up_gpui_spike::Store::open(&world.folder.join("fixture.sqlite"))?;
    for (offset, text) in [
        (0, "A precisely timed utterance"),
        (3000, "The later utterance"),
    ] {
        store.ingest_segment(&team_up_gpui_spike::model::Segment {
            id: uuid::Uuid::new_v4(),
            source: "microphone".into(),
            start: start + chrono::Duration::seconds(offset),
            end: start + chrono::Duration::seconds(offset + 7),
            text: text.into(),
        })?;
    }
    let words: usize = store
        .utterances()?
        .iter()
        .filter(|u| {
            chrono::DateTime::from_timestamp_millis(u.time)
                .unwrap_or_default()
                .with_timezone(&chrono_tz::Europe::Berlin)
                .date_naive()
                == day
        })
        .map(|u| u.text.split_whitespace().count())
        .sum();
    popup_action(world, &format!("{day} · {words} spoken words"))?;
    world.wait("Speech time 10:30:02–10:30:09")?;
    world.wait("Hour 11:00")?;
    world.wait("10-minute mark 10:40")?;
    world.command(&[
        "screenshot",
        "--app",
        APP,
        world
            .folder
            .join("utterance-times.png")
            .to_str()
            .context("Screenshot path")?,
    ])?;
    Ok(())
}
