use super::*;
use crate::local_audio::canned::Clock;
use serde_json::json;

fn command(args: &[&str]) -> DataCommand {
    Cli::try_parse_from(std::iter::once("worklog").chain(args.iter().copied()))
        .unwrap()
        .command
        .into_data()
        .unwrap()
}
fn page(mode: &str, cursor: &str, events: Value, more: bool) -> Value {
    json!({"mode":mode,"next_cursor":cursor,"events":events,"has_more":more})
}

#[test]
fn session_follow_advances_every_cursor_and_flushes_empty_pagination_and_timeout_documents()
-> Result<()> {
    let time = Clock::default();
    let mut out = vec![];
    let mut cursors = vec![];
    let pages = [
        page("snapshot", "a", json!([{"text":"one"}]), true),
        page("updates", "b", json!([]), true),
        page("updates", "c", json!([{"text":"two"}]), false),
        page("updates", "d", json!([]), false),
        page("updates", "e", json!([]), false),
        page("updates", "f", json!([]), false),
        page("updates", "g", json!([]), false),
    ];
    let mut replies = pages.clone().into_iter();
    session_with(
        command(&["timeline", "--follow", "--duration", "1"]),
        "key",
        Format::Json,
        &mut out,
        &time,
        |id, request| {
            assert_eq!(id, "key");
            assert!(request.activity.is_none());
            cursors.push(request.cursor.clone());
            replies.next().context("Unexpected extra API request")
        },
    )?;
    assert_eq!(
        cursors,
        [
            None,
            Some("a".into()),
            Some("b".into()),
            Some("c".into()),
            Some("d".into()),
            Some("e".into()),
            Some("f".into())
        ]
    );
    assert_eq!(time.elapsed(), Duration::from_secs(1));
    let documents = String::from_utf8(out)?
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(
        documents,
        [
            pages[0].clone(),
            pages[1].clone(),
            pages[2].clone(),
            pages[6].clone()
        ]
    );
    Ok(())
}

#[test]
fn session_wait_returns_an_empty_page_with_more_data_and_reports_missing_cursors_or_network_errors()
-> Result<()> {
    let time = Clock::default();
    let mut out = vec![];
    let mut calls = 0;
    session_with(
        command(&["timeline", "--resume", "start", "--wait", "1"]),
        "key",
        Format::Json,
        &mut out,
        &time,
        |_, request| {
            calls += 1;
            assert_eq!(
                request.cursor.as_deref(),
                Some(if calls == 1 { "start" } else { "empty" })
            );
            Ok(page(
                "updates",
                if calls == 1 { "empty" } else { "more" },
                json!([]),
                calls > 1,
            ))
        },
    )?;
    assert_eq!(calls, 2);
    assert_eq!(time.elapsed(), Duration::from_millis(250));
    assert_eq!(
        serde_json::from_slice::<Value>(&out)?["next_cursor"],
        "more"
    );
    for (reply, expected) in [
        (
            Ok(json!({"events":[],"has_more":false})),
            "Context response has no cursor",
        ),
        (
            Err(anyhow::anyhow!("Connection failed")),
            "Connection failed",
        ),
    ] {
        let mut reply = Some(reply);
        let error = session_with(
            command(&["timeline", "--follow", "--duration", "1"]),
            "key",
            Format::Json,
            &mut vec![],
            &Clock::default(),
            |_, _| reply.take().unwrap(),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
    Ok(())
}

#[test]
fn session_activity_and_single_snapshot_output_keep_their_format_and_reject_owner_queries()
-> Result<()> {
    let time = Clock::default();
    let mut out = vec![];
    session_with(
        command(&["activity", "activity:42"]),
        "key",
        Format::Gcf,
        &mut out,
        &time,
        |_, request| {
            assert_eq!(request.activity.as_deref(), Some("activity:42"));
            Ok(json!({"id":"activity:42","payload":{"window":"A page"}}))
        },
    )?;
    assert_eq!(
        gcf::decode_generic(std::str::from_utf8(&out)?).map_err(anyhow::Error::msg)?["id"],
        "activity:42"
    );
    out.clear();
    session_with(
        command(&["timeline"]),
        "key",
        Format::Json,
        &mut out,
        &time,
        |_, _| Ok(page("snapshot", "next", json!([]), true)),
    )?;
    assert_eq!(
        serde_json::from_slice::<Value>(&out)?["next_cursor"],
        "next"
    );
    assert_eq!(time.elapsed(), Duration::ZERO);
    for args in [vec!["days"], vec!["timeline", "--today"]] {
        let error = session_with(
            command(&args),
            "key",
            Format::Json,
            &mut vec![],
            &time,
            |_, _| panic!("Rejected query reached the API"),
        )
        .unwrap_err();
        assert!(error.to_string().contains(if args[0] == "days" {
            "With --session"
        } else {
            "Context session defines the time intervals"
        }));
    }
    Ok(())
}

struct FaultyOutput {
    flush: bool,
}
impl Write for FaultyOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.flush {
            Ok(bytes.len())
        } else {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Output pipe closed",
            ))
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("Flush failed"))
    }
}
#[test]
fn output_preserves_document_boundaries_and_propagates_write_and_flush_errors() -> Result<()> {
    let value = json!({"words":"A sentence\nwith another line"});
    for (format, stream) in [
        (Format::Json, false),
        (Format::Json, true),
        (Format::Gcf, true),
    ] {
        let mut out = vec![];
        output(&value, format, stream, &mut out)?;
        if matches!(format, Format::Gcf) {
            assert!(out.ends_with(b"\n\n"));
            assert_eq!(
                gcf::decode_generic(std::str::from_utf8(&out)?).map_err(anyhow::Error::msg)?,
                value
            );
        } else {
            assert_eq!(serde_json::from_slice::<Value>(&out)?, value);
        }
    }
    assert!(
        output(
            &value,
            Format::Json,
            true,
            &mut FaultyOutput { flush: false }
        )
        .unwrap_err()
        .to_string()
        .contains("Output pipe closed")
    );
    assert!(
        output(&value, Format::Gcf, true, &mut FaultyOutput { flush: true })
            .unwrap_err()
            .to_string()
            .contains("Flush failed")
    );
    let error = output(&json!({"n":u64::MAX}), Format::Gcf, false, &mut vec![]).unwrap_err();
    assert!(error.to_string().contains("GCF encoding failed"));
    assert!(output(&json!({"n":u64::MAX}), Format::Json, false, &mut vec![]).is_ok());
    Ok(())
}

