//! Property lists with which the receiver describes itself: `/info` and `/server-info`.

use crate::plists::{dictionary, to_binary, to_xml};
use crate::service::{Receiver, encode_txt};
use crate::{MODEL, PUBLIC_ID, SOURCE_VERSION};
use plist::Value;

pub const BINARY_TYPE: &str = "application/x-apple-binary-plist";
pub const XML_TYPE: &str = "text/x-apple-plist+xml";

/// Picture that the client is asked to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Display {
    pub width: u16,
    pub height: u16,
    pub refresh_rate: u16,
    pub max_fps: u16,
    pub overscanned: bool,
}

/// Which DNS-SD record a client asks for in the body of `/info`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Record {
    AirPlay,
    Raop,
}

/// Body with only one DNS-SD record.
pub fn record(receiver: &Receiver, record: Record) -> Vec<u8> {
    to_binary(dictionary([record_item(receiver, record)]))
}

fn record_item(receiver: &Receiver, record: Record) -> (&'static str, Value) {
    let (key, txt) = match record {
        Record::AirPlay => ("txtAirPlay", receiver.airplay_txt()),
        Record::Raop => ("txtRAOP", receiver.raop_txt()),
    };
    (key, Value::Data(encode_txt(&txt)))
}

/// For a client that found us through a Bluetooth beacon, and knows nothing else.
pub fn beacon(receiver: &Receiver, records: &[Record]) -> Vec<u8> {
    let mut all = identity(receiver, receiver.features.0);
    all.extend(records.iter().map(|r| record_item(receiver, *r)));
    to_binary(dictionary(all))
}

/// What we are.
fn identity(receiver: &Receiver, features: u64) -> Vec<(&'static str, Value)> {
    let id = receiver.device_id.to_string();
    vec![
        ("deviceID", id.clone().into()),
        ("macAddress", id.into()),
        ("pk", Value::Data(receiver.public_key.to_vec())),
        ("features", features.into()),
        ("name", receiver.name.clone().into()),
        ("pi", PUBLIC_ID.into()),
        ("vv", 2u64.into()),
        ("statusFlags", 68u64.into()),
        ("keepAliveLowPower", true.into()),
        ("sourceVersion", SOURCE_VERSION.into()),
        ("keepAliveSendStatsAsBody", true.into()),
        ("model", MODEL.into()),
    ]
}

/// Body of `GET /info`. `volume` is in the client's units (-30 to 0 dB). In a connection that
/// declared a mirroring session (`mirroring`), AirPlay video is not offered.
pub fn info(receiver: &Receiver, display: &Display, volume: f64, mirroring: bool) -> Vec<u8> {
    let features = if mirroring {
        receiver.features.while_mirroring()
    } else {
        receiver.features
    };
    let uint = |n: u64| Value::from(n);
    let latency = |kind| {
        Value::Dictionary(dictionary([
            ("type", uint(kind)),
            ("inputLatencyMicros", uint(0)),
            ("audioType", "default".into()),
            // The type is odd, but it is what the C version sends.
            ("outputLatencyMicros", false.into()),
        ]))
    };
    let format = |kind| {
        Value::Dictionary(dictionary([
            ("type", uint(kind)),
            ("audioInputFormats", uint(0x3ff_fffc)),
            ("audioOutputFormats", uint(0x3ff_fffc)),
        ]))
    };
    let (width, height) = (u64::from(display.width), u64::from(display.height));
    let screen = Value::Dictionary(dictionary([
        ("uuid", "e0ff8a27-6738-3d56-8a16-cc53aacee925".into()),
        ("widthPhysical", uint(0)),
        ("heightPhysical", uint(0)),
        ("width", uint(width)),
        ("height", uint(height)),
        ("widthPixels", uint(width)),
        ("heightPixels", uint(height)),
        ("rotation", false.into()),
        (
            "refreshRate",
            Value::Real(1.0 / f64::from(display.refresh_rate.max(1))),
        ),
        ("maxFPS", uint(display.max_fps.into())),
        ("overscanned", display.overscanned.into()),
        ("features", uint(14)),
    ]));
    let mut all = identity(receiver, features.0);
    all.extend([
        ("initialVolume", Value::Real(volume)),
        (
            "audioLatencies",
            Value::Array(vec![latency(100), latency(101)]),
        ),
        ("audioFormats", Value::Array(vec![format(100), format(101)])),
        ("displays", Value::Array(vec![screen])),
    ]);
    to_binary(dictionary(all))
}

/// Body of `GET /server-info`.
pub fn server_info(receiver: &Receiver) -> Vec<u8> {
    let id = receiver.device_id.to_string();
    to_xml(dictionary([
        ("features", 0x27fu64.into()),
        ("macAddress", id.clone().into()),
        ("model", MODEL.into()),
        ("osBuildVersion", "12B435".into()),
        ("protovers", "1.0".into()),
        ("srcvers", SOURCE_VERSION.into()),
        ("vv", 2u64.into()),
        ("deviceid", id.into()),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plists::parse_dictionary;
    use crate::service::{Access, Features};

    #[test]
    fn contents() {
        let receiver = Receiver {
            name: "Prueba".into(),
            device_id: "02:00:5e:10:20:30".parse().unwrap(),
            public_key: [1; 32],
            features: Features::new(false, true, false),
            access: Access::Open,
        };
        let display = Display {
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            max_fps: 30,
            overscanned: false,
        };
        let dict = parse_dictionary(&info(&receiver, &display, -15.0, false)).unwrap();
        let bits = dict["features"].as_unsigned_integer();
        assert_eq!(bits, Some(0x400_527F_FEE6));
        let displays = dict["displays"].as_array().unwrap();
        let screen = displays[0].as_dictionary().unwrap();
        assert_eq!(screen["width"].as_unsigned_integer(), Some(1920));
        let dict = parse_dictionary(&record(&receiver, Record::Raop)).unwrap();
        assert!(dict["txtRAOP"].as_data().unwrap().starts_with(b"\x04ch=2"));
        let xml = String::from_utf8(server_info(&receiver)).unwrap();
        assert!(xml.contains("<string>12B435</string>"));
    }
}
