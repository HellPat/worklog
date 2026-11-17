use super::*;
pub(crate) struct Canned {
    pub(super) _commands: Receiver<CommandEnvelope>,
    pub(super) updates: SyncSender<Update>,
}
impl Canned {
    pub fn acknowledge_stop(&self) -> Result<()> {
        let commands: Vec<_> = self._commands.try_iter().collect();
        assert!(
            commands
                .iter()
                .any(|e| matches!(e.command, Command::Stop(_)))
        );
        let revision = commands.iter().map(|e| e.revision).max().unwrap();
        self.status_at(revision, Phase::Stopped, Phase::Stopped)
    }
    pub fn close_requests(&self) -> usize {
        self._commands
            .try_iter()
            .filter(|envelope| matches!(envelope.command, Command::Close))
            .count()
    }
    pub fn configurations(&self) -> Vec<AudioSettings> {
        self._commands
            .try_iter()
            .filter_map(|envelope| match envelope.command {
                Command::Configure(settings) => Some(settings),
                _ => None,
            })
            .collect()
    }
    pub fn live(&self, live: AudioLive) -> Result<()> {
        self.updates.send(Update::Live(live))?;
        Ok(())
    }
    pub fn event(&self, event: Event) -> Result<()> {
        self.updates.send(Update::Event(event))?;
        Ok(())
    }
    pub fn changed(&self) -> Result<()> {
        self.updates.send(Update::Changed)?;
        Ok(())
    }
    pub fn activity(&self, activity: ActivityEntry) -> Result<()> {
        self.updates.send(Update::Activity(activity))?;
        Ok(())
    }
    pub fn closed(&self) -> Result<()> {
        self.updates.send(Update::Closed)?;
        Ok(())
    }
    pub fn status(&self, audio: Phase, activity: Phase) -> Result<()> {
        self.status_at(0, audio, activity)
    }
    fn status_at(&self, revision: u64, audio: Phase, activity: Phase) -> Result<()> {
        self.updates.send(Update::Status(
            revision,
            [
                (
                    SensorId::Audio,
                    Status {
                        phase: audio,
                        ..Default::default()
                    },
                ),
                (
                    SensorId::Activity,
                    Status {
                        phase: activity,
                        ..Default::default()
                    },
                ),
            ]
            .into_iter()
            .collect(),
        ))?;
        Ok(())
    }
}
