//! What all pipelines have in common.

use crate::Error;
use crate::player::Command;
use crate::window::Window;
use gst::prelude::*;
use gst_video::prelude::*;
use gstreamer as gst;
use gstreamer_video as gst_video;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use tracing::warn;

/// Tells the player thread that a bus has messages. Never waits.
#[derive(Clone)]
pub struct Waker {
    pending: Arc<AtomicBool>,
    sender: Sender<Command>,
}

impl Waker {
    pub fn new(sender: Sender<Command>) -> Self {
        Self {
            pending: Arc::default(),
            sender,
        }
    }

    fn wake(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            // Fails only if the player has ended.
            let _ = self.sender.send(Command::Wake);
        }
    }

    /// To be called before the buses are read.
    pub fn clear(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

/// A pipeline that is stopped when it is dropped.
pub struct Pipe {
    pub pipeline: gst::Pipeline,
    bus: gst::Bus,
    messages: Receiver<gst::Message>,
}

impl Pipe {
    pub fn new(
        pipeline: gst::Pipeline,
        waker: Waker,
        window: Option<Arc<Window>>,
    ) -> Result<Self, Error> {
        let clock = gst::SystemClock::obtain();
        // The clock of all our times. It never jumps, unlike the time of day.
        clock.set_property("clock-type", gst::ClockType::Monotonic);
        pipeline.use_clock(Some(&clock));
        let bus = pipeline.bus().ok_or_else(|| Error::Missing("bus".into()))?;
        let (sender, messages) = mpsc::channel();
        bus.set_sync_handler(move |_, message| {
            if let Some(window) = &window
                && gst_video::is_video_overlay_prepare_window_handle_message(message)
            {
                give_window(message, window);
                return gst::BusSyncReply::Drop;
            }
            use gst::MessageView as View;
            let wanted = matches!(
                message.view(),
                View::Error(_)
                    | View::Warning(_)
                    | View::Eos(_)
                    | View::AsyncDone(_)
                    | View::Buffering(_)
                    | View::DurationChanged(_)
                    | View::Latency(_)
                    | View::StreamCollection(_)
                    | View::Element(_)
            );
            if wanted {
                // Our own queue, because the bus would get the message only after the wake-up.
                let _ = sender.send(message.clone());
                waker.wake();
            }
            gst::BusSyncReply::Drop
        });
        Ok(Self {
            pipeline,
            bus,
            messages,
        })
    }

    pub fn from_description(
        description: &str,
        waker: Waker,
        window: Option<Arc<Window>>,
    ) -> Result<Self, Error> {
        let element = gst::parse::launch(description)?;
        let pipeline = element
            .downcast::<gst::Pipeline>()
            .map_err(|_| Error::Missing(description.to_owned()))?;
        Self::new(pipeline, waker, window)
    }

    /// Starts a live pipeline. Returns the time of the clock that is its time zero.
    pub fn play_live(&self) -> Result<u64, Error> {
        let base = uxplay_server::clock::now();
        // Without a start time, the pipeline keeps the base time that it is given.
        self.pipeline.set_start_time(gst::ClockTime::NONE);
        self.pipeline
            .set_base_time(gst::ClockTime::from_nseconds(base));
        self.pipeline.set_state(gst::State::Playing)?;
        Ok(base)
    }

    pub fn next_message(&self) -> Option<gst::Message> {
        self.messages.try_recv().ok()
    }

    pub fn element(&self, name: &str) -> Result<gst::Element, Error> {
        self.pipeline
            .by_name(name)
            .ok_or_else(|| Error::Missing(name.to_owned()))
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        if let Err(error) = self.pipeline.set_state(gst::State::Null) {
            warn!("a pipeline does not stop: {error}");
        }
        self.bus.unset_sync_handler();
    }
}

/// Gives our window to the sink that asks for one.
fn give_window(message: &gst::Message, window: &Window) {
    let overlay = message
        .src()
        .and_then(|src| src.dynamic_cast_ref::<gst_video::VideoOverlay>());
    if let (Some(overlay), Some(id)) = (overlay, window.acquire()) {
        // SAFETY: `id` is a window of this X server. It is only destroyed by the player thread,
        // after the pipelines that use it have stopped.
        unsafe { overlay.set_window_handle(id as usize) };
    }
}

/// Text of an error message, for the log.
pub fn describe(error: &gst::message::Error) -> String {
    let source = error.src().map(|s| s.name().to_string());
    format!("{}: {}", source.unwrap_or_default(), error.error())
}
