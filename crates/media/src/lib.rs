//! The player: GStreamer pipelines, owned by one thread, and the X11 window that is kept between
//! videos.

mod audio;
mod buffering;
mod cover;
mod download;
mod hold;
mod margin;
mod mirror;
mod options;
mod pipe;
mod player;
mod stretch;
mod ts;
mod video;
mod window;

pub use options::{Options, VolumeRange, gain};
pub use player::{Event, GstPlayer};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("GStreamer: {0}")]
    GStreamer(#[from] gstreamer::glib::Error),
    #[error("GStreamer: {0}")]
    Object(#[from] gstreamer::glib::BoolError),
    #[error("the pipeline does not start: {0}")]
    State(#[from] gstreamer::StateChangeError),
    #[error("the GStreamer element \"{0}\" does not exist")]
    Missing(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Checks that GStreamer has what is always needed. Returns the names of what is missing.
pub fn missing_elements(options: &Options) -> Result<Vec<String>, Error> {
    gstreamer::init()?;
    let mut needed = vec!["appsrc", "queue", "audioconvert", "audioresample", "volume"];
    needed.extend(["videoconvert", "videoscale", "avdec_aac", "avdec_alac"]);
    let first = |text: &'_ str| {
        text.split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let mut names: Vec<String> = needed.into_iter().map(str::to_owned).collect();
    names.push(first(&options.parser));
    names.push(first(&options.decoder));
    names.extend(options.video_sink.as_deref().map(first));
    names.extend(options.audio_sink.as_deref().map(first));
    if options.show_cover {
        names.extend(["imagefreeze", "textoverlay"].map(str::to_owned));
    }
    names.retain(|name| gstreamer::ElementFactory::find(name).is_none());
    Ok(names)
}

/// Whether GStreamer has an element.
pub fn has_element(name: &str) -> bool {
    gstreamer::init().is_ok() && gstreamer::ElementFactory::find(name).is_some()
}
