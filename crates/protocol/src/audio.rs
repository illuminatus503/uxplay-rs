//! Audio stream: RTP packets over UDP, put back in order, decrypted and dated.

use crate::bytes::{be16, be32, be64};
use crate::crypto::{self, Key};
use crate::ntp;
use std::collections::VecDeque;

pub const SAMPLE_RATE: f64 = 44_100.0;
const HEADER_LEN: usize = 12;
/// Packets that can wait in the buffer.
const CAPACITY: usize = 256;
/// Payload of packets that carry no sound.
const NO_DATA: [u8; 4] = [0x00, 0x68, 0x34, 0x00];
const MS: u64 = 1_000_000;
/// Shortest time between two requests for the same packet.
const RESEND_INTERVAL: u64 = 20 * MS;

/// Audio formats, with the numbers (`ct`) that the client uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Pcm,
    Alac,
    AacLc,
    AacEld,
}

impl Codec {
    pub fn from_ct(ct: u64) -> Option<Self> {
        match ct {
            1 => Some(Self::Pcm),
            2 => Some(Self::Alac),
            4 => Some(Self::AacLc),
            8 => Some(Self::AacEld),
            _ => None,
        }
    }

    /// How long to wait for a lost packet. The C version waits until 256 packets have arrived,
    /// which is 0.9 s of silence for AAC-ELD and 2 s for ALAC.
    fn patience(self) -> u64 {
        match self {
            // Mirroring: there is little latency to spend.
            Self::AacEld => 200 * MS,
            // Music is sent about 2 s ahead.
            Self::Pcm | Self::Alac | Self::AacLc => 1000 * MS,
        }
    }
}

/// One decrypted packet, ready to decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub data: Vec<u8>,
    pub rtp_time: u32,
    /// Nanoseconds since the client booted.
    pub remote_time: u64,
    /// Whether packets were lost just before this one.
    pub discontinuity: bool,
}

/// Relation between the RTP clock and the client's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sync {
    rtp: u32,
    remote: u64,
}

struct Entry {
    data: Vec<u8>,
    rtp_time: u32,
}

/// What a control packet contained.
#[derive(Debug, PartialEq, Eq)]
pub enum Control {
    Sync,
    Resent,
    Unknown,
}

/// What has happened since the last time that it was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counters {
    /// Packets that arrived, without repeated ones.
    pub packets: u32,
    /// Packets that were missing when a later one arrived.
    pub missing: u32,
    /// Packets that arrived after they were asked for, in time.
    pub resent: u32,
    /// Packets that did not arrive in time.
    pub given_up: u32,
}

pub struct Receiver {
    codec: Codec,
    key: Key,
    iv: Key,
    /// Whether lost packets can be requested.
    can_resend: bool,
    /// Packets from `first` on; `None` are missing.
    queue: VecDeque<Option<Entry>>,
    first: Option<u16>,
    sync: Option<Sync>,
    /// When the packet at the front was found to be missing.
    gap_since: Option<u64>,
    last_request: Option<(u16, u64)>,
    lost: bool,
    /// The last packets that were given up: the first one, how many, and since when they were
    /// missing.
    given_up: Option<(u16, u16, u64)>,
    /// How long the packet that arrived too late would have needed.
    needed: Option<u64>,
    /// Time of the last call of `next`.
    now: u64,
    /// How long to wait for a lost packet.
    patience: u64,
    counters: Counters,
}

impl Receiver {
    pub fn new(codec: Codec, key: Key, iv: Key, can_resend: bool) -> Self {
        Self {
            codec,
            key,
            iv,
            can_resend,
            queue: VecDeque::new(),
            first: None,
            sync: None,
            gap_since: None,
            last_request: None,
            lost: false,
            given_up: None,
            needed: None,
            now: 0,
            patience: codec.patience(),
            counters: Counters::default(),
        }
    }

    pub fn take_counters(&mut self) -> Counters {
        std::mem::take(&mut self.counters)
    }

    /// Sets how many nanoseconds to wait for a lost packet.
    pub fn set_patience(&mut self, patience: u64) {
        self.patience = patience;
    }

    /// If a lost packet arrived after its turn: how many nanoseconds it was missing.
    pub fn take_needed(&mut self) -> Option<u64> {
        self.needed.take()
    }

    pub fn is_synced(&self) -> bool {
        self.sync.is_some()
    }

