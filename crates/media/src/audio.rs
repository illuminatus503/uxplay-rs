//! The sound of a mirrored screen, and music.

use crate::mirror::live_source;
use crate::pipe::{Pipe, Waker};
use crate::{Error, Options};
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::AppSrc;
use tracing::debug;
use uxplay_protocol::audio::Codec;
use uxplay_server::player::{AudioFeed, AudioFormat, Closed, Id, Sound};

/// Packets that may wait: at least 10 seconds.
const MAX_WAITING: u64 = 1500;

pub struct Audio {
    pub id: Id,
    pub pipe: Pipe,
    volume: gst::Element,
}

pub struct Feed {
    source: AppSrc,
    codec: Codec,
    base: u64,
    sync: bool,
    delay: i64,
}

const fn caps(codec: Codec) -> &'static str {
    match codec {
        Codec::Pcm => "audio/x-raw,format=S16LE,layout=interleaved,rate=(int)44100,channels=(int)2",
        // `codec_data` is the ALAC cookie: 352 samples per packet, 16 bits.
        Codec::Alac => {
            "audio/x-alac,mpegversion=(int)4,channels=(int)2,rate=(int)44100,stream-format=raw,\
             codec_data=(buffer)00000024616c616300000000000001600010280a0e0200ff0000000000000000\
             0000ac44"
        }
        // `codec_data` is the configuration of ISO 14496-3, section 1.6.2.1.
        Codec::AacLc => {
            "audio/mpeg,mpegversion=(int)4,channels=(int)2,rate=(int)44100,stream-format=raw,\
             codec_data=(buffer)1210"
        }
        Codec::AacEld => {
            "audio/mpeg,mpegversion=(int)4,channels=(int)2,rate=(int)44100,stream-format=raw,\
             codec_data=(buffer)f8e85000"
        }
    }
}

fn describe(options: &Options, sink: &str, codec: Codec, sync: bool) -> String {
    let decoder = match codec {
        Codec::Pcm => "",
        Codec::Alac => "avdec_alac ! ",
        Codec::AacLc | Codec::AacEld => "avdec_aac ! ",
    };
    let start = format!(
        "appsrc name=source ! queue ! {decoder}audioconvert ! audioresample quality=10 ! \
         volume name=volume ! "
    );
    match &options.audio_rtp {
        Some(rtp) => {
            let format = "audio/x-raw,format=S16BE,rate=44100,channels=2";
            format!("{start}audioconvert ! {format} ! rtpL16pay {rtp}")
        }
        None => format!("{start}{sink} sync={sync}"),
    }
}

/// Whether a packet may be of this format. For AAC-ELD only the decoder can tell: its packets
/// have no fixed beginning.
fn is_plausible(codec: Codec, data: &[u8]) -> bool {
    data.first().is_some_and(|first| match codec {
        // A stereo pair.
        Codec::Alac => *first == 0x20,
        Codec::AacLc => *first == 0xff,
        Codec::AacEld | Codec::Pcm => true,
    })
}

impl Audio {
    pub fn start(
        id: Id,
        format: AudioFormat,
        gain: f64,
        options: &Options,
        waker: Waker,
    ) -> Result<(Self, Feed), Error> {
        let codec = format.codec;
        let (sync, delay) = match codec {
            Codec::Pcm => (false, 0),
            Codec::Alac => (options.sync_music, options.music_delay),
            Codec::AacLc | Codec::AacEld => (options.sync_mirror, options.mirror_sound_delay),
        };
        let sink = options.audio_sink.as_deref().unwrap_or("fakesink");
        let description = describe(options, sink, codec, sync);
        debug!("sound: {description}");
        let pipe = Pipe::from_description(&description, waker, None)?;
        let volume = pipe.element("volume")?;
        volume.set_property("volume", gain);
        let caps: gst::Caps = caps(codec).parse()?;
        let source = live_source(&pipe, &caps)?;
        let base = pipe.play_live()?;
        let feed = Feed {
            source,
            codec,
            base,
            sync,
            delay,
        };
        Ok((Self { id, pipe, volume }, feed))
    }

    pub fn set_gain(&self, gain: f64) {
        self.volume.set_property("volume", gain);
    }

    /// Discards what has not been heard.
    pub fn flush(&self) {
        let Ok(source) = self.pipe.element("source") else {
            return;
        };
        source.send_event(gst::event::FlushStart::new());
        source.send_event(gst::event::FlushStop::new(false));
    }
}

impl AudioFeed for Feed {
    fn push(&mut self, sound: Sound) -> Result<(), Closed> {
        if !is_plausible(self.codec, &sound.data) {
            debug!("a sound packet is not valid");
            return Ok(());
        }
        if self.source.current_level_buffers() > MAX_WAITING {
            return Ok(());
        }
        let mut buffer = gst::Buffer::from_mut_slice(sound.data);
        if let Some(buffer) = buffer.get_mut() {
            if self.sync {
                let time = sound.time.saturating_add_signed(self.delay);
                let Some(time) = time.checked_sub(self.base) else {
                    // From before the pipeline started: its moment has passed.
                    return Ok(());
                };
                buffer.set_pts(gst::ClockTime::from_nseconds(time));
            }
            if sound.discontinuity {
                buffer.set_flags(gst::BufferFlags::DISCONT);
            }
        }
        self.source.push_buffer(buffer).map_err(|_| Closed)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        gst::init().unwrap();
        for codec in [Codec::Pcm, Codec::Alac, Codec::AacLc, Codec::AacEld] {
            let parsed: gst::Caps = caps(codec).parse().unwrap();
            assert!(parsed.is_fixed(), "{parsed}");
        }
        let alac: gst::Caps = caps(Codec::Alac).parse().unwrap();
        let cookie = alac.structure(0).unwrap().get::<gst::Buffer>("codec_data");
        assert_eq!(cookie.unwrap().size(), 36);
        assert!(is_plausible(Codec::Alac, &[0x20]) && !is_plausible(Codec::Alac, &[]));
    }
}
