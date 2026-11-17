//! Headless Cucumber contracts: never opens a window or captures a device.
#[allow(dead_code)]
#[path = "support/sensor_scenarios.rs"]
mod checks;
use anyhow::Result;
use cucumber::{World, when};
#[derive(Debug, Default, World)]
struct Sensors;
#[when("native activity starts without its required HOME directory")]
fn native_activity_failure(_: &mut Sensors) -> Result<()> {
    checks::native_activity_startup_failure_exits_with_a_diagnosis_without_capture()
}
#[when("a sensor process stops answering heartbeat requests")]
fn hung_sensor(_: &mut Sensors) -> Result<()> {
    checks::supervision_replaces_an_unresponsive_sensor_without_interrupting_its_peer()
}
#[when("a sensor configuration cannot be written and is repaired")]
fn config_recovery(_: &mut Sensors) -> Result<()> {
    checks::supervision_recovers_from_unwritable_configuration_without_losing_settings()
}
#[when("a sensor is started independently after the host and later crashes")]
fn late_adoption(_: &mut Sensors) -> Result<()> {
    checks::supervision_adopts_late_sensors_configures_them_and_recovers_their_crash()
}
#[when("the host starts with an independent storage process then closes")]
fn reused_storage(_: &mut Sensors) -> Result<()> {
    checks::supervision_reuses_independent_storage_and_shutdown_waits_for_it()
}
#[when("a sensor crashes and restarts independently")]
fn isolation(_: &mut Sensors) -> Result<()> {
    checks::independent_sensors_restart_without_stopping_the_other_and_shutdown_drains()
}
#[when("queued events are replayed after storage becomes available")]
fn replay(_: &mut Sensors) -> Result<()> {
    checks::outbox_survives_missing_storage_and_lost_ack_does_not_duplicate_comments()
}
#[when("storage is repeatedly stopped and restarted")]
fn shutdown_ack(_: &mut Sensors) -> Result<()> {
    checks::storage_shutdown_acknowledgement_is_flushed_before_exit()
}
#[when("live and durable events use their separate delivery rules")]
fn streams(_: &mut Sensors) -> Result<()> {
    checks::committed_cursor_feed_and_live_snapshots_have_separate_delivery_rules()
}
#[when("activity details are loaded from the lossless store")]
fn projection(_: &mut Sensors) -> Result<()> {
    checks::raw_activity_is_lossless_but_the_gui_projection_is_small()
}
#[when("the storage process crashes during capture")]
fn storage(_: &mut Sensors) -> Result<()> {
    checks::storage_crash_recovers_while_both_sensor_pids_stay_the_same()
}
#[when("the GUI adapter selects stops and reconnects sensors")]
fn gui(_: &mut Sensors) -> Result<()> {
    checks::gui_adapter_is_nonblocking_defaults_to_both_and_can_reconnect_to_running_sensors()
}
#[when("protocol messages cross the framing boundary")]
fn framing(_: &mut Sensors) -> Result<()> {
    checks::protocol_rejects_truncated_or_oversized_frames_and_retains_unicode()
}
fn main() -> Result<()> {
    tokio::runtime::Runtime::new()?.block_on(
        Sensors::cucumber()
            .max_concurrent_scenarios(1)
            .fail_on_skipped()
            .run_and_exit(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("contracts/sensors.feature"),
            ),
    );
    Ok(())
}

#[when("the orchestrator restarts while sensors are running")]
fn adoption(_: &mut Sensors) -> Result<()> {
    checks::restarted_orchestrator_adopts_existing_sensors()
}
#[when("the GUI stops consuming events temporarily")]
fn backpressure(_: &mut Sensors) -> Result<()> {
    checks::paused_gui_does_not_block_durable_publishing()
}

#[when("a standalone sensor uses explicitly configured destinations")]
fn destination(_: &mut Sensors) -> Result<()> {
    checks::standalone_sensor_publishes_to_configured_endpoints()
}

#[when("adopted storage crashes while both sensors are running")]
fn adopted_storage_recovery(_: &mut Sensors) -> Result<()> {
    checks::adopted_storage_crash_recovers_without_replacing_active_sensors()
}
#[when("owned or adopted storage fails just before host shutdown")]
fn failed_storage_shutdown(_: &mut Sensors) -> Result<()> {
    checks::shutdown_finishes_when_owned_or_adopted_storage_has_already_failed()
}

#[when("storage temporarily rejects the shutdown request")]
fn shutdown_retry(_: &mut Sensors) -> Result<()> {
    checks::shutdown_retries_a_temporary_storage_rejection_before_exiting()
}
