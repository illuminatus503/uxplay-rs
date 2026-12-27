//! Mirrors a film to a running receiver, to compare receivers or to try options by hand:
//! `phone ADDRESS:PORT FILM.h264 SOUND.eld SECONDS`. The film is in Annex B format, at 30 frames
//! per second, one slice per frame, beginning with a key frame.

use std::time::{Duration, Instant};
use uxplay_testclient::{Pairing, Phone, uptime};

fn units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts: Vec<usize> = data
        .windows(3)
        .enumerate()
        .filter(|(_, window)| *window == [0, 0, 1])
        .map(|(at, _)| at)
        .collect();
    starts.push(data.len());
    let unit = |pair: &[usize]| {
        let mut unit = &data[pair[0] + 3..pair[1]];
        while let Some((0, rest)) = unit.split_last() {
            unit = rest;
        }
        unit
    };
    starts.windows(2).map(unit).collect()
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [address, film, sound, seconds] = arguments.as_slice() else {
        panic!("usage: phone ADDRESS:PORT FILM.h264 SOUND.eld SECONDS");
    };
    let film = std::fs::read(film).unwrap();
    let film = units(&film);
    let find = |kind: u8| *film.iter().find(|unit| unit[0] & 31 == kind).unwrap();
    let (sps, pps) = (find(7), find(8));
    let frames: Vec<&[u8]> = film
        .iter()
        .copied()
        .filter(|unit| matches!(unit[0] & 31, 1 | 5))
        .collect();
    let sound = std::fs::read(sound).unwrap();
    let mut packets: Vec<&[u8]> = Vec::new();
    let mut rest = sound.as_slice();
    while let [a, b, after @ ..] = rest {
        let (packet, after) = after.split_at(usize::from(*a) << 8 | usize::from(*b));
        packets.push(packet);
        rest = after;
    }

    let mut phone = Phone::connect(address.parse().unwrap(), Pairing::Legacy, true);
    let mut screen = phone.start_mirror();
    let speaker = phone.start_audio(8);
    let start = Instant::now();
    let first = uptime();
    let end = Duration::from_secs(seconds.parse().unwrap());
    let (mut frame, mut packet, mut feedback) = (0_usize, 0_usize, 0);
    while start.elapsed() < end {
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed >= frame as f64 / 30.0 {
            let unit = frames[frame % frames.len()];
            let now = uptime();
            if unit[0] & 31 == 5 {
                screen.parameters(sps, pps, now);
            }
            if !screen.try_frame(&[unit], now) {
                panic!("the receiver closed the connection after {elapsed:.1} s");
            }
            frame += 1;
        }
        while elapsed >= packet as f64 * 480.0 / 44100.0 {
            let rtp = packet as u32 * 480;
            if packet % 90 == 0 {
                let time = f64::from(rtp) / 44100.0 * 1e9;
                speaker.sync(rtp, first + time as u64);
            }
            speaker.packet(packet as u16, rtp, packets[packet % packets.len()]);
            packet += 1;
        }
        if elapsed >= f64::from(feedback) * 2.0 {
            assert_eq!(phone.control.request("POST", "/feedback").status, 200);
            feedback += 1;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    println!("{frame} frames, {packet} sound packets");
    phone.teardown(&[110, 96]);
}
