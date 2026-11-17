use super::*;
use std::{cell::Cell, io, os::unix::process::ExitStatusExt, rc::Rc};

struct Process {
    exited: Option<i32>,
    poll_error: bool,
    wait_error: bool,
    polls: Rc<Cell<usize>>,
    waits: Rc<Cell<usize>>,
}
impl ShutdownProcess for Process {
    fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        self.polls.set(self.polls.get() + 1);
        if self.poll_error {
            return Err(io::Error::other("Canned child wait failure"));
        }
        Ok(self.exited.map(std::process::ExitStatus::from_raw))
    }
    fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        self.waits.set(self.waits.get() + 1);
        if self.wait_error {
            return Err(io::Error::other("Canned reap failure"));
        }
        Ok(std::process::ExitStatus::from_raw(0))
    }
}
fn process(exited: Option<i32>) -> Process {
    Process {
        exited,
        poll_error: false,
        wait_error: false,
        polls: Rc::default(),
        waits: Rc::default(),
    }
}
#[test]
fn an_already_exited_owned_store_finishes_without_sending_shutdown_or_waiting_again() -> Result<()>
{
    for status in [0, 256] {
        let child = process(Some(status));
        let polls = child.polls.clone();
        let waits = child.waits.clone();
        let mut storage = Some(child);
        assert!(storage_shutdown_finished(
            &mut storage,
            || anyhow::bail!("An exited store must not receive RPC"),
            || panic!("Must not probe an owned store")
        )?);
        assert_eq!(polls.get(), 1);
        assert_eq!(waits.get(), 0);
        assert!(storage.is_some());
    }
    Ok(())
}
#[test]
fn acknowledging_owned_storage_is_reaped_and_released_even_if_wait_reports_an_error() -> Result<()>
{
    for wait_error in [false, true] {
        let mut child = process(None);
        child.wait_error = wait_error;
        let polls = child.polls.clone();
        let waits = child.waits.clone();
        let mut storage = Some(child);
        let requests = Cell::new(0);
        assert!(storage_shutdown_finished(
            &mut storage,
            || {
                requests.set(requests.get() + 1);
                Ok(())
            },
            || panic!("Acknowleged store must not be probed")
        )?);
        assert_eq!(requests.get(), 1);
        assert_eq!(polls.get(), 1);
        assert_eq!(waits.get(), 1);
        assert!(storage.is_none());
    }
    Ok(())
}
#[test]
fn a_running_owned_store_retains_its_handle_until_shutdown_is_acknowledged() -> Result<()> {
    let child = process(None);
    let waits = child.waits.clone();
    let mut storage = Some(child);
    assert!(!storage_shutdown_finished(
        &mut storage,
        || anyhow::bail!("Still draining"),
        || panic!("A missing socket does not prove an owned process has exited")
    )?);
    assert!(storage.is_some());
    assert_eq!(waits.get(), 0);
    assert!(storage_shutdown_finished(
        &mut storage,
        || Ok(()),
        || panic!("Already acknowledged")
    )?);
    assert!(storage.is_none());
    assert_eq!(waits.get(), 1);
    Ok(())
}
#[test]
fn adopted_storage_retries_while_reachable_and_finishes_after_acknowledgement_or_disappearance()
-> Result<()> {
    for acknowledged in [false, true] {
        for reachable in [false, true] {
            let mut storage: Option<Process> = None;
            let probes = Cell::new(0);
            let finished = storage_shutdown_finished(
                &mut storage,
                || {
                    if acknowledged {
                        Ok(())
                    } else {
                        anyhow::bail!("RPC failed")
                    }
                },
                || {
                    probes.set(probes.get() + 1);
                    reachable
                },
            )?;
            assert_eq!(finished, acknowledged || !reachable);
            assert_eq!(probes.get(), usize::from(!acknowledged));
            assert!(storage.is_none());
        }
    }
    Ok(())
}
#[test]
fn child_wait_errors_are_reported_before_attempting_an_rpc_or_discarding_the_handle() {
    let mut child = process(None);
    child.poll_error = true;
    let waits = child.waits.clone();
    let mut storage = Some(child);
    let error = storage_shutdown_finished(
        &mut storage,
        || panic!("Must report the process error first"),
        || panic!("Must not probe an owned store"),
    )
    .unwrap_err();
    assert!(error.to_string().contains("Canned child wait failure"));
    assert!(storage.is_some());
    assert_eq!(waits.get(), 0);
}

#[test]
fn an_adopted_sensor_disconnect_preserves_the_cause_and_recovers_only_if_still_requested() {
    for (desired, phase) in [(true, Phase::Recovering), (false, Phase::Stopped)] {
        let error = "Private sensor connection disappeared 🐝".to_owned();
        assert_eq!(
            disconnected_status(desired, error.clone()),
            Status {
                phase,
                error: Some(error),
                pid: None,
                generation: 0,
            }
        );
    }
}
