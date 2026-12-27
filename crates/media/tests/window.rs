//! The window that stays between videos, on a real X server. They are ignored normally, because
//! they need one that nobody is looking at:
//!
//! `DISPLAY=:9 cargo test -p uxplay-media --test window -- --ignored --test-threads=1`

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

// The other test uses the rest.
#[allow(dead_code)]
mod common;

use common::{Film, Setup, Web, film, start, wait, web_film};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use uxplay_media::Event;
use uxplay_testclient::{Connection, Phone, Screen, VideoApp, uptime};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, ImageFormat,
};
use x11rb::rust_connection::RustConnection;

fn web() -> &'static Web {
    static WEB: OnceLock<Web> = OnceLock::new();
    WEB.get_or_init(|| web_film(16))
}

fn white() -> &'static Film {
    static FILM: OnceLock<Film> = OnceLock::new();
    FILM.get_or_init(|| film(320, 180, 300, 10))
}

struct Desk {
    setup: Setup,
    x: RustConnection,
    root: u32,
    title: String,
}

fn desk() -> Desk {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let title = format!("Prueba {}", NEXT.fetch_add(1, Ordering::Relaxed));
    let setup = start(|options| {
        options.title.clone_from(&title);
        options.video_sink = Some("xvimagesink".into());
        options.fullscreen = true;
        options.sync_mirror = false;
    });
    let (x, screen) = x11rb::connect(None).unwrap();
    let root = x.setup().roots[screen].root;
    Desk {
        setup,
        x,
        root,
        title,
    }
}

impl Desk {
    fn window(&self) -> Option<u32> {
        let tree = self.x.query_tree(self.root).unwrap().reply().unwrap();
        tree.children.into_iter().find(|window| {
            let name = AtomEnum::WM_NAME;
            let request = self
                .x
                .get_property(false, *window, name, AtomEnum::STRING, 0, 100);
            let property = request.unwrap().reply();
            property.is_ok_and(|p| p.value == self.title.as_bytes())
        })
    }

    /// Brightness (0 to 255) in the middle of the window.
    fn brightness(&self) -> Option<u8> {
        let window = self.window()?;
        let size = self.x.get_geometry(window).unwrap().reply().ok()?;
        let (x, y) = (size.width as i16 / 2, size.height as i16 / 2);
        let format = ImageFormat::Z_PIXMAP;
        let image = self.x.get_image(format, window, x, y, 1, 1, !0).unwrap();
        image.reply().ok().map(|image| image.data[1])
    }

    fn wait_for_window(&self) {
        wait("the window", || self.window().is_some());
    }

    /// Waits until the window is closed, and checks how many milliseconds that took.
    fn closes_after(&self, start: Instant, range: std::ops::Range<u64>) {
        wait("the end of the window", || self.window().is_none());
        let after = start.elapsed();
        println!("closed after {after:?}");
        let range = Duration::from_millis(range.start)..Duration::from_millis(range.end);
        assert!(range.contains(&after), "{after:?}");
    }

