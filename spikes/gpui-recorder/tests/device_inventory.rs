//! Read-only macOS checks: enumerate devices and inspect status, never open a
//! capture/playback stream, register a login item, or request a permission.
use anyhow::Result;
use team_up_gpui_spike::{audio_settings, local_audio, setup, startup};

#[test]
fn native_probe_entry_points_reject_an_unavailable_device_without_opening_streams() -> Result<()> {
    let selected = format!("Unavailable Worklog test device {}", uuid::Uuid::new_v4());
    let mut test = team_up_gpui_spike::device_test::Tests::default();
    test.start(false, selected.clone());
    let mut permissions = setup::Permissions::default();
    permissions.check_system_audio(selected);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while (test.busy() || permissions.system_audio == setup::AudioCheck::Checking)
        && std::time::Instant::now() < deadline
    {
        test.poll();
        permissions.poll(false);
        std::thread::yield_now();
    }
    assert!(
        matches!(test.state, team_up_gpui_spike::device_test::State::Failed(ref error) if error.contains("unavailable"))
    );
    assert!(
        matches!(permissions.system_audio, setup::AudioCheck::Failed(ref error) if error.contains("unavailable"))
    );
    Ok(())
}

#[test]
fn settings_inventory_has_a_stable_default_and_unique_sorted_device_names() -> Result<()> {
    for output in [false, true] {
        let names = audio_settings::devices(output)?;
        assert_eq!(
            names.first().map(String::as_str),
            Some(audio_settings::SYSTEM_DEFAULT)
        );
        assert!(names[1..].windows(2).all(|pair| pair[0] < pair[1]));
        assert!(names.iter().all(|name| !name.trim().is_empty()));
        // The shared recorder discovery must also tolerate a Mac with no
        // connected devices. Device lists can legitimately change between calls.
        assert!(
            local_audio::devices(output)
                .iter()
                .all(|name| !name.trim().is_empty())
        );
    }
    Ok(())
}

#[test]
fn native_status_reads_are_valid_without_changing_system_configuration() {
    assert_ne!(setup::microphone_status(), setup::Access::Unknown);
    assert!((0..=3).contains(&startup::login_status()));
    let idle = startup::idle_seconds();
    assert!(idle.is_finite() && idle >= 0.);
}
