//! Sound. The game queues [`Cue`]s as things happen; the window plays them
//! here once a frame.
//!
//! The sounds are the `.wav` files in `assets/sounds/` (built by
//! `assets/src/sounds.py`). Without an audio device, or without the files,
//! the game is simply silent.

use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use glam::Vec2;
use kira::sound::static_sound::StaticSoundData;
use kira::{AudioManager, AudioManagerSettings, Decibels, DefaultBackend, Tween};

/// The sounds the game makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// A unit fired.
    Shot,
    /// A projectile hit a unit.
    Hit,
    /// A unit died.
    Death,
    /// An order was sent.
    Ack,
    /// A second of the countdown.
    Tick,
    /// The match began.
    Start,
    Win,
    Lose,
    Draw,
}

impl Sound {
    pub const ALL: [Sound; 9] = [
        Sound::Shot,
        Sound::Hit,
        Sound::Death,
        Sound::Ack,
        Sound::Tick,
        Sound::Start,
        Sound::Win,
        Sound::Lose,
        Sound::Draw,
    ];

    /// The file in `assets/sounds/`.
    pub fn file(self) -> &'static str {
        match self {
            Sound::Shot => "shot.wav",
            Sound::Hit => "hit.wav",
            Sound::Death => "death.wav",
            Sound::Ack => "ack.wav",
            Sound::Tick => "tick.wav",
            Sound::Start => "start.wav",
            Sound::Win => "win.wav",
            Sound::Lose => "lose.wav",
            Sound::Draw => "draw.wav",
        }
    }

    fn index(self) -> usize {
        Sound::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }
}

/// A sound to play: where it happened on the ground, or nowhere (the UI).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cue {
    pub sound: Sound,
    pub at: Option<Vec2>,
}

/// Where the listener is: the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listener {
    /// The ground point the camera looks at.
    pub focus: Vec2,
    /// How far the camera is from it (meters).
    pub distance: f32,
}

/// How sounds are mixed.
#[derive(Clone, Debug)]
pub struct AudioParams {
    /// A sound this close to the camera (meters) plays at full volume;
    /// farther ones fade in proportion to the distance.
    pub full_volume_distance: f32,
    /// The quietest a far-off sound gets (a fraction of full volume).
    pub min_gain: f32,
    /// How far left or right a sound at the edge of the view goes
    /// (1 is one speaker only).
    pub max_pan: f32,
    /// The most plays of one battle sound (shots, hits, deaths) that may
    /// start within `burst_window`. A volley is twenty shots in one tick;
    /// that many copies of one sound at once is just louder and harsher.
    pub burst_limit: usize,
    pub burst_window: Duration,
}

impl Default for AudioParams {
    fn default() -> Self {
        Self {
            full_volume_distance: 45.0,
            min_gain: 0.1,
            max_pan: 0.7,
            burst_limit: 3,
            burst_window: Duration::from_millis(60),
        }
    }
}

/// The volume setting (0 to 1) in decibels. The slider's taper is squared,
/// so the middle of the slider sounds about half as loud.
pub fn volume_db(volume: f32) -> f32 {
    gain_db(volume.clamp(0.0, 1.0).powi(2))
}

/// An amplitude factor in decibels, silent at zero.
fn gain_db(gain: f32) -> f32 {
    if gain <= 0.001 {
        Decibels::SILENCE.0
    } else {
        20.0 * gain.log10()
    }
}

/// How loud (0 to 1) and how far to the right (-1 to 1) a sound at `at`
/// is for the listener.
pub fn placement(params: &AudioParams, listener: Listener, at: Vec2) -> (f32, f32) {
    let offset = at - listener.focus;
    // The camera looks down at the focus from `distance` away.
    let range = offset.length().hypot(listener.distance);
    let gain =
        (params.full_volume_distance / range.max(params.full_volume_distance)).max(params.min_gain);
    // Screen right is +x. The view is about as wide as the camera is far.
    let pan = (offset.x / listener.distance.max(1.0)).clamp(-1.0, 1.0) * params.max_pan;
    (gain, pan)
}

/// Keeps bursts of one sound from piling up.
#[derive(Default)]
pub struct Limiter {
    recent: [VecDeque<Instant>; Sound::ALL.len()],
}

impl Limiter {
    /// Whether `sound` may start now. Counts it if so.
    pub fn allow(&mut self, params: &AudioParams, sound: Sound, now: Instant) -> bool {
        if !matches!(sound, Sound::Shot | Sound::Hit | Sound::Death) {
            return true;
        }
        let recent = &mut self.recent[sound.index()];
        while recent
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= params.burst_window)
        {
            recent.pop_front();
        }
        if recent.len() >= params.burst_limit {
            return false;
        }
        recent.push_back(now);
        true
    }
}

pub struct Audio {
    /// `None` without an audio device.
    manager: Option<AudioManager>,
    /// By [`Sound::index`]. `None` for a file that didn't load.
    sounds: Vec<Option<StaticSoundData>>,
    limiter: Limiter,
    params: AudioParams,
    volume: f32,
}

