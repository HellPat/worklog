//! Runtime launcher contracts. Child processes use an isolated HOME and fake
//! engine executable; no model is loaded and no capture device is opened.
use super::*;
use std::os::unix::fs::PermissionsExt;
const CASE: &str = "WORKLOG_RUNTIME_LAUNCH_CASE";
fn run_child_case(mode: &str, root: &Path) -> Result<()> {
    assert!(Runtime::start_with_model(ModelChoice::Whisper).is_err());
    if mode == "missing-home" {
        assert!(Runtime::start().is_err());
        return Ok(());
    }
    let base = PathBuf::from(std::env::var("HOME")?).join("Library/Application Support/team-up");
    std::fs::create_dir_all(base.join("models"))?;
    for model in [ModelChoice::Nemotron, ModelChoice::Parakeet] {
        std::fs::write(base.join("models").join(model.model_file()), [])?;
    }
    let version = if mode == "fallback" {
        "nemo-speech-0.3.0-macos-aarch64-metal"
    } else {
        "nemo-speech-0.3.0-worklog1-macos-aarch64-metal"
    };
    let executable = base.join("runtime").join(version).join("bin/nemo-speech");
    std::fs::create_dir_all(executable.parent().context("Missing binary parent")?)?;
    let script = b"#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$WORKLOG_RUNTIME_ARGS\"\necho fixture-runtime-started >&2\nexec /bin/cat > /dev/null\n";
    std::fs::write(&executable, script)?;
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755))?;
    if mode == "override" {
        let override_path =
            PathBuf::from(std::env::var_os("WORKLOG_SPEECH_RUNTIME").context("Missing override")?);
        std::fs::copy(&executable, &override_path)?;
        std::fs::set_permissions(override_path, std::fs::Permissions::from_mode(0o755))?;
    }
    if mode == "missing-runtime" {
        let result = Runtime::start();
        assert!(result.is_err());
        assert!(
            result
                .err()
                .is_some_and(|e| format!("{e:#}").contains("Could not start the installed"))
        );
        return Ok(());
    }
    if mode == "missing-model" {
        std::fs::remove_file(base.join("models").join(ModelChoice::Nemotron.model_file()))?;
        assert!(Runtime::start().is_err());
        return Ok(());
    }
    if mode == "invalid-log-directory" {
        let logs = root.join("not-a-directory");
        std::fs::write(&logs, b"existing file")?;
        assert!(Runtime::start_with_model_logged(ModelChoice::Nemotron, Some(&logs)).is_err());
        return Ok(());
    }
    let logs = root.join("logs");
    if mode == "override" {
        std::fs::create_dir_all(&logs)?;
        std::fs::write(logs.join("speech-runtime.log"), vec![b'x'; 1024 * 1024 + 1])?;
    }
    let mut runtime = match mode {
        "corrected" => Runtime::start()?,
        "fallback" => Runtime::start_with_model(ModelChoice::Parakeet)?,
        "override" => Runtime::start_with_model_logged(ModelChoice::Nemotron, Some(&logs))?,
        _ => anyhow::bail!("Unknown runtime test case"),
    };
    let args = root.join("arguments");
    // Allow cold process startup during instrumented and mutation builds.
    let until = Instant::now() + Duration::from_secs(15);
    while !std::fs::read_to_string(&args).is_ok_and(|text| text.ends_with("6\n"))
        || (mode == "override"
            && !std::fs::read_to_string(logs.join("speech-runtime.log"))
                .is_ok_and(|text| text.contains("fixture-runtime-started")))
    {
        anyhow::ensure!(
            runtime.child.try_wait()?.is_none(),
            "Fixture runtime exited before receiving arguments"
        );
        anyhow::ensure!(Instant::now() < until, "Fixture runtime launch timed out");
        thread::sleep(Duration::from_millis(5));
    }
    let arguments = std::fs::read_to_string(args)?;
    assert!(arguments.contains("serve\n--host\n127.0.0.1\n--port\n"));
    assert!(arguments.contains(runtime.model.model_file()));
    assert!(arguments.contains("--no-ui\n--threads\n6"));
    assert!(runtime.port > 0);
    let pid = runtime.child.id();
    drop(runtime);
    assert!(
        !Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success(),
        "Runtime child was not reaped"
    );
    if mode == "override" {
        assert_eq!(
            std::fs::metadata(logs.join("speech-runtime.previous.log"))?.len(),
            1024 * 1024 + 1
        );
        assert!(
            std::fs::read_to_string(logs.join("speech-runtime.log"))?
                .contains("fixture-runtime-started")
        );
    }
    Ok(())
}
#[test]
fn process_launcher_uses_selected_runtime_and_reaps_its_child() -> Result<()> {
    if let Ok(mode) = std::env::var(CASE) {
        let root = PathBuf::from(
            std::env::var_os("WORKLOG_RUNTIME_FIXTURE").context("Missing runtime fixture")?,
        );
        return run_child_case(&mode, &root);
    }
    let module = module_path!()
        .split_once("::")
        .context("Missing test module")?
        .1;
    let name = format!("{module}::process_launcher_uses_selected_runtime_and_reaps_its_child");
    for mode in [
        "corrected",
        "fallback",
        "override",
        "missing-runtime",
        "missing-model",
        "missing-home",
        "invalid-log-directory",
    ] {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let mut command = Command::new(std::env::current_exe()?);
        command
            .args(["--exact", &name, "--nocapture"])
            .env(CASE, mode)
            .env("WORKLOG_RUNTIME_FIXTURE", root)
            .env("WORKLOG_RUNTIME_ARGS", root.join("arguments"))
            .env("HOME", root.join("home"))
            .env_remove("WORKLOG_SPEECH_RUNTIME");
        if mode == "override" {
            command.env("WORKLOG_SPEECH_RUNTIME", root.join("override-runtime"));
        }
        if mode == "missing-runtime" {
            command.env("WORKLOG_SPEECH_RUNTIME", root.join("does-not-exist"));
        }
        if mode == "missing-home" {
            command.env_remove("HOME");
        }
        let output = command.output()?;
        anyhow::ensure!(
            output.status.success(),
            "Runtime case {mode}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}
