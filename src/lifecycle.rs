//! Mixer lifecycle
//!
//! Owns the audio engine, the mixer core and the config for as long as the
//! mixer runs, and holds the one shutdown sequence that the TUI and headless
//! mode share: close the core, save the volumes, stop the engine.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Result};

use crate::audio::AudioEngine;
use crate::config::Config;
use crate::ipc::{ChannelKind, MixerState};
use crate::mixer::{MixerCore, SharedCore};

/// What the lifecycle needs from an audio engine
pub trait Engine {
    /// Whether the audio server has shut the engine down
    fn is_dead(&self) -> bool;

    /// Ask the audio thread to stop
    fn stop(&mut self);
}

impl Engine for AudioEngine {
    fn is_dead(&self) -> bool {
        AudioEngine::is_dead(self)
    }

    fn stop(&mut self) {
        self.quit();
    }
}

/// A running mixer
pub struct Lifecycle<E: Engine = AudioEngine> {
    engine: E,
    core: SharedCore,

    /// Configuration, for saving volumes on exit
    config: Config,
}

impl Lifecycle<AudioEngine> {
    /// Start the audio engine and the core that controls it. Both start from
    /// the volumes in the config, so nothing needs sending yet.
    pub fn start(config: Config) -> Result<Self> {
        let (engine, control_producer) = AudioEngine::new(config.clone())?;
        let core = MixerCore::new(MixerState::from_config(&config), control_producer)
            .with_engine_stopped_flag(engine.stopped_flag());
        Ok(Self::new(engine, SharedCore::new(core), config))
    }
}

impl<E: Engine> Lifecycle<E> {
    /// `core` must control `engine`, and `config` hold its channels.
    pub fn new(engine: E, core: SharedCore, config: Config) -> Self {
        Self {
            engine,
            core,
            config,
        }
    }

    /// Handle to the mixer core, for the TUI and the API server
    pub fn core(&self) -> SharedCore {
        self.core.clone()
    }

    pub fn engine(&self) -> &E {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut E {
        &mut self.engine
    }

    /// Close the core, save the volumes and stop the engine, in this order.
    ///
    /// The core is closed first, so that no request arriving from now on can
    /// report success for a change that will not be saved. The engine is
    /// stopped even if saving fails; the save error is returned.
    pub fn shutdown(mut self) -> Result<()> {
        let (input_volumes, output_volumes) = {
            let mut core = self.core.lock();
            core.close();
            (
                core.volumes(ChannelKind::Input),
                core.volumes(ChannelKind::Output),
            )
        };
        self.config.update_volumes(&input_volumes, &output_volumes);
        let saved = self.config.save();
        self.engine.stop();
        saved
    }
}

/// How often headless mode checks whether it should stop
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Why headless mode stopped
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopReason {
    /// SIGINT or SIGTERM was received
    Signal,

    /// The audio server shut the engine down
    EngineStopped,
}

/// Register SIGINT and SIGTERM to set the returned flag instead of ending
/// the process. Further signals only set the flag again, so they cannot cut
/// the shutdown short: an exit while the config file is being written would
/// leave it truncated.
///
/// Call this before the API starts, so that every change it accepts is saved.
pub fn register_stop_signals() -> Result<Arc<AtomicBool>> {
    use signal_hook::consts::{SIGINT, SIGTERM};

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        signal_hook::flag::register(signal, stop.clone())?;
    }
    Ok(stop)
}

/// Run without a terminal until `stop` is set by a signal or the engine is
/// shut down, then shut down cleanly.
///
/// Returns an error after a shutdown caused by the engine, so that the exit
/// status tells a service manager to restart rmixer. The engine has already
/// logged the reason the audio server gave.
pub fn run_headless<E: Engine>(mixer: Lifecycle<E>, stop: &AtomicBool) -> Result<()> {
    log::info!("Running headless");
    let reason = wait_for_stop(stop, || mixer.engine().is_dead(), STOP_POLL_INTERVAL);
    log::info!("Stopping: {:?}", reason);
    finish_headless(mixer, reason)
}

/// Shut down and turn the reason for stopping into the result
fn finish_headless<E: Engine>(mixer: Lifecycle<E>, reason: StopReason) -> Result<()> {
    mixer.shutdown()?;
    match reason {
        StopReason::Signal => Ok(()),
        StopReason::EngineStopped => {
            bail!("The JACK server shut the audio engine down; volumes were saved")
        }
    }
}

