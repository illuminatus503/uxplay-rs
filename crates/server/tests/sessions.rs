//! Complete sessions of a simulated client, over real sockets.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Note, Notes, Recorder, Setup, config, start};
use proptest::prelude::*;
use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use uxplay_protocol::fcup::Playback;
use uxplay_protocol::http::{Buffer, Protocol, Request};
use uxplay_protocol::plists::{dictionary, to_binary};
use uxplay_server::clock;
use uxplay_server::dump::{Dump, Target};
use uxplay_server::player::{Id, VideoState};
use uxplay_server::session::{Auth, Link, Session};
use uxplay_testclient::{BINARY, Connection, MASTER, Pairing, Phone, VideoApp, pair, uptime};

const SPS: &[u8] = b"\x67sps";
const PPS: &[u8] = b"\x68pps";

fn open(hls: bool) -> Setup {
    start(config(hls, Auth::Open))
}

fn playing(position: f64) -> VideoState {
    VideoState::Playing(Playback {
        duration: 600.0,
        position,
        rate: 1.0,
        ready: true,
        ..Playback::default()
    })
}

fn opened(setup: &Setup) -> Id {
    setup.notes.wait("mirror", |n| match n {
        Note::OpenVideo(id, _) => Some(*id),
        _ => None,
    })
}

fn played(setup: &Setup) -> (Id, String, f64) {
    setup.notes.wait("video", |n| match n {
        Note::Play(id, url, start) => Some((*id, url.clone(), *start)),
        _ => None,
    })
}

/// Waits for a frame that ends with these bytes, and returns its time.
fn shown(setup: &Setup, end: &[u8]) -> u64 {
    setup.notes.wait("frame", |n| match n {
        Note::Frame(data, time) => data.ends_with(end).then_some(*time),
        _ => None,
    })
}

/// Connects when the server has noticed that the previous client is gone.
fn retry(connect: impl Fn() -> Connection) -> Connection {
    for _ in 0..100 {
        let mut connection = connect();
        connection.send("OPTIONS", "*", None, Vec::new());
        if connection.reply().unwrap().status == 200 {
            return connection;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the server is still busy");
}

fn mirror(pairing: Pairing) {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, pairing, true);
    let mut screen = phone.start_mirror();
    assert_eq!(phone.control.request("RECORD", "rtsp://x/1").status, 200);
    let time = uptime();
    screen.parameters(SPS, PPS, time);
    screen.frame(&[b"\x65picture"], time);
    screen.frame(&[b"\x41next"], time + 33_000_000);
    let id = opened(&setup);
    let wanted = b"\0\0\0\x01\x67sps\0\0\0\x01\x68pps\0\0\0\x01\x65picture";
    let first = shown(&setup, wanted);
    let second = shown(&setup, b"\0\0\0\x01\x41next");
    assert!(second.abs_diff(first + 33_000_000) < 1000);
    // Not the age of the phone, nor twice the difference of the clocks (#654).
    let age = clock::now().abs_diff(first);
    assert!(age < 3_000_000_000, "the time of a frame is local: {age}");

    assert_eq!(phone.control.request("POST", "/feedback").status, 200);
    phone.teardown(&[110]);
    assert!(setup.notes.has(|n| *n == Note::Close(id)));
}

#[test]
fn mirroring_without_pairing() {
    mirror(Pairing::None);
}

#[test]
fn mirroring_with_pairing() {
    mirror(Pairing::Legacy);
}

/// The point of having one receiver for everything: inside a mirroring session, and only there,
/// `/info` does not offer AirPlay video.
#[test]
fn info_depends_on_the_session() {
    let setup = open(true);
    let features = |connection: &mut Connection| {
        let reply = connection.request("GET", "/info");
        assert_eq!(reply.header("Content-Type"), Some(BINARY));
        reply.plist()["features"].as_unsigned_integer().unwrap()
    };
    let mut phone = Phone::connect(setup.address, Pairing::None, true);
    assert_eq!(features(&mut phone.control), 0x527F_FEE6);
    // The records do not change.
    let qualifier = plist::Value::Array(vec!["txtAirPlay".into()]);
    let reply = phone
        .control
        .plist("GET", "/info", [("qualifier", qualifier)]);
    let record = reply.plist()["txtAirPlay"].as_data().unwrap().to_vec();
    assert!(String::from_utf8_lossy(&record).contains("features=0x527FFEF7,0x0"));
    drop(phone);

    // Music: everything is offered, before and after SETUP.
    let mut control = retry(|| Connection::rtsp(setup.address));
    assert_eq!(features(&mut control), 0x527F_FEF7);
    let mut phone = Phone::with_control(setup.address, control);
    assert_eq!(phone.setup(None, false).status, 200);
    assert_eq!(features(&mut phone.control), 0x527F_FEF7);

    // A mirror and then music on the same connection.
    assert_eq!(phone.setup(None, true).status, 200);
    assert_eq!(features(&mut phone.control), 0x527F_FEE6);
    phone.teardown(&[]);
    assert_eq!(features(&mut phone.control), 0x527F_FEF7);
}

#[test]
fn rotation_goes_on_in_the_same_stream() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, true);
    let mut screen = phone.start_mirror();
    let time = uptime();
    screen.parameters_of(SPS, PPS, time, (500, 1080));
    screen.frame(&[b"\x65tall"], time);
    screen.parameters_of(b"\x67new", PPS, time + 1000, (1920, 888));
    screen.frame(&[b"\x65wide"], time + 1000);
    shown(&setup, b"\x65wide");
    let list = setup.notes.list.lock().unwrap();
    let opened = |n: &&Note| matches!(n, Note::OpenVideo(..));
    let sizes: Vec<_> = list
        .iter()
        .filter_map(|n| match n {
            Note::OpenVideo(_, g) | Note::Resize(g) => Some(g.encoded),
            _ => None,
        })
        .collect();
    assert_eq!(list.iter().filter(opened).count(), 1);
    assert_eq!(sizes, [(500, 1080), (1920, 888)]);
}

/// #647: however a mirror ends, its fixed port is free for the next one.
#[test]
fn ports_are_free_after_a_broken_stream() {
    let setup = open(true);
    for round in 0..6 {
        let mut phone =
            Phone::with_control(setup.address, retry(|| Connection::rtsp(setup.address)));
        assert_eq!(phone.setup(None, true).status, 200);
        let mut screen = phone.start_mirror();
        setup.notes.clear();
        screen.parameters(SPS, PPS, uptime());
        screen.frame(&[b"\x65picture"], uptime());
        shown(&setup, b"\x65picture");
        match round % 3 {
            // The data connection breaks: the session ends.
            0 => {
                screen.raw(&[0xff; 4096]);
                assert!(phone.control.is_closed());
            }
            // Only the data connection is closed, and another stream is asked for.
            1 => {
                drop(screen);
                phone.start_mirror();
            }
            // Everything vanishes at once.
            _ => {}
        }
    }
}

