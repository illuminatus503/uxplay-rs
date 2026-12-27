//! The sound of a mirrored screen, and music.

use crate::margin::{self, Decision, Margin};
use crate::mirror::live_source;
use crate::pipe::{Pipe, Waker};
use crate::stretch::Stretch;
use crate::{Error, Options};
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::AppSrc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tracing::debug;
use uxplay_protocol::audio::Codec;
use uxplay_server::clock::now;
use uxplay_server::player::{AudioFeed, AudioFormat, Closed, Id, Playout, Sound};

/// Packets that may wait: at least 10 seconds.
const MAX_WAITING: u64 = 1500;

pub struct Audio {
    pub id: Id,
    pub pipe: Pipe,
    volume: gst::Element,
    /// Tells the feed that the sound was discarded.
    flushed: Arc<AtomicBool>,
}

pub struct Feed {
    source: AppSrc,
    codec: Codec,
    base: u64,
    timing: Timing,
    flushed: Arc<AtomicBool>,
}

/// What decides when a packet is played.
enum Timing {
    /// The time that the client gave it, and a change to that.
    Client(i64),
    /// Its arrival.
    Arrival(Box<Arrival>),
    /// The pipeline.
    None,
}

struct Arrival {
    margin: Margin,
    pipeline: gst::Pipeline,
    /// Time that the sink needs, which the pipeline adds to all times.
    latency: u64,
    /// Packets until that time is asked for again.
    ask_in: u32,
}

/// What sinks usually need, until they can say it.
const USUAL_LATENCY: u64 = 200_000_000;

impl Arrival {
    /// Time for the pipeline, or `None` if the packet must not be played.
    fn time(&mut self, rtp_time: u32) -> Option<u64> {
        if self.ask_in == 0 {
            let mut query = gst::query::Latency::new();
            let known = self.pipeline.query(&mut query);
            if known {
                self.latency = query.result().1.nseconds();
            }
            self.ask_in = if known { 200 } else { 5 };
        }
        self.ask_in -= 1;
        match self.margin.packet(rtp_time, now().cast_signed()) {
            Decision::Play(at) => Some(u64::try_from(at).unwrap_or(0).saturating_sub(self.latency)),
            Decision::Drop => None,
        }
    }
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

/// Makes the sound that leaves the decoder follow its times without breaks.
fn install_stretch(pipe: &Pipe) -> Result<(), Error> {
    let pad = pipe.element("samples")?.static_pad("src");
    let pad = pad.ok_or_else(|| Error::Missing("src".into()))?;
    let stretch = Mutex::new(Stretch::default());
    pad.add_probe(gst::PadProbeType::BUFFER, move |_, info| {
        if let Some(gst::PadProbeData::Buffer(buffer)) = &mut info.data
            && let Ok(mut stretch) = stretch.lock()
            && let Some(new) = stretch_buffer(&mut stretch, buffer)
        {
            *buffer = new;
        }
        gst::PadProbeReturn::Ok
    });
    Ok(())
}

fn stretch_buffer(stretch: &mut Stretch, buffer: &gst::Buffer) -> Option<gst::Buffer> {
    let time = buffer.pts()?.nseconds();
    let map = buffer.map_readable().ok()?;
    let (values, _) = map.as_chunks::<4>();
    let (samples, _) = values.as_chunks::<2>();
    let samples = samples.iter().map(|pair| pair.map(f32::from_le_bytes));
    let piece = stretch.piece(time, samples.collect());
    let count = piece.samples.len() as u64;
    let values = piece.samples.iter().flatten();
    let bytes: Vec<u8> = values.flat_map(|value| value.to_le_bytes()).collect();
    let mut new = gst::Buffer::from_mut_slice(bytes);
    let buffer = new.get_mut()?;
    buffer.set_pts(gst::ClockTime::from_nseconds(piece.time));
    buffer.set_duration(gst::ClockTime::from_nseconds(
        count * 1_000_000_000 / 44_100,
    ));
    if piece.jump {
        buffer.set_flags(gst::BufferFlags::DISCONT);
    }
    Some(new)
}

const fn decoder(codec: Codec) -> &'static str {
    match codec {
        Codec::Pcm => "",
        Codec::Alac => "avdec_alac ! ",
        Codec::AacLc | Codec::AacEld => "avdec_aac ! ",
    }
}

