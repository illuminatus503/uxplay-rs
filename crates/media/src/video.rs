//! A video that the player downloads by itself: HLS, or a file on a web server.

use crate::buffering::Buffering;
use crate::download::Download;
use crate::pipe::{Pipe, Waker, describe};
use crate::window::Window;
use crate::{Error, Options, ts};
use gst::prelude::*;
use gstreamer as gst;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};
use uxplay_protocol::fcup::Playback;
use uxplay_server::player::Id;

/// Time in which a video must become playable.
const LOAD_TIMEOUT: Duration = Duration::from_secs(20);
/// The old playbin has no first quality, only a fixed speed in kbit/s: the best one is taken.
const CONNECTION_SPEED: u64 = 20_000;
/// A movement shorter than this is not worth a new loading, in seconds.
const NEAR: f64 = 0.5;
/// For this time after a movement, the same one again is only a repetition.
const REPEATED: Duration = Duration::from_secs(2);

/// Where the output of a video goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// The screen.
    Screen,
    /// The screen, but nothing may appear before the video replaces what is there.
    ScreenLater,
    /// Nowhere: only find out whether it can be played.
    Nowhere,
}

/// What happened to a video.
#[derive(Debug)]
pub enum Change {
    /// It can be played.
    Ready,
    Ended,
    Failed(String),
    /// A key was pressed in the window.
    Key(gst::Message),
}

pub struct Video {
    pub id: Id,
    pub url: String,
    pub output: Output,
    pub pipe: Pipe,
    /// Whether it has replaced what was on the screen.
    pub visible: bool,
    since: Instant,
    ready: bool,
    /// Whether the client wants it to move.
    playing: bool,
    /// Where to go when that becomes possible.
    pub seek: Option<f64>,
    /// Where it is going, until it is there.
    going: Option<f64>,
    /// Where it went the last time, and when it was there.
    went: Option<(f64, Instant)>,
    buffering: Buffering,
    download: Download,
    duration: Option<gst::ClockTime>,
    /// Start and end of the part where it is possible to seek.
    seekable: Option<(u64, u64)>,
}

fn sink(description: &str) -> Result<gst::Element, Error> {
    // What follows the first element cannot be used inside of playbin.
    let first = description.split('!').next().unwrap_or_default();
    Ok(gst::parse::launch(first.trim())?)
}

fn seconds(time: u64) -> f64 {
    time as f64 / 1e9
}

/// Notes the size of the picture in the log, also when the quality changes.
fn tell_quality(sink: &gst::Element) {
    let Some(pad) = sink.static_pad("sink") else {
        return;
    };
    pad.connect_caps_notify(|pad| {
        let caps = pad.current_caps();
        let size = caps.as_ref().and_then(|c| c.structure(0)).and_then(|s| {
            let size = (s.get::<i32>("width").ok()?, s.get::<i32>("height").ok()?);
            Some((size, s.get::<gst::Fraction>("framerate").ok()))
        });
        if let Some(((width, height), rate)) = size {
            let rate = rate.map_or(0.0, |r| f64::from(r.numer()) / f64::from(r.denom().max(1)));
            info!("the picture has {width}x{height} at {rate:.0} per second");
        }
    });
}

/// Start and end of the part where it is possible to seek. The outer `None`: it does not say.
fn seekable(element: &gst::Element) -> Option<Option<(u64, u64)>> {
    let mut query = gst::query::Seeking::new(gst::Format::Time);
    if !element.query(&mut query) {
        return None;
    }
    let (possible, start, end) = query.result();
    let time = |value| match value {
        gst::GenericFormattedValue::Time(time) => time.map(gst::ClockTime::nseconds),
        _ => None,
    };
    Some(time(start).zip(time(end)).filter(|_| possible))
}

/// The nearest possible place, in nanoseconds.
fn within(position: f64, (start, end): (u64, u64)) -> u64 {
    // The very end would finish the video at once.
    let last = end.saturating_sub(1000);
    ((position * 1e9) as u64).min(last).max(start)
}

