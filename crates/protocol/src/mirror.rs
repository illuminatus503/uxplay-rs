//! Screen mirroring stream: packets over TCP with a 128-byte header.

use crate::bytes::{be16, be32, le_f32, le32, le64, slice};
use crate::crypto::{self, CtrStream, Key};

pub const HEADER_LEN: usize = 128;
/// Largest accepted payload.
pub const MAX_PAYLOAD: usize = 32 * 1024 * 1024;

const START_CODE: [u8; 4] = [0, 0, 0, 1];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    H265,
}

/// Picture geometry announced by the client, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Geometry {
    /// Size of the client's screen.
    pub source: (u16, u16),
    /// Size of the encoded picture.
    pub encoded: (u16, u16),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The stream starts, or the picture changes.
    Format { codec: Codec, geometry: Geometry },
    /// The client's screen went to sleep, or woke up.
    Paused(bool),
    /// What the client says each second about its own work: a property list.
    Statistics(Vec<u8>),
    /// One access unit, in Annex B format.
    Frame {
        data: Vec<u8>,
        /// Raw time of the client: Q32.32 seconds since it booted.
        timestamp: u64,
        /// Whether it can be decoded without the previous ones.
        key: bool,
    },
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("payload of {0} bytes")]
    PayloadSize(u32),
    #[error("the client sent an unknown video codec; H.265 needs the option -h265")]
    UnsupportedCodec,
    #[error("the video codec changed in the middle of the stream")]
    CodecChanged,
}

/// Problems that lose one packet but not the stream.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Dropped {
    #[error("frame that is not valid video after decryption")]
    InvalidFrame,
    #[error("malformed codec parameters")]
    InvalidParameters,
}

/// What a packet produced.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub events: Vec<Event>,
    pub dropped: Option<Dropped>,
}

/// Header of a packet.
pub struct Header([u8; HEADER_LEN]);

impl Header {
    pub fn parse(bytes: [u8; HEADER_LEN]) -> Result<Self, Error> {
        let header = Self(bytes);
        if header.payload_len() > MAX_PAYLOAD {
            return Err(Error::PayloadSize(le32(&header.0, 0).unwrap_or(0)));
        }
        Ok(header)
    }

    pub fn payload_len(&self) -> usize {
        le32(&self.0, 0).map_or(0, |size| size as usize)
    }

    fn kind(&self) -> u8 {
        self.0.get(4).copied().unwrap_or(0xff)
    }

    fn option(&self) -> u8 {
        self.0.get(6).copied().unwrap_or(0)
    }

    fn timestamp(&self) -> u64 {
        le64(&self.0, 8).unwrap_or(0)
    }

    fn geometry(&self) -> Geometry {
        // These are whole numbers. The conversion saturates, and turns NaN into 0.
        let read = |at| le_f32(&self.0, at).unwrap_or(0.0) as u16;
        Geometry {
            source: (read(40), read(44)),
            encoded: (read(56), read(60)),
        }
    }
}

/// SPS, PPS (and VPS) waiting for the frame that they belong to.
/// Turns the packets of one stream into events.
pub struct Decoder {
    cipher: CtrStream,
    codec: Option<Codec>,
    /// Parameters, with their time, for the frame that has the same time or the next key frame.
    parameters: Option<(Vec<u8>, u64)>,
    /// The last parameters, for a player that starts later.
    known: Vec<u8>,
    paused: bool,
}

impl Decoder {
    pub fn new(key: &Key, connection_id: u64) -> Self {
        Self {
            cipher: stream_cipher(key, connection_id),
            codec: None,
            parameters: None,
            known: Vec::new(),
            paused: false,
        }
    }

    /// Codec parameters that a new video decoder needs before a key frame.
    pub fn known_parameters(&self) -> &[u8] {
        &self.known
    }

    pub fn packet(&mut self, header: &Header, payload: Vec<u8>) -> Result<Output, Error> {
        match header.kind() {
            0 => Ok(self.frame(header, payload)),
            1 => self.parameters(header, &payload),
            5 => Ok(statistics(payload)),
            // 2 is a heartbeat.
            _ => Ok(Output::default()),
        }
    }