fn with_timeout(timeout: Duration) -> Setup {
    let mut config = config(true, Auth::Open);
    config.timeout = Some(timeout);
    start(config)
}

/// #638: a client whose network is gone is dropped, also if sending to it fails.
#[test]
fn a_vanished_client_is_dropped() {
    let setup = with_timeout(Duration::from_secs(1));
    let mut phone = Phone::connect(setup.address, Pairing::None, true);
    let mut screen = phone.start_mirror();
    screen.parameters(SPS, PPS, uptime());
    let id = opened(&setup);
    phone.stop_clock();
    assert!(phone.control.is_closed());
    assert!(setup.notes.has(|n| *n == Note::Close(id)));
    // And the next one is welcome.
    let mut next = retry(|| Connection::rtsp(setup.address));
    assert_eq!(next.request("GET", "/info").status, 200);
}

/// #623: a client that only asks for the state of its video is alive.
#[test]
fn requests_about_a_video_are_signs_of_life() {
    let setup = with_timeout(Duration::from_secs(1));
    let mut app = VideoApp::connect(setup.address, "S-1");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        assert!(app.playback_info().is_none());
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(app.control.is_closed());
}

/// While a video plays, silence is normal: an iPhone may say nothing for 30 s. Any request, also
/// `/playback-info`, begins a new period of 75 s.
#[test]
fn silence_during_a_video() {
    #[derive(Default)]
    struct Closed(AtomicBool);
    impl Link for Closed {
        fn send(&self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn close(&self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let notes = Arc::new(Notes::default());
    let recorder = Arc::new(Recorder(notes));
    let mut session = Session::new(config(true, Auth::Open), 7000, recorder.clone(), recorder);
    let link = Arc::new(Closed::default());
    let address = "192.0.2.1:7000".parse().unwrap();
    let id = session.connect(link.clone(), address, address).unwrap();
    let request = |method: &str, target: &str, body: Vec<u8>, session: &mut Session| {
        let head = format!(
            "{method} {target} HTTP/1.1\r\nX-Apple-Session-ID: s\r\nContent-Type: {BINARY}\r\n\
             Content-Length: {}\r\n\r\n",
            body.len()
        );
        let mut data = head.into_bytes();
        data.extend(body);
        let mut buffer = Buffer::default();
        buffer.push(&data);
        let request = buffer.next_request().unwrap().unwrap();
        session.handle(id, &request).unwrap()
    };
    let play = to_binary(dictionary([
        ("uuid", "v".into()),
        ("Content-Location", "http://192.0.2.1/v.m3u8".into()),
    ]));
    let closed = || link.0.load(Ordering::Relaxed);
    let later = |seconds| Instant::now() + Duration::from_secs(seconds);
    request("GET", "/server-info", Vec::new(), &mut session);
    session.tick(later(14));
    assert!(!closed());
    request("POST", "/play", play, &mut session);
    session.tick(later(74));
    assert!(!closed());
    std::thread::sleep(Duration::from_millis(1500));
    let before = Instant::now();
    request("GET", "/playback-info", Vec::new(), &mut session);
    session.tick(before + Duration::from_millis(74_500));
    assert!(!closed());
    session.tick(later(76));
    assert!(closed());
}

/// An iPhone usually connects with IPv6.
#[test]
fn ipv6() {
    let setup = common::start_at("::1".parse().unwrap(), config(true, Auth::Open));
    let mut phone = Phone::connect(setup.address, Pairing::Legacy, true);
    let mut screen = phone.start_mirror();
    screen.parameters(SPS, PPS, uptime());
    screen.frame(&[b"\x65picture"], uptime());
    shown(&setup, b"\x65picture");
    losses(&setup, &mut phone);
    assert!(phone.clock_requests() > 0);
}

#[test]
fn sound_with_losses() {
    let setup = open(false);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    losses(&setup, &mut phone);
}

fn losses(setup: &Setup, phone: &mut Phone) {
    let speaker = phone.start_audio(8);
    let payload = |seq: u16| vec![seq as u8; 50];
    speaker.sync(48_000, uptime());
    std::thread::sleep(Duration::from_millis(50));
    for seq in [100, 101, 103] {
        speaker.packet(seq, u32::from(seq) * 480, &payload(seq));
    }
    assert_eq!(speaker.resend_request(), (102, 1));
    speaker.resend(102, 102 * 480, &payload(102));
    // 105 is lost for good.
    speaker.packet(104, 104 * 480, &payload(104));
    speaker.packet(106, 106 * 480, &payload(106));
    setup.notes.wait("last sound", |n| {
        matches!(n, Note::Sound(data, _, true) if *data == payload(106)).then_some(())
    });
    let sounds = sounds(&setup.notes);
    let order: Vec<u8> = sounds.iter().map(|(first, _)| *first).collect();
    assert_eq!(order, [100, 101, 102, 103, 104, 106]);
    let step = sounds[1].1 - sounds[0].1;
    assert!(step.abs_diff(10_884_354) < 10, "{step}");
}

/// First byte and time of each packet that was played.
fn sounds(notes: &Notes) -> Vec<(u8, u64)> {
    let list = notes.list.lock().unwrap();
    list.iter()
        .filter_map(|n| match n {
            Note::Sound(data, time, _) => Some((data[0], *time)),
            _ => None,
        })
        .collect()
}

/// #539, #668: when the sound comes back with the same format, nothing of the old stream is
/// left: neither its player, nor the relation between its RTP times and the clock.
#[test]
fn sound_that_comes_back_is_synchronised_again() {
    let setup = open(false);
    let mut phone = Phone::connect(setup.address, Pairing::None, true);
    let mut streams = Vec::new();
    for (round, base) in [(1, 4_000_000_000_u32), (2, 1000), (3, 900_000_000)] {
        setup.notes.clear();
        let speaker = phone.start_audio(8);
        speaker.sync(base, uptime());
        std::thread::sleep(Duration::from_millis(50));
        speaker.packet(7, base, &[round; 40]);
        streams.push(setup.notes.wait("sound card", |n| match n {
            Note::OpenAudio(id, _) => Some(*id),
            _ => None,
        }));
        let time = setup.notes.wait("sound", |n| match n {
            Note::Sound(data, time, _) => (data[0] == round).then_some(*time),
            _ => None,
        });
        let age = clock::now().abs_diff(time);
        assert!(age < 1_000_000_000, "round {round}: {age}");
        phone.teardown(&[96]);
    }
    streams.dedup();
    assert_eq!(streams.len(), 3);
}

/// #611: without a sound card there is still a picture.
#[test]
fn a_mirror_without_sound_card() {
    let setup = open(true);
    setup.notes.mute.store(true, Ordering::Relaxed);
    let mut phone = Phone::connect(setup.address, Pairing::None, true);
    let mut screen = phone.start_mirror();
    let speaker = phone.start_audio(8);
    speaker.sync(0, uptime());
    screen.parameters(SPS, PPS, uptime());
    for i in 0..20_u16 {
        speaker.packet(i, u32::from(i) * 480, &[1; 40]);
        screen.frame(&[&[0x65, i as u8]], uptime());
        std::thread::sleep(Duration::from_millis(5));
    }
    shown(&setup, &[0x65, 19]);
    let refused = |n: &Note| matches!(n, Note::OpenAudio(..));
    setup.notes.wait("attempt", |n| refused(n).then_some(()));
    assert_eq!(phone.control.request("POST", "/feedback").status, 200);
    // It is tried again, in case it was only busy.
    setup.notes.mute.store(false, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(600));
    speaker.packet(20, 9600, &[2; 40]);
    setup.notes.wait("sound", |n| {
        matches!(n, Note::Sound(data, ..) if data[0] == 2).then_some(())
    });
}

#[test]
fn music_controls() {
    let setup = open(false);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    let _speaker = phone.start_audio(2);
    let control = &mut phone.control;
    let text = "text/parameters";
    control.post("SET_PARAMETER", "*", text, b"volume: -15.5\r\n".to_vec());
    let reply = control.post("GET_PARAMETER", "*", text, b"volume\r\n".to_vec());
    assert_eq!(reply.text(), "volume: -15.500000\r\n");
    control.post("SET_PARAMETER", "*", text, b"volume: nan\r\n".to_vec());
    control.post("SET_PARAMETER", "*", text, b"progress: 1/2/3\r\n".to_vec());
    control.post("SET_PARAMETER", "*", "image/jpeg", vec![1; 100_000]);
    let track = b"mlit\0\0\0\x0cminm\0\0\0\x04Song".to_vec();
    control.post("SET_PARAMETER", "*", "application/x-dmap-tagged", track);
    assert_eq!(control.request("SET_PARAMETER", "*").status, 451);
    assert_eq!(control.request("FLUSH", "*").status, 200);
    let reply = control.request("RECORD", "*");
    assert_eq!(reply.header("Audio-Latency"), Some("11025"));
    phone.teardown(&[96]);
    for note in [
        Note::RemoteControl(Some("ABCDEF 123456".into())),
        Note::Volume(-15.5),
        Note::Progress(1, 2, 3),
        Note::Artwork(Some(100_000)),
        Note::Metadata("Title: Song\n".into()),
        Note::Flush,
        Note::Artwork(None),
    ] {
        assert!(setup.notes.has(|n| *n == note), "{note:?}");
    }
    drop(phone);
    setup
        .notes
        .wait("end", |n| (*n == Note::RemoteControl(None)).then_some(()));
}

/// `-vdmp` and `-admp`: the files have what the client sent, without its encryption.
#[test]
fn dumps() {
    let folder = std::env::temp_dir().join(format!("uxplay-rs-dumps-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let target = |name| {
        let name = folder.join(name);
        Some(Target { name, limit: None })
    };
    let mut config = config(false, Auth::Open);
    config.dump = Arc::new(Dump::new(target("video"), target("sound"), true));
    let setup = start(config);
    let mut phone = Phone::connect(setup.address, Pairing::None, true);
    let mut screen = phone.start_mirror();
    let speaker = phone.start_audio(8);
    let time = uptime();
    // A report that is not a property list.
    let mut report = vec![0; 128 + 4];
    report[0] = 4;
    report[4] = 5;
    screen.raw(&report);
    screen.parameters(SPS, PPS, time);
    screen.frame(&[b"\x65picture"], time);
    let wanted = b"\0\0\0\x01\x67sps\0\0\0\x01\x68pps\0\0\0\x01\x65picture";
    shown(&setup, wanted);
    speaker.sync(0, time);
    speaker.packet(10, 0, &[0x8c; 40]);
    setup.notes.wait("sound", |n| {
        matches!(n, Note::Sound(data, ..) if data[0] == 0x8c).then_some(())
    });
    let read = |name| std::fs::read(folder.join(name)).unwrap();
    let video = read("video.h264");
    assert_eq!(video, wanted);
    assert_eq!(read("sound.1.aac"), [0x8c; 40]);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The client may describe the music before it sends the sound.
#[test]
fn music_described_early() {
    let setup = open(false);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    let control = &mut phone.control;
    for size in [10, 20] {
        control.post("SET_PARAMETER", "*", "image/png", vec![1; size]);
    }
    assert!(!setup.notes.has(|n| matches!(n, Note::Artwork(_))));
    let _speaker = phone.start_audio(2);
    assert!(setup.notes.has(|n| *n == Note::Artwork(Some(20))));
    assert!(!setup.notes.has(|n| *n == Note::Artwork(Some(10))));
}

/// Packets from before a flush can arrive after it.
#[test]
fn flush_with_a_sequence_number() {
    let setup = open(false);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    let speaker = phone.start_audio(2);
    speaker.sync(0, uptime());
    speaker.packet(10, 3520, &[1; 40]);
    setup.notes.wait("sound", |n| {
        matches!(n, Note::Sound(data, ..) if data[0] == 1).then_some(())
    });
    let control = &mut phone.control;
    control.raw(b"FLUSH * RTSP/1.0\r\nCSeq: 90\r\nRTP-Info: seq=50;rtptime=17600\r\n\r\n");
    assert_eq!(control.reply().unwrap().status, 200);
    std::thread::sleep(Duration::from_millis(100));
    speaker.packet(11, 3872, &[2; 40]);
    speaker.packet(50, 17600, &[3; 40]);
    setup.notes.wait("sound", |n| {
        matches!(n, Note::Sound(data, ..) if data[0] == 3).then_some(())
    });
    let old = |n: &Note| matches!(n, Note::Sound(data, ..) if data[0] == 2);
    assert!(!setup.notes.has(old));
}

fn playlists() -> HashMap<String, String> {
    let master = "#EXTM3U\n\
        #EXT-X-STREAM-INF:CODECS=\"avc1.4D401F\",RESOLUTION=1280x720\nmlhls://localhost/a.m3u8\n\
        #EXT-X-STREAM-INF:CODECS=\"vp09.00\",RESOLUTION=1280x720\nmlhls://localhost/b.m3u8\n";
    let media = "#EXTM3U\n#EXTINF:600,\nhttps://example.invalid/1.ts\n#EXT-X-ENDLIST";
    HashMap::from([
        (MASTER.to_owned(), master.to_owned()),
        ("mlhls://localhost/a.m3u8".to_owned(), media.to_owned()),
    ])
}

fn video_app(setup: &Setup, session_id: &str) -> VideoApp {
    let mut app = VideoApp::connect(setup.address, session_id);
    app.playlists = playlists();
    app
}

/// What our own player does.
fn download(setup: &Setup, url: &str) -> (u16, String) {
    let (host, path) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    assert_eq!(host, format!("localhost:{}", setup.address.port()));
    let request = Request::new("GET", &format!("/{path}"), Protocol::Http);
    let mut connection = Connection::open(setup.address);
    connection.raw(&request.with_header("Host", host).encode());
    let reply = connection.reply().unwrap();
    (reply.status, reply.text())
}

#[test]
fn hls_video() {
    let setup = open(true);
    let mut app = video_app(&setup, "S-1");
    assert!(app.playback_info().is_none());
    assert_eq!(app.play("main", MASTER, 7.0).status, 200);
    assert!(app.playback_info().is_none());
    app.serve_playlists(2);
    let (id, url, start) = played(&setup);
    assert_eq!(start, 7.0);
    let (status, master) = download(&setup, &url);
    assert_eq!(status, 200);
    assert!(!master.contains("b.m3u8") && !master.contains("mlhls"));
    let media = master.lines().last().unwrap();
    assert!(download(&setup, media).1.contains("/1.ts"));
    let wrong = media.replace("a.m3u8", "c.m3u8");
    assert_eq!(download(&setup, &wrong).0, 404);

    *setup.notes.state.lock().unwrap() = playing(100.0);
    let info = app.playback_info().unwrap();
    assert_eq!(info["position"].as_real(), Some(100.0));
    app.control.request("POST", "/scrub?position=30.5");
    // Without this it would be part of the movement.
    std::thread::sleep(Duration::from_secs(1));
    app.control.request("POST", "/rate?value=0.000000");
    assert!(setup.notes.has(|n| *n == Note::Seek(30.5)));
    assert!(setup.notes.has(|n| *n == Note::Rate(0.0)));
    // At once, although the player has not obeyed yet.
    let info = app.playback_info().unwrap();
    assert_eq!(info["rate"].as_real(), Some(0.0));
    let reply = app.control.request("PUT", "/setProperty?actionAtItemEnd");
    assert!(reply.text().contains("errorCode"));

    // An advertisement interrupts the video, which then goes on where it was.
    assert_eq!(app.remove("main").status, 200);
    assert!(setup.notes.has(|n| *n == Note::Stop(id)));
    setup.notes.clear();
    app.play("ad", "https://example.invalid/ad.mp4", 0.0);
    assert_eq!(played(&setup).1, "https://example.invalid/ad.mp4");
    app.remove("ad");
    setup.notes.clear();
    app.play("main", MASTER, 7.0);
    let (again, _, start) = played(&setup);
    assert_eq!(start, 100.0);
    assert_ne!(again, id);

    *setup.notes.state.lock().unwrap() = VideoState::Finished;
    assert!(app.playback_info().is_none());
    assert!(app.control.is_closed());
}

#[test]
fn missing_playlists() {
    let setup = open(true);
    let mut app = VideoApp::connect(setup.address, "S-1");
    // They are asked for again some times. Then the client is told.
    app.play("main", MASTER, 0.0);
    app.serve_playlists(4);
    assert!(app.playback_info().is_none());
    assert!(app.control.is_closed());

    for body in [Vec::new(), b"bplist00".to_vec(), to_binary(dictionary([]))] {
        let mut control = Connection::airplay(setup.address, "S-2");
        assert_eq!(control.post("POST", "/play", BINARY, body).status, 400);
        assert!(control.is_closed());
    }
    let mut control = Connection::airplay(setup.address, "S-3");
    let play = [
        ("uuid", "x".into()),
        ("Content-Location", "ftp://x/y".into()),
    ];
    assert_eq!(control.plist("POST", "/play", play).status, 400);
    assert!(!setup.notes.has(|n| matches!(n, Note::Play(..))));
}

/// #617: a second reversed connection replaces the first one, and gets the requests.
#[test]
fn the_last_reversed_connection_counts() {
    let setup = open(true);
    let mut old = video_app(&setup, "S-1");
    let mut new = video_app(&setup, "S-2");
    assert!(old.is_reverse_closed());
    new.play("main", MASTER, 0.0);
    new.serve_playlists(2);
    played(&setup);
    // The old session still gets answers on its other connection.
    assert_eq!(old.control.request("GET", "/server-info").status, 200);
}

/// #624: the late end of an old session does not stop the video of the new one.
#[test]
fn an_old_session_cannot_stop_the_new_video() {
    let setup = open(true);
    let mut old = video_app(&setup, "S-1");
    old.play("first", "https://example.invalid/1.mp4", 0.0);
    played(&setup);
    let mut new = video_app(&setup, "S-2");
    setup.notes.clear();
    new.play("second", "https://example.invalid/2.mp4", 0.0);
    let (video, ..) = played(&setup);
    assert_eq!(old.control.request("POST", "/stop").status, 200);
    assert_eq!(old.remove("second").status, 400);
    *setup.notes.state.lock().unwrap() = playing(1.0);
    assert!(new.playback_info().is_some());
    assert!(!setup.notes.has(|n| *n == Note::Stop(video)));
    new.control.request("POST", "/stop");
    assert!(setup.notes.has(|n| *n == Note::Stop(video)));
}

/// #545: valid requests with missing parts, at any moment.
#[test]
fn incomplete_actions() {
    let setup = open(true);
    let mut app = video_app(&setup, "S-1");
    for round in 0..2 {
        let empty = plist::Dictionary::new;
        let item = |d| dictionary([("item", plist::Value::Dictionary(d))]);
        assert_eq!(app.action("playlistRemove", empty()).status, 400);
        assert_eq!(app.action("playlistRemove", item(empty())).status, 400);
        // Like the C version: an iPhone waits for ever if this seems to work without a video.
        assert_eq!(app.remove("unknown").status, [400, 200][round]);
        assert_eq!(app.action("playlistInsert", empty()).status, 400);
        assert_eq!(app.action("unhandledURLResponse", empty()).status, 400);
        assert_eq!(app.action("something", empty()).status, 200);
        assert_eq!(app.control.request("POST", "/action").status, 400);
        for target in ["/stop", "/scrub", "/rate?value=x", "/getProperty?x"] {
            assert_eq!(app.control.request("POST", target).status, 200, "{target}");
        }
        if round == 0 {
            app.play("main", MASTER, 0.0);
        }
    }
}

/// Mirror, video, mirror, with each order of the old session's end. The mirror is not touched
/// by the new video, and the video is not stopped by the late end of the mirror.
#[test]
fn mirror_and_video_in_any_order() {
    for order in 0..6 {
        let setup = open(true);
        let mut phone = Phone::connect(setup.address, Pairing::None, true);
        let mut screen = phone.start_mirror();
        let time = uptime();
        screen.parameters(SPS, PPS, time);
        screen.frame(&[b"\x65one"], time);
        let mirror = opened(&setup);
        if order == 0 {
            phone.teardown(&[110]);
        }
        let mut app = video_app(&setup, "S-1");
        if order == 1 {
            phone.teardown(&[]);
        }
        app.play("main", MASTER, 0.0);
        if order == 2 {
            phone.teardown(&[110]);
            phone.teardown(&[]);
        }
        app.serve_playlists(2);
        let (video, ..) = played(&setup);
        let ended = setup.notes.has(|n| *n == Note::Close(mirror));
        assert_eq!(ended, order <= 2, "{order}");
        *setup.notes.state.lock().unwrap() = playing(1.0);
        match order {
            3 => phone.teardown(&[]),
            4 => drop(phone),
            _ => {}
        }
        assert!(app.playback_info().is_some(), "{order}");
        std::thread::sleep(Duration::from_millis(20));
        assert!(!setup.notes.has(|n| *n == Note::Stop(video)), "{order}");
        app.control.request("POST", "/stop");
        assert!(setup.notes.has(|n| *n == Note::Stop(video)));
        assert!(app.playback_info().is_none());
    }
}

/// An iPhone with iOS 27 ends a video with a `TEARDOWN` without streams.
#[test]
fn teardown_of_a_video_session() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    let mut app = VideoApp::connect(setup.address, "S-1");
    app.play("main", "https://example.invalid/v.mp4", 0.0);
    let (video, ..) = played(&setup);
    // While it loads, it is more likely the end of something older.
    phone.teardown(&[]);
    assert!(!setup.notes.has(|n| *n == Note::Stop(video)));
    *setup.notes.state.lock().unwrap() = playing(1.0);
    phone.teardown(&[]);
    assert!(setup.notes.has(|n| *n == Note::Stop(video)));
}

#[test]
fn one_client_at_a_time() {
    let setup = open(true);
    let mut first = Phone::connect(setup.address, Pairing::None, true);
    let _screen = first.start_mirror();
    let mut second = Connection::rtsp(setup.address);
    assert_eq!(second.request("GET", "/info").status, 409);
    assert!(second.is_closed());
    assert_eq!(first.control.request("POST", "/feedback").status, 200);

    let mut takeover = config(true, Auth::Open);
    takeover.allow_takeover = true;
    let setup = start(takeover);
    let mut first = Phone::connect(setup.address, Pairing::None, true);
    let _screen = first.start_mirror();
    let mut second = Phone::connect(setup.address, Pairing::None, true);
    assert!(first.control.is_closed());
    second.start_mirror();
}

/// The user closes the window.
#[test]
fn everything_can_be_closed() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, true);
    let _screen = phone.start_mirror();
    let mut app = video_app(&setup, "S-1");
    setup.server.close_clients();
    assert!(phone.control.is_closed());
    assert!(app.control.is_closed() && app.is_reverse_closed());
    retry(|| Connection::rtsp(setup.address));
}

#[test]
fn password() {
    let setup = start(config(false, Auth::Password(Some("secreto".into()))));
    let mut phone = Phone::with_control(setup.address, Connection::rtsp(setup.address));
    let reply = phone.setup(None, true);
    assert_eq!(reply.status, 401);
    let answer = |reply: &uxplay_testclient::Reply, password: &str| {
        use md5::{Digest, Md5};
        let md5 = |text: String| uxplay_protocol::bytes::hex(&Md5::digest(text.as_bytes()));
        let challenge = reply.header("WWW-Authenticate").unwrap();
        let nonce = challenge.split("nonce=\"").nth(1).unwrap();
        let nonce = nonce.split('"').next().unwrap();
        let user = md5(format!("AirPlay:raop:{password}"));
        let request = md5("SETUP:/1".into());
        let response = md5(format!("{user}:{nonce}:{request}"));
        format!(
            "Digest username=\"AirPlay\", realm=\"raop\", nonce=\"{nonce}\", uri=\"/1\", \
             response=\"{response}\""
        )
    };
    let wrong = answer(&reply, "otro");
    let control = phone.control.with("Authorization", &wrong);
    let mut phone = Phone::with_control(setup.address, control);
    let reply = phone.setup(None, true);
    assert_eq!(reply.status, 401);
    drop(phone);

    // The challenge belongs to the receiver, not to the connection.
    let right = answer(&reply, "secreto");
    let control = retry(|| Connection::rtsp(setup.address)).with("Authorization", &right);
    let mut phone = Phone::with_control(setup.address, control);
    assert_eq!(phone.setup(None, true).status, 200);
}

#[test]
fn pin() {
    use uxplay_protocol::{crypto, pairing, srp};
    let setup = start(config(false, Auth::Pin(None)));
    // A register without this client.
    *setup.notes.registered.lock().unwrap() = Some("nobody".into());
    let id = "02:00:00:00:00:99";
    let mut control = Connection::rtsp(setup.address);
    control.request("POST", "/pair-pin-start");
    let pin = setup.notes.wait("PIN", |n| match n {
        Note::Pin(pin) => Some(pin.clone()),
        _ => None,
    });
    let target = "/pair-setup-pin";
    let start = [("method", "pin".into()), ("user", id.into())];
    let reply = control.plist("POST", target, start).plist();
    let data = |dict: &plist::Dictionary, key: &str| dict[key].as_data().unwrap().to_vec();
    let (salt, server) = (data(&reply, "salt"), data(&reply, "pk"));
    let client = srp::client::Client::new(id, &pin, &salt, &server, &[9; 32]);
    let bytes = |b: &[u8]| plist::Value::Data(b.to_vec());
    let proof = [
        ("pk", bytes(&client.public_key)),
        ("proof", bytes(&client.proof)),
    ];
    let reply = control.plist("POST", target, proof).plist();
    assert_eq!(data(&reply, "proof"), client.expected_server_proof);

    let key = crypto::derive(b"Pair-Setup-AES-Key", &client.key);
    let mut iv = crypto::derive(b"Pair-Setup-AES-IV", &client.key);
    iv[15] = iv[15].wrapping_add(1);
    let mut epk = pairing::client::Client::new([0x66; 32]).public_key();
    let tag = crypto::gcm_encrypt(&key, &iv, &mut epk).unwrap();
    let sealed = [("epk", bytes(&epk)), ("authTag", bytes(&tag))];
    assert_eq!(control.plist("POST", target, sealed).status, 200);

    let secret = pair(&mut control);
    let mut phone = Phone::with_control(setup.address, control);
    assert_eq!(phone.setup(Some(secret), true).status, 200);
    assert!(setup.notes.has(|n| matches!(n, Note::Register(_))));
    drop(phone);

    // Next time the key is enough.
    let mut control = retry(|| Connection::rtsp(setup.address));
    let secret = pair(&mut control);
    let mut phone = Phone::with_control(setup.address, control);
    assert_eq!(phone.setup(Some(secret), true).status, 200);
    drop(phone);

    // Without it, nothing works.
    *setup.notes.registered.lock().unwrap() = Some("nobody".into());
    let control = retry(|| Connection::rtsp(setup.address));
    let mut phone = Phone::with_control(setup.address, control);
    assert_eq!(phone.setup(None, true).status, 401);
    let first = pairing::client::Client::new([0x66; 32]).first_message();
    let octets = "application/octet-stream";
    let reply = phone.control.post("POST", "/pair-verify", octets, first);
    // An answer without a key, and the client goes on with the PIN on this connection.
    assert_eq!((reply.status, reply.body.len()), (200, 0));
    assert_eq!(phone.control.request("POST", "/pair-pin-start").status, 200);
    assert_eq!(phone.setup(None, true).status, 401);
}

/// A client that found us through a Bluetooth beacon knows nothing else, and sends no `CSeq`.
#[test]
fn after_a_beacon() {
    let setup = open(true);
    let mut control = Connection::open(setup.address);
    control.raw(b"GET /info?txtAirPlay?txtRAOP RTSP/1.0\r\n\r\n");
    let info = control.reply().unwrap().plist();
    for key in [
        "txtAirPlay",
        "txtRAOP",
        "deviceID",
        "pk",
        "features",
        "name",
    ] {
        assert!(info.contains_key(key), "{key}");
    }
    assert!(!info.contains_key("displays"));
}

/// The protocol of a request says what it is, not its connection: an iPhone sends RTSP requests
/// on its connections for videos.
#[test]
fn rtsp_on_a_connection_for_videos() {
    let setup = open(true);
    let mut app = Connection::open(setup.address);
    for (request, body) in [("GET /info", true), ("POST /feedback", false)] {
        app.raw(format!("{request} RTSP/1.0\r\nX-Apple-Session-ID: s1\r\n\r\n").as_bytes());
        let reply = app.reply().unwrap();
        assert_eq!((reply.status, !reply.body.is_empty()), (200, body));
    }
    app.raw(b"OPTIONS * RTSP/1.0\r\nX-Apple-Session-ID: s1\r\n\r\n");
    assert!(app.reply().unwrap().header("Public").is_some());
}

/// Garbage on every socket. The server must still work afterwards.
#[test]
fn garbage() {
    let setup = open(true);
    for data in [
        &b"\0\x01\x02\xff\r\n\r\n"[..],
        b"GET\r\n\r\n",
        b"GET /info RTSP/1.0\r\nContent-Length: 99999999999\r\n\r\n",
        b"GET /info RTSP/1.0\r\nContent-Length: -1\r\n\r\n",
        &[b'A'; 200_000],
    ] {
        let mut connection = Connection::open(setup.address);
        connection.try_raw(data);
        assert!(connection.is_closed(), "{:?}", data.get(..20));
    }
    let mut phone = Phone::connect(setup.address, Pairing::None, true);
    let speaker = phone.start_audio(8);
    for len in [0, 1, 3, 11, 12, 13, 27, 28, 500, 8000] {
        for first in [0x80, 0x90, 0xff] {
            let mut data = vec![0xd4; len];
            data.iter_mut().take(1).for_each(|b| *b = first);
            speaker.raw(&data);
        }
    }
    speaker.sync(0, uptime());
    std::thread::sleep(Duration::from_millis(50));
    speaker.packet(1, 480, &[5; 40]);
    setup.notes.wait("sound", |n| {
        matches!(n, Note::Sound(data, ..) if data[0] == 5).then_some(())
    });
    let mut screen = phone.start_mirror();
    screen.raw(&[0xff; 128]);
    assert!(phone.control.is_closed());
}

struct Nowhere;

impl Link for Nowhere {
    fn send(&self, _: &[u8]) -> io::Result<()> {
        Ok(())
    }
    fn close(&self) {}
}

fn any_value() -> impl Strategy<Value = plist::Value> {
    let leaf = prop_oneof![
        any::<u64>().prop_map(plist::Value::from),
        any::<bool>().prop_map(plist::Value::from),
        any::<f64>().prop_map(plist::Value::Real),
        proptest::collection::vec(any::<u8>(), 0..80).prop_map(plist::Value::Data),
        prop_oneof![
            Just(MASTER),
            Just("u-1"),
            Just("https://example.invalid/x"),
            Just("playlistRemove"),
            Just("unhandledURLResponse"),
            Just("pin"),
            Just("")
        ]
        .prop_map(plist::Value::from),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        let key = prop_oneof![
            Just("uuid"),
            Just("Content-Location"),
            Just("Start-Position-Seconds"),
            Just("type"),
            Just("params"),
            Just("item"),
            Just("FCUP_Response_URL"),
            Just("FCUP_Response_Data"),
            Just("FCUP_Response_StatusCode"),
            Just("streams"),
            Just("eiv"),
            Just("ekey"),
            Just("method"),
            Just("user"),
            Just("pk"),
            Just("proof"),
            Just("qualifier")
        ];
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..4).prop_map(plist::Value::Array),
            proptest::collection::vec((key, inner), 0..6).prop_map(|items| {
                let items = items.into_iter().map(|(k, v)| (k.to_owned(), v));
                plist::Value::Dictionary(items.collect())
            }),
        ]
    })
}