    /// Provisional relation between the clocks, until the client sends the first one.
    pub fn assume_sync(&mut self, packet: &[u8], remote: u64) {
        if let (None, Some(rtp)) = (self.sync, be32(packet, 4)) {
            self.sync = Some(Sync { rtp, remote });
        }
    }

    /// Handles a packet of the control channel.
    pub fn control(&mut self, packet: &[u8]) -> Control {
        match packet.get(1).map(|b| b & 0x7f) {
            Some(0x54) => {
                let (Some(rtp), Some(raw)) = (be32(packet, 4), be64(packet, 8)) else {
                    return Control::Unknown;
                };
                let remote = ntp::remote_time(raw);
                self.sync = Some(Sync { rtp, remote });
                Control::Sync
            }
            Some(0x56) => {
                if self.accept(packet.get(4..).unwrap_or_default()) {
                    self.counters.resent += 1;
                }
                Control::Resent
            }
            _ => Control::Unknown,
        }
    }

    /// Handles a packet of the data channel.
    pub fn data(&mut self, packet: &[u8]) {
        self.accept(packet);
    }

    /// Returns whether the packet was new and in time.
    fn accept(&mut self, packet: &[u8]) -> bool {
        let (Some(seq), Some(rtp_time)) = (be16(packet, 2), be32(packet, 4)) else {
            return false;
        };
        let Some(payload) = packet.get(HEADER_LEN..) else {
            return false;
        };
        // 44-byte ALAC packets only describe the format.
        if self.codec == Codec::Alac && packet.len() == 44 {
            return false;
        }
        let first = *self.first.get_or_insert(seq);
        let distance = seq.wrapping_sub(first);
        if distance > 0x8000 {
            // Too late: its turn has passed.
            if let Some((first, count, since)) = self.given_up
                && seq.wrapping_sub(first) < count
            {
                self.needed = Some(self.now.saturating_sub(since));
            }
            return false;
        }
        let mut at = usize::from(distance);
        if at >= CAPACITY {
            // The stream jumped: start again from here.
            self.queue.clear();
            self.first = Some(seq);
            self.gap_since = None;
            self.lost = true;
            at = 0;
        }
        if self.queue.len() <= at {
            let missing = at - self.queue.len();
            self.counters.missing += u32::try_from(missing).unwrap_or(0);
            self.queue.resize_with(at + 1, || None);
        }
        let Some(slot) = self.queue.get_mut(at) else {
            return false;
        };
        let new = slot.is_none();
        if new {
            let mut data = payload.to_vec();
            if data.is_empty() {
                data = NO_DATA.to_vec();
            } else if data != NO_DATA {
                crypto::cbc_decrypt_packet(&self.key, &self.iv, &mut data);
            }
            *slot = Some(Entry { data, rtp_time });
            self.counters.packets += 1;
        }
        new
    }

    /// The client's time for an RTP time, if their relation is known.
    pub fn remote_time(&self, rtp_time: u32) -> Option<u64> {
        let sync = self.sync?;
        let samples = rtp_time.wrapping_sub(sync.rtp).cast_signed();
        let elapsed = (f64::from(samples) * 1e9 / SAMPLE_RATE) as i64;
        Some(sync.remote.saturating_add_signed(elapsed))
    }

    /// Next packet in order. After a loss it returns nothing until the packet arrives again, or
    /// until it is too late for it.
    pub fn next(&mut self, now: u64) -> Option<Packet> {
        self.now = now;
        self.sync?;
        loop {
            match self.queue.front()? {
                Some(_) => {
                    let entry = self.advance()??;
                    self.gap_since = None;
                    if entry.data == NO_DATA {
                        continue;
                    }
                    return Some(Packet {
                        data: entry.data,
                        rtp_time: entry.rtp_time,
                        remote_time: self.remote_time(entry.rtp_time)?,
                        discontinuity: std::mem::take(&mut self.lost),
                    });
                }
                None => {
                    let since = *self.gap_since.get_or_insert(now);
                    if self.can_resend && now.saturating_sub(since) < self.patience {
                        return None;
                    }
                    let first = self.first.unwrap_or(0);
                    let mut count = 0;
                    while matches!(self.queue.front(), Some(None)) {
                        self.advance();
                        count += 1;
                    }
                    self.counters.given_up += u32::from(count);
                    self.given_up = Some((first, count, since));
                    self.gap_since = None;
                    self.lost = true;
                }
            }
        }
    }

    fn advance(&mut self) -> Option<Option<Entry>> {
        self.first = self.first.map(|seq| seq.wrapping_add(1));
        self.queue.pop_front()
    }

