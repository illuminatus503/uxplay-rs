//! End to end: a simulated phone, the server and real GStreamer pipelines. Needs the encoders
//! x264enc and avenc_aac, and hlssink2.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Film, Setup, Web, film, music, start, wait, wait_up_to, web_film};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use uxplay_media::Event;
use uxplay_testclient::{MASTER, Phone, Screen, VideoApp, uptime};

/// The encoded films are reused, to save time.
fn portrait() -> &'static Film {
    static FILM: OnceLock<Film> = OnceLock::new();
    FILM.get_or_init(|| film(180, 320, 60, 1000))
}

fn landscape() -> &'static Film {
    static FILM: OnceLock<Film> = OnceLock::new();
    FILM.get_or_init(|| film(320, 180, 60, 1000))
}

fn web() -> &'static Web {
    static WEB: OnceLock<Web> = OnceLock::new();
    WEB.get_or_init(|| web_film(4))
}

/// Sends frames at some 60 per second.
fn send(screen: &mut Screen, film: &Film, range: std::ops::Range<usize>) {
    if range.start == 0 {
        let now = uptime();
        screen.parameters(&film.sps, &film.pps, now);
        screen.frame(&film.units(0), now);
    }
    for frame in range.skip_while(|f| *f == 0) {
        std::thread::sleep(Duration::from_millis(16));
        screen.frame(&film.units(frame), uptime());
    }
}

fn mirror(setup: &Setup) -> (Phone, Screen) {
    let mut phone = Phone::connect_again(setup.address, true);
    let screen = phone.start_mirror();
    (phone, screen)
}

/// Every frame is shown, soon, and a rotation does not rebuild anything.
#[test]
fn mirror_and_rotation() {
    let setup = start(|_| {});
    let (mut phone, mut screen) = mirror(&setup);
    send(&mut screen, portrait(), 0..60);
    send(&mut screen, landscape(), 0..60);
    wait("120 pictures", || setup.pictures().len() >= 120);
    let pictures = setup.pictures();
    assert_eq!(pictures.len(), 120);
    assert!(pictures[..60].iter().all(|p| p.size == (180, 320)));
    assert!(pictures[60..].iter().all(|p| p.size == (320, 180)));
    assert!(pictures.iter().all(|p| p.sink == pictures[0].sink));
    assert!(pictures.iter().all(|p| p.level > 200));
    phone.teardown(&[]);
    wait("the end", || {
        *setup.events.lock().unwrap() == [Event::Showing(true), Event::Showing(false)]
    });
}

/// How long a frame takes from the phone to the screen, without -vsync.
#[test]
fn mirror_delay() {
    let setup = start(|o| o.sync_mirror = false);
    let (_phone, mut screen) = mirror(&setup);
    let film = landscape();
    send(&mut screen, film, 0..20);
    wait("20 pictures", || setup.pictures().len() == 20);
    let mut worst = Duration::ZERO;
    for frame in 20..60 {
        let sent = Instant::now();
        screen.frame(&film.units(frame), uptime());
        wait("a picture", || setup.pictures().len() == frame + 1);
        worst = worst.max(setup.pictures()[frame].at - sent);
    }
    println!("worst delay: {worst:?}");
    assert!(worst < Duration::from_millis(500), "{worst:?}");
}