    fn frame(&mut self, header: &Header, mut payload: Vec<u8>) -> Output {
        self.cipher.apply(&mut payload);
        let timestamp = header.timestamp();
        let codec = self.codec.unwrap_or(Codec::H264);
        let Some(key) = to_annex_b(&mut payload, codec) else {
            return Output {
                events: Vec::new(),
                dropped: Some(Dropped::InvalidFrame),
            };
        };
        let parameters = self
            .parameters
            .take_if(|(_, time)| key || *time == timestamp);
        let data = match parameters {
            Some((mut parameters, _)) => {
                parameters.append(&mut payload);
                parameters
            }
            None => payload,
        };
        let frame = Event::Frame {
            data,
            timestamp,
            key,
        };
        Output {
            events: vec![frame],
            dropped: None,
        }
    }

    fn parameters(&mut self, header: &Header, payload: &[u8]) -> Result<Output, Error> {
        let mut output = Output::default();
        let pause = match header.option() {
            0x56 | 0x5e => Some(true),
            0x16 | 0x1e => Some(false),
            _ => None,
        };
        if let Some(pause) = pause.filter(|p| *p != self.paused) {
            self.paused = pause;
            output.events.push(Event::Paused(pause));
        }
        if payload.is_empty() {
            return Err(Error::UnsupportedCodec);
        }
        let (codec, data) = if slice(payload, 4, 4) == Some(b"hvc1") {
            (Codec::H265, h265_parameters(payload))
        } else {
            (Codec::H264, h264_parameters(payload))
        };
        let Some(data) = data else {
            output.dropped = Some(Dropped::InvalidParameters);
            return Ok(output);
        };
        if self.codec.is_some_and(|known| known != codec) {
            return Err(Error::CodecChanged);
        }
        self.codec = Some(codec);
        self.known.clone_from(&data);
        self.parameters = Some((data, header.timestamp()));
        let geometry = header.geometry();
        output.events.push(Event::Format { codec, geometry });
        Ok(output)
    }
}

/// While the screen of the client is locked, its report has a trailer that is always the same.
fn statistics(mut payload: Vec<u8>) -> Output {
    const TRAILER: usize = 25_000;
    if payload.len() > TRAILER {
        payload.truncate(payload.len() - TRAILER);
    }
    let events = if payload.is_empty() {
        Vec::new()
    } else {
        vec![Event::Statistics(payload)]
    };
    Output {
        events,
        dropped: None,
    }
}

fn stream_cipher(key: &Key, connection_id: u64) -> CtrStream {
    let label = |name| format!("AirPlayStream{name}{connection_id}");
    CtrStream::new(
        &crypto::derive(label("Key").as_bytes(), key),
        &crypto::derive(label("IV").as_bytes(), key),
    )
}

/// Replaces the length of each NAL unit with a start code. Returns whether there is a key
/// picture, or `None` if the data are not video.
fn to_annex_b(data: &mut [u8], codec: Codec) -> Option<bool> {
    if data.is_empty() {
        return None;
    }
    let mut key = false;
    let mut at = 0;
    while at < data.len() {
        let len = usize::try_from(be32(data, at)?).ok()?;
        let unit = slice(data, at + 4, len)?;
        let first = *unit.first()?;
        if first & 0x80 != 0 {
            return None;
        }
        key |= match codec {
            Codec::H264 => first & 0x1f == 5,
            Codec::H265 => (16..=23).contains(&(first >> 1)),
        };
        data.get_mut(at..at + 4)?.copy_from_slice(&START_CODE);
        at += 4 + len;
    }
    Some(key)
}

/// SPS and PPS from an `avcC` record.
fn h264_parameters(record: &[u8]) -> Option<Vec<u8>> {
    let sps_len = usize::from(be16(record, 6)?);
    let sps = slice(record, 8, sps_len)?;
    let pps_len = usize::from(be16(record, sps_len + 9)?);
    let pps = slice(record, sps_len + 11, pps_len)?;
    (sps_len > 0 && pps_len > 0).then(|| [&START_CODE, sps, &START_CODE, pps].concat())
}

