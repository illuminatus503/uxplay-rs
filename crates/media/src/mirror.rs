//! The picture of a mirrored screen.

use crate::pipe::{Pipe, Waker};
use crate::window::Window;
use crate::{Error, Options};
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::AppSrc;
use std::sync::Arc;
use tracing::{debug, warn};
use uxplay_protocol::mirror::{Codec, Geometry};
use uxplay_server::player::{Closed, Frame, Id, VideoFeed};

/// Frames that may wait for the decoder: some 5 seconds. If there are more, it is too slow.
const MAX_WAITING: u64 = 300;
/// How long to wait for a key frame after frames were dropped. An iPhone sends one only when
/// something changes; a broken picture for a moment is better than none.
const MAX_WITHOUT_KEY: u64 = 3_000_000_000;

pub struct Mirror {
    pub id: Id,
    pub pipe: Pipe,
}

pub struct Feed {
    source: AppSrc,
    base: u64,
    sync: bool,
    /// When frames began to be dropped.
    dropping_since: Option<u64>,
}

/// Description of the pipeline.
fn describe(options: &Options, sink: &str, codec: Codec) -> String {
    let mut text = format!("appsrc name=source ! queue ! {} ! ", options.parser);
    if let Some(rtp) = &options.video_rtp {
        text += &format!("rtph264pay {rtp}");
    } else {
        text += &format!("{} ! ", options.decoder);
        if let Some(direction) = options.flip {
            text += &format!("videoflip video-direction={direction} ! ");
        }
        let (converter, sync) = (&options.converter, options.sync_mirror);
        text += &format!("{converter} ! videoscale ! {sink} name=sink sync={sync}");
    }
    match codec {
        Codec::H264 => text.replace("h265", "h264"),
        Codec::H265 => text.replace("h264", "h265"),
    }
}

impl Mirror {
    pub fn start(
        id: Id,
        codec: Codec,
        options: &Options,
        waker: Waker,
        window: Option<Arc<Window>>,
    ) -> Result<(Self, Feed), Error> {
        let sink = options.video_sink.as_deref().unwrap_or("fakesink");
        let description = describe(options, sink, codec);
        debug!("picture: {description}");
        let pipe = Pipe::from_description(&description, waker, window)?;
        if let Ok(sink) = pipe.element("sink") {
            // A late frame is still better than no frame.
            if sink.has_property_with_type("max-lateness", i64::static_type()) {
                sink.set_property("max-lateness", -1_i64);
            }
            if sink.has_property_with_type("qos", bool::static_type()) {
                sink.set_property("qos", false);
            }
        }
        let name = match codec {
            Codec::H264 => "video/x-h264",
            Codec::H265 => "video/x-h265",
        };
        let caps = gst::Caps::builder(name)
            .field("stream-format", "byte-stream")
            .field("alignment", "au")
            .build();
        let source = live_source(&pipe, &caps)?;
        let base = pipe.play_live()?;
        let feed = Feed {
            source,
            base,
            sync: options.sync_mirror,
            dropping_since: None,
        };
        Ok((Self { id, pipe }, feed))
    }
}

/// The `appsrc` called "source" of a pipeline, set up for live data.
pub fn live_source(pipe: &Pipe, caps: &gst::Caps) -> Result<AppSrc, Error> {
    let source = pipe
        .element("source")?
        .downcast::<AppSrc>()
        .map_err(|_| Error::Missing("appsrc".into()))?;
    source.set_caps(Some(caps));
    source.set_format(gst::Format::Time);
    source.set_is_live(true);
    // The feeds have their own limit, which knows about key frames.
    source.set_max_bytes(0);
    Ok(source)
}

impl VideoFeed for Feed {
    fn push(&mut self, frame: Frame) -> Result<(), Closed> {
        let waiting = self.source.current_level_buffers();
        match self.dropping_since {
            None if waiting > MAX_WAITING => {
                warn!("the decoder is too slow: frames are dropped");
                self.dropping_since = Some(frame.time);
                return Ok(());
            }
            Some(since) => {
                let patient = frame.time.saturating_sub(since) < MAX_WITHOUT_KEY;
                if waiting > MAX_WAITING / 2 || (!frame.key && patient) {
                    return Ok(());
                }
                self.dropping_since = None;
            }
            None => {}
        }
        let mut buffer = gst::Buffer::from_mut_slice(frame.data);
        if self.sync
            && let Some(buffer) = buffer.get_mut()
        {
            // What was sent before the pipeline started is shown at once.
            let time = frame.time.saturating_sub(self.base);
            buffer.set_pts(gst::ClockTime::from_nseconds(time));
        }
        self.source.push_buffer(buffer).map_err(|_| Closed)?;
        Ok(())
    }

    fn resize(&mut self, geometry: Geometry) {
        // The new parameters are in the stream, and the elements adapt themselves.
        debug!("the picture is now {geometry:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions() {
        let options = Options {
            decoder: "avdec_h264".into(),
            flip: Some("90r"),
            sync_mirror: false,
            ..Options::default()
        };
        assert_eq!(
            describe(&options, "xvimagesink", Codec::H264),
            "appsrc name=source ! queue ! h264parse ! avdec_h264 ! videoflip video-direction=90r ! \
             videoconvert ! videoscale ! xvimagesink name=sink sync=false"
        );
        let text = describe(&options, "x", Codec::H265);
        assert!(text.contains("h265parse ! avdec_h265 "));
    }
}