/// Sound and picture with the same time are played at the same time.
#[test]
fn music_and_synchronisation() {
    let setup = start(|o| o.sync_music = true);
    let (mut phone, mut screen) = mirror(&setup);
    let speaker = phone.start_audio(2);
    let packets = music(250);
    let film = landscape();
    screen.parameters(&film.sps, &film.pps, uptime());
    screen.frame(&film.units(0), uptime());
    // Both begin 0.6 s from now.
    let start = uptime() + 600_000_000;
    speaker.sync(0, start);
    for (n, packet) in packets.iter().enumerate() {
        speaker.packet(n as u16, n as u32 * 352, packet);
        if n % 8 == 0 {
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    setup.clear();
    let expected = Instant::now() + Duration::from_nanos(start.saturating_sub(uptime()));
    for frame in 1..30 {
        screen.frame(&film.units(frame), start + frame as u64 * 33_000_000);
    }
    wait("the sound", || setup.sounds().len() >= 200);
    wait("the picture", || setup.pictures().len() >= 29);
    let sounds = setup.sounds();
    let loud = sounds.iter().find(|s| s.level > 1000).expect("a tone").at;
    // The first of the 29 frames after the one that was sent at the beginning.
    let pictures = setup.pictures();
    let picture = pictures[pictures.len() - 29].at - Duration::from_millis(33);
    let difference = |a: Instant, b: Instant| a.max(b) - a.min(b);
    println!(
        "sound/picture: {:?}, sound/wanted: {:?}",
        difference(loud, picture),
        difference(loud, expected)
    );
    assert!(difference(loud, picture) < Duration::from_millis(120));
    assert!(difference(loud, expected) < Duration::from_millis(300));
}

/// AAC-ELD, the format of the sound of a mirrored iPhone.
#[test]
fn sound_of_a_mirror() {
    let setup = start(|_| {});
    let (mut phone, _screen) = mirror(&setup);
    let speaker = phone.start_audio(8);
    let mut data: &[u8] = include_bytes!("data/tone.eld");
    let mut packets = Vec::new();
    while let [a, b, rest @ ..] = data {
        let (packet, rest) = rest.split_at(usize::from(*a) << 8 | usize::from(*b));
        packets.push(packet);
        data = rest;
    }
    speaker.sync(0, uptime() + 200_000_000);
    for (n, packet) in packets.iter().enumerate() {
        speaker.packet(n as u16, n as u32 * 480, packet);
        std::thread::sleep(Duration::from_millis(5));
    }
    wait("the tone", || {
        setup.sounds().iter().filter(|s| s.level > 2000).count() > 40
    });
}

/// Without synchronisation (`-vsync no`), a bad network is heard once, and not each time.
#[test]
fn sound_through_a_bad_network() {
    let setup = start(|o| o.sync_mirror = false);
    let (mut phone, _screen) = mirror(&setup);
    let speaker = phone.start_audio(8);
    let mut data: &[u8] = include_bytes!("data/tone.eld");
    let mut packets = Vec::new();
    while let [a, b, rest @ ..] = data {
        let (packet, rest) = rest.split_at(usize::from(*a) << 8 | usize::from(*b));
        packets.push(packet);
        data = rest;
    }
    let begin = Instant::now();
    speaker.sync(0, uptime());
    for n in 0..400_u32 {
        let time = Duration::from_secs(1) * (n * 480) / 44_100;
        std::thread::sleep(time.saturating_sub(begin.elapsed()));
        // The network stops for 400 ms, twice.
        if n == 100 || n == 250 {
            std::thread::sleep(Duration::from_millis(400));
        }
        speaker.packet(n as u16, n * 480, packets[n as usize % packets.len()]);
    }
    let heard = |after: Duration| setup.sounds().iter().any(|s| s.at > begin + after);
    wait("the end", || heard(Duration::from_millis(4600)));
    let longest = |from: u64, to: u64| {
        let part = begin + Duration::from_millis(from)..begin + Duration::from_millis(to);
        let sounds = setup.sounds();
        let times = sounds.iter().map(|s| s.at).filter(|at| part.contains(at));
        let times: Vec<Instant> = times.collect();
        let gaps = times.windows(2).map(|w| w[1] - w[0]);
        gaps.max().expect("sound")
    };
    let (first, second) = (longest(1000, 2200), longest(2600, 4400));
    println!("breaks: {first:?}, {second:?}");
    assert!((100..400).contains(&first.as_millis()), "{first:?}");
    assert!(second < Duration::from_millis(90), "{second:?}");
}

/// Music without synchronisation, and a jump to another part of it.
#[test]
fn music_as_it_arrives() {
    let setup = start(|_| {});
    let (mut phone, _screen) = mirror(&setup);
    let speaker = phone.start_audio(2);
    let packets = music(250);
    let play = |from: u16, rtp: u32| {
        setup.clear();
        speaker.sync(rtp, uptime());
        for (n, packet) in packets.iter().enumerate().take(125) {
            speaker.packet(from + n as u16, rtp + n as u32 * 352, packet);
            std::thread::sleep(Duration::from_millis(8));
        }
        let loud = || setup.sounds().iter().filter(|s| s.level > 1000).count();
        wait("the music", || loud() >= 115);
    };
    play(0, 0);
    let reply = phone.control.request("FLUSH", "rtsp://127.0.0.1/1");
    assert_eq!(reply.status, 200);
    play(500, 90_000_000);
}

/// #611: without a sound card, the picture goes on.
#[test]
fn no_sound_card() {
    let setup = start(|o| o.audio_sink = Some("alsasink device=does-not-exist".into()));
    let (mut phone, mut screen) = mirror(&setup);
    let speaker = phone.start_audio(2);
    speaker.sync(0, uptime());
    for (n, packet) in music(20).iter().enumerate() {
        speaker.packet(n as u16, n as u32 * 352, packet);
    }
    send(&mut screen, landscape(), 0..40);
    wait("the pictures", || setup.pictures().len() == 40);
    assert!(!setup.events.lock().unwrap().contains(&Event::MirrorFailed));
}

/// A mirror that cannot be shown ends the session, instead of leaving a phone that believes
/// that it is mirroring.
#[test]
fn broken_video_sink() {
    let setup = start(|o| o.video_sink = Some("filesink location=/does/not/exist".into()));
    let (_phone, mut screen) = mirror(&setup);
    let film = landscape();
    screen.parameters(&film.sps, &film.pps, uptime());
    wait("the error", || {
        setup.events.lock().unwrap().contains(&Event::MirrorFailed)
    });
}

/// The information that the phone sees, once the video plays.
fn position(app: &mut VideoApp) -> Option<f64> {
    app.playback_info()?.get("position")?.as_real()
}

/// Whether the client is told that the video ended or failed: its connection is closed.
fn is_over(app: &mut VideoApp) -> bool {
    app.playback_info().is_none() && app.control.is_closed_now()
}

/// A whole video, with counters that jump at each segment: no picture is lost.
#[test]
fn video_to_the_end() {
    let setup = start(|_| {});
    let mut app = VideoApp::connect(setup.address, "s1");
    assert_eq!(app.play("v1", &web().url("/list.m3u8"), 0.0).status, 200);
    wait("the video", || position(&mut app).is_some_and(|p| p > 0.5));
    let info = app.playback_info().unwrap();
    let duration = info["duration"].as_real().unwrap();
    assert!((7.5..8.5).contains(&duration), "{duration}");
    // Pause and resume.
    assert_eq!(app.control.request("POST", "/rate?value=0").status, 200);
    std::thread::sleep(Duration::from_millis(300));
    let paused = position(&mut app).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!((position(&mut app).unwrap() - paused).abs() < 0.05);
    assert_eq!(app.control.request("POST", "/rate?value=1").status, 200);
    wait("the end", || setup.pictures().len() >= 239);
    let pictures = setup.pictures();
    assert!((239..=241).contains(&pictures.len()), "{}", pictures.len());
    assert!(pictures.iter().all(|p| p.level < 40));
    assert!(setup.sounds().iter().any(|s| s.level > 1000));
}

/// #626: the start position, and a seek that arrives before the video is loaded.
#[test]
fn early_seeks() {
    for by_action in [false, true] {
        let setup = start(|_| {});
        let mut app = VideoApp::connect(setup.address, "s1");
        let from = if by_action { 0.0 } else { 5.0 };
        app.play("v1", &web().url("/list.m3u8"), from);
        if by_action {
            let reply = app.control.request("POST", "/scrub?position=5.0");
            assert_eq!(reply.status, 200);
        }
        let mut first = 0.0;
        wait("the video", || {
            first = position(&mut app).unwrap_or_default();
            first > 0.0
        });
        assert!((4.9..7.0).contains(&first), "{first}");
        wait("movement", || position(&mut app).is_some_and(|p| p > 5.5));
    }
}

/// An iPhone moves the video to where it has just begun: it must not be loaded again.
#[test]
fn repeated_seek() {
    let web = web_film(6);
    let setup = start(|_| {});
    let mut app = VideoApp::connect(setup.address, "s1");
    app.play("v1", &web.url("/list.m3u8"), 5.0);
    wait("the video", || position(&mut app).is_some_and(|p| p > 4.9));
    let loaded = || {
        let requests = web.requests.lock().unwrap();
        requests.iter().filter(|r| *r == "/s2.ts").count()
    };
    assert_eq!(loaded(), 1);
    app.control.request("POST", "/scrub?position=5.018");
    wait("movement", || position(&mut app).is_some_and(|p| p > 5.8));
    assert_eq!(loaded(), 1);
    // A real one.
    app.control.request("POST", "/scrub?position=9.0");
    let mut now = 0.0;
    wait("the other place", || {
        now = position(&mut app).unwrap_or_default();
        now > 9.2
    });
    assert!(now < 11.0, "{now}");
}

/// The way of YouTube: playlists that come through the reversed connection.
#[test]
fn video_with_playlists_from_the_client() {
    let setup = start(|_| {});
    let mut app = VideoApp::connect(setup.address, "s1");
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=320x180,\
                  CODECS=\"avc1.42c00c,mp4a.40.2\"\nmlhls://localhost/media.m3u8\n";
    let list = web().files.lock().unwrap()["/list.m3u8"].clone();
    let list = String::from_utf8(list).unwrap();
    app.playlists.insert(MASTER.into(), master.into());
    app.playlists
        .insert("mlhls://localhost/media.m3u8".into(), list);
    app.play("v1", MASTER, 0.0);
    app.serve_playlists(2);
    setup.wait_for(false);
    wait("movement", || position(&mut app).is_some_and(|p| p > 0.5));
}

/// As an iPhone with YouTube: another video, and a seek before its playlists are here.
#[test]
fn another_video_with_a_seek() {
    let setup = start(|_| {});
    let mut app = VideoApp::connect(setup.address, "s1");
    let list = web().files.lock().unwrap()["/list.m3u8"].clone();
    let list = String::from_utf8(list).unwrap();
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=320x180,\
                  CODECS=\"avc1.42c00c,mp4a.40.2\"\nmlhls://localhost/media.m3u8\n";
    app.playlists.insert(MASTER.into(), master.into());
    app.playlists
        .insert("mlhls://localhost/media.m3u8".into(), list);
    app.play("old", &web().url("/list.m3u8"), 0.0);
    wait("the old video", || {
        position(&mut app).is_some_and(|p| p > 0.5)
    });
    let old = setup.pictures()[0].sink;
    app.play("new", MASTER, 0.0);
    app.control.request("POST", "/rate?value=1.000000");
    app.control.request("POST", "/scrub?position=5.000000");
    let before = setup.pictures().len();
    std::thread::sleep(Duration::from_millis(500));
    let pictures = setup.pictures();
    assert!(pictures.len() > before && pictures.iter().all(|p| p.sink == old));
    app.serve_playlists(2);
    let mut first = 0.0;
    wait("the new video", || {
        first = position(&mut app).unwrap_or_default();
        first > 0.0
    });
    assert!((4.9..7.0).contains(&first), "{first}");
}

/// Nothing comes back after a stop, not even the previous video when the new one was still
/// waiting for its playlists.
#[test]
fn quiet_after_a_stop() {
    let setup = start(|_| {});
    for waiting in [false, true] {
        let mut app = VideoApp::connect(setup.address, "s1");
        app.play("v1", &web().url("/list.m3u8"), 0.0);
        wait("the video", || position(&mut app).is_some_and(|p| p > 0.3));
        if waiting {
            app.play("v2", MASTER, 0.0);
        }
        app.control.request("POST", "/stop");
        std::thread::sleep(Duration::from_millis(300));
        let before = setup.pictures().len();
        for target in ["/rate?value=1.0", "/scrub?position=5.0"] {
            assert_eq!(app.control.request("POST", target).status, 200);
        }
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(setup.pictures().len(), before, "waiting: {waiting}");
        assert!(app.playback_info().is_none());
    }
}

/// The files, or the list of a live video, disappear in the middle: a few attempts, and the
/// client is told.
#[test]
fn files_that_disappear() {
    for live in [false, true] {
        let web = web_film(40);
        if live {
            let mut files = web.files.lock().unwrap();
            let list = files.get_mut("/list.m3u8").unwrap();
            let text = String::from_utf8(list.clone()).unwrap();
            assert!(text.contains("#EXT-X-ENDLIST"));
            *list = text.replace("#EXT-X-ENDLIST", "").into_bytes();
        }
        let setup = start(|_| {});
        let mut app = VideoApp::connect(setup.address, "s1");
        app.play("v1", &web.url("/list.m3u8"), 0.0);
        wait("the video", || position(&mut app).is_some_and(|p| p > 0.5));
        web.files.lock().unwrap().clear();
        web.requests.lock().unwrap().clear();
        if !live {
            app.control.request("POST", "/scrub?position=70.0");
        }
        let start = Instant::now();
        wait_up_to(Duration::from_secs(40), "the end", || is_over(&mut app));
        let after = start.elapsed();
        let count = web.requests.lock().unwrap().len();
        println!("live: {live}, told after {after:?}, {count} requests");
        assert!(count < 50, "{count}");
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(web.requests.lock().unwrap().len(), count);
    }
}

/// What cannot be played is told soon, and the mirror goes on meanwhile.
#[test]
fn bad_addresses() {
    let page = b"<!DOCTYPE html><html><body>Not a video</body></html>".to_vec();
    let empty = b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\n/none.ts\n#EXT-X-ENDLIST\n";
    let files = [("/page.html", page), ("/empty.m3u8", empty.to_vec())];
    let web = Web::start(HashMap::from(files.map(|(k, v)| (k.to_owned(), v))));
    let setup = start(|_| {});
    let (_phone, mut screen) = mirror(&setup);
    let film = film(320, 180, 600, 1000);
    send(&mut screen, &film, 0..5);
    setup.wait_for(true);
    let mirror_sink = setup.pictures()[0].sink;
    let mut frame = 5;
    let closed_port = "http://127.0.0.1:9/video.m3u8".to_owned();
    let addresses = [
        web.url("/page.html"),
        web.url("/missing.m3u8"),
        web.url("/empty.m3u8"),
        closed_port,
        "nonsense".to_owned(),
    ];
    for (n, address) in addresses.iter().enumerate() {
        let mut app = VideoApp::connect(setup.address, &format!("s{n}"));
        let start = Instant::now();
        let reply = app.play("v1", address, 0.0);
        if reply.status == 200 {
            wait_up_to(Duration::from_secs(4), address, || {
                screen.frame(&film.units(frame), uptime());
                frame += 1;
                std::thread::sleep(Duration::from_millis(20));
                is_over(&mut app)
            });
        }
        println!("{address}: told after {:?}", start.elapsed());
    }
    wait("the mirror", || setup.pictures().len() == frame);
    assert!(setup.pictures().iter().all(|p| p.sink == mirror_sink));
}

/// The race that made the C version crash or lose the video: mirror, video and mirror again,
/// with the commands in every order and with no pause between them.
#[test]
fn mirror_video_mirror() {
    let rounds: usize = std::env::var("ROUNDS").map_or(12, |n| n.parse().unwrap());
    let setup = start(|_| {});
    let film = landscape();
    let url = web().url("/list.m3u8");
    let start = Instant::now();
    for round in 0..rounds {
        let (mut phone, mut screen) = mirror(&setup);
        send(&mut screen, film, 0..5);
        if round % 2 == 0 {
            setup.wait_for(true);
        }
        let mut app = VideoApp::connect(setup.address, &format!("s{round}"));
        match round % 4 {
            0 => {
                phone.teardown(&[110]);
                app.play("v", &url, 0.0);
            }
            1 => {
                app.play("v", &url, 0.0);
                phone.teardown(&[110, 96]);
            }
            2 => {
                // The phone just closes its connections, below.
                app.play("v", &url, 0.0);
            }
            _ => {
                phone.teardown(&[]);
                app.play("v", &url, 0.0);
                app.control.request("POST", "/stop");
                app.play("v", &url, 0.0);
            }
        }
        drop((phone, screen));
        setup.wait_for(false);
        // Back to the mirror.
        let (mut phone, mut screen) = if round % 3 == 0 {
            app.control.request("POST", "/stop");
            mirror(&setup)
        } else {
            let mirror = mirror(&setup);
            if round % 3 == 1 {
                app.control.request("POST", "/stop");
            }
            mirror
        };
        send(&mut screen, film, 0..5);
        setup.wait_for(true);
        phone.teardown(&[]);
        assert!(
            setup
                .events
                .lock()
                .unwrap()
                .iter()
                .all(|e| *e != Event::MirrorFailed)
        );
        setup.clear();
    }
    println!("{rounds} rounds in {:?}", start.elapsed());
}

/// A mirror that was hidden by a video comes back with the next key frame, although the phone
/// does not repeat the parameters.
#[test]
fn the_mirror_comes_back() {
    let setup = start(|_| {});
    let (_phone, mut screen) = mirror(&setup);
    let film = film(320, 180, 400, 30);
    send(&mut screen, &film, 0..5);
    setup.wait_for(true);
    let mut app = VideoApp::connect(setup.address, "s1");
    app.play("v1", &web().url("/list.m3u8"), 0.0);
    let mut frame = 5;
    let mut until = |white: bool| {
        let start = Instant::now();
        while setup
            .pictures()
            .last()
            .is_none_or(|p| (p.level > 128) != white)
        {
            assert!(start.elapsed() < Duration::from_secs(5));
            screen.frame(&film.units(frame), uptime());
            frame += 1;
            std::thread::sleep(Duration::from_millis(16));
        }
    };
    until(false);
    app.control.request("POST", "/stop");
    until(true);
}

/// The whole session ends while everything is running.
#[test]
fn stop_at_any_moment() {
    for step in 0..6 {
        let setup = start(|_| {});
        let (_phone, mut screen) = mirror(&setup);
        send(&mut screen, landscape(), 0..2);
        let mut app = VideoApp::connect(setup.address, "s1");
        app.play("v1", &web().url("/list.m3u8"), 3.0);
        std::thread::sleep(Duration::from_millis(60 * step));
        let start = Instant::now();
        drop(setup);
        assert!(start.elapsed() < Duration::from_secs(5), "step {step}");
    }
}

/// Damaged pictures and sounds do not end the mirror: the next good ones are shown and heard.
#[test]
fn damaged_data() {
    let setup = start(|_| {});
    let (mut phone, mut screen) = mirror(&setup);
    let film = film(320, 180, 60, 10);
    send(&mut screen, &film, 0..10);
    setup.wait_for(true);
    let mut seed = 1_u32;
    let mut noise = |len: usize| -> Vec<u8> {
        let mut byte = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        };
        (0..len).map(|_| byte()).collect()
    };
    for round in 0..200 {
        let mut unit = noise(20 + round * 7);
        // Key frames, others, information and parameters.
        unit[0] = [0x65, 0x41, 0x06, 0x67, 0x68][round % 5];
        screen.frame(&[&unit], uptime());
    }
    let speaker = phone.start_audio(8);
    speaker.sync(0, uptime() + 100_000_000);
    for n in 0..100 {
        speaker.packet(n, u32::from(n) * 480, &noise(10 + usize::from(n) * 3));
    }
    setup.clear();
    screen.parameters(&film.sps, &film.pps, uptime());
    for frame in 10..60 {
        screen.frame(&film.units(frame), uptime());
        std::thread::sleep(Duration::from_millis(16));
    }
    wait("good pictures", || {
        let good = setup.pictures().into_iter();
        good.filter(|p| p.size == (320, 180) && p.level > 200)
            .count()
            > 30
    });
    assert!(!setup.events.lock().unwrap().contains(&Event::MirrorFailed));
}

/// The network stops for some seconds: the video waits, goes on, and loses nothing.
#[test]
fn interrupted_download() {
    let web = web_film(4);
    let pause = Duration::from_secs(6);
    web.breaks.lock().unwrap().insert("/s1.ts".into(), pause);
    let setup = start(|_| {});
    let mut app = VideoApp::connect(setup.address, "s1");
    app.play("v1", &web.url("/list.m3u8"), 0.0);
    wait_up_to(Duration::from_secs(30), "the end", || {
        setup.pictures().len() >= 239
    });
    let pictures = setup.pictures();
    let gaps = pictures.windows(2).map(|p| p[1].at - p[0].at);
    let longest = gaps.max().unwrap();
    println!("longest stop: {longest:?}");
    assert!(longest > Duration::from_secs(1), "{longest:?}");
    assert!(longest < pause + Duration::from_secs(1), "{longest:?}");
}
