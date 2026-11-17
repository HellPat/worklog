Feature: Local timeline and context sessions

  Scenario: Start pause resume finish and delete a context session from the timeline
    Given a fresh launched fixture for "access-range"
    When I manage a context session from the timeline

  Scenario: Activity with a repeated headline forms an expandable page tree
    Given a fresh launched fixture for "activity-pages"
    When I inspect repeated activity headlines and minimap hours

  Scenario: Grouped capture settings explain devices and engines without a sidebar
    Given a fresh launched fixture for "grouped-settings"
    When I review the grouped capture settings

  @local_audio
  Scenario: Recording streams real fixture speech into the conversation and survives restart
    Given a fresh launched fixture for "live-recording"
    When I record the real fixture audio from the empty transcript

  Scenario: Final utterances show exact ranges and the middle ruler has ten-minute and hour labels
    Given a fresh launched fixture for "utterance-times"
    When I inspect utterance ranges and middle timeline marks
