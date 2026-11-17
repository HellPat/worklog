use super::*;
#[test]
fn poisoned_disk_state_is_reported_and_dropping_a_packet_never_panics() -> Result<()> {
    let spool = Spool::new(0);
    let packet = spool.push(vec![1; 16])?;
    assert!(
        std::panic::catch_unwind(|| {
            let _held = spool.disk.lock().unwrap();
            panic!("Canned disk worker panic");
        })
        .is_err()
    );
    assert!(
        packet
            .read()
            .unwrap_err()
            .to_string()
            .contains("Audio backlog lock failed")
    );
    assert!(spool.push(vec![2; 16]).is_err());
    assert_eq!(spool.memory.load(Ordering::Relaxed), 0);
    Ok(())
}
