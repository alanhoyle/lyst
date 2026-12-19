//! Plays a sound file, when lyst runs on the computer the user is sitting
//! at: over SSH it would come out of the wrong one.
//!
//! The device and the decoder are used on a thread of their own, which
//! takes commands and notes how far the sound has got. So the screen never
//! waits for the device, which may take a moment to open, or may stop
//! answering when it's unplugged.
//!
//! Only macOS and Windows builds, and others with the `sound` feature, can
//! play: the static Linux binaries can't link to ALSA.

use crate::archive::Origin;
use crate::scope::Tap;
use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

const OVER_SSH: &str = "Sound plays only where lyst runs: this is an SSH session";
const NO_DEVICE: &str = "No sound output device";
#[cfg(not(any(feature = "sound", target_os = "macos", windows)))]
const NO_SOUND: &str = "This build of lyst has no sound (see docs/reference.md)";

/// A sound being played, or paused.
pub trait Player {
    fn play(&mut self);
    fn pause(&mut self);
    fn seek(&mut self, to: Duration);
    fn status(&self) -> Status;
    /// The samples being played, for showing what they sound like.
    fn tap(&self) -> Option<Arc<Tap>>;
}

/// How far a sound has got.
#[derive(Clone, Debug, Default)]
#[cfg_attr(
    not(any(feature = "sound", target_os = "macos", windows)),
    allow(dead_code)
)]
pub struct Status {
    pub pos: Duration,
    pub ended: bool,
    /// Why it stopped, if it wasn't at its end.
    pub error: Option<String>,
}

/// A sound ready to play, or why it isn't.
type Opened = Result<Box<dyn Player>, &'static str>;

/// Whether sound can be played, or why it can't.
pub type Check = Result<(), &'static str>;

/// Makes players, and says whether it can. Tests use a fake one.
pub struct Speaker {
    check: Box<dyn Fn() -> Check>,
    open: Box<dyn Fn(Origin) -> Opened>,
}

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets the viewer play sound, which it does only on a real terminal (not
/// in tests).
pub fn allow() {
    ALLOWED.store(true, Relaxed);
}

impl Speaker {
    /// This computer's.
    pub fn system() -> Speaker {
        Speaker {
            check: Box::new(check),
            open: Box::new(open),
        }
    }

    #[cfg(test)]
    pub fn fake(check: Check, open: impl Fn(Origin) -> Box<dyn Player> + 'static) -> Speaker {
        Speaker {
            check: Box::new(move || check),
            open: Box::new(move |o| Ok(open(o))),
        }
    }

    pub fn check(&self) -> Check {
        (self.check)()
    }

    /// The sound at `origin`, paused at its start.
    pub fn open(&self, origin: Origin) -> Opened {
        (self.open)(origin)
    }
}

fn check() -> Check {
    if !ALLOWED.load(Relaxed) {
        return Err(NO_DEVICE);
    }
    if over_ssh(|name| std::env::var_os(name), tmux_connection) {
        return Err(OVER_SSH);
    }
    device()
}

/// Whether lyst runs at the other end of an SSH connection, going by the
/// environment. tmux's panes keep the one they were started with, so inside
/// it `tmux` (what it says of `SSH_CONNECTION`) decides: it's brought up to
/// date whenever a terminal attaches.
fn over_ssh(var: impl Fn(&str) -> Option<OsString>, tmux: impl FnOnce() -> Option<String>) -> bool {
    if var("TMUX").is_some()
        && let Some(answer) = tmux()
    {
        // `-NAME` when the terminal attached last didn't have it.
        match answer.trim() {
            a if a.starts_with("SSH_CONNECTION=") => return true,
            "-SSH_CONNECTION" => return false,
            _ => {}
        }
    }
    ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|n| var(n).is_some_and(|v| !v.is_empty()))
}