impl Video {
    pub fn start(
        id: Id,
        url: &str,
        output: Output,
        options: &Options,
        speed: Option<u32>,
        waker: Waker,
        window: Option<Arc<Window>>,
    ) -> Result<Self, Error> {
        let factory = if options.playbin == 2 {
            "playbin"
        } else {
            "playbin3"
        };
        let pipeline = gst::ElementFactory::make(factory)
            .build()?
            .downcast::<gst::Pipeline>()
            .map_err(|_| Error::Missing(factory.into()))?;
        let choose = |sink: &Option<String>| match (output, sink) {
            (Output::Nowhere, _) | (_, None) => "fakesink sync=true".to_owned(),
            (_, Some(sink)) => sink.clone(),
        };
        let video_sink = sink(&choose(&options.video_sink))?;
        if output == Output::ScreenLater
            && video_sink.has_property_with_type("show-preroll-frame", bool::static_type())
        {
            video_sink.set_property("show-preroll-frame", false);
        }
        tell_quality(&video_sink);
        pipeline.set_property("video-sink", &video_sink);
        pipeline.set_property("audio-sink", sink(&choose(&options.audio_sink))?);
        let flags = pipeline.property_value("flags");
        if let Some(class) = gst::glib::FlagsClass::with_type(flags.type_())
            && let Some(flags) = class.builder_with_value(flags)
            && let Some(flags) = flags
                .set_by_nick("download")
                .set_by_nick("buffering")
                .build()
        {
            pipeline.set_property_from_value("flags", &flags);
        }
        if options.playbin == 2 {
            pipeline.set_property("connection-speed", CONNECTION_SPEED);
        }
        // A fixed speed would forbid playbin3 to change the quality.
        let download = Download::install(&pipeline, speed);
        pipeline.set_property("uri", url);
        ts::install(&pipeline);
        let pipe = Pipe::new(pipeline, waker, window)?;
        pipe.pipeline.set_state(gst::State::Paused)?;
        Ok(Self {
            id,
            url: url.to_owned(),
            output,
            pipe,
            visible: false,
            since: Instant::now(),
            ready: false,
            playing: true,
            seek: None,
            going: None,
            went: None,
            buffering: Buffering::default(),
            download,
            duration: None,
            seekable: None,
        })
    }

    pub fn set_gain(&self, gain: f64) {
        self.pipe.pipeline.set_property("volume", gain);
    }

    /// Reads the messages of the pipeline until something important happens.
    pub fn poll(&mut self) -> Option<Change> {
        while let Some(message) = self.pipe.next_message() {
            if let Some(change) = self.message(&message) {
                return Some(change);
            }
        }
        self.update_buffering(|b| b.tick(Instant::now()));
        if !self.ready && self.since.elapsed() > LOAD_TIMEOUT {
            return Some(Change::Failed("it takes too long to load".into()));
        }
        None
    }

    fn message(&mut self, message: &gst::Message) -> Option<Change> {
        use gst::MessageView as View;
        match message.view() {
            View::Error(error) => {
                if let Some(details) = error.debug() {
                    // Without the location of the video.
                    let words = details.split_whitespace().filter(|w| !w.contains("://"));
                    debug!("{}", words.collect::<Vec<_>>().join(" "));
                }
                return Some(Change::Failed(describe(error)));
            }
            View::Eos(_) => return Some(Change::Ended),
            View::Element(element) => {
                let structure = element.structure()?;
                if structure.name() == "GstNavigationMessage" {
                    return Some(Change::Key(message.clone()));
                }
                // Without a decoder for the picture, playbin would play only the sound.
                if structure.name() == "missing-plugin"
                    && let Ok(detail) = structure.get::<gst::Caps>("detail")
                    && let Some(kind) = detail.structure(0).map(|s| s.name())
                    && kind.starts_with("video/")
                {
                    return Some(Change::Failed(format!("there is no decoder for {kind}")));
                }
            }
            View::Buffering(buffering) => {
                let level = self.download.level();
                self.update_buffering(|b| b.update(buffering.percent(), level, Instant::now()));
            }
            // The playlists are here, and almost nothing else.
            View::StreamCollection(_) if !self.ready => self.start_there(message),
            View::DurationChanged(_) => self.duration = None,
            View::Latency(_) => {
                let _ = self.pipe.pipeline.recalculate_latency();
            }
            View::AsyncDone(_) => {
                self.query();
                let first = !self.ready;
                self.ready = true;
                if let Some(position) = self.going.take() {
                    self.went = Some((position, Instant::now()));
                }
                self.try_seek();
                self.apply_state();
                if first {
                    return Some(Change::Ready);
                }
            }
            _ => {}
        }
        None
    }

    fn update_buffering(&mut self, update: impl FnOnce(&mut Buffering)) {
        let before = self.buffering.is_waiting();
        update(&mut self.buffering);
        let waiting = self.buffering.is_waiting();
        if waiting != before {
            debug!(
                "the video {}",
                if waiting { "waits for data" } else { "goes on" }
            );
            self.apply_state();
        }
    }

