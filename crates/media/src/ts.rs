//! Repair of the continuity counters of MPEG-TS segments.
//!
//! Every segment of a YouTube video starts its counters again. `tsdemux` takes that for lost
//! packets and drops the start of the segment, which is the key frame, and the picture breaks into
//! blocks. HTTP does not lose packets, so the counters are renumbered to be continuous.
#![cfg_attr(not(test), deny(clippy::indexing_slicing))]

use gst::prelude::*;
use gstreamer as gst;
use std::sync::{Mutex, PoisonError};

const PACKET: usize = 188;
const NULL_PID: usize = 0x1fff;
const NONE: u8 = 0xff;

/// Renumbers one stream, which may arrive cut at any place.
pub struct Renumber {
    /// Position in the current packet.
    position: usize,
    /// Bytes 1 to 3 of the header of the current packet.
    header: [u8; 3],
    /// Counter of the current PID before the current packet.
    previous: u8,
    /// Last counter of each PID.
    counters: Vec<u8>,
}

impl Default for Renumber {
    fn default() -> Self {
        Self {
            position: 0,
            header: [0; 3],
            previous: NONE,
            counters: vec![NONE; NULL_PID + 1],
        }
    }
}

impl Renumber {
    pub fn reset(&mut self) {
        self.position = 0;
        self.counters.fill(NONE);
    }

    fn counter(&mut self) -> Option<&mut u8> {
        let [high, low, _] = self.header;
        let pid = usize::from(u16::from_be_bytes([high & 0x1f, low]));
        if pid == NULL_PID {
            return None;
        }
        self.counters.get_mut(pid)
    }

    pub fn process(&mut self, data: &mut [u8]) {
        let mut rest = data;
        while let Some(byte) = rest.first_mut() {
            let mut used = 1;
            match self.position {
                // Not at the start of a packet: look for the next one.
                0 if *byte != 0x47 => {
                    rest = rest.get_mut(1..).unwrap_or_default();
                    continue;
                }
                0 => {}
                1 => self.header[0] = *byte,
                2 => self.header[1] = *byte,
                3 => {
                    self.header[2] = *byte;
                    let has_payload = *byte & 0x10 != 0;
                    let mut previous = NONE;
                    if let Some(counter) = self.counter() {
                        previous = *counter;
                        if previous == NONE {
                            *counter = *byte & 0x0f;
                        } else {
                            // It only advances in packets with a payload.
                            *counter = previous.wrapping_add(u8::from(has_payload)) & 0x0f;
                            *byte = (*byte & 0xf0) | *counter;
                        }
                    }
                    self.previous = previous;
                }
                4 => {
                    // Segments end with stuffing packets that claim to have a payload, but are
                    // filled by the adaptation field. `tsdemux` does not count them.
                    let previous = self.previous;
                    if self.header[2] & 0x30 == 0x30
                        && *byte >= 183
                        && let Some(counter) = self.counter()
                    {
                        *counter = previous;
                    }
                }
                position => used = (PACKET - position).min(rest.len()),
            }
            self.position = (self.position + used) % PACKET;
            rest = rest.get_mut(used..).unwrap_or_default();
        }
    }
}

/// Repairs everything that goes into the `tsdemux` elements that `playbin` creates.
pub fn install(playbin: &gst::Pipeline) {
    playbin.connect_deep_element_added(|_, _, element| {
        if element.factory().is_none_or(|f| f.name() != "tsdemux") {
            return;
        }
        let Some(pad) = element.static_pad("sink") else {
            return;
        };
        let state = Mutex::new(Renumber::default());
        let mask = gst::PadProbeType::BUFFER | gst::PadProbeType::EVENT_FLUSH;
        pad.add_probe(mask, move |_, info| {
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            match &mut info.data {
                Some(gst::PadProbeData::Event(event))
                    if event.type_() == gst::EventType::FlushStop =>
                {
                    state.reset();
                }
                Some(gst::PadProbeData::Buffer(buffer)) => {
                    if buffer.flags().contains(gst::BufferFlags::DISCONT) {
                        state.reset();
                    }
                    if let Ok(mut map) = buffer.make_mut().map_writable() {
                        state.process(map.as_mut_slice());
                    }
                }
                _ => {}
            }
            gst::PadProbeReturn::Ok
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(pid: u16, control: u8, counter: u8, adaptation: u8) -> Vec<u8> {
        let [high, low] = pid.to_be_bytes();
        let mut packet = vec![0x47, high, low, control | counter, adaptation];
        packet.resize(PACKET, 0x47);
        packet
    }

    fn counters(data: &[u8]) -> Vec<u8> {
        data.chunks(PACKET).map(|p| p[3] & 0x0f).collect()
    }

    /// Two segments of a video, the first one with stuffing at its end.
    fn segments() -> Vec<u8> {
        let mut data = Vec::new();
        for counter in [0, 1, 2] {
            data.extend(packet(0x100, 0x10, counter, 0));
        }
        data.extend(packet(0x100, 0x20, 2, 50)); // no payload
        data.extend(packet(0x100, 0x30, 3, 183)); // stuffing
        data.extend(packet(0x1fff, 0x10, 7, 0));
        for counter in [0, 1] {
            data.extend(packet(0x100, 0x10, counter, 0));
        }
        data
    }

    #[test]
    fn counters_are_continuous() {
        let mut data = segments();
        Renumber::default().process(&mut data);
        // After the stuffing packet, 3 is used again: it was not counted.
        assert_eq!(counters(&data), [0, 1, 2, 2, 3, 7, 3, 4]);
    }

    #[test]
    fn any_cut_gives_the_same() {
        let mut whole = segments();
        Renumber::default().process(&mut whole);
        for size in [1, 2, 3, 5, 100, 187, 188, 189, 1000] {
            let mut data = segments();
            let mut state = Renumber::default();
            data.chunks_mut(size).for_each(|part| state.process(part));
            assert_eq!(data, whole, "{size}");
        }
    }

    #[test]
    fn garbage_before_a_packet_is_skipped() {
        let mut data = vec![1, 2, 3];
        data.extend(segments());
        Renumber::default().process(&mut data);
        assert_eq!(counters(&data[3..]), [0, 1, 2, 2, 3, 7, 3, 4]);
        let mut state = Renumber::default();
        state.process(&mut data);
        state.reset();
        let mut data = segments();
        state.process(&mut data);
        assert_eq!(counters(&data)[0], 0);
    }
}
