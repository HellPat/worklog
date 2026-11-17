Feature: Bundled vertical slices run independently of the GUI
  Scenario: Native activity setup failures report their cause before any capture starts
    When native activity starts without its required HOME directory
  Scenario: An unresponsive sensor is replaced while the other keeps running
    When a sensor process stops answering heartbeat requests
  Scenario: A sensor retries a failed configuration write with the latest settings
    When a sensor configuration cannot be written and is repaired
  Scenario: A late standalone sensor is adopted, configured, and recovered after a crash
    When a sensor is started independently after the host and later crashes
  Scenario: Existing storage is reused and stopped during host shutdown
    When the host starts with an independent storage process then closes
  Scenario: A failed sensor recovers without restarting the other sensor
    When a sensor crashes and restarts independently
  Scenario: Durable events survive an unavailable store and ambiguous acknowledgements
    When queued events are replayed after storage becomes available
  Scenario: Storage acknowledges shutdown before its process exits
    When storage is repeatedly stopped and restarted
  Scenario: Live state is replaceable and persisted state has a resumable cursor
    When live and durable events use their separate delivery rules
  Scenario: The complete OS payload survives a small GUI projection
    When activity details are loaded from the lossless store
  Scenario: Storage can restart while sensors keep running
    When the storage process crashes during capture
  Scenario: GUI commands and subscriptions remain nonblocking
    When the GUI adapter selects stops and reconnects sensors
  Scenario: Protocol framing preserves Unicode and rejects incomplete messages
    When protocol messages cross the framing boundary
  Scenario: Restarted orchestration adopts running sensors
    When the orchestrator restarts while sensors are running
  Scenario: A paused GUI never blocks capture or durable publishing
    When the GUI stops consuming events temporarily
  Scenario: A standalone sensor can publish to another compatible endpoint
    When a standalone sensor uses explicitly configured destinations
  Scenario: Independently started storage is replaced after a crash without replacing sensors
    When adopted storage crashes while both sensors are running
  Scenario: Closing finishes when storage has already failed
    When owned or adopted storage fails just before host shutdown

  Scenario: Closing retries a temporary storage rejection
    When storage temporarily rejects the shutdown request
