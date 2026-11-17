use super::*;
use std::sync::Arc;

#[test]
fn callback_timestamps_before_and_after_the_reference_epoch_keep_their_sign() {
    let reference = Reference::default();
    assert_eq!(reference.position(reference.epoch), 0);
    assert_eq!(
        reference.position(reference.epoch + Duration::from_secs(1)),
        RATE as i64
    );
    assert_eq!(
        reference.position(reference.epoch - Duration::from_secs(1)),
        -(RATE as i64)
    );
}

#[test]
fn a_late_render_callback_wakes_the_waiting_microphone_and_a_missing_one_is_bounded() -> Result<()>
{
    let reference = Arc::new(Reference::default());
    reference.push(0, vec![0.25; FRAME])?;
    let render = reference.clone();
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5));
        render.push(FRAME as i64, vec![0.5; FRAME])
    });
    let frame = reference.frame(FRAME as i64)?;
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Render worker panicked"))??;
    assert_eq!(frame, [0.5; FRAME]);
    let started = Instant::now();
    assert_eq!(reference.frame((2 * FRAME) as i64)?, [0.; FRAME]);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "A missing render callback blocked microphone processing"
    );
    Ok(())
}

#[test]
fn a_real_device_time_gap_starts_a_clean_filter_without_replaying_old_pending_audio() -> Result<()>
{
    let reference = Reference::default();
    let mut cleaner = Cleaner::default();
    assert!(cleaner.push(0, &[0.25; FRAME / 2], &reference)?.is_empty());
    let mut input = [0.; FRAME];
    input[30] = 0.5;
    let mut output = cleaner.push((RATE * 4) as i64, &input, &reference)?;
    output.extend(cleaner.finish(&reference)?);
    assert_eq!(output.len(), FRAME + 128);
    assert!((output[158] - 0.5).abs() < 0.01);
    assert!(output[..128].iter().all(|sample| sample.abs() < 0.01));
    Ok(())
}

#[test]
fn a_poisoned_reference_is_an_error_instead_of_silently_disabling_echo_cancellation() {
    let reference = Arc::new(Reference::default());
    let other = reference.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = other.history.lock().unwrap();
            panic!("Simulated failed render callback");
        })
        .join()
        .is_err()
    );
    assert!(
        reference
            .push(0, vec![0.; FRAME])
            .unwrap_err()
            .to_string()
            .contains("reference lock")
    );
    assert!(
        reference
            .frame(0)
            .unwrap_err()
            .to_string()
            .contains("reference lock")
    );
}

struct Preempted {
    now: std::cell::Cell<Instant>,
}
impl crate::time_source::TimeSource for Preempted {
    fn now(&self) -> Instant {
        let now = self.now.get();
        self.now.set(now + Duration::from_millis(40));
        now
    }
    fn sleep(&self, _: Duration) {
        panic!("No sleep expected after deadline");
    }
}
#[test]
fn scheduling_delay_cannot_extend_the_echo_reference_deadline() -> Result<()> {
    let reference = Reference::default();
    reference.push(0, vec![0.25; FRAME / 2])?;
    let epoch = Instant::now();
    reference.history.lock().unwrap().last = Some(epoch);
    let time = Preempted {
        now: std::cell::Cell::new(epoch),
    };
    let frame = reference.frame_with_time(0, &time)?;
    assert_eq!(&frame[..FRAME / 2], &[0.25; FRAME / 2]);
    assert_eq!(&frame[FRAME / 2..], &[0.; FRAME / 2]);
    assert_eq!(time.now.get(), epoch + Duration::from_millis(120));
    Ok(())
}

#[test]
fn poisoning_the_reference_while_a_frame_waits_reports_the_wait_failure() -> Result<()> {
    use std::sync::{Mutex, mpsc};
    struct WaitingClock {
        epoch: Instant,
        start: Mutex<Option<mpsc::Sender<()>>>,
    }
    impl crate::time_source::TimeSource for WaitingClock {
        fn now(&self) -> Instant {
            if let Some(start) = self.start.lock().unwrap().take() {
                start.send(()).unwrap();
            }
            self.epoch
        }
        fn sleep(&self, _: Duration) {
            panic!("The reference uses its condition variable");
        }
    }
    struct Wake(Arc<Reference>);
    impl Drop for Wake {
        fn drop(&mut self) {
            self.0.changed.notify_all();
        }
    }
    let reference = Arc::new(Reference::default());
    reference.push(0, vec![0.25; FRAME])?;
    let (tx, rx) = mpsc::channel();
    let epoch = Instant::now();
    reference.history.lock().unwrap().last = Some(epoch);
    let render = reference.clone();
    let worker = std::thread::spawn(move || {
        rx.recv().unwrap();
        let _held = render.history.lock().unwrap();
        let _wake = Wake(render.clone());
        panic!("Canned render failure while the microphone waits");
    });
    let result = reference.frame_with_time(
        FRAME as i64,
        &WaitingClock {
            epoch,
            start: Mutex::new(Some(tx)),
        },
    );
    assert!(worker.join().is_err());
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Echo reference wait failed")
    );
    Ok(())
}