fn any_request() -> impl Strategy<Value = (bool, Request)> {
    let method = prop_oneof![
        Just("GET"),
        Just("POST"),
        Just("PUT"),
        Just("SETUP"),
        Just("TEARDOWN"),
        Just("FLUSH"),
        Just("RECORD"),
        Just("SET_PARAMETER"),
        Just("GET_PARAMETER")
    ];
    let target = prop_oneof![
        Just("/info"),
        Just("/play"),
        Just("/action"),
        Just("/stop"),
        Just("/reverse"),
        Just("/playback-info"),
        Just("/scrub?position=1e999"),
        Just("/rate?value="),
        Just("/pair-setup"),
        Just("/pair-verify"),
        Just("/pair-setup-pin"),
        Just("/pair-pin-start"),
        Just("/fp-setup"),
        Just("*")
    ];
    let kind = prop_oneof![
        Just(BINARY),
        Just("text/parameters"),
        Just("application/x-dmap-tagged"),
        Just("image/png")
    ];
    let body = prop_oneof![
        any_value().prop_map(|v| match v {
            plist::Value::Dictionary(d) => to_binary(d),
            other => to_binary(dictionary([("params", other)])),
        }),
        proptest::collection::vec(any::<u8>(), 0..200),
        Just(b"volume: -1e400\r\nprogress: 1/2\r\n".to_vec()),
    ];
    (any::<bool>(), method, target, kind, body).prop_map(|(rtsp, method, target, kind, body)| {
        let request = if rtsp {
            Request::new(method, target, Protocol::Rtsp).with_header("CSeq", "1")
        } else {
            Request::new(method, target, Protocol::Http).with_header("X-Apple-Session-ID", "S")
        };
        (
            rtsp,
            request.with_header("Content-Type", kind).with_body(body),
        )
    })
}

