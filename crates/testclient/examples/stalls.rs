//! Sends the sound of a mirrored screen through a bad network, to a running receiver:
//! `stalls ADDRESS:PORT SOUND.eld SECONDS STALL_MS LOSS [EVERY]`. From second 3 on, the network
//! stops for `STALL_MS` every `EVERY` seconds (1), and then everything arrives at once. One packet
//! of each `LOSS` is lost (0: none), and is sent again if the receiver asks for it.
//!
//! Prints the time (`CLOCK_MONOTONIC`, in seconds) of the first and of the last packet.

use std::time::{Duration, Instant};
use uxplay_testclient::{Pairing, Phone, uptime};

const SECONDS_PER_PACKET: f64 = 480.0 / 44100.0;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [address, sound, numbers @ ..] = arguments.as_slice() else {
        panic!("usage: stalls ADDRESS:PORT SOUND.eld SECONDS STALL_MS LOSS [EVERY]");
    };
    let numbers: Vec<f64> = numbers.iter().map(|n| n.parse().unwrap()).collect();
    let (seconds, stall, loss) = (numbers[0], numbers[1] / 1000.0, numbers[2] as usize);
    let every = numbers.get(3).copied().unwrap_or(1.0);
    let sound = std::fs::read(sound).unwrap();
    let mut packets: Vec<&[u8]> = Vec::new();
    let mut rest = sound.as_slice();
    while let [a, b, after @ ..] = rest {
        let (packet, after) = after.split_at(usize::from(*a) << 8 | usize::from(*b));
        packets.push(packet);
        rest = after;
    }

    let mut phone = Phone::connect(address.parse().unwrap(), Pairing::Legacy, true);
    let _screen = phone.start_mirror();
    let speaker = phone.start_audio(8);
    speaker.control.set_nonblocking(true).unwrap();
    let start = Instant::now();
    let first = uptime();
    let (mut sent, mut feedback, mut requests) = (0_usize, 0, 0);
    let mut again: Vec<(f64, usize)> = Vec::new();
    let mut last = 0.0;
    loop {
        let time = start.elapsed().as_secs_f64();
        let stalled = time > 3.0 && time % every < stall;
        if time >= seconds && !stalled {
            break;
        }
        while !stalled && time >= sent as f64 * SECONDS_PER_PACKET {
            let rtp = sent as u32 * 480;
            if sent % 90 == 0 {
                speaker.sync(rtp, first + (f64::from(rtp) / 44100.0 * 1e9) as u64);
            }
            if loss == 0 || sent < 200 || sent % loss != 0 {
                speaker.packet(sent as u16, rtp, packets[sent % packets.len()]);
            }
            last = time;
            sent += 1;
        }
        let mut request = [0; 64];
        while let Ok((8, _)) = speaker.control.recv_from(&mut request) {
            requests += 1;
            let word = |at: usize| usize::from(u16::from_be_bytes([request[at], request[at + 1]]));
            again.extend((word(4)..word(4) + word(6)).map(|seq| (time + 0.008, seq)));
        }
        again.retain(|(at, seq)| {
            let wait = *at > time;
            if !wait {
                let packet = packets[*seq % packets.len()];
                speaker.resend(*seq as u16, *seq as u32 * 480, packet);
            }
            wait
        });
        if time >= f64::from(feedback) * 2.0 {
            assert_eq!(phone.control.request("POST", "/feedback").status, 200);
            feedback += 1;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let zero = first as f64 / 1e9;
    println!("{zero:.3} {:.3}", zero + last);
    eprintln!("{sent} packets, {requests} requests to send again");
    // What is on its way can still be heard.
    std::thread::sleep(Duration::from_millis(1500));
    phone.teardown(&[110, 96]);
}