    /// The video may now be seen.
    pub fn show(&mut self) {
        self.visible = true;
        self.apply_state();
    }

    /// Whether the client wants it to move.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        self.apply_state();
    }

    fn apply_state(&self) {
        if !self.ready || !self.visible {
            return;
        }
        let state = if self.playing && !self.buffering.is_waiting() {
            gst::State::Playing
        } else {
            gst::State::Paused
        };
        if let Err(error) = self.pipe.pipeline.set_state(state) {
            warn!("the video does not change to {state:?}: {error}");
        }
    }

    /// Goes to a position, or remembers it until the video is loaded.
    /// To be called right after `start`: the position where it begins.
    pub fn begin_at(&mut self, position: f64) {
        self.seek = Some(position).filter(|p| *p > 0.0);
    }

    pub fn seek_to(&mut self, position: f64) {
        if self.is_near(position) {
            info!("the video is already at {position:.1} s");
            return;
        }
        self.seek = Some(position);
        self.query();
        self.try_seek();
    }

    fn query(&mut self) {
        if self.duration.is_none() {
            self.duration = self.pipe.pipeline.query_duration();
        }
        if let Some(seekable) = seekable(self.pipe.pipeline.upcast_ref()) {
            self.seekable = seekable;
        }
    }

    /// Goes to the initial position before the start is loaded. If this is not possible, it goes
    /// there when the start is loaded.
    fn start_there(&mut self, message: &gst::Message) {
        let (Some(position), Some(demuxer)) = (self.seek, self.download.demuxer()) else {
            return;
        };
        if self.output == Output::Nowhere || message.src() != Some(demuxer.upcast_ref()) {
            return;
        }
        // The pipeline does not answer yet.
        let Some(Some(range)) = seekable(&demuxer) else {
            return;
        };
        let target = within(position, range);
        let event = gst::event::Seek::new(
            1.0,
            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
            gst::SeekType::Set,
            gst::ClockTime::from_nseconds(target),
            gst::SeekType::None,
            gst::ClockTime::NONE,
        );
        if demuxer.send_event(event) {
            info!("the video begins at {:.1} s", seconds(target));
            self.seek = None;
            self.going = Some(seconds(target));
        }
    }

    /// Measured speed of the network, in bits per second.
    pub fn speed(&self) -> Option<u32> {
        self.download.speed()
    }

    /// Whether it is there, or almost, or on its way.
    fn is_near(&self, position: f64) -> bool {
        let near = |other: f64| (position - other).abs() < NEAR;
        if self.seek.is_some() {
            return false;
        }
        if let Some(going) = self.going {
            return near(going);
        }
        if !self.ready {
            return false;
        }
        self.went
            .is_some_and(|(went, at)| near(went) && at.elapsed() < REPEATED)
            || self
                .pipe
                .pipeline
                .query_position::<gst::ClockTime>()
                .is_some_and(|now| near(seconds(now.nseconds())))
    }

    fn try_seek(&mut self) {
        if !self.ready || self.output == Output::Nowhere {
            return;
        }
        let (Some(position), Some((start, end))) = (self.seek, self.seekable) else {
            return;
        };
        let target = within(position, (start, end));
        info!("the video goes to {:.1} s", seconds(target));
        self.seek = None;
        let flags = gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE;
        let target = gst::ClockTime::from_nseconds(target);
        if self.pipe.pipeline.seek_simple(flags, target).is_err() {
            warn!("the video cannot go there");
        } else {
            self.going = Some(seconds(target.nseconds()));
        }
    }

    /// What the client is told.
    pub fn state(&mut self) -> Option<Playback> {
        if !self.visible {
            return None;
        }
        self.query();
        let position: Option<gst::ClockTime> = self.pipe.pipeline.query_position();
        // While it moves to another place, it says 0.
        let position = self
            .seek
            .or(self.going)
            .unwrap_or_else(|| position.map_or(0.0, |p| seconds(p.nseconds())));
        Some(Playback {
            duration: self.duration.map_or(0.0, |d| seconds(d.nseconds())),
            position,
            // Also while it waits for data: otherwise the client believes that it is paused.
            rate: if self.playing { 1.0 } else { 0.0 },
            ready: true,
            buffer_empty: self.buffering.is_empty(),
            buffer_full: self.buffering.is_full(),
            seekable: self.seekable.map_or((0.0, 0.0), |(start, end)| {
                (seconds(start), seconds(end.saturating_sub(start)))
            }),
        })
    }
}