/// VPS, SPS and PPS from an `hvc1` record.
fn h265_parameters(record: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0x75;
    for kind in [0xa0, 0xa1, 0xa2] {
        if slice(record, at, 4)? != [kind, 0, 1, 0] {
            return None;
        }
        let len = usize::from(be16(record, at + 3)?);
        out.extend_from_slice(&START_CODE);
        out.extend_from_slice(slice(record, at + 5, len)?);
        at += 5 + len;
    }
    Some(out)
}

/// The client's side of the stream, for tests of this and other crates.
pub mod client {
    use super::*;

    pub struct Encoder {
        cipher: CtrStream,
    }

    fn packet(kind: u8, option: u8, timestamp: u64, payload: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(payload.len())
            .unwrap_or(0)
            .to_le_bytes()
            .to_vec();
        out.extend([kind, 0, option, 0]);
        out.extend(timestamp.to_le_bytes());
        for size in [
            640.0f32, 360.0, 0.0, 0.0, 0.0, 0.0, 640.0, 360.0, 0.0, 0.0, 640.0, 360.0,
        ] {
            out.extend(size.to_le_bytes());
        }
        out.resize(HEADER_LEN, 0);
        out.extend(payload);
        out
    }

    impl Encoder {
        pub fn new(key: &Key, connection_id: u64) -> Self {
            Self {
                cipher: stream_cipher(key, connection_id),
            }
        }

        /// Packet with codec parameters. `option` is 0x16 for a stream that runs.
        pub fn parameters(&self, sps: &[u8], pps: &[u8], option: u8, timestamp: u64) -> Vec<u8> {
            let len = |data: &[u8]| u16::try_from(data.len()).unwrap_or(0).to_be_bytes();
            let mut record = vec![1, 0x64, 0, 0x28, 0xff, 0xe1];
            record.extend(len(sps));
            record.extend(sps);
            record.push(1);
            record.extend(len(pps));
            record.extend(pps);
            packet(1, option, timestamp, &record)
        }

        /// Packet with one access unit.
        pub fn frame(&mut self, units: &[&[u8]], timestamp: u64) -> Vec<u8> {
            let mut payload = Vec::new();
            for unit in units {
                payload.extend(u32::try_from(unit.len()).unwrap_or(0).to_be_bytes());
                payload.extend(*unit);
            }
            self.cipher.apply(&mut payload);
            packet(0, 0, timestamp, &payload)
        }