impl Audio {
    /// Opens the default audio device and loads the sounds from
    /// `assets/sounds`. Never fails: what is missing is logged and stays
    /// silent.
    pub fn new(assets: &Path, volume: f32) -> Self {
        let manager = match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
            Ok(manager) => Some(manager),
            Err(e) => {
                log::warn!("no sound: {e}");
                None
            }
        };
        let dir = assets.join("sounds");
        let sounds = Sound::ALL
            .iter()
            .map(|sound| {
                let path = dir.join(sound.file());
                StaticSoundData::from_file(&path)
                    .map_err(|e| log::warn!("no sound for {sound:?}: {}: {e}", path.display()))
                    .ok()
            })
            .collect();
        let mut audio = Self {
            manager,
            sounds,
            limiter: Limiter::default(),
            params: AudioParams::default(),
            volume: -1.0,
        };
        audio.set_volume(volume);
        audio
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// Sets the overall volume, 0 (silent) to 1.
    pub fn set_volume(&mut self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        if volume == self.volume {
            return;
        }
        self.volume = volume;
        if let Some(manager) = &mut self.manager {
            manager
                .main_track()
                .set_volume(volume_db(volume), Tween::default());
        }
    }

    /// Plays a cue as heard from `listener`.
    pub fn play(&mut self, cue: Cue, listener: Listener, now: Instant) {
        let (Some(manager), Some(Some(data))) =
            (&mut self.manager, self.sounds.get(cue.sound.index()))
        else {
            return;
        };
        if self.volume <= 0.0 || !self.limiter.allow(&self.params, cue.sound, now) {
            return;
        }
        let (gain, pan) = match cue.at {
            Some(at) => placement(&self.params, listener, at),
            None => (1.0, 0.0),
        };
        // Too many sounds at once is the only way this fails; dropping one
        // is fine.
        let _ = manager.play(data.volume(gain_db(gain)).panning(pan));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_volume_slider_maps_to_decibels() {
        assert_eq!(volume_db(1.0), 0.0);
        assert_eq!(volume_db(0.0), Decibels::SILENCE.0);
        assert_eq!(volume_db(-3.0), Decibels::SILENCE.0);
        assert_eq!(volume_db(7.0), 0.0);
        // Half the slider is a quarter of the amplitude: about -12 dB.
        assert!((volume_db(0.5) + 12.04).abs() < 0.01);
        assert!(volume_db(0.2) < volume_db(0.4));
    }

    #[test]
    fn far_sounds_are_quieter_and_side_sounds_are_panned() {
        let p = AudioParams::default();
        let close = Listener {
            focus: Vec2::new(10.0, -5.0),
            distance: 30.0,
        };
        // Zoomed in on the spot: full volume, centered.
        assert_eq!(placement(&p, close, close.focus), (1.0, 0.0));
        // Zoomed out: quieter, still centered.
        let far = Listener {
            distance: 90.0,
            ..close
        };
        let (gain, pan) = placement(&p, far, far.focus);
        assert!((gain - 0.5).abs() < 1e-5 && pan == 0.0);
        // Off to the east: right speaker, and quieter with distance.
        let (near_gain, near_pan) = placement(&p, close, close.focus + Vec2::new(15.0, 0.0));
        let (far_gain, far_pan) = placement(&p, close, close.focus + Vec2::new(200.0, 0.0));
        assert!(near_pan > 0.0 && near_pan < far_pan);
        assert_eq!(far_pan, p.max_pan);
        assert!(far_gain < near_gain && near_gain <= 1.0);
        // Never silent, however far.
        assert_eq!(
            placement(&p, close, Vec2::new(-5000.0, 0.0)),
            (p.min_gain, -p.max_pan)
        );
        // North and south don't pan.
        assert_eq!(
            placement(&p, close, close.focus + Vec2::new(0.0, 40.0)).1,
            0.0
        );
    }

    #[test]
    fn a_volley_is_a_few_shots_not_twenty() {
        let p = AudioParams::default();
        let mut limiter = Limiter::default();
        let t = Instant::now();
        let allowed = (0..20)
            .filter(|_| limiter.allow(&p, Sound::Shot, t))
            .count();
        assert_eq!(allowed, p.burst_limit);
        // Other sounds have their own count; UI sounds are never limited.
        assert!(limiter.allow(&p, Sound::Hit, t));
        assert!((0..20).all(|_| limiter.allow(&p, Sound::Ack, t)));
        // After the window, shots are heard again.
        assert!(!limiter.allow(&p, Sound::Shot, t + p.burst_window / 2));
        assert!(limiter.allow(&p, Sound::Shot, t + p.burst_window));
    }

    /// The committed sounds are all there and decode.
    #[test]
    fn committed_sounds_load() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/sounds");
        for sound in Sound::ALL {
            let data = StaticSoundData::from_file(dir.join(sound.file()))
                .unwrap_or_else(|e| panic!("{sound:?}: {e}"));
            let secs = data.duration().as_secs_f32();
            assert!(secs > 0.03 && secs < 2.0, "{sound:?} lasts {secs} s");
        }
    }
}
