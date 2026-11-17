Feature: Installed local speech engines through the bundled sensor process
  Scenario Outline: A local engine transcribes fixture speech and persists timestamped speech
    When the <engine> engine receives fixture audio through its sensor
    Then final speech is stored once and reaches the GUI subscriber
    Examples:
      | engine   |
      | Nemotron |
      | Whisper  |
      | Parakeet |

  Scenario: Opus at 20 kbps can be imported by the installed local engine
    When a 20 kbps Opus recording is imported with the local Whisper model
    Then compressed speech is stored once with its recording time
