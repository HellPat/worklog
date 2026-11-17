//! Headless process contracts; shared with the Cucumber runner.
#[path = "support/sensor_scenarios.rs"]
mod checks;

#[test]
fn native_activity_startup_failure_exits_with_a_diagnosis_without_capture() -> anyhow::Result<()> {
    checks::native_activity_startup_failure_exits_with_a_diagnosis_without_capture()
}

#[test]
fn supervision_replaces_an_unresponsive_sensor_without_interrupting_its_peer() -> anyhow::Result<()>
{
    checks::supervision_replaces_an_unresponsive_sensor_without_interrupting_its_peer()
}

#[test]
fn supervision_recovers_from_unwritable_configuration_without_losing_settings() -> anyhow::Result<()>
{
    checks::supervision_recovers_from_unwritable_configuration_without_losing_settings()
}

#[test]
fn supervision_adopts_late_sensors_configures_them_and_recovers_their_crash() -> anyhow::Result<()>
{
    checks::supervision_adopts_late_sensors_configures_them_and_recovers_their_crash()
}

#[test]
fn supervision_reuses_independent_storage_and_shutdown_waits_for_it() -> anyhow::Result<()> {
    checks::supervision_reuses_independent_storage_and_shutdown_waits_for_it()
}

#[test]
fn bootstrap_and_rejected_rpcs_keep_services_usable() -> anyhow::Result<()> {
    checks::bootstrap_and_unknown_rpc_requests_preserve_running_services()
}

#[test]
fn storage_shutdown_acknowledgement_is_flushed_before_exit() -> anyhow::Result<()> {
    checks::storage_shutdown_acknowledgement_is_flushed_before_exit()
}

#[test]
fn independent_sensors_restart_without_stopping_the_other_and_shutdown_drains() -> anyhow::Result<()>
{
    checks::independent_sensors_restart_without_stopping_the_other_and_shutdown_drains()
}

#[test]
fn outbox_survives_missing_storage_and_lost_ack_does_not_duplicate_comments() -> anyhow::Result<()>
{
    checks::outbox_survives_missing_storage_and_lost_ack_does_not_duplicate_comments()
}

#[test]
fn committed_cursor_feed_and_live_snapshots_have_separate_delivery_rules() -> anyhow::Result<()> {
    checks::committed_cursor_feed_and_live_snapshots_have_separate_delivery_rules()
}

#[test]
fn raw_activity_is_lossless_but_the_gui_projection_is_small() -> anyhow::Result<()> {
    checks::raw_activity_is_lossless_but_the_gui_projection_is_small()
}

#[test]
fn protocol_rejects_truncated_or_oversized_frames_and_retains_unicode() -> anyhow::Result<()> {
    checks::protocol_rejects_truncated_or_oversized_frames_and_retains_unicode()
}

#[test]
fn storage_crash_recovers_while_both_sensor_pids_stay_the_same() -> anyhow::Result<()> {
    checks::storage_crash_recovers_while_both_sensor_pids_stay_the_same()
}

#[test]
fn gui_adapter_is_nonblocking_defaults_to_both_and_can_reconnect_to_running_sensors()
-> anyhow::Result<()> {
    checks::gui_adapter_is_nonblocking_defaults_to_both_and_can_reconnect_to_running_sensors()
}

#[test]
#[ignore = "uses installed local speech models; no windows or audio devices"]
fn real_fixture_crosses_sensor_process_storage_and_gui_subscription() -> anyhow::Result<()> {
    checks::real_fixture_crosses_sensor_process_storage_and_gui_subscription()
}

#[test]
fn restarted_orchestrator_adopts_existing_sensors() -> anyhow::Result<()> {
    checks::restarted_orchestrator_adopts_existing_sensors()
}
#[test]
fn paused_gui_does_not_block_durable_publishing() -> anyhow::Result<()> {
    checks::paused_gui_does_not_block_durable_publishing()
}

#[test]
fn standalone_sensor_publishes_to_configured_endpoints() -> anyhow::Result<()> {
    checks::standalone_sensor_publishes_to_configured_endpoints()
}

#[test]
fn adopted_storage_crash_recovers_without_replacing_active_sensors() -> anyhow::Result<()> {
    checks::adopted_storage_crash_recovers_without_replacing_active_sensors()
}
#[test]
fn shutdown_finishes_when_owned_or_adopted_storage_has_already_failed() -> anyhow::Result<()> {
    checks::shutdown_finishes_when_owned_or_adopted_storage_has_already_failed()
}

#[test]
fn shutdown_retries_a_temporary_storage_rejection_before_exiting() -> anyhow::Result<()> {
    checks::shutdown_retries_a_temporary_storage_rejection_before_exiting()
}
