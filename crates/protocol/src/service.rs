//! What the receiver says about itself: feature bits and DNS-SD records.

use crate::bytes::hex;
use crate::{MODEL, PUBLIC_ID, SOURCE_VERSION};

/// Hardware address that identifies the receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceId(pub [u8; 6]);

impl std::fmt::Display for DeviceId {
    /// Like "aa:bb:cc:dd:ee:ff".
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text: Vec<String> = self.0.iter().map(|b| format!("{b:02x}")).collect();
        f.write_str(&text.join(":"))
    }
}

impl std::str::FromStr for DeviceId {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let mut parts = text.split(':');
        let mut bytes = [0; 6];
        for byte in &mut bytes {
            let part = parts.next().filter(|p| p.len() == 2).ok_or(())?;
            *byte = u8::from_str_radix(part, 16).map_err(|_| ())?;
        }
        parts.next().map_or(Ok(Self(bytes)), |_| Err(()))
    }
}

/// How a client proves that it may connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Access {
    #[default]
    Open,
    Pin,
    Password,
}

/// AirPlay feature bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features(pub u64);

const VIDEO: u64 = 1;
const HLS: u64 = 1 << 4;
const LEGACY_PAIRING: u64 = 1 << 27;
const H265: u64 = 1 << 42;

impl Features {
    /// Without `hls`, the client does not offer to send videos, and keeps mirroring them.
    pub fn new(hls: bool, h265: bool, pairing: bool) -> Self {
        let mut bits = 0x527F_FEE6;
        if hls {
            bits |= VIDEO | HLS;
        }
        if h265 {
            bits |= H265;
        }
        if pairing {
            bits |= LEGACY_PAIRING;
        }
        Self(bits)
    }

    /// What is offered inside a mirroring session: everything except AirPlay video. An iPhone
    /// then keeps mirroring when a video goes to full screen, instead of replacing the mirror
    /// with the address of the video, which might not be playable here.
    pub fn while_mirroring(self) -> Self {
        Self(self.0 & !(VIDEO | HLS))
    }
}

impl std::fmt::Display for Features {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "0x{:X},0x{:X}", self.0 & 0xffff_ffff, self.0 >> 32)
    }
}

/// Identity of the receiver.
#[derive(Debug, Clone)]
pub struct Receiver {
    pub name: String,
    pub device_id: DeviceId,
    pub public_key: [u8; 32],
    pub features: Features,
    pub access: Access,
}

pub type Txt = Vec<(&'static str, String)>;

impl Receiver {
    fn flags(&self) -> &'static str {
        match self.access {
            Access::Open => "0x4",
            Access::Pin => "0x8c",
            Access::Password => "0x84",
        }
    }

    /// Name of the `_raop._tcp` service. The `_airplay._tcp` one uses the plain name.
    pub fn raop_name(&self) -> String {
        format!("{}@{}", hex(&self.device_id.0).to_uppercase(), self.name)
    }

    pub fn airplay_txt(&self) -> Txt {
        vec![
            ("deviceid", self.device_id.to_string()),
            ("features", self.features.to_string()),
            ("pw", (self.access != Access::Open).to_string()),
            ("flags", self.flags().to_owned()),
            ("model", MODEL.to_owned()),
            ("pk", hex(&self.public_key)),
            ("pi", PUBLIC_ID.to_owned()),
            ("srcvers", SOURCE_VERSION.to_owned()),
            ("vv", "2".to_owned()),
        ]
    }

    pub fn raop_txt(&self) -> Txt {
        let fixed = |text: &str| text.to_owned();
        vec![
            ("ch", fixed("2")),
            ("cn", fixed("0,1,2,3")),
            ("da", fixed("true")),
            ("et", fixed("0,3,5")),
            ("vv", fixed("2")),
            ("ft", self.features.to_string()),
            ("am", fixed(MODEL)),
            ("md", fixed("0,1,2")),
            ("rhd", fixed("5.6.0.0")),
            ("pw", (self.access != Access::Open).to_string()),
            ("sf", self.flags().to_owned()),
            ("sr", fixed("44100")),
            ("ss", fixed("16")),
            ("sv", fixed("false")),
            ("tp", fixed("UDP")),
            ("txtvers", fixed("1")),
            ("vs", fixed(SOURCE_VERSION)),
            ("vn", fixed("65537")),
            ("pk", hex(&self.public_key)),
        ]
    }
}

/// DNS-SD wire format of a TXT record.
pub fn encode_txt(txt: &Txt) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in txt {
        let item = format!("{key}={value}");
        let bytes = item.as_bytes();
        let bytes = bytes.get(..255).unwrap_or(bytes);
        out.push(u8::try_from(bytes.len()).unwrap_or(u8::MAX));
        out.extend_from_slice(bytes);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records() {
        let receiver = Receiver {
            name: "Prueba".into(),
            device_id: "02:00:5e:10:20:3F".parse().unwrap(),
            public_key: [0xab; 32],
            features: Features::new(true, false, false),
            access: Access::Open,
        };
        assert_eq!(receiver.raop_name(), "02005E10203F@Prueba");
        let txt = encode_txt(&receiver.airplay_txt());
        assert!(txt.starts_with(b"\x1adeviceid=02:00:5e:10:20:3f\x17features=0x527FFEF7,0x0"));
        assert_eq!(receiver.raop_txt().len(), 19);
    }

    #[test]
    fn features() {
        assert_eq!(
            Features::new(false, false, false).to_string(),
            "0x527FFEE6,0x0"
        );
        assert_eq!(
            Features::new(false, true, true).to_string(),
            "0x5A7FFEE6,0x400"
        );
        let mirroring = Features::new(true, false, false).while_mirroring();
        assert_eq!(mirroring, Features::new(false, false, false));
    }

    #[test]
    fn device_ids() {
        for bad in [
            "",
            "02:00:5e:10:20",
            "02:00:5e:10:20:30:40",
            "02:00:5e:10:20:zz",
            "2:0:5:1:2:3",
        ] {
            assert!(bad.parse::<DeviceId>().is_err());
        }
    }
}