    /// First packet and number of packets to ask the client for, if some are missing.
    pub fn missing(&mut self, now: u64) -> Option<(u16, u16)> {
        let count = self
            .queue
            .iter()
            .take_while(|entry| entry.is_none())
            .count();
        let first = self.first?;
        if count == 0 || !self.can_resend {
            return None;
        }
        if let Some((last, at)) = self.last_request
            && last == first
            && now.saturating_sub(at) < RESEND_INTERVAL
        {
            return None;
        }
        self.last_request = Some((first, now));
        Some((first, u16::try_from(count).ok()?))
    }

    /// Discards everything, for a seek or a pause of the music. The stream goes on with the packet
    /// `next`, or with any if the client does not say it.
    pub fn flush(&mut self, next: Option<u16>) {
        self.queue.clear();
        self.first = next;
        self.given_up = None;
        self.gap_since = None;
        self.lost = true;
    }
}

/// RTP time of a packet of the data channel.
pub fn rtp_time(packet: &[u8]) -> Option<u32> {
    be32(packet, 4)
}

/// Request to send packets again.
pub fn resend_request(own_seq: u16, first: u16, count: u16) -> [u8; 8] {
    let [a, b] = own_seq.to_be_bytes();
    let [c, d] = first.to_be_bytes();
    let [e, f] = count.to_be_bytes();
    [0x80, 0xd5, a, b, c, d, e, f]
}

/// The client's side of the stream, for tests of this and other crates.
pub mod client {
    use super::*;
    use aes::cipher::{BlockModeEncrypt, KeyIvInit};

    /// Data packet with an encrypted payload.
    pub fn data(key: &Key, iv: &Key, seq: u16, rtp_time: u32, payload: &[u8]) -> Vec<u8> {
        let mut payload = payload.to_vec();
        if payload != NO_DATA {
            let mut cipher = cbc::Encryptor::<aes::Aes128>::new(&(*key).into(), &(*iv).into());
            let (blocks, _) = aes::Block::slice_as_chunks_mut(&mut payload);
            cipher.encrypt_blocks(blocks);
        }
        let mut packet = vec![0x80, 0x60];
        packet.extend(seq.to_be_bytes());
        packet.extend(rtp_time.to_be_bytes());
        packet.extend([0; 4]);
        packet.extend(payload);
        packet
    }

    /// Control packet that relates the RTP clock with the client's clock.
    pub fn sync(rtp_time: u32, remote: u64) -> Vec<u8> {
        let mut packet = vec![0x90, 0xd4, 0, 4];
        packet.extend(rtp_time.to_be_bytes());
        packet.extend(ntp::to_raw(remote).to_be_bytes());
        packet.extend(rtp_time.wrapping_add(7497).to_be_bytes());
        packet
    }

