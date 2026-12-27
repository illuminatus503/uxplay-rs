//! What the server needs from the rest of the program. The implementations are in other crates,
//! and in the tests of this one.

use uxplay_protocol::audio;
use uxplay_protocol::dmap::Track;
use uxplay_protocol::fcup::Playback;
use uxplay_protocol::mirror::{self, Geometry};

/// Identifies a stream or a video. A new one is made each time, so that a late command about an
/// old one can be recognised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub u64);

/// The stream has been replaced or its pipeline has failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

/// One picture of a mirroring stream.
#[derive(Debug)]
pub struct Frame {
    /// Access unit in Annex B format.
    pub data: Vec<u8>,
    /// Local monotonic time in nanoseconds.
    pub time: u64,
    pub key: bool,
}

/// Where a mirroring stream delivers its pictures. Dropping it does not stop the stream.
pub trait VideoFeed: Send {
    fn push(&mut self, frame: Frame) -> Result<(), Closed>;
    /// The size of the picture changed, for example because the phone was rotated.
    fn resize(&mut self, geometry: Geometry);
}

/// One packet of an audio stream.
#[derive(Debug)]
pub struct Sound {
    pub data: Vec<u8>,
    /// Local monotonic time in nanoseconds.
    pub time: u64,
    pub rtp_time: u32,
    pub discontinuity: bool,
}

/// What went wrong with the sound that is played as it arrives, since the last time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Playout {
    /// Times that a packet came after its moment.
    pub breaks: u32,
    /// Packets that came much too late, and were not played.
    pub dropped: u32,
}

pub trait AudioFeed: Send {
    fn push(&mut self, sound: Sound) -> Result<(), Closed>;

    /// A packet that had been lost arrived this number of nanoseconds after it was missed, and
    /// that was too late.
    fn resend_needed(&mut self, _time: u64) {}

    /// `None` if the client decides when to play the sound.
    fn playout(&mut self) -> Option<Playout> {
        None
    }

    /// Nanoseconds between the arrival of a packet, if it is not late, and its sound. `None` if
    /// the client decides when to play it.
    fn margin(&self) -> Option<u64> {
        None
    }
}

/// What an audio stream contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    pub codec: audio::Codec,
    /// Whether it is the sound of a mirrored screen, and not music.
    pub with_screen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum VideoState {
    /// There is no such video, or it is not known yet whether it can be played.
    #[default]
    Loading,
    Playing(Playback),
    /// It played to its end, after this time in seconds.
    Ended(f64),
    /// It was stopped, or could not be played.
    Finished,
}

/// The media side. Methods return at once, except `open_video` and `open_audio`, which are
/// called from the threads of the streams and not while the session is locked.
pub trait Player: Send + Sync {
    /// Starts to show a mirroring stream, in place of what was on the screen.
    fn open_video(
        &self,
        id: Id,
        codec: mirror::Codec,
        geometry: Geometry,
    ) -> Option<Box<dyn VideoFeed>>;
    fn open_audio(&self, id: Id, format: AudioFormat) -> Option<Box<dyn AudioFeed>>;
    /// Ends a mirroring or audio stream, if it is still the current one.
    fn close_stream(&self, id: Id);
    /// The client's screen went to sleep, or woke up.
    fn pause_stream(&self, id: Id, paused: bool);
    /// Discards sound that has not been heard yet.
    fn flush_audio(&self, id: Id);
    /// Volume in the client's units: -30 to 0 dB, or -144 for silence.
    fn set_volume(&self, db: f64);

    /// Loads a video. What is on the screen stays until the video is known to be playable.
    fn play(&self, id: Id, url: &str, start: f64);
    /// Ends this video, and any older one that is still on the screen because this one was loading.
    fn stop(&self, id: Id);
    fn seek(&self, id: Id, position: f64);
    fn set_rate(&self, id: Id, rate: f64);
    /// State of a video, from a snapshot: it never waits for the pipeline.
    fn video_state(&self, id: Id) -> VideoState;

    /// Number of open connections of clients, each time that it changes.
    fn set_clients(&self, count: usize);

    fn metadata(&self, track: Track);
    /// JPEG or PNG image. `None` when the music ends.
    fn artwork(&self, image: Option<Vec<u8>>);
    /// Start, current position and end of the track, as RTP times.
    fn progress(&self, start: u32, current: u32, end: u32);
}

/// Who wants to connect.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Client {
    pub device_id: String,
    pub name: String,
    pub model: String,
}

/// Decisions and notices for the program around the server.
pub trait Host: Send + Sync {
    fn admit(&self, _client: &Client) -> bool {
        true
    }
    /// Shows a PIN or a password that the client must type.
    fn show_pin(&self, _pin: &str) {}
    /// Whether a client with this key (in base64) was paired earlier.
    fn is_registered(&self, _key: &str) -> bool {
        true
    }
    fn register(&self, _key: &str, _client: &Client) {}
    /// How to send commands to the client's music player: DACP-ID and Active-Remote. `None` when
    /// the client is gone.
    fn remote_control(&self, _ids: Option<(&str, &str)>) {}
    /// A client was disconnected after its video. It may keep this receiver chosen for its sound
    /// until the receiver disappears.
    fn release_client(&self) {}
}
