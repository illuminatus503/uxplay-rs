//! The thread that owns everything that is seen and heard.
//!
//! Streams and videos have ids that grow with time. When two of them want the screen, the newer
//! one gets it, whatever the order in which their commands arrive.

use crate::audio::Audio;
use crate::cover::Cover;
use crate::hold::Use;
use crate::mirror::Mirror;
use crate::options::gain;
use crate::pipe::{Waker, describe};
use crate::video::{Change, Output, Video};
use crate::window::Window;
use crate::{Error, Options};
use gst::prelude::*;
use gst_video::{NavigationEvent, NavigationMessage};
use gstreamer as gst;
use gstreamer_video as gst_video;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};
use uxplay_protocol::dmap::Track;
use uxplay_protocol::mirror::{Codec, Geometry};
use uxplay_server::player::{AudioFeed, AudioFormat, Id, Player, VideoFeed, VideoState};

/// Longest wait of a stream for its pipeline.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

/// What the program around the player must know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The user closed the window: the client must be disconnected.
    WindowClosed,
    /// The picture of the mirror cannot be shown: the client must be disconnected.
    MirrorFailed,
    /// The player has a defect and has ended: the program must be started again.
    Crashed,
    /// Whether there is a moving picture on the screen, which must then stay on.
    Showing(bool),
}

pub enum Command {
    /// A bus has messages.
    Wake,
    OpenVideo(Id, Codec, SyncSender<Option<Box<dyn VideoFeed>>>),
    OpenAudio(Id, AudioFormat, SyncSender<Option<Box<dyn AudioFeed>>>),
    Close(Id),
    Pause(Id, bool),
    Flush(Id),
    Volume(f64),
    Play(Id, String, f64),
    Stop(Id),
    Seek(Id, f64),
    Rate(Id, f64),
    /// Open connections of clients.
    Clients(usize),
    /// Title, and the whole description.
    Metadata(String, String),
    /// The image is in [`Shared::artwork`].
    Artwork,
    Quit,
}