    /// Control packet with a data packet that was asked for.
    pub fn resent(data: &[u8]) -> Vec<u8> {
        [&[0x80, 0xd6, 0, 1], data].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const KEY: Key = [1; 16];
    const IV: Key = [2; 16];
    const SPF: u32 = 480;

    fn receiver() -> Receiver {
        let mut receiver = Receiver::new(Codec::AacEld, KEY, IV, true);
        assert_eq!(
            receiver.control(&client::sync(0, 1_000_000_000)),
            Control::Sync
        );
        receiver
    }

    fn packet(seq: u16) -> Vec<u8> {
        let payload: Vec<u8> = (0..37).map(|i| i ^ seq as u8).collect();
        client::data(&KEY, &IV, seq, u32::from(seq) * SPF, &payload)
    }

    fn drain(receiver: &mut Receiver, now: u64) -> Vec<u32> {
        std::iter::from_fn(|| receiver.next(now))
            .map(|p| p.rtp_time / SPF)
            .collect()
    }

    #[test]
    fn decrypts_and_dates() {
        let mut receiver = receiver();
        receiver.data(&packet(147));
        let found = receiver.next(0).unwrap();
        assert_eq!(found.data, (0..37).map(|i| i ^ 147).collect::<Vec<u8>>());
        assert_eq!(found.remote_time, 1_000_000_000 + 1_600_000_000);
    }

    #[test]
    fn reorders_and_ignores_duplicates() {
        let mut receiver = receiver();
        for seq in [10, 10, 12, 11, 10, 13, 12] {
            receiver.data(&packet(seq));
        }
        assert_eq!(drain(&mut receiver, 0), [10, 11, 12, 13]);
        receiver.data(&packet(11));
        assert_eq!(drain(&mut receiver, 0), []);
    }

    #[test]
    fn wraps_around() {
        let mut receiver = receiver();
        for seq in [65534, 65535, 0, 1] {
            receiver.data(&packet(seq));
        }
        assert_eq!(drain(&mut receiver, 0), [65534, 65535, 0, 1]);
    }

    #[test]
    fn asks_for_lost_packets() {
        let mut receiver = receiver();
        for seq in [1, 4, 5] {
            receiver.data(&packet(seq));
        }
        assert_eq!(drain(&mut receiver, 0), [1]);
        assert_eq!(receiver.missing(0), Some((2, 2)));
        assert_eq!(receiver.missing(MS), None);
        assert_eq!(receiver.missing(30 * MS), Some((2, 2)));
        assert_eq!(
            receiver.control(&client::resent(&packet(2))),
            Control::Resent
        );
        assert_eq!(
            receiver.control(&client::resent(&packet(3))),
            Control::Resent
        );
        assert_eq!(drain(&mut receiver, 0), [2, 3, 4, 5]);
        assert_eq!(receiver.take_counters().resent, 2);
        assert_eq!(receiver.missing(60 * MS), None);
    }

    #[test]
    fn gives_up_on_lost_packets() {
        let mut receiver = receiver();
        for seq in [1, 4, 6] {
            receiver.data(&packet(seq));
        }
        assert_eq!(drain(&mut receiver, 0), [1]);
        assert_eq!(drain(&mut receiver, 100 * MS), []);
        assert!(receiver.next(300 * MS).unwrap().discontinuity);
        assert_eq!(drain(&mut receiver, 300 * MS), []);
        // The first ones arrive after all, too late.
        assert_eq!(receiver.take_needed(), None);
        receiver.control(&client::resent(&packet(3)));
        assert_eq!(receiver.take_needed(), Some(300 * MS));
        assert_eq!(drain(&mut receiver, 600 * MS), [6]);
        let counters = receiver.take_counters();
        assert_eq!((counters.packets, counters.missing), (3, 3));
        assert_eq!((counters.resent, counters.given_up), (0, 3));
        assert_eq!(receiver.take_counters(), Counters::default());
        assert_eq!(resend_request(1, 2, 3), [0x80, 0xd5, 0, 1, 0, 2, 0, 3]);
    }

    #[test]
    fn jumps_flushes_and_waits_for_sync() {
        let mut receiver = receiver();
        receiver.data(&packet(1));
        receiver.data(&packet(5000));
        assert_eq!(drain(&mut receiver, 0), [5000]);
        receiver.data(&packet(5001));
        receiver.flush(None);
        receiver.data(&packet(20));
        assert_eq!(drain(&mut receiver, 0), [20]);

        let mut receiver = Receiver::new(Codec::Alac, KEY, IV, true);
        receiver.data(&packet(1));
        assert_eq!(receiver.next(0), None);
        receiver.assume_sync(&packet(1), 0);
        assert!(receiver.next(0).is_some());
        receiver.data(&client::data(&KEY, &IV, 2, 0, &NO_DATA));
        receiver.data(&packet(2)[..12]);
        assert_eq!(receiver.next(0), None);
    }

    proptest! {
        #[test]
        fn any_packets_are_safe(packets in proptest::collection::vec(
            (any::<bool>(), proptest::collection::vec(any::<u8>(), 0..60)), 0..50)) {
            let mut receiver = Receiver::new(Codec::AacEld, KEY, IV, true);
            for (now, (control, packet)) in packets.into_iter().enumerate() {
                if control { receiver.control(&packet); } else { receiver.data(&packet); }
                let now = now as u64 * 50 * MS;
                receiver.missing(now);
                while receiver.next(now).is_some() {}
                prop_assert!(receiver.queue.len() <= CAPACITY);
            }
        }

        /// Whatever the order within a window, each packet comes out once and in order.
        #[test]
        fn order_is_restored(order in Just((1u16..60).collect::<Vec<_>>()).prop_shuffle()) {
            let mut receiver = receiver();
            receiver.data(&packet(0));
            let mut found = drain(&mut receiver, 0);
            for seq in order {
                receiver.data(&packet(seq));
                found.extend(drain(&mut receiver, 0));
            }
            prop_assert_eq!(found, (0..60).collect::<Vec<u32>>());
        }
    }
}
