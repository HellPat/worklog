Feature: Worklog's visible controls and persisted user journeys
  Scenario Outline: An interruption is shown during the longer passage
    Given an idle Worklog window
    And the system theme is <theme>
    When a short reply interrupts a longer utterance
    Then the reply sits beside the longer speech with two speaker timing marks
    Examples:
      | theme |
      | light |
      | dark  |
  Scenario: Clicking yesterday loads its saved speech and activity
    Given an idle Worklog window
    And yesterday and today have saved speech and activity
    When I select yesterday in the calendar
    Then only yesterday's saved speech and activity are loaded
    And the capture control is absent

  Scenario: Compact timeline icons keep both minimaps usable
    Given an idle Worklog window
    Then the minimap rail uses compact icon controls
    When I switch to the Activity timeline
    Then both timeline minimaps remain visible
    When I switch to the Talk timeline
    Then both timeline minimaps remain visible
  Scenario: Inspecting activity exports the complete private journey to the editor
    Given an idle Worklog window
    Then no activity inspection is available
    When Chrome sends several actions on two pages
    And I switch to the Activity timeline
    And I inspect computer activity
    Then the configured system receives editor
    And the editor receives the full private activity journey

  Scenario: Failed editor launches can be retried from the same activity
    Given an idle Worklog window
    When Chrome sends several actions on two pages
    And the next system effect fails
    And I switch to the Activity timeline
    And I inspect computer activity
    Then the system failure is reported
    When I switch to the Activity timeline
    And I inspect computer activity
    Then the system failure is cleared
    And the editor receives the full private activity journey

  Scenario Outline: Both live speakers remain readable in the conversation and lens
    Given an idle Worklog window
    And the system theme is <theme>
    When both audio sources stream words
    Then both live bubbles have readable widths in separate columns
    When I hover the minimap
    Then the minimap lens is visible
    When I click a message in the minimap lens
    Then the minimap lens is closed
    Examples:
      | theme |
      | light |
      | dark  |

  Scenario: Central timeline dragging can share its marked interval
    Given an idle Worklog window
    When I drag a range on the central timeline
    Then the selected range can be shared
    When I share the selected range
    Then the marked interval becomes a paused context session

  Scenario: Clicking the central timeline exposes insertion actions
    Given an idle Worklog window
    When I click the central timeline
    Then the timeline insertion menu is visible

  Scenario: Clicking the minimap opens a persistent preview
    Given an idle Worklog window
    When I click the minimap rail
    Then the minimap lens is visible

  Scenario: Escape cancels the close confirmation
    Given an idle Worklog window
    When I request to close Worklog
    And I press Escape
    Then the close confirmation is dismissed
    And capture is Off

  Scenario: Enter confirms close and reaches the farewell
    Given an idle Worklog window
    When I request to close Worklog
    And I confirm with Enter
    Then capture drains and the farewell becomes visible

  Scenario Outline: Microphone permission controls reach their configured OS boundary
    Given an idle Worklog window
    And permissions are <state>
    When I activate permission action 0
    Then the configured system receives <effect>
    Examples:
      | state    | effect                     |
      | checking | microphone                 |
      | denied   | privacy:Privacy_Microphone |
      | unknown  | privacy:Privacy_Microphone |

  Scenario Outline: Privacy settings links reach the correct configured OS boundary
    Given an idle Worklog window
    And permissions are denied
    When I open privacy settings for feature <index>
    Then the configured system receives <effect>
    Examples:
      | index | effect                         |
      | 0     | privacy:Privacy_Microphone      |
      | 1     | privacy:Privacy_AudioCapture    |
      | 2     | accessibility                  |

  Scenario: Accessibility permission requests can fail visibly and then retry
    Given an idle Worklog window
    And permissions are denied
    And the next system effect fails
    When I activate permission action 2
    Then the system failure is reported
    When I activate permission action 2
    Then the system failure is cleared

  Scenario: System audio verification consumes a canned probe result
    Given an idle Worklog window
    And permissions are granted
    When I activate permission action 1
    Then the system audio check is verified

  Scenario Outline: Failed or silent system audio probes offer retry
    Given an idle Worklog window
    And permissions are granted
    When the system audio probe will return <result>
    And I activate permission action 1
    Then the system audio check offers retry
    Examples:
      | result  |
      | failure |
      | silence |

  Scenario Outline: Device test buttons consume their configured device results
    Given an idle Worklog window
    And permissions are granted
    When I test the <source> device
    Then the device test finishes successfully
    Examples:
      | source |
      | input  |
      | output |

  Scenario: Device test errors leave the test control usable
    Given an idle Worklog window
    And permissions are granted
    And the next system effect fails
    When I test the input device
    Then the device test fails and can be retried

  Scenario: Login startup controls use the configured system boundary
    Given an idle Worklog window
    When I open Settings
    And I toggle launch at login
    Then the configured system receives login:true
    When I toggle launch at login
    Then the configured system receives login:false
    When macOS requires login item approval
    And I open login item settings
    Then the configured system receives login-settings

  Scenario: Login registration errors are displayed
    Given an idle Worklog window
    When I open Settings
    And the next system effect fails
    And I toggle launch at login
    Then the system failure is reported

  Scenario: Closing builds its backdrop from the configured screenshot dependency
    Given an idle Worklog window
    When I request to close Worklog
    Then the close dialog has a blurred snapshot

  Scenario Outline: Start one or both sensors directly
    Given an idle Worklog window
    When I start <selection> capture
    Then the requested sensors show Starting
    And the selected sensors are running
    When I click Stop
    Then all sensors are Off
    Examples:
      | selection |
      | both      |
      | audio     |
      | activity  |

  Scenario: Sensors can be switched separately while capture continues
    Given an idle Worklog window
    When I click Start
    And the selected sensors are running
    And I stop Audio
    Then Activity stays running while Audio is Off

  Scenario: Sidebar visibility can be changed without affecting capture
    Given an idle Worklog window
    When I hide the sidebar
    Then the sidebar is collapsed
    When I show the sidebar
    Then the sidebar is expanded

  Scenario: Settings is a bounded subpage with a way back
    Given an idle Worklog window
    When I open Settings
    Then the capture control and sidebar are absent
    And there is a Back button

  Scenario: A context card provides scoped instructions and lifecycle actions
    Given an idle Worklog window
    And a context session
    Then the context card has Copy, Pause, Finish, and Delete controls
    When I delete the context session
    Then the card is removed and the session cannot read the timeline

  Scenario: Pausing context excludes the paused interval on resume
    Given an idle Worklog window
    And a context session
    When I pause the context session
    Then the context card offers Resume
    When I resume the context session
    Then another context interval begins

  Scenario: Revocation survives rendering and storage reopening
    Given an idle Worklog window
    And a context session
    When I delete the context session
    Then the card is removed and the session cannot read the timeline
    And deletion remains after reopening storage

  Scenario: Comment creation is removed
    Given an idle Worklog window
    Then comment creation is unavailable

  Scenario: Live speech appears before text and is replaced by its final utterance
    Given an idle Worklog window
    When the audio sensor detects voice
    Then a listening bubble appears without a stored utterance
    When the audio sensor sends partial words
    Then the listening bubble contains those words
    When the audio sensor persists the completed utterance
    Then one final bubble replaces the live bubble

  Scenario: Changing data choices takes effect on the same session
    Given an idle Worklog window
    And a context session
    When I disable transcript access
    Then the session has no transcript data
    When I enable activity access
    Then the same session can read activity

  Scenario: Copy provides a scoped prompt with a session ID
    Given an idle Worklog window
    And a context session
    When I copy the context prompt
    Then the clipboard contains scoped instructions and the session ID

  Scenario: Closing is cancellable while sensors are running
    Given an idle Worklog window
    When I click Start
    And the selected sensors are running
    When I request to close Worklog
    Then a stop and close confirmation appears
    When I keep Worklog open
    Then the selected sensors are running

  Scenario: Settings returns to the timeline
    Given an idle Worklog window
    When I open Settings
    And I click Back
    Then capture is Off

  Scenario: Finishing freezes the range but keeps it readable
    Given an idle Worklog window
    And a context session
    When I finish the context session
    Then the finished session stays readable and cannot resume

  Scenario: Both running sensor states are visible without opening a menu
    Given an idle Worklog window
    When I click Start
    And the selected sensors are running
    Then Audio shows Recording, Transcript shows Live and Activity shows Active

  Scenario: Browser journeys group by app and page and expand into timed actions
    Given an idle Worklog window
    When Chrome sends several actions on two pages
    When I switch to the Activity timeline
    Then both page headings appear under the app
    When I expand the guide page
    Then the guide page can be collapsed again

  Scenario: A past day hides capture controls
    Given an idle Worklog window
    When I select yesterday in the calendar
    Then the capture control is absent
    When a historical note is stored
    Then the note appears on the timeline and in storage

  Scenario: The minimap lens offers nearby messages
    Given an idle Worklog window
    When Chrome sends several actions on two pages
    And I switch to the Activity timeline
    And I hover the minimap
    Then the minimap lens is visible

  Scenario: A minimap preview remains open while entering it and jumps on click
    Given an idle Worklog window
    When Chrome sends several actions on two pages
    And I switch to the Activity timeline
    And I hover the minimap
    And I click a message in the minimap lens
    Then the minimap lens is closed

  Scenario: Calendar months contain their actual days and prevent future navigation
    Given an idle Worklog window
    Then the calendar has exactly this month's days
    And the next month button is disabled
    When I visit the previous month
    Then the calendar has exactly this month's days
    When I return to the next month
    Then the next month button is disabled

  Scenario Outline: Own activity visibility is a persisted setting
    Given an idle Worklog window
    When I open Settings
    And I select own activity <mode>
    Then own activity <mode> is saved
    Examples:
      | mode    |
      | Off     |
      | Hidden  |
      | Visible |

  Scenario: Startup and inactivity preferences persist through the actual controls
    Given an idle Worklog window
    When I open Settings
    And I enable recording on launch and a 30 minute inactivity limit
    Then these startup preferences are saved

  Scenario: Saved automatic recording starts both permitted sensors
    Given Worklog opens with automatic recording enabled and microphone allowed
    Then the selected sensors are running

  Scenario: Automatic recording returns to setup when permission is missing
    Given Worklog opens with automatic recording enabled and microphone denied
    Then the setup page is visible and capture has not started

  Scenario Outline: Both live speakers have readable bubbles in their own timeline columns
    Given an idle Worklog window
    And the system theme is <theme>
    When both audio sources stream words
    Then both live bubbles have readable widths in separate columns
    When I hover the minimap
    Then the minimap lens is visible
    Examples:
      | theme |
      | light |
      | dark  |

  Scenario Outline: Permission onboarding explains each state without claiming unchecked features work
    Given an idle Worklog window
    And permissions are <state>
    Then the permission actions read <voice>, <audio>, <activity>
    And the microphone action is <availability>
    Examples:
      | state      | voice       | audio        | activity    | availability |
      | unknown    | Enable      | Check audio  | Enable      | enabled      |
      | checking   | Enable      | Checking…    | Enable      | enabled      |
      | denied     | Enable      | Retry check  | Enable      | enabled      |
      | restricted | Enable      | Retry check  | Enable      | disabled     |
      | granted    | Check again | Check again  | Check again | enabled      |

  Scenario: Setup can finish at the timeline
    Given an idle Worklog window
    And permissions are granted
    When I finish setup
    Then setup is remembered and capture is Off

  Scenario: Setup can finish at Settings and still has a way back
    Given an idle Worklog window
    And permissions are denied
    When I choose Settings after setup
    Then the capture control and sidebar are absent
    And there is a Back button

  Scenario Outline: Each local engine can be selected and persisted
    Given an idle Worklog window
    When I open Settings
    And I select the <engine> engine
    Then the <engine> engine preference is saved
    Examples:
      | engine   |
      | Nemotron |
      | Whisper  |
      | Parakeet |

  Scenario: Dragging the minimap creates a context selection
    Given an idle Worklog window
    When I drag a range on the minimap
    Then the selected range can be shared

  Scenario: Sharing a minimap selection grants the selected interval
    Given an idle Worklog window
    When I drag a range on the minimap
    And I share the selected range
    Then the marked interval becomes a paused context session

  Scenario Outline: Speech and notes remain visible through minimap navigation
    Given an idle Worklog window
    And the system theme is <theme>
    When the audio sensor detects voice
    And the audio sensor sends partial words
    And the audio sensor persists the completed utterance
    Then one final bubble replaces the live bubble
    When a historical note is stored
    Then the note appears on the timeline and in storage
    When I hover the minimap
    Then the minimap lens is visible
    When I click a message in the minimap lens
    Then the minimap lens is closed
    Examples:
      | theme |
      | light |
      | dark  |

  Scenario: Timeline insertion creates context at the chosen point
    Given an idle Worklog window
    When I open timeline actions
    And I start a range at that point
    Then the context card has Copy, Pause, Finish, and Delete controls

  Scenario Outline: Conversation controls remain usable in both system themes
    Given an idle Worklog window
    And the system theme is <theme>
    When Chrome sends several actions on two pages
    When I switch to the Activity timeline
    Then both page headings appear under the app
    Examples:
      | theme |
      | dark  |
      | light |

  Scenario: A local read updates last-read status on the context card
    Given an idle Worklog window
    And a context session
    When an agent reads that session
    Then its last-read time appears on the card

  Scenario: Old context sessions have no expiry
    Given Worklog reopened with an old context session
    Then its copy and pause controls remain available
    When I delete the context session
    Then the card is removed and the session cannot read the timeline

  Scenario: Confirmed close drains capture and reaches the farewell
    Given an idle Worklog window
    When I click Start
    And the selected sensors are running
    When I request to close Worklog
    And I confirm stopping and closing
    Then capture drains and the farewell becomes visible

  Scenario: Recovered system audio clears its old error without stopping activity
    Given an idle Worklog window
    When I click Start
    And the selected sensors are running
    When the audio sensor reports a system audio problem
    Then a system audio error is visible
    When the audio sensor reports recovery
    Then the audio error disappears and capture continues

  Scenario: Transcription recovery shows a retrying state and returns to active capture
    Given an idle Worklog window
    When I click Start
    And the selected sensors are running
    When the audio sensor reconnects transcription
    Then the capture control and error explain that transcription is reconnecting
    When the audio sensor reports recovery
    Then the audio error disappears and capture continues

  Scenario: Done returns from Settings to the current timeline
    Given an idle Worklog window
    When I open Settings
    And I finish Settings with Done
    Then capture is Off

  Scenario: Capture diagnostics can be expanded and collapsed
    Given an idle Worklog window
    When I click Start
    And the selected sensors are running
    When the audio sensor reports a system audio problem
    Then a system audio error is visible
    And the capture error action says Show details
    When I toggle capture error details
    Then the capture error action says Hide details
    When I toggle capture error details
    Then the capture error action says Show details

  Scenario Outline: Minimap legend explains each color without selecting a range
    Given an idle Worklog window
    When I hover minimap legend <index>
    Then the legend tooltip says <label>
    When I move away from the minimap legend
    Then the legend tooltip is closed

    Examples:
      | index | label             |
      | 0     | Me                |
      | 1     | Them              |
      | 2     | Computer activity |

  Scenario: Talk and Activity have separate minimaps and exclusive timelines
    Given an idle Worklog window
    When both audio sources stream words
    And Chrome sends several actions on two pages
    Then both timeline minimaps remain visible
    And only the Talk timeline is shown
    When I switch to the Activity timeline
    Then both timeline minimaps remain visible
    And only the Activity timeline is shown
    When a historical note is stored
    Then the note appears on the timeline and in storage
    When I switch to the Talk timeline
    Then only the Talk timeline is shown
    And the note appears on the timeline and in storage

  Scenario Outline: Solo speech starts centered and stays centered while words stream
    Given an idle Worklog window
    And the system theme is <theme>
    When the audio sensor detects voice
    Then a listening bubble appears without a stored utterance
    And my solo speech bubble is centered on the timeline
    When the audio sensor sends partial words
    Then the listening bubble contains those words
    And my solo speech bubble is centered on the timeline
    When the audio sensor persists the completed utterance
    Then one final bubble replaces the live bubble
    Examples:
      | theme |
      | light |
      | dark  |

  Scenario: Direct capture controls cover Off Audio Activity and All without restarting a peer
    Given an idle Worklog window
    Then capture controls are visible without a dropdown
    When I start audio capture
    Then the selected sensors are running
    When I remember the Audio sensor process
    And I start both capture
    Then the selected sensors are running
    And that sensor is still running in the same process
    When I stop Audio
    Then Activity stays running while Audio is Off
    When I remember the Activity sensor process
    And I start both capture
    Then the selected sensors are running
    And that sensor is still running in the same process
    When I stop Activity
    Then Audio stays running while Activity is Off
    When I click Stop
    Then all sensors are Off


  Scenario Outline: Audio, Transcript and Activity are independently selectable and remembered
    Given an idle Worklog window
    When I enable capture parts "<parts>"
    Then only those capture parts run
    And the capture choice is saved for next Start
    When I click Stop
    Then all sensors are Off
    And the capture choice is saved for next Start
    When I press the primary Start button
    Then only those capture parts run

    Examples:
      | parts                     |
      | Audio                     |
      | Transcript                |
      | Activity                  |
      | Audio+Transcript          |
      | Audio+Activity            |
      | Transcript+Activity       |
      | Audio+Transcript+Activity |

  Scenario: Turning Transcript off keeps audio and activity running without restarting capture
    Given an idle Worklog window
    When I enable capture parts "Audio+Transcript+Activity"
    Then only those capture parts run
    When I remember the Audio sensor process
    And I switch Transcript off directly
    Then only those capture parts run
    And that sensor is still running in the same process
    And the capture choice is saved for next Start

  Scenario: Agent context starts from the sidebar without finding timeline actions
    Given an idle Worklog window
    When I create agent context from the sidebar
    Then the context card has Copy, Pause, Finish, and Delete controls
    When I copy the context prompt
    Then the clipboard contains scoped instructions and the session ID
    And the copy button confirms where to paste

  Scenario: Agent context uses a selected historical day without following today
    Given an idle Worklog window
    And yesterday and today have saved speech and activity
    When I select yesterday in the calendar
    And I create agent context for the selected day
    Then the agent context covers yesterday only

  Scenario: Agent context can use a marked meeting from the sidebar
    Given an idle Worklog window
    When I drag a range on the minimap
    And I create agent context for the selected day
    Then the marked interval becomes a paused context session