proptest! {
    /// #545: no sequence of requests can cause a panic.
    #[test]
    fn any_requests_are_safe(
        requests in proptest::collection::vec(any_request(), 1..25),
        with_pin in any::<bool>(),
    ) {
        let auth = if with_pin { Auth::Pin(None) } else { Auth::Open };
        let notes = Arc::new(Notes::default());
        let player = Arc::new(Recorder(Arc::clone(&notes)));
        let host = Arc::new(Recorder(notes));
        let mut session = Session::new(config(true, auth), 7300, player, host);
        let address = "127.0.0.1:9".parse().unwrap();
        let connect = |session: &mut Session| {
            session.connect(Arc::new(Nowhere), address, address).unwrap()
        };
        let mut ids = [connect(&mut session), connect(&mut session)];
        for (rtsp, request) in requests {
            // Through the parser, as if it had arrived from the network.
            let mut buffer = Buffer::default();
            buffer.push(&request.encode());
            let request = buffer.next_request().unwrap().unwrap();
            let id = &mut ids[usize::from(rtsp)];
            let response = session.handle(*id, &request);
            if response.is_none_or(|r| r.disconnect) {
                session.disconnect(*id);
                *id = connect(&mut session);
            }
        }
        session.close_all();
    }
}

/// The player knows how many connections there are, without its own, and a video ends soon if its
/// client vanishes.
#[test]
fn clients_are_counted() {
    let setup = open(true);
    let count = |wanted: usize| {
        let start = Instant::now();
        loop {
            let list = setup.notes.list.lock().unwrap();
            let last = list.iter().rev().find_map(|n| match n {
                Note::Clients(count) => Some(*count),
                _ => None,
            });
            drop(list);
            if last == Some(wanted) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{last:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let control = Connection::rtsp(setup.address);
    count(1);
    let mut app = VideoApp::connect(setup.address, "S-1");
    count(3);
    app.play("v", "http://127.0.0.1/v.m3u8", 0.0);
    let (id, ..) = played(&setup);
    drop(app);
    count(1);
    drop(control);
    count(0);
    let start = Instant::now();
    setup
        .notes
        .wait("stop", |n| (*n == Note::Stop(id)).then_some(()));
    let after = start.elapsed();
    assert!(
        after > Duration::from_secs(1) && after < Duration::from_secs(3),
        "{after:?}"
    );
}

/// The client changes to another video, and wants another position before it has sent the
/// playlists: that is for the new video, and the old one goes on untouched until then.
#[test]
fn a_seek_before_the_playlists() {
    let setup = open(true);
    let mut app = video_app(&setup, "S-1");
    app.play("old", "https://example.invalid/1.mp4", 0.0);
    played(&setup);
    setup.notes.clear();
    let touched = |n: &Note| matches!(n, Note::Seek(_) | Note::Rate(_) | Note::Stop(_));
    app.play("new", MASTER, 0.0);
    app.control.request("POST", "/rate?value=1.000000");
    app.control.request("POST", "/scrub?position=20.000000");
    assert!(app.playback_info().is_none());
    app.serve_playlists(2);
    assert_eq!(played(&setup).2, 20.0);
    assert!(!setup.notes.has(touched));

    // It can also be paused. And going back to an earlier position is remembered.
    app.play("other", MASTER, 30.0);
    app.control.request("POST", "/rate?value=0.000000");
    setup.notes.clear();
    app.serve_playlists(2);
    assert_eq!(played(&setup).2, 30.0);
    setup
        .notes
        .wait("pause", |n| (*n == Note::Rate(0.0)).then_some(()));
    *setup.notes.state.lock().unwrap() = playing(12.0);
    app.remove("other");
    setup.notes.clear();
    app.play("other", MASTER, 30.0);
    assert_eq!(played(&setup).2, 12.0);
}

/// Late requests about a video that was stopped do nothing.
#[test]
fn requests_after_the_stop() {
    let setup = open(true);
    let mut app = video_app(&setup, "S-1");
    app.play("main", "https://example.invalid/1.mp4", 0.0);
    played(&setup);
    app.control.request("POST", "/stop");
    setup.notes.clear();
    for target in ["/rate?value=1.0", "/scrub?position=5.0"] {
        assert_eq!(app.control.request("POST", target).status, 200);
    }
    assert!(app.playback_info().is_none());
    assert!(!setup.notes.has(|_| true));
}

/// Whether the connection is closed between 3 and 6 seconds from now.
fn closes_after_the_video(control: &mut Connection) {
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(control.request("POST", "/feedback").status, 200);
    let start = Instant::now();
    while !control.is_closed_now() {
        assert!(start.elapsed() < Duration::from_secs(3), "still open");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn stays_open(control: &mut Connection) {
    for _ in 0..6 {
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(control.request("POST", "/feedback").status, 200);
    }
}

/// An iPhone that stops a video stays connected, and opens a stream of sound 2 s later.
#[test]
fn sound_that_is_left_after_a_video() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    let mut app = video_app(&setup, "S-1");
    app.play("v", "https://example.invalid/1.mp4", 0.0);
    played(&setup);
    app.control.request("POST", "/stop");
    drop(app);
    let _speaker = phone.start_audio(2);
    closes_after_the_video(&mut phone.control);
    // Only once: then there can be music.
    let mut phone = Phone::with_control(setup.address, retry(|| Connection::rtsp(setup.address)));
    assert_eq!(phone.setup(None, false).status, 200);
    let _speaker = phone.start_audio(2);
    stays_open(&mut phone.control);
}

/// The same if the app disappears without stopping its video, or removes it from its list.
#[test]
fn sound_that_is_left_after_an_app() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    let mut app = video_app(&setup, "S-1");
    app.play("v", "https://example.invalid/1.mp4", 0.0);
    let (id, ..) = played(&setup);
    let _speaker = phone.start_audio(2);
    drop(app);
    closes_after_the_video(&mut phone.control);
    assert!(setup.notes.has(|n| *n == Note::Stop(id)));
}

#[test]
fn an_advertisement_is_not_the_end() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    let mut app = video_app(&setup, "S-1");
    app.play("ad", "https://example.invalid/ad.mp4", 0.0);
    played(&setup);
    app.control.request("POST", "/stop");
    drop(app);
    std::thread::sleep(Duration::from_secs(2));
    let mut app = video_app(&setup, "S-2");
    // Its playlists do not arrive for some time.
    app.play("v", MASTER, 0.0);
    stays_open(&mut phone.control);
}

/// An advertisement that plays to its end. The client waits until it is told, and with the
/// connections that it has it goes on to its video.
#[test]
fn the_client_knows_when_a_video_has_ended() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    let mut app = video_app(&setup, "S-1");
    app.play("ad", MASTER, 0.0);
    app.serve_playlists(2);
    let (ad, ..) = played(&setup);
    *setup.notes.state.lock().unwrap() = VideoState::Ended(15.0);
    let mut told = Vec::new();
    for _ in 0..6 {
        let event = app.event();
        let text = |key: &str| event.get(key).and_then(plist::Value::as_string);
        assert_eq!(text("category"), Some("video"));
        let name = text("type").or(text("state")).unwrap().to_owned();
        assert_eq!(text("reason"), (told.len() == 2).then_some("ended"));
        told.push(name);
    }
    let expected = [
        "loading",
        "itemPlayedToEnd",
        "stopped",
        "itemRemoved",
        "currentItemChanged",
        "stopped",
    ];
    assert_eq!(told, expected);
    let info = app.playback_info().unwrap();
    assert_eq!(info["position"].as_real(), Some(15.0));
    assert_eq!(info["duration"].as_real(), Some(15.0));
    assert!(setup.notes.has(|n| *n == Note::Stop(ad)));
    // Nothing of the old video begins again.
    setup.notes.clear();
    app.control.request("POST", "/rate?value=1.0");
    app.control.request("POST", "/scrub?position=5.0");
    assert!(!setup.notes.has(|_| true));

    assert_eq!(app.remove("ad").status, 200);
    *setup.notes.state.lock().unwrap() = playing(1.0);
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(phone.control.request("POST", "/feedback").status, 200);
    app.play("main", MASTER, 7.0);
    app.serve_playlists(2);
    assert_eq!(played(&setup).2, 7.0);
    assert_eq!(
        app.playback_info().unwrap()["position"].as_real(),
        Some(1.0)
    );
}

fn state_of(event: &plist::Dictionary) -> &str {
    event["state"].as_string().unwrap()
}

/// What an iPhone sends when the user moves a video that plays: pause, position, pause. The
/// video goes on by itself, and the phone is told, so that nobody has to press the button.
#[test]
fn a_video_goes_on_after_a_movement() {
    let setup = open(true);
    let mut app = video_app(&setup, "S-1");
    app.play("v", "https://example.invalid/1.mp4", 0.0);
    played(&setup);
    *setup.notes.state.lock().unwrap() = playing(10.0);
    assert_eq!(state_of(&app.event()), "playing");

    let last_rate = |setup: &Setup| {
        setup.notes.wait("rate", |n| match n {
            Note::Rate(rate) => Some(*rate),
            _ => None,
        })
    };
    app.control.request("POST", "/rate?value=0.000000");
    assert_eq!(last_rate(&setup), 0.0);
    std::thread::sleep(Duration::from_millis(300));
    setup.notes.clear();
    app.control.request("POST", "/scrub?position=300.0");
    assert!(setup.notes.has(|n| *n == Note::Seek(300.0)));
    assert_eq!(last_rate(&setup), 1.0);
    setup.notes.clear();
    app.control.request("POST", "/rate?value=0.000000");
    assert!(!setup.notes.has(|n| matches!(n, Note::Rate(_))));
    assert_eq!(state_of(&app.event()), "loading");
    let event = app.event();
    assert_eq!(state_of(&event), "playing");
    // Again after the second pause, which changed the button of the phone.
    assert_eq!(state_of(&app.event()), "loading");
    assert_eq!(state_of(&app.event()), "playing");
    let params = event["params"].as_dictionary().unwrap();
    assert_eq!(params["position"].as_real(), Some(300.0));
    assert_eq!(params["duration"].as_real(), Some(600.0));

    // A pause of the user is still a pause, also when the video is moved later.
    std::thread::sleep(Duration::from_secs(1));
    app.control.request("POST", "/rate?value=0.000000");
    assert_eq!(last_rate(&setup), 0.0);
    assert_eq!(state_of(&app.event()), "paused");
    // From time to time it is told again.
    let start = Instant::now();
    assert_eq!(state_of(&app.event()), "paused");
    assert!(start.elapsed() > Duration::from_secs(1));
    setup.notes.clear();
    app.control.request("POST", "/scrub?position=100.0");
    assert!(setup.notes.has(|n| *n == Note::Seek(100.0)));
    assert!(!setup.notes.has(|n| matches!(n, Note::Rate(_))));
    app.control.request("POST", "/rate?value=1.000000");
    assert_eq!(last_rate(&setup), 1.0);
    assert_eq!(state_of(&app.event()), "playing");
}

/// Nothing else is played: in the end the phone is disconnected, and its sound is free.
#[test]
fn after_the_last_video_the_phone_is_disconnected() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    let mut app = video_app(&setup, "S-1");
    app.play("v", "https://example.invalid/1.mp4", 0.0);
    played(&setup);
    let _speaker = phone.start_audio(2);
    *setup.notes.state.lock().unwrap() = VideoState::Ended(15.0);
    let start = Instant::now();
    while !phone.control.is_closed_now() {
        assert!(start.elapsed() < Duration::from_secs(18), "still open");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(start.elapsed() > Duration::from_secs(13));
}

/// `playlistInsert`: at once without a video, and otherwise after the current one.
#[test]
fn videos_in_a_queue() {
    let setup = open(true);
    let mut app = video_app(&setup, "S-1");
    let url = |n| format!("https://example.invalid/{n}.mp4");
    assert_eq!(app.insert("1", &url(1)).status, 200);
    assert_eq!(played(&setup).1, url(1));
    *setup.notes.state.lock().unwrap() = playing(1.0);
    setup.notes.clear();
    assert_eq!(app.insert("2", &url(2)).status, 200);
    std::thread::sleep(Duration::from_millis(600));
    assert!(!setup.notes.has(|n| matches!(n, Note::Play(..))));
    assert_eq!(app.remove("1").status, 200);
    assert_eq!(played(&setup).1, url(2));
    assert_eq!(app.insert("3", "ftp://x/y").status, 200);
    assert_eq!(app.control.request("POST", "/stop").status, 200);
    assert_eq!(app.insert("4", "ftp://x/y").status, 400);
}

/// A playlist that the client could not get the first time.
#[test]
fn a_playlist_is_asked_for_again() {
    let setup = open(true);
    let mut app = video_app(&setup, "S-1");
    let all = std::mem::take(&mut app.playlists);
    app.play("v", MASTER, 0.0);
    app.serve_playlist();
    app.playlists = all;
    app.serve_playlists(2);
    played(&setup);
}

#[test]
fn music_without_a_video_stays() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, false);
    // It looked for a video receiver, but did not send any.
    let mut app = video_app(&setup, "S-1");
    app.control.request("POST", "/stop");
    drop(app);
    let speaker = phone.start_audio(2);
    stays_open(&mut phone.control);
    drop(speaker);
}

/// The mirror stays, before and after a video from the same phone.
#[test]
fn a_mirror_stays_after_a_video() {
    let setup = open(true);
    let mut phone = Phone::connect(setup.address, Pairing::None, true);
    let screen = phone.start_mirror();
    let mut app = video_app(&setup, "S-1");
    app.play("v", "https://example.invalid/1.mp4", 0.0);
    played(&setup);
    // The picture has ended, and the phone has not started it again yet.
    phone.teardown(&[110]);
    drop(screen);
    app.control.request("POST", "/stop");
    drop(app);
    let _speaker = phone.start_audio(8);
    stays_open(&mut phone.control);
}
