//! The cover and the title of the music that is played.

use crate::pipe::{Pipe, Waker};
use crate::window::Window;
use crate::{Error, Options};
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::AppSrc;
use std::sync::Arc;

pub struct Cover {
    pub pipe: Pipe,
    text: gst::Element,
}

impl Cover {
    pub fn start(
        image: Vec<u8>,
        text: &str,
        options: &Options,
        waker: Waker,
        window: Option<Arc<Window>>,
    ) -> Result<Self, Error> {
        let sink = options.video_sink.as_deref().unwrap_or("fakesink");
        // The picture is still: one frame per second is enough to show a new title.
        let description = format!(
            "appsrc name=source ! decodebin ! {} ! videoscale ! imagefreeze ! \
             video/x-raw,framerate=1/1 ! textoverlay name=text shaded-background=true \
             font-desc=\"Sans, 16\" ! {} ! {sink} sync=true",
            options.converter, options.converter
        );
        let pipe = Pipe::from_description(&description, waker, window)?;
        let label = pipe.element("text")?;
        label.set_property("text", escape(text));
        let source = pipe
            .element("source")?
            .downcast::<AppSrc>()
            .map_err(|_| Error::Missing("appsrc".into()))?;
        pipe.pipeline.set_state(gst::State::Playing)?;
        // The pipeline is new, so it takes one picture and the end of the stream.
        let _ = source.push_buffer(gst::Buffer::from_mut_slice(image));
        let _ = source.end_of_stream();
        Ok(Self { pipe, text: label })
    }

    pub fn set_text(&self, text: &str) {
        self.text.set_property("text", escape(text));
    }
}

/// `textoverlay` understands Pango markup.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
