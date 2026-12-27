//! The element that downloads HLS, `hlsdemux2`, which `playbin3` hides.
//!
//! It is needed to choose the first quality, to know how much film is there in seconds, and to go
//! to the initial position before anything is shown.

use gst::prelude::*;
use gstreamer as gst;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Quality at the start while the speed of the network is not known: the best one that is allowed.
const START: u32 = 20_000_000;
/// The lowest one that is taken because of the last video: a bad moment must not ruin the next.
const LOWEST_START: u32 = 2_500_000;
/// Part of the measured speed that a video may need. All of it, because playlists tell the peak
/// and up to 30 s are downloaded in advance; with the usual 0.8 the quality is lower than needed.
const USABLE: f32 = 1.0;

type Demuxer = gst::glib::WeakRef<gst::Element>;

pub struct Download(Arc<Mutex<Option<Demuxer>>>);

impl Download {
    /// `speed` is what the last video measured, in bits per second.
    pub fn install(playbin: &gst::Pipeline, speed: Option<u32>) -> Self {
        let found = Arc::new(Mutex::new(None));
        let place = Arc::clone(&found);
        let bitrate = start_bitrate(speed);
        playbin.connect_deep_element_added(move |_, _, element| {
            if element.factory().is_some_and(|f| f.name() == "hlsdemux2") {
                element.set_property("start-bitrate", bitrate);
                element.set_property("bandwidth-target-ratio", USABLE);
                *place.lock().unwrap_or_else(PoisonError::into_inner) = Some(element.downgrade());
            }
        });
        Self(found)
    }

    pub fn demuxer(&self) -> Option<gst::Element> {
        let found = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        found.as_ref()?.upgrade()
    }

    /// How much film is downloaded and not yet used.
    pub fn level(&self) -> Option<Duration> {
        let demuxer = self.demuxer()?;
        ["current-level-time-video", "current-level-time-audio"]
            .into_iter()
            .map(|name| demuxer.property::<u64>(name))
            // A video may have no sound. The percentage tells when a stream that exists is empty.
            .filter(|level| *level > 0)
            .min()
            .map(Duration::from_nanos)
    }

    /// Measured speed of the network, in bits per second.
    pub fn speed(&self) -> Option<u32> {
        let speed: u32 = self.demuxer()?.property("current-bandwidth");
        Some(speed).filter(|speed| *speed > 0)
    }
}

fn start_bitrate(speed: Option<u32>) -> u32 {
    speed.map_or(START, |speed| speed.clamp(LOWEST_START, START))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_quality() {
        assert_eq!(start_bitrate(None), START);
        assert_eq!(start_bitrate(Some(10_000_000)), 10_000_000);
        assert_eq!(start_bitrate(Some(100_000)), LOWEST_START);
        assert_eq!(start_bitrate(Some(u32::MAX)), START);
    }
}