#[test]
fn local_scope_checks_unknown_types_missing_bounds_and_out_of_range_dates() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("scope.sqlite");
    drop(crate::Store::open(&path)?);
    let reader = Reader::open(&path)?;
    let DataCommand::Timeline(mut args) = command(&["timeline"]) else {
        unreachable!()
    };
    args.query.kinds = vec!["unknown".into()];
    assert!(
        scope(args.query, &reader)
            .unwrap_err()
            .to_string()
            .contains("Unknown kind")
    );
    let DataCommand::Timeline(mut args) = command(&["timeline"]) else {
        unreachable!()
    };
    args.query.from = Some(DateTime::parse_from_rfc3339("2026-11-12T00:00:00Z")?);
    assert_eq!(
        scope(args.query, &reader).unwrap_err().to_string(),
        "Missing --to"
    );
    assert!(day_range(NaiveDate::MAX).is_err());
    let (from, to) = day_range(NaiveDate::from_ymd_opt(2026, 3, 29).unwrap())?;
    assert_eq!(to - from, 23 * 3_600_000);
    let (from, to) = day_range(NaiveDate::from_ymd_opt(2026, 10, 25).unwrap())?;
    assert_eq!(to - from, 25 * 3_600_000);
    Ok(())
}

#[test]
fn local_watch_timeout_emits_a_resume_cursor_and_stops_on_output_failure() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("watch.sqlite");
    drop(crate::Store::open(&path)?);
    let reader = Reader::open(&path)?;
    let scope = Scope {
        from: 0,
        to: 10000,
        kinds: vec!["transcript".into()],
        after: None,
    };
    let page = reader.snapshot(scope, 200)?;
    let mut out = vec![];
    watch(
        &reader,
        page.next_cursor.clone(),
        200,
        false,
        Some(0),
        Format::Json,
        &mut out,
    )?;
    let result: Value = serde_json::from_slice(&out)?;
    assert_eq!(result["events"], json!([]));
    assert!(result["next_cursor"].is_string());
    let error = watch(
        &reader,
        page.next_cursor,
        200,
        true,
        Some(0),
        Format::Gcf,
        &mut FaultyOutput { flush: false },
    )
    .unwrap_err();
    assert!(error.to_string().contains("Output pipe closed"));
    assert!(
        watch(
            &reader,
            "invalid".into(),
            200,
            false,
            Some(0),
            Format::Json,
            &mut vec![]
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn no_command_leaves_desktop_startup_to_the_caller() -> Result<()> {
    assert!(!run([OsString::from("worklog")])?);
    Ok(())
}

#[test]
fn parsed_resume_commands_cannot_override_the_cursor_scope_or_wait_without_a_cursor() {
    for flags in [
        vec!["--date", "2026-11-12"],
        vec!["--today"],
        vec![
            "--from",
            "2026-11-12T00:00:00Z",
            "--to",
            "2026-11-13T00:00:00Z",
        ],
        vec!["--range", "span:1"],
        vec!["--after", "message:1"],
        vec!["--after-breakpoint", "entry:1"],
        vec!["--include", "transcript"],
        vec![
            "--include",
            "transcript,activity,note,breakpoint,span,comment",
        ],
    ] {
        let error = Cli::try_parse_from(
            ["worklog", "timeline", "--resume", "cursor"]
                .into_iter()
                .chain(flags.iter().copied()),
        )
        .err()
        .unwrap_or_else(|| panic!("Resume accepted a second scope: {flags:?}"));
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::ArgumentConflict,
            "{flags:?}: {error}"
        );
    }
    let error = Cli::try_parse_from(["worklog", "timeline", "--wait", "1"])
        .err()
        .unwrap_or_else(|| panic!("A wait without a cursor was accepted"));
    assert_eq!(
        error.kind(),
        clap::error::ErrorKind::MissingRequiredArgument
    );
    for args in [
        vec!["timeline"],
        vec!["timeline", "--follow"],
        vec!["timeline", "--resume", "cursor"],
        vec!["timeline", "--resume", "cursor", "--wait", "1"],
        vec![
            "timeline",
            "--resume",
            "cursor",
            "--follow",
            "--duration",
            "1",
        ],
    ] {
        let DataCommand::Timeline(args) = command(&args) else {
            panic!("Expected parsed timeline command")
        };
        assert!(args.wait.is_none() || args.resume.is_some());
        assert!(!args.follow || args.wait.is_none());
    }
}