    /// Checks that the window is there all the time.
    fn stays(&self, time: Duration) {
        let start = Instant::now();
        while start.elapsed() < time {
            assert!(self.window().is_some(), "after {:?}", start.elapsed());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn control(&self) -> Connection {
        let mut control = Connection::rtsp(self.setup.address);
        assert_eq!(control.request("GET", "/info").status, 200);
        control
    }

    fn app(&self) -> VideoApp {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let session = format!("s{}", NEXT.fetch_add(1, Ordering::Relaxed));
        VideoApp::connect(self.setup.address, &session)
    }

    /// A video that is playing.
    fn video(&self) -> VideoApp {
        let mut app = self.app();
        app.play("v", &web().url("/list.m3u8"), 0.0);
        moves(&mut app);
        self.wait_for_window();
        app
    }

    fn mirror(&self) -> (Phone, Screen) {
        let mut phone = Phone::connect_again(self.setup.address, true);
        let mut screen = phone.start_mirror();
        frames(&mut screen, 0..10);
        (phone, screen)
    }

    fn is_white(&self) -> bool {
        self.brightness().is_some_and(|b| b > 200)
    }
}

fn moves(app: &mut VideoApp) {
    wait("the video", || {
        app.playback_info()
            .is_some_and(|info| info["position"].as_real().unwrap() > 0.3)
    });
}

fn stop(app: &mut VideoApp) {
    assert_eq!(app.control.request("POST", "/stop").status, 200);
}

fn frames(screen: &mut Screen, range: std::ops::Range<usize>) {
    let film = white();
    for frame in range {
        if frame % 10 == 0 {
            screen.parameters(&film.sps, &film.pps, uptime());
        }
        screen.frame(&film.units(frame), uptime());
        std::thread::sleep(Duration::from_millis(16));
    }
}

#[test]
#[ignore = "needs an X server"]
fn stopped_with_the_control_connection() {
    let desk = desk();
    let _control = desk.control();
    let mut app = desk.video();
    let start = Instant::now();
    stop(&mut app);
    // Late requests do not make it stay.
    app.control.request("POST", "/rate?value=1.0");
    app.control.request("POST", "/scrub?position=5.0");
    drop(app);
    desk.closes_after(start, 2400..3200);
    std::thread::sleep(Duration::from_secs(1));
    assert!(desk.window().is_none());
}

#[test]
#[ignore = "needs an X server"]
fn stopped_and_disconnected() {
    let desk = desk();
    let control = desk.control();
    let mut app = desk.video();
    let start = Instant::now();
    stop(&mut app);
    drop((app, control));
    desk.closes_after(start, 250..1000);
}

#[test]
#[ignore = "needs an X server"]
fn vanished() {
    let desk = desk();
    let control = desk.control();
    let app = desk.video();
    let start = Instant::now();
    drop((app, control));
    desk.closes_after(start, 1400..2400);
}

#[test]
#[ignore = "needs an X server"]
fn stopped_with_all_connections() {
    let desk = desk();
    let _control = desk.control();
    let mut app = desk.video();
    let start = Instant::now();
    stop(&mut app);
    desk.closes_after(start, 7900..8800);
}

/// An advertisement, a new connection, and a video that needs 10 s to load.
#[test]
#[ignore = "needs an X server"]
fn it_stays_between_videos() {
    let desk = desk();
    let _control = desk.control();
    let mut app = desk.video();
    stop(&mut app);
    drop(app);
    desk.stays(Duration::from_millis(1500));
    let mut app = desk.app();
    let slow = web_film(4);
    let pause = Duration::from_secs(10);
    let mut breaks = slow.breaks.lock().unwrap();
    breaks.insert("/list.m3u8".into(), pause);
    drop(breaks);
    app.play("v", &slow.url("/list.m3u8"), 0.0);
    desk.stays(Duration::from_secs(11));
    moves(&mut app);
    desk.stays(Duration::from_secs(1));
}

/// The user closes the window: everything ends, and the next client is welcome.
#[test]
#[ignore = "needs an X server"]
fn closed_by_the_user() {
    let desk = desk();
    for round in 0..4 {
        let with_video = round % 2 == 0;
        let mut app = with_video.then(|| desk.video());
        let mut phone = (!with_video).then(|| desk.mirror());
        desk.wait_for_window();
        let atom = |name: &str| {
            let request = desk.x.intern_atom(false, name.as_bytes()).unwrap();
            request.reply().unwrap().atom
        };
        let window = desk.window().unwrap();
        let data = [atom("WM_DELETE_WINDOW"), 0, 0, 0, 0];
        let message = ClientMessageEvent::new(32, window, atom("WM_PROTOCOLS"), data);
        let nobody = EventMask::NO_EVENT;
        desk.x.send_event(false, window, nobody, message).unwrap();
        desk.x.flush().unwrap();
        desk.closes_after(Instant::now(), 0..1000);
        wait("the notice", || {
            let events = desk.setup.events.lock().unwrap();
            events.iter().filter(|e| **e == Event::WindowClosed).count() == round + 1
        });
        desk.setup.close_clients();
        if let Some(app) = &mut app {
            assert!(app.control.is_closed());
        }
        if let Some((phone, _)) = &mut phone {
            assert!(phone.control.is_closed());
        }
    }
    let events = desk.setup.events.lock().unwrap();
    assert_eq!(
        events.iter().filter(|e| **e == Event::WindowClosed).count(),
        4
    );
}

/// The mirror survives a video that cannot be played, a video replaces it, and it comes back,
/// always in the same window.
#[test]
#[ignore = "needs an X server"]
fn mirror_video_mirror() {
    let desk = desk();
    let (phone, mut screen) = desk.mirror();
    wait("the mirror", || desk.is_white());
    let window = desk.window();
    let mut app = desk.app();
    app.play("bad", &web().url("/missing.m3u8"), 0.0);
    // The phone sends nothing: its last picture must stay.
    for _ in 0..50 {
        assert!(desk.is_white());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(app.playback_info().is_none() && app.control.is_closed());
    frames(&mut screen, 10..20);
    let mut app = desk.video();
    wait("the video", || !desk.is_white());
    assert_eq!(desk.window(), window);
    drop((phone, screen));
    stop(&mut app);
    let (_phone, _screen) = desk.mirror();
    wait("the mirror", || desk.is_white());
    assert_eq!(desk.window(), window);
}

/// The mirror ends while a video is loading. The time limits of that moment must not end the
/// video later.
#[test]
#[ignore = "needs an X server"]
fn long_video_after_a_mirror() {
    let desk = desk();
    let (mut phone, screen) = desk.mirror();
    let mut app = desk.app();
    app.play("v", &web().url("/list.m3u8"), 0.0);
    phone.teardown(&[110]);
    drop(screen);
    moves(&mut app);
    desk.stays(Duration::from_secs(28));
    assert!(app.playback_info().is_some());
}
