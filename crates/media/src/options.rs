//! How to build the pipelines.

use std::path::PathBuf;

/// Range in decibels to which the client's volume control is mapped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeRange {
    pub low: f64,
    pub high: f64,
    /// Whether half of the control means half as loud (`-taper`).
    pub taper: bool,
}

impl Default for VolumeRange {
    fn default() -> Self {
        Self {
            low: -30.0,
            high: 0.0,
            taper: false,
        }
    }
}

/// Linear gain for a volume of the client: -30 to 0 dB, or -144 for silence.
pub fn gain(client: f64, range: VolumeRange) -> f64 {
    let fraction = ((client + 30.0) / 30.0).clamp(0.0, 1.0);
    if fraction == 0.0 {
        return 0.0;
    }
    let mut db = range.low + (range.high - range.low) * fraction;
    if range.taper {
        db = db.max(range.high + 10.0 * fraction.log2());
    }
    // `volume` accepts no more than 10.
    10_f64.powf(0.05 * db).min(10.0)
}

/// Parts of the pipelines, in the syntax of `gst-launch-1.0`.
#[derive(Debug, Clone)]
pub struct Options {
    /// Title of the window.
    pub title: String,
    /// `None`: nothing is shown.
    pub video_sink: Option<String>,
    /// `None`: nothing is heard.
    pub audio_sink: Option<String>,
    /// For H.264. The names for H.265 are derived from it, as for the decoder.
    pub parser: String,
    pub decoder: String,
    pub converter: String,
    /// `videoflip` direction, if the picture must be turned.
    pub flip: Option<&'static str>,
    /// Whether the picture and the sound of a mirror wait for their time.
    pub sync_mirror: bool,
    /// Whether music waits for its time.
    pub sync_music: bool,
    /// Added to the time of the sound of a mirror, in nanoseconds.
    pub mirror_sound_delay: i64,
    /// Added to the time of music, in nanoseconds.
    pub music_delay: i64,
    /// Whether the window that we create covers the screen.
    pub fullscreen: bool,
    /// Whether the window stays after the client has left (`-nc`).
    pub keep_window: bool,
    /// Whether to show the cover of the music that is played.
    pub show_cover: bool,
    /// Where to write the cover.
    pub cover_file: Option<PathBuf>,
    /// Where to write the description of the music.
    pub metadata_file: Option<PathBuf>,
    /// 2 or 3.
    pub playbin: u8,
    pub volume: VolumeRange,
    /// End of a pipeline that sends the H.264 stream on instead of showing it.
    pub video_rtp: Option<String>,
    /// The same for the sound.
    pub audio_rtp: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            title: "UxPlay".into(),
            video_sink: Some("autovideosink".into()),
            audio_sink: Some("autoaudiosink".into()),
            parser: "h264parse".into(),
            decoder: "decodebin".into(),
            converter: "videoconvert".into(),
            flip: None,
            sync_mirror: true,
            sync_music: false,
            mirror_sound_delay: 0,
            music_delay: 0,
            fullscreen: false,
            keep_window: false,
            show_cover: false,
            cover_file: None,
            metadata_file: None,
            playbin: 3,
            volume: VolumeRange::default(),
            video_rtp: None,
            audio_rtp: None,
        }
    }
}

impl Options {
    /// Whether the video sink draws on an X11 window that we can provide.
    pub fn uses_x11_window(&self) -> bool {
        let sink = self.video_sink.as_deref().unwrap_or_default();
        sink.contains("ximagesink") || sink.contains("xvimagesink")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume() {
        let flat = VolumeRange::default();
        assert_eq!(gain(0.0, flat), 1.0);
        assert_eq!(gain(-144.0, flat), 0.0);
        assert_eq!(gain(-30.0, flat), 0.0);
        assert!((gain(-20.0, flat) - 0.1).abs() < 1e-9);
        let taper = VolumeRange {
            taper: true,
            ..flat
        };
        // Half of the control: -10 dB instead of -15 dB.
        assert!((gain(-15.0, taper) - 10_f64.powf(-0.5)).abs() < 1e-9);
        let loud = VolumeRange { high: 40.0, ..flat };
        assert_eq!(gain(0.0, loud), 10.0);
        assert!(gain(f64::NAN, flat).is_nan() || gain(f64::NAN, flat) >= 0.0);
    }

    #[test]
    fn x11() {
        let with = |sink: &str| Options {
            video_sink: Some(sink.into()),
            ..Options::default()
        };
        assert!(with("xvimagesink").uses_x11_window());
        assert!(with("ximagesink force-aspect-ratio=true").uses_x11_window());
        assert!(!with("kmssink").uses_x11_window());
        assert!(!Options::default().uses_x11_window());
    }
}