/// What the player thread and the others both use. The locks are held only for a moment.
#[derive(Default)]
struct Shared {
    /// State of the last video.
    video: Mutex<(Option<Id>, VideoState)>,
    /// Only the last image, because they are large.
    artwork: Mutex<Option<Vec<u8>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Handle of the player thread, which ends when this is dropped.
pub struct GstPlayer {
    commands: Sender<Command>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl GstPlayer {
    /// `on_event` is called from the player thread and must not wait for it.
    pub fn start(
        options: Options,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> Result<Self, Error> {
        gst::init()?;
        let (commands, receiver) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let window = options.uses_x11_window().then(|| {
            Arc::new(Window::new(
                &options.title,
                options.fullscreen,
                options.keep_window,
            ))
        });
        let mut actor = Actor {
            waker: Waker::new(commands.clone()),
            window,
            options,
            shared: Arc::clone(&shared),
            on_event: Box::new(on_event),
            volume: 0.0,
            mirror: None,
            audio: None,
            preparing: None,
            video: None,
            speed: None,
            cover: None,
            title: String::new(),
            image: None,
            showing: false,
            alt_pressed: false,
            last_window_check: Instant::now(),
        };
        let thread = thread::Builder::new()
            .name("player".into())
            .spawn(move || {
                let run = AssertUnwindSafe(|| actor.run(&receiver));
                if catch_unwind(run).is_err() {
                    (actor.on_event)(Event::Crashed);
                }
            })?;
        Ok(Self {
            commands,
            shared,
            thread: Some(thread),
        })
    }

    fn send(&self, command: Command) {
        if self.commands.send(command).is_err() {
            error!("the player has ended");
        }
    }

    fn ask<T>(&self, command: impl FnOnce(SyncSender<Option<T>>) -> Command) -> Option<T> {
        let (sender, receiver) = mpsc::sync_channel(1);
        self.send(command(sender));
        receiver.recv_timeout(OPEN_TIMEOUT).ok().flatten()
    }
}

impl Drop for GstPlayer {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            error!("the player thread panicked");
        }
    }
}

impl Player for GstPlayer {
    fn open_video(&self, id: Id, codec: Codec, _: Geometry) -> Option<Box<dyn VideoFeed>> {
        self.ask(|reply| Command::OpenVideo(id, codec, reply))
    }
    fn open_audio(&self, id: Id, format: AudioFormat) -> Option<Box<dyn AudioFeed>> {
        self.ask(|reply| Command::OpenAudio(id, format, reply))
    }
    fn close_stream(&self, id: Id) {
        self.send(Command::Close(id));
    }
    fn pause_stream(&self, id: Id, paused: bool) {
        self.send(Command::Pause(id, paused));
    }
    fn flush_audio(&self, id: Id) {
        self.send(Command::Flush(id));
    }
    fn set_volume(&self, db: f64) {
        self.send(Command::Volume(db));
    }
    fn play(&self, id: Id, url: &str, start: f64) {
        *lock(&self.shared.video) = (Some(id), VideoState::Loading);
        self.send(Command::Play(id, url.to_owned(), start));
    }
    fn stop(&self, id: Id) {
        self.send(Command::Stop(id));
    }
    fn seek(&self, id: Id, position: f64) {
        self.send(Command::Seek(id, position));
    }
    fn set_rate(&self, id: Id, rate: f64) {
        self.send(Command::Rate(id, rate));
    }
    fn video_state(&self, id: Id) -> VideoState {
        let (current, state) = *lock(&self.shared.video);
        if current == Some(id) {
            state
        } else {
            VideoState::Finished
        }
    }
    fn set_clients(&self, count: usize) {
        self.send(Command::Clients(count));
    }
    fn metadata(&self, track: Track) {
        let artist = track.get("Artist").map(|a| format!("{a}: "));
        let title = track.get("Title").map(|t| format!("\"{t}\""));
        let text = artist.unwrap_or_default() + &title.unwrap_or_default();
        self.send(Command::Metadata(text, track.to_string()));
    }
    fn artwork(&self, image: Option<Vec<u8>>) {
        *lock(&self.shared.artwork) = image;
        self.send(Command::Artwork);
    }
    fn progress(&self, _: u32, _: u32, _: u32) {}
}

struct Actor {
    options: Options,
    waker: Waker,
    window: Option<Arc<Window>>,
    shared: Arc<Shared>,
    on_event: Box<dyn Fn(Event) + Send>,
    /// In the client's units.
    volume: f64,
    mirror: Option<Mirror>,
    audio: Option<Audio>,
    /// A video that is not visible yet. It may exist together with a mirror.
    preparing: Option<Video>,
    video: Option<Video>,
    /// Speed of the network that the last video measured, in bits per second.
    speed: Option<u32>,
    cover: Option<Cover>,
    title: String,
    image: Option<Vec<u8>>,
    showing: bool,
    alt_pressed: bool,
    last_window_check: Instant,
}

impl Actor {
    fn run(&mut self, commands: &Receiver<Command>) {
        loop {
            let window_open = self.window.as_ref().is_some_and(|w| w.is_open());
            let busy = window_open || self.video.is_some() || self.preparing.is_some();
            let wait = Duration::from_millis(if busy { 200 } else { 1000 });
            match commands.recv_timeout(wait) {
                Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(command) => self.command(command),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.waker.clear();
            self.poll_streams();
            self.poll_videos();
            self.update_window();
            if window_open && self.last_window_check.elapsed() >= Duration::from_millis(150) {
                self.last_window_check = Instant::now();
                self.check_window();
            }
            self.report_showing();
        }
        self.stop_everything();
        if let Some(window) = &self.window {
            window.close();
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Wake | Command::Quit => {}
            Command::OpenVideo(id, codec, reply) => {
                let feed = self.open_video(id, codec);
                // Nobody is there if the stream was closed in the meantime.
                let _ = reply.send(feed);
            }
            Command::OpenAudio(id, format, reply) => {
                let feed = self.open_audio(id, format);
                let _ = reply.send(feed);
            }
            Command::Close(id) => {
                if self.mirror.as_ref().is_some_and(|m| m.id == id) {
                    self.mirror = None;
                }
                if self.audio.as_ref().is_some_and(|a| a.id == id) {
                    self.audio = None;
                }
            }
            Command::Pause(id, paused) => {
                if let Some(mirror) = self.mirror.as_ref().filter(|m| m.id == id) {
                    let state = if paused {
                        gst::State::Paused
                    } else {
                        gst::State::Playing
                    };
                    if let Err(error) = mirror.pipe.pipeline.set_state(state) {
                        warn!("the mirror does not change to {state:?}: {error}");
                    }
                }
            }
            Command::Flush(id) => {
                if let Some(audio) = self.audio.as_ref().filter(|a| a.id == id) {
                    audio.flush();
                }
            }
            Command::Volume(volume) => {
                self.volume = volume;
                let gain = self.gain();
                if let Some(audio) = &self.audio {
                    audio.set_gain(gain);
                }
                for video in self.video.iter().chain(&self.preparing) {
                    video.set_gain(gain);
                }
            }
            Command::Play(id, url, start) => self.play(id, &url, start),
            Command::Stop(id) => {
                // Also an older one, which was still on the screen while this one was loading.
                if self.preparing.as_ref().is_some_and(|v| v.id <= id) {
                    self.preparing = None;
                    self.set_state(id, VideoState::Finished);
                }
                if self.video.as_ref().is_some_and(|v| v.id <= id) {
                    self.video = None;
                    self.set_state(id, VideoState::Finished);
                }
            }
            Command::Seek(id, position) => {
                if let Some(video) = self.find_video(id) {
                    video.seek_to(position);
                }
            }
            Command::Rate(id, rate) => {
                if let Some(video) = self.find_video(id) {
                    video.set_playing(rate > 0.0);
                }
            }
            Command::Clients(count) => {
                if let Some(window) = &self.window {
                    window.set_clients(count);
                }
            }
            Command::Metadata(title, description) => {
                write_file(self.options.metadata_file.as_ref(), description.as_bytes());
                self.title = title;
                if let Some(cover) = &self.cover {
                    cover.set_text(&self.title);
                }
            }
            Command::Artwork => {
                self.image = lock(&self.shared.artwork).take();
                let image = self.image.as_deref().unwrap_or_default();
                write_file(self.options.cover_file.as_ref(), image);
                self.show_cover();
            }
        }
    }

    fn gain(&self) -> f64 {
        gain(self.volume, self.options.volume)
    }

    fn find_video(&mut self, id: Id) -> Option<&mut Video> {
        let mut videos = self.preparing.iter_mut().chain(&mut self.video);
        videos.find(|video| video.id == id)
    }

    fn set_state(&self, id: Id, state: VideoState) {
        let mut video = lock(&self.shared.video);
        // A newer video may have been asked for.
        if video.0 == Some(id) {
            video.1 = state;
        }
    }

    // ---- Mirror and music ----

    fn open_video(&mut self, id: Id, codec: Codec) -> Option<Box<dyn VideoFeed>> {
        self.options.video_sink.as_ref()?;
        if self.video.as_ref().is_some_and(|video| video.id > id) {
            debug!("a newer video is on the screen: the mirror stays hidden");
            return None;
        }
        self.cover = None;
        // The mirror is newer than these.
        if let Some(video) = self.video.take() {
            self.set_state(video.id, VideoState::Finished);
        }
        if let Some(video) = self.preparing.take_if(|video| video.id < id) {
            self.set_state(video.id, VideoState::Finished);
        }
        // Its sink must release the screen before the next one takes it.
        self.mirror = None;
        let (waker, window) = (self.waker.clone(), self.window.clone());
        match Mirror::start(id, codec, &self.options, waker, window) {
            Ok((mirror, feed)) => {
                self.mirror = Some(mirror);
                Some(Box::new(feed))
            }
            Err(error) => {
                error!("the mirror cannot be shown: {error}");
                (self.on_event)(Event::MirrorFailed);
                None
            }
        }
    }

    fn open_audio(&mut self, id: Id, format: AudioFormat) -> Option<Box<dyn AudioFeed>> {
        self.options.audio_sink.as_ref()?;
        if self.video.as_ref().is_some_and(|video| video.id > id) {
            return None;
        }
        self.audio = None;
        match Audio::start(id, format, self.gain(), &self.options, self.waker.clone()) {
            Ok((audio, feed)) => {
                self.audio = Some(audio);
                self.show_cover();
                Some(Box::new(feed))
            }
            Err(error) => {
                warn!("there is no sound: {error}");
                None
            }
        }
    }

    fn poll_streams(&mut self) {
        let mut mirror_failed = None;
        let mut keys = Vec::new();
        while let Some(message) = self.mirror.as_ref().and_then(|m| m.pipe.next_message()) {
            match message.view() {
                gst::MessageView::Error(error) => {
                    mirror_failed = Some(describe(error));
                    break;
                }
                gst::MessageView::Element(_) => keys.push(message.clone()),
                gst::MessageView::Latency(_) => {
                    if let Some(mirror) = &self.mirror {
                        let _ = mirror.pipe.pipeline.recalculate_latency();
                    }
                }
                _ => {}
            }
        }
        for message in keys {
            self.key_press(&message);
        }
        if let Some(reason) = mirror_failed {
            error!("the mirror failed: {reason}");
            self.mirror = None;
            (self.on_event)(Event::MirrorFailed);
        }
        while let Some(message) = self.audio.as_ref().and_then(|a| a.pipe.next_message()) {
            match message.view() {
                // The picture goes on. The stream will ask for a new pipeline.
                gst::MessageView::Error(error) => {
                    warn!("the sound failed: {}", describe(error));
                    self.audio = None;
                }
                gst::MessageView::Latency(_) => {
                    if let Some(audio) = &self.audio {
                        let _ = audio.pipe.pipeline.recalculate_latency();
                    }
                }
                _ => {}
            }
        }
        while let Some(message) = self.cover.as_ref().and_then(|c| c.pipe.next_message()) {
            if let gst::MessageView::Error(error) = message.view() {
                warn!("the cover cannot be shown: {}", describe(error));
                self.cover = None;
            }
        }
    }

    fn show_cover(&mut self) {
        let free = self.mirror.is_none() && self.video.is_none();
        self.cover = None;
        let image = self.image.clone().filter(|_| {
            free && self.options.show_cover
                && self.options.video_sink.is_some()
                && self.audio.is_some()
        });
        let Some(image) = image else {
            return;
        };
        let (waker, window) = (self.waker.clone(), self.window.clone());
        match Cover::start(image, &self.title, &self.options, waker, window) {
            Ok(cover) => self.cover = Some(cover),
            Err(error) => warn!("the cover cannot be shown: {error}"),
        }
    }

    // ---- Videos ----

    fn play(&mut self, id: Id, url: &str, start: f64) {
        info!("loading the video");
        self.preparing = None;
        // Only one video at a time: the old one ends here, and the window stays.
        if let Some(old) = self.video.take() {
            self.set_state(old.id, VideoState::Finished);
        }
        // It must turn black before the next pipeline draws on it.
        self.update_window();
        let output = match (&self.mirror, &self.window) {
            (None, _) => Output::Screen,
            (Some(_), Some(_)) => Output::ScreenLater,
            // Other sinks cannot share the screen.
            (Some(_), None) => Output::Nowhere,
        };
        self.prepare(id, url, start, output);
    }

    fn prepare(&mut self, id: Id, url: &str, start: f64, output: Output) {
        let (waker, window) = (self.waker.clone(), self.window.clone());
        match Video::start(id, url, output, &self.options, self.speed, waker, window) {
            Ok(mut video) => {
                video.begin_at(start);
                video.set_gain(self.gain());
                self.preparing = Some(video);
            }
            Err(error) => self.video_failed(id, &error.to_string()),
        }
    }

    fn video_failed(&mut self, id: Id, reason: &str) {
        error!("the video cannot be played: {reason}");
        self.set_state(id, VideoState::Finished);
    }

    fn poll_videos(&mut self) {
        while let Some(video) = &mut self.preparing {
            let id = video.id;
            match video.poll() {
                None => break,
                Some(Change::Ready) => self.show_video(),
                Some(Change::Key(_)) => {}
                Some(Change::Ended) => {
                    self.preparing = None;
                    self.video_failed(id, "it is empty");
                }
                Some(Change::Failed(reason)) => {
                    self.preparing = None;
                    self.video_failed(id, &reason);
                }
            }
        }
        while let Some(video) = &mut self.video {
            let id = video.id;
            match video.poll() {
                None => break,
                Some(Change::Ready) => {}
                Some(Change::Key(message)) => self.key_press(&message),
                Some(Change::Ended) => {
                    info!("end of the video");
                    self.video = None;
                    let state = lock(&self.shared.video).1;
                    let state = match state {
                        VideoState::Playing(last) if last.duration > 0.0 => {
                            VideoState::Ended(last.duration)
                        }
                        _ => VideoState::Finished,
                    };
                    self.set_state(id, state);
                }
                Some(Change::Failed(reason)) => {
                    self.video = None;
                    self.video_failed(id, &reason);
                }
            }
        }
        self.speed = self.video.as_ref().and_then(Video::speed).or(self.speed);
        if let Some(video) = &mut self.video
            && let Some(state) = video.state()
        {
            let id = video.id;
            self.set_state(id, VideoState::Playing(state));
        }
    }

    /// The video that was being prepared can be played: it gets the screen and the sound.
    fn show_video(&mut self) {
        let Some(mut video) = self.preparing.take() else {
            return;
        };
        self.mirror = None;
        self.audio = None;
        self.cover = None;
        if video.output == Output::Nowhere {
            // It was only a test. Now for real, from the position that is wanted by now.
            let (id, url) = (video.id, video.url.clone());
            let start = video.seek.unwrap_or(0.0);
            let playing = video.is_playing();
            drop(video);
            self.prepare(id, &url, start, Output::Screen);
            if let Some(video) = &mut self.preparing {
                video.set_playing(playing);
            }
            return;
        }
        info!("the video starts");
        video.show();
        self.video = Some(video);
    }

    // ---- Window ----

    /// Tells the window what is there now. Called after every change, so none can be forgotten.
    fn update_window(&self) {
        if let Some(window) = &self.window {
            let visible = self.mirror.is_some() || self.video.is_some() || self.cover.is_some();
            window.set_use(match (visible, &self.preparing) {
                (true, _) => Use::Visible,
                (false, Some(_)) => Use::Loading,
                (false, None) => Use::Nothing,
            });
        }
    }

    fn check_window(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if window.is_closed_by_user() {
            info!("the window was closed");
            self.stop_everything();
            window.close();
            (self.on_event)(Event::WindowClosed);
        } else if window.is_expired() {
            window.close();
        }
    }

    fn stop_everything(&mut self) {
        for video in self.preparing.take().into_iter().chain(self.video.take()) {
            self.set_state(video.id, VideoState::Finished);
        }
        self.mirror = None;
        self.audio = None;
        self.cover = None;
    }

    /// F11 and Alt+Return change between a window and the full screen.
    fn key_press(&mut self, message: &gst::Message) {
        let Ok(NavigationMessage::Event(event)) = NavigationMessage::parse(message) else {
            return;
        };
        match NavigationEvent::parse(&event.event) {
            Ok(NavigationEvent::KeyPress { key, .. }) => match key.as_str() {
                "Alt_L" => self.alt_pressed = true,
                "F11" => self.toggle_fullscreen(),
                "Return" if self.alt_pressed => self.toggle_fullscreen(),
                _ => {}
            },
            Ok(NavigationEvent::KeyRelease { key, .. }) if key == "Alt_L" => {
                self.alt_pressed = false;
            }
            _ => {}
        }
    }

    fn toggle_fullscreen(&self) {
        if let Some(window) = &self.window {
            window.toggle_fullscreen();
        }
    }

    fn report_showing(&mut self) {
        let showing = self.mirror.is_some() || self.video.is_some();
        if showing != self.showing {
            self.showing = showing;
            (self.on_event)(Event::Showing(showing));
        }
    }
}

fn write_file(file: Option<&PathBuf>, contents: &[u8]) {
    if let Some(file) = file
        && let Err(error) = std::fs::write(file, contents)
    {
        warn!("cannot write {}: {error}", file.display());
    }
}