fn tmux_connection() -> Option<String> {
    let out = std::process::Command::new("tmux")
        .args(["show-environment", "SSH_CONNECTION"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A time as a player shows it: `1:23`, or `1:02:03`.
pub fn clock(t: Duration) -> String {
    let s = t.as_secs();
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

#[cfg(not(any(feature = "sound", target_os = "macos", windows)))]
fn device() -> Check {
    Err(NO_SOUND)
}

#[cfg(not(any(feature = "sound", target_os = "macos", windows)))]
fn open(_: Origin) -> Opened {
    Err(NO_SOUND)
}

#[cfg(any(feature = "sound", target_os = "macos", windows))]
use output::{device, open};

#[cfg(any(feature = "sound", target_os = "macos", windows))]
mod output {
    use super::{Check, NO_DEVICE, Opened, Player, Status};
    use crate::archive::Origin;
    use crate::scope::Tap;
    use crate::waveform::Reader;
    use rodio::Source;
    use rodio::cpal::BufferSize;
    use rodio::cpal::traits::HostTrait;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    /// How often the thread notes how far the sound has got.
    const NOTE: Duration = Duration::from_millis(20);

    enum Command {
        Play,
        Pause,
        Seek(Duration),
    }

    #[derive(Default)]
    struct State {
        status: Status,
        /// Commands carried out.
        done: u64,
    }

    /// The hand that holds the thread: dropping it ends the sound.
    struct Output {
        commands: mpsc::Sender<Command>,
        state: Arc<Mutex<State>>,
        /// Commands sent.
        sent: u64,
        /// The last seek: which command it was, and where to.
        seek: (u64, Duration),
        tap: Arc<Tap>,
    }

    fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
        state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn device() -> Check {
        rodio::cpal::default_host()
            .default_output_device()
            .map(drop)
            .ok_or(NO_DEVICE)
    }

    pub fn open(origin: Origin) -> Opened {
        let (commands, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(State::default()));
        let tap = Tap::new();
        let (s, t) = (state.clone(), tap.clone());
        std::thread::Builder::new()
            .name("sound".into())
            .spawn(move || {
                if let Err(e) = run(&origin, &rx, &s, &t) {
                    lock(&s).status.error.get_or_insert(e);
                }
            })
            .map_err(|_| "Can't start a thread to play it")?;
        Ok(Box::new(Output {
            commands,
            state,
            sent: 0,
            seek: (0, Duration::ZERO),
            tap,
        }))
    }

    impl Output {
        fn send(&mut self, c: Command) {
            self.sent += 1;
            // If the thread is gone, its state says why.
            let _ = self.commands.send(c);
        }
    }

    impl Player for Output {
        fn play(&mut self) {
            self.send(Command::Play);
        }

        fn pause(&mut self) {
            self.send(Command::Pause);
        }

        fn seek(&mut self, to: Duration) {
            self.send(Command::Seek(to));
            self.seek = (self.sent, to);
        }

        fn status(&self) -> Status {
            let state = lock(&self.state);
            let mut status = state.status.clone();
            if state.done < self.seek.0 {
                // Still on its way there.
                status.pos = self.seek.1;
            }
            status
        }

        fn tap(&self) -> Option<Arc<Tap>> {
            Some(self.tap.clone())
        }
    }

    /// A sound that copies what's played of it into a tap.
    struct Tapped<S> {
        sound: S,
        tap: Arc<Tap>,
        /// The frame being played: its channels' sum, how many have been
        /// added, and how many there are.
        sum: f32,
        seen: u16,
        channels: u16,
    }

    impl<S: Source> Iterator for Tapped<S> {
        type Item = rodio::Sample;

        fn next(&mut self) -> Option<rodio::Sample> {
            if self.seen == 0 {
                // They may change along the way.
                self.channels = self.sound.channels().get();
                self.tap.set_rate(self.sound.sample_rate().get());
            }
            let s = self.sound.next()?;
            self.sum += s;
            self.seen += 1;
            if self.seen >= self.channels {
                self.tap.push(self.sum / f32::from(self.channels));
                (self.sum, self.seen) = (0.0, 0);
            }
            Some(s)
        }
    }

    impl<S: Source> Source for Tapped<S> {
        fn current_span_len(&self) -> Option<usize> {
            self.sound.current_span_len()
        }

        fn channels(&self) -> rodio::ChannelCount {
            self.sound.channels()
        }

        fn sample_rate(&self) -> rodio::SampleRate {
            self.sound.sample_rate()
        }

        fn total_duration(&self) -> Option<Duration> {
            self.sound.total_duration()
        }

        fn try_seek(&mut self, to: Duration) -> Result<(), rodio::source::SeekError> {
            self.sound.try_seek(to)?;
            self.tap.sought();
            Ok(())
        }
    }

    /// Plays the sound as told, until it ends, fails, or is dropped.
    fn run(
        origin: &Origin,
        commands: &mpsc::Receiver<Command>,
        state: &Arc<Mutex<State>>,
        tap: &Arc<Tap>,
    ) -> Result<(), String> {
        let failed = state.clone();
        let mut device = rodio::DeviceSinkBuilder::from_default_device()
            .map_err(|e| e.to_string())?
            // By default it would print them on lyst's screen.
            .with_error_callback(move |e| {
                use rodio::cpal::ErrorKind;
                // A glitch or a change of device that it copes with.
                if matches!(
                    e.kind(),
                    ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied
                ) {
                    return;
                }
                lock(&failed).status.error.get_or_insert(e.to_string());
            })
            .open_sink_or_fallback()
            .map_err(|e| e.to_string())?;
        device.log_on_drop(false);
        // Samples are asked for a buffer ahead of being heard.
        let config = device.config();
        tap.set_delay(match config.buffer_size() {
            BufferSize::Fixed(frames) => {
                Duration::from_secs_f64(f64::from(*frames) / f64::from(config.sample_rate().get()))
            }
            BufferSize::Default => Duration::from_millis(50),
        });
        let player = rodio::Player::connect_new(device.mixer());
        player.pause();
        let decoder = rodio::Decoder::builder()
            .with_data(Reader::new(origin).map_err(|e| e.to_string())?)
            .with_byte_len(origin.len())
            .build()
            .map_err(|e| e.to_string())?;
        player.append(Tapped {
            sound: decoder,
            tap: tap.clone(),
            sum: 0.0,
            seen: 0,
            channels: 0,
        });
        loop {
            let acted = match commands.recv_timeout(NOTE) {
                Ok(c) => {
                    match c {
                        Command::Play => player.play(),
                        Command::Pause => player.pause(),
                        Command::Seek(to) => player.try_seek(to).map_err(|e| e.to_string())?,
                    }
                    1
                }
                Err(RecvTimeoutError::Timeout) => 0,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            };
            let mut s = lock(state);
            s.done += acted;
            s.status.pos = player.get_pos();
            s.status.ended = player.empty();
            if s.status.ended || s.status.error.is_some() {
                return Ok(());
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Plays real files aloud, so quiet ones are best:
        /// `LYST_SOUNDS=dir cargo test real_sounds -- --ignored --nocapture`.
        #[test]
        #[ignore = "needs a sound device"]
        fn real_sounds_play_pause_seek_and_end() {
            let dir =
                std::env::var("LYST_SOUNDS").expect("LYST_SOUNDS: a folder of 20-second sounds");
            let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
            for f in std::fs::read_dir(dir).unwrap() {
                let path = f.unwrap().path();
                let mut p = open(Origin::file(&path).unwrap()).unwrap();
                p.play();
                wait(700);
                let a = p.status();
                assert!(
                    a.error.is_none() && a.pos > Duration::from_millis(200),
                    "{path:?}: {a:?}"
                );
                p.pause();
                wait(100);
                let b = p.status().pos;
                wait(200);
                assert_eq!(p.status().pos, b, "{path:?} paused");
                for to in [12, 3] {
                    p.seek(Duration::from_secs(to));
                    assert_eq!(p.status().pos.as_secs(), to);
                    wait(200);
                    let s = p.status();
                    assert!(
                        s.error.is_none() && s.pos.as_secs() == to,
                        "{path:?} to {to}: {s:?}"
                    );
                }
                p.play();
                p.seek(Duration::from_millis(19_700));
                wait(1000);
                let s = p.status();
                assert!(s.ended && s.error.is_none(), "{path:?} at the end: {s:?}");
                println!("{path:?} plays");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_sessions_are_recognized() {
        let ssh = |vars: &[&str], tmux: Option<&str>| {
            over_ssh(
                |n| vars.contains(&n).then(|| "x".into()),
                || tmux.map(String::from),
            )
        };
        assert!(!ssh(&[], None));
        for v in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"] {
            assert!(ssh(&[v], None), "{v}");
        }
        // Started over SSH and attached here since, and the other way about.
        assert!(!ssh(
            &["TMUX", "SSH_CONNECTION", "SSH_TTY"],
            Some("-SSH_CONNECTION\n")
        ));
        assert!(ssh(
            &["TMUX"],
            Some("SSH_CONNECTION=10.0.0.1 5 10.0.0.2 22\n")
        ));
        // tmux doesn't know, or isn't what lyst runs in.
        assert!(ssh(&["TMUX", "SSH_TTY"], None));
        assert!(!ssh(&["TMUX"], None));
        assert!(!ssh(&[], Some("SSH_CONNECTION=x")));
    }

    #[test]
    fn tests_never_play() {
        assert_eq!(check(), Err(NO_DEVICE));
    }

    #[test]
    fn times_read_like_a_player_s() {
        let clock = |s| clock(Duration::from_secs(s));
        assert_eq!(
            (clock(0), clock(83), clock(3723)),
            ("0:00".into(), "1:23".into(), "1:02:03".into())
        );
    }
}