/// Wait until `stop` is set or `engine_dead` returns true, checking every
/// `interval`. A signal wins when both hold.
fn wait_for_stop(
    stop: &AtomicBool,
    engine_dead: impl Fn() -> bool,
    interval: Duration,
) -> StopReason {
    loop {
        if stop.load(Ordering::Relaxed) {
            return StopReason::Signal;
        }
        if engine_dead() {
            return StopReason::EngineStopped;
        }
        std::thread::sleep(interval);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::tests::test_state;
    use crate::mixer::{ChannelUpdate, CoreError, VolumeChange};
    use rtrb::RingBuffer;
    use std::cell::Cell;
    use std::fs;
    use std::path::PathBuf;
    use std::rc::Rc;

    /// The channels of `test_state`, all at 0 dB
    const CONFIG: &str = r#"
client_name: "Mixer"
inputs:
  - {name: "Mic", ports: ["mic_in"]}
  - {name: "Music", ports: ["music_in_L", "music_in_R"]}
outputs:
  - {name: "Main", ports: ["main_out_L", "main_out_R"]}
  - {name: "Monitor", ports: ["monitor_out_L", "monitor_out_R"]}
"#;

    /// A config file in the temporary directory, removed when dropped
    struct ConfigFile(PathBuf);

    impl ConfigFile {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "rmixer-test-{}-lifecycle-{}.yaml",
                std::process::id(),
                name
            ));
            fs::write(&path, CONFIG).unwrap();
            Self(path)
        }

        fn load(&self) -> Config {
            Config::load(&self.0).unwrap()
        }

        fn saved_volumes(&self) -> (Vec<Option<f32>>, Vec<Option<f32>>) {
            let config = self.load();
            let volumes = |channels: &[crate::config::ChannelConfig]| {
                channels.iter().map(|c| c.volume_db).collect()
            };
            (volumes(&config.inputs), volumes(&config.outputs))
        }
    }

    impl Drop for ConfigFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    /// Checks, when stopped, that the core is closed and the volumes saved
    struct FakeEngine {
        core: SharedCore,
        file: Rc<ConfigFile>,
        dead: bool,
        stopped: Rc<Cell<bool>>,

        /// Whether the volumes must be in the file when stopped
        expect_saved: bool,
    }

    impl Engine for FakeEngine {
        fn is_dead(&self) -> bool {
            self.dead
        }

        fn stop(&mut self) {
            assert!(!self.stopped.get(), "stopped twice");
            let refused = self.core.lock().update(ChannelKind::Input, 0, volume(3.0));
            assert_eq!(refused, Err(CoreError::Closed), "core open when stopped");
            if self.expect_saved {
                assert_eq!(
                    self.file.saved_volumes().0[0],
                    Some(-12.0),
                    "volumes not saved when stopped"
                );
            }
            self.stopped.set(true);
        }
    }

    fn volume(db: f32) -> ChannelUpdate {
        ChannelUpdate {
            volume: Some(VolumeChange::Absolute(db)),
            ..Default::default()
        }
    }

    /// A mixer whose core has the test state with Mic set to -12 dB, as if
    /// by a client, and whose config is `file`
    fn mixer(file: &Rc<ConfigFile>, dead: bool) -> (Lifecycle<FakeEngine>, Rc<Cell<bool>>) {
        let (producer, _consumer) = RingBuffer::new(8);
        let core = SharedCore::new(MixerCore::new(test_state(), producer));
        core.lock()
            .update(ChannelKind::Input, 0, volume(-12.0))
            .unwrap();
        let stopped = Rc::new(Cell::new(false));
        let engine = FakeEngine {
            core: core.clone(),
            file: file.clone(),
            dead,
            stopped: stopped.clone(),
            expect_saved: true,
        };
        (Lifecycle::new(engine, core, file.load()), stopped)
    }

    #[test]
    fn shutdown_closes_the_core_then_saves_then_stops_the_engine() {
        let file = Rc::new(ConfigFile::new("order"));
        let (mixer, stopped) = mixer(&file, false);
        mixer.shutdown().unwrap();
        assert!(stopped.get());
        assert_eq!(
            file.saved_volumes(),
            (vec![Some(-12.0), Some(0.0)], vec![Some(0.0), Some(0.0)])
        );
    }

    #[test]
    fn requests_after_shutdown_are_refused() {
        let file = Rc::new(ConfigFile::new("refused"));
        let (mixer, _stopped) = mixer(&file, false);
        let core = mixer.core();
        mixer.shutdown().unwrap();
        assert_eq!(
            core.lock().update(ChannelKind::Output, 1, volume(-3.0)),
            Err(CoreError::Closed)
        );
        assert_eq!(file.saved_volumes().1, vec![Some(0.0), Some(0.0)]);
    }

    #[test]
    fn engine_is_stopped_even_if_saving_fails() {
        let file = Rc::new(ConfigFile::new("unsaved"));
        let (mut mixer, stopped) = mixer(&file, false);
        mixer.engine_mut().expect_saved = false;
        // A directory cannot be written as a file
        mixer.config.config_path = Some(std::env::temp_dir().to_string_lossy().to_string());
        assert!(mixer.shutdown().is_err());
        assert!(stopped.get());
    }

    #[test]
    fn signal_ends_headless_mode_with_success_and_saves() {
        let file = Rc::new(ConfigFile::new("signal"));
        let (mixer, stopped) = mixer(&file, false);
        let stop = AtomicBool::new(true);
        run_headless(mixer, &stop).unwrap();
        assert!(stopped.get());
        assert_eq!(file.saved_volumes().0[0], Some(-12.0));
    }

    #[test]
    fn engine_shutdown_ends_headless_mode_with_an_error_and_saves() {
        let file = Rc::new(ConfigFile::new("dead"));
        let (mixer, stopped) = mixer(&file, true);
        let stop = AtomicBool::new(false);
        let error = run_headless(mixer, &stop).unwrap_err();
        assert!(error.to_string().contains("shut the audio engine down"));
        assert!(stopped.get());
        assert_eq!(file.saved_volumes().0[0], Some(-12.0));
    }

    #[test]
    fn waiting_ends_on_a_signal_or_engine_shutdown() {
        let interval = Duration::ZERO;
        let set = AtomicBool::new(true);
        let unset = AtomicBool::new(false);
        assert_eq!(wait_for_stop(&set, || false, interval), StopReason::Signal);
        assert_eq!(wait_for_stop(&set, || true, interval), StopReason::Signal);
        assert_eq!(
            wait_for_stop(&unset, || true, interval),
            StopReason::EngineStopped
        );

        // Neither holds at first
        let checks = Cell::new(0);
        let dead_on_third_check = || {
            checks.set(checks.get() + 1);
            checks.get() == 3
        };
        assert_eq!(
            wait_for_stop(&unset, dead_on_third_check, interval),
            StopReason::EngineStopped
        );
    }
}