        /// Packet without payload.
        pub fn heartbeat() -> Vec<u8> {
            packet(2, 0, 0, &[])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const KEY: Key = [3; 16];

    fn feed(decoder: &mut Decoder, packet: &[u8]) -> Result<Output, Error> {
        let (header, payload) = packet.split_at(HEADER_LEN);
        let header = Header::parse(header.try_into().unwrap())?;
        assert_eq!(header.payload_len(), payload.len());
        decoder.packet(&header, payload.to_vec())
    }

    #[test]
    fn statistics() {
        let mut decoder = Decoder::new(&KEY, 1);
        let mut send = |report: &[u8]| {
            let mut packet = vec![0; HEADER_LEN];
            packet[..4].copy_from_slice(&u32::try_from(report.len()).unwrap().to_le_bytes());
            packet[4] = 5;
            packet.extend(report);
            feed(&mut decoder, &packet).unwrap().events
        };
        assert_eq!(send(b"report"), [Event::Statistics(b"report".to_vec())]);
        // With the trailer of a locked screen.
        let long = [b"report".as_slice(), &[7; 25_000]].concat();
        assert_eq!(send(&long), [Event::Statistics(b"report".to_vec())]);
        assert_eq!(send(b""), []);
    }

    #[test]
    fn stream() {
        let mut decoder = Decoder::new(&KEY, u64::MAX);
        let mut encoder = client::Encoder::new(&KEY, u64::MAX);
        let output = feed(
            &mut decoder,
            &encoder.parameters(b"\x67sps", b"\x68pps", 0x16, 5),
        )
        .unwrap();
        let geometry = Geometry {
            source: (640, 360),
            encoded: (640, 360),
        };
        let format = Event::Format {
            codec: Codec::H264,
            geometry,
        };
        assert_eq!(output.events, [format]);

        let output = feed(&mut decoder, &encoder.frame(&[b"\x06s", b"\x65idr"], 5)).unwrap();
        let data = b"\0\0\0\x01\x67sps\0\0\0\x01\x68pps\0\0\0\x01\x06s\0\0\0\x01\x65idr".to_vec();
        let frame = Event::Frame {
            data,
            timestamp: 5,
            key: true,
        };
        assert_eq!(output.events, [frame]);

        // The key stream continues over frames of any length.
        let output = feed(&mut decoder, &encoder.frame(&[b"\x41p"], 6)).unwrap();
        let frame = Event::Frame {
            data: b"\0\0\0\x01\x41p".to_vec(),
            timestamp: 6,
            key: false,
        };
        assert_eq!(output.events, [frame]);
        assert_eq!(
            feed(&mut decoder, &client::Encoder::heartbeat()),
            Ok(Output::default())
        );
    }

    #[test]
    fn pause_and_late_parameters() {
        let mut decoder = Decoder::new(&KEY, 1);
        let mut encoder = client::Encoder::new(&KEY, 1);
        let output = feed(&mut decoder, &encoder.parameters(b"\x67", b"\x68", 0x56, 5)).unwrap();
        assert_eq!(output.events[0], Event::Paused(true));
        // Parameters with another time do not belong to this frame, but the next key frame needs
        // them.
        let mut frame_len = |unit: &[u8]| {
            let output = feed(&mut decoder, &encoder.frame(&[unit], 9)).unwrap();
            match output.events.as_slice() {
                [Event::Frame { data, .. }] => data.len(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            [frame_len(b"\x41"), frame_len(b"\x65"), frame_len(b"\x65")],
            [5, 15, 5]
        );
        let output = feed(&mut decoder, &encoder.parameters(b"\x67", b"\x68", 0x16, 5)).unwrap();
        assert_eq!(output.events[0], Event::Paused(false));
    }

    #[test]
    fn invalid_packets() {
        let mut header = [0; HEADER_LEN];
        header[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            Header::parse(header).err(),
            Some(Error::PayloadSize(u32::MAX))
        );

        let mut decoder = Decoder::new(&KEY, 1);
        let mut wrong = client::Encoder::new(&[4; 16], 1);
        let output = feed(&mut decoder, &wrong.frame(&[b"\x65idr"], 1)).unwrap();
        assert_eq!(output.dropped, Some(Dropped::InvalidFrame));
        let output = feed(&mut decoder, &wrong.frame(&[], 1)).unwrap();
        assert_eq!(output.dropped, Some(Dropped::InvalidFrame));

        let mut header = [0; HEADER_LEN];
        header[4] = 1;
        let header = Header::parse(header).unwrap();
        assert_eq!(
            decoder.packet(&header, vec![]),
            Err(Error::UnsupportedCodec)
        );
    }

    #[test]
    fn h265() {
        let mut record = vec![0; 0x75];
        record[4..8].copy_from_slice(b"hvc1");
        for (kind, data) in [(0xa0, b"vv"), (0xa1, b"ss"), (0xa2, b"pp")] {
            record.extend([kind, 0, 1, 0, 2]);
            record.extend(data);
        }
        let parameters = h265_parameters(&record).unwrap();
        assert_eq!(parameters, b"\0\0\0\x01vv\0\0\0\x01ss\0\0\0\x01pp");
        for len in 0..record.len() {
            assert_eq!(h265_parameters(&record[..len]), None);
        }
        let mut frame = b"\0\0\0\x02\x26x".to_vec();
        assert_eq!(to_annex_b(&mut frame, Codec::H265), Some(true));
    }

    proptest! {
        #[test]
        fn any_payload_is_safe(kind in 0u8..6, option in any::<u8>(),
                               payload in proptest::collection::vec(any::<u8>(), 0..200)) {
            let mut decoder = Decoder::new(&KEY, 1);
            let mut header = [0; HEADER_LEN];
            header[4] = kind;
            header[6] = option;
            let _ = decoder.packet(&Header::parse(header).unwrap(), payload.clone());
            let mut hvc1 = payload;
            if hvc1.len() > 8 { hvc1[4..8].copy_from_slice(b"hvc1"); }
            let _ = h265_parameters(&hvc1);
        }
    }
}