/// For sound that is played as it arrives, with a margin that depends on the network.
fn describe_with_margin(sink: &str, codec: Codec) -> String {
    let decoder = decoder(codec);
    format!(
        "appsrc name=source ! queue ! {decoder}audioconvert ! capsfilter name=samples \
         caps=audio/x-raw,format=F32LE,layout=interleaved,rate=44100,channels=2 ! \
         audioresample quality=10 ! volume name=volume ! audioconvert ! {sink} sync=true"
    )
}

fn describe(options: &Options, sink: &str, codec: Codec, sync: bool) -> String {
    let decoder = decoder(codec);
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
        // Another program receives what `-artp` sends, and has its own margin.
        let with_margin = !sync && options.audio_rtp.is_none();
        let description = if with_margin {
            describe_with_margin(sink, codec)
        } else {
            describe(options, sink, codec, sync)
        };
        debug!("sound: {description}");
        let pipe = Pipe::from_description(&description, waker, None)?;
        let volume = pipe.element("volume")?;
        volume.set_property("volume", gain);
        let caps: gst::Caps = caps(codec).parse()?;
        let source = live_source(&pipe, &caps)?;
        let timing = if with_margin {
            install_stretch(&pipe)?;
            // AAC-ELD is chosen for a short delay, also without a screen.
            let limits = if format.with_screen || codec == Codec::AacEld {
                margin::SCREEN
            } else {
                margin::MUSIC
            };
            Timing::Arrival(Box::new(Arrival {
                margin: Margin::new(limits),
                pipeline: pipe.pipeline.clone(),
                latency: USUAL_LATENCY,
                ask_in: 0,
            }))
        } else if sync {
            Timing::Client(delay)
        } else {
            Timing::None
        };
        let base = pipe.play_live()?;
        let flushed = Arc::new(AtomicBool::new(false));
        let feed = Feed {
            source,
            codec,
            base,
            timing,
            flushed: Arc::clone(&flushed),
        };
        let audio = Self {
            id,
            pipe,
            volume,
            flushed,
        };
        Ok((audio, feed))
    }

    pub fn set_gain(&self, gain: f64) {
        self.volume.set_property("volume", gain);
    }

    /// Discards what has not been heard.
    pub fn flush(&self) {
        let Ok(source) = self.pipe.element("source") else {
            return;
        };
        self.flushed.store(true, Ordering::Relaxed);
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
        let time = match &mut self.timing {
            Timing::Client(delay) => Some(sound.time.saturating_add_signed(*delay)),
            Timing::Arrival(arrival) => {
                if self.flushed.swap(false, Ordering::Relaxed) {
                    arrival.margin.restart();
                }
                let Some(time) = arrival.time(sound.rtp_time) else {
                    return Ok(());
                };
                Some(time)
            }
            Timing::None => None,
        };
        let mut buffer = gst::Buffer::from_mut_slice(sound.data);
        if let Some(buffer) = buffer.get_mut() {
            if let Some(time) = time {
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

    fn resend_needed(&mut self, time: u64) {
        if let Timing::Arrival(arrival) = &mut self.timing {
            let now = now().cast_signed();
            arrival.margin.resend_needed(time.cast_signed(), now);
        }
    }

    fn playout(&mut self) -> Option<Playout> {
        let Timing::Arrival(arrival) = &mut self.timing else {
            return None;
        };
        let (breaks, dropped) = arrival.margin.take_counters();
        Some(Playout { breaks, dropped })
    }

    fn margin(&self) -> Option<u64> {
        match &self.timing {
            Timing::Arrival(arrival) => u64::try_from(arrival.margin.current()).ok(),
            _ => None,
        }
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
