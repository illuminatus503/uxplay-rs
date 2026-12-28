//! Sends some pictures of a mirrored screen, that no decoder understands, to a running receiver:
//! `pictures ADDRESS:PORT`. The codec parameters change in the middle, and there is a report as those
//! of an iPhone. It is for `-vdmp` and `-FPSdata`.

use std::time::Duration;
use uxplay_protocol::plists::{dictionary, to_binary};
use uxplay_testclient::{Pairing, Phone, uptime};

fn main() {
    let address = std::env::args().nth(1).expect("ADDRESS:PORT");
    let mut phone = Phone::connect(address.parse().unwrap(), Pairing::None, true);
    let mut screen = phone.start_mirror();
    let pps = b"\x68\xeb\xe3\xcb\x22\xc0";
    let first = b"\x67\x64\x00\x1f\xac\xd9\x40\x50\x05\xbb\x01\x10\x00\x00\x03\x00\x10\x00\x00";
    let second = b"\x67\x64\x00\x28\xac\xd9\x40\x78\x02\x27\xe5\xc0\x44\x00\x00\x03\x00\x04\x00";
    for (sps, size) in [(first, (1280, 720)), (second, (1920, 1080))] {
        // The parameters and their picture have the same time: UxPlay needs it.
        let start = uptime();
        screen.parameters_of(sps, pps, start, size);
        for (i, data) in (0..).zip([b"\x65one", b"\x41two", b"\x41six"]) {
            screen.frame(&[data], start + i * 50_000_000);
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let report = to_binary(dictionary([("fps", 30u64.into())]));
    let mut packet = vec![0; 128];
    packet[0] = u8::try_from(report.len()).unwrap();
    packet[4] = 5;
    packet.extend(report);
    screen.raw(&packet);
    std::thread::sleep(Duration::from_millis(500));
}
