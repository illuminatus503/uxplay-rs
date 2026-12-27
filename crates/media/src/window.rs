//! The black X11 window that stays between advertisements, videos and mirroring, so that the
//! desktop does not show through.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tracing::{debug, warn};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
    EventMask, PropMode, StackMode, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// How long the window waits for another video after one ends.
pub const AFTER_STOP: Duration = Duration::from_secs(8);
/// How long it waits for a video that was asked for.
pub const WHILE_LOADING: Duration = Duration::from_secs(25);

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        _NET_WM_NAME,
        UTF8_STRING,
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
    }
}

struct Open {
    connection: RustConnection,
    root: u32,
    id: u32,
    atoms: Atoms,
    fullscreen: bool,
    /// When to close it. `None` while it is in use.
    deadline: Option<Instant>,
}

pub struct Window {
    title: String,
    fullscreen: bool,
    /// Whether it waits forever for the next video.
    keep: bool,
    open: Mutex<Option<Open>>,
}

impl Window {
    pub fn new(title: &str, fullscreen: bool, keep: bool) -> Self {
        Self {
            title: title.to_owned(),
            fullscreen,
            keep,
            open: Mutex::new(None),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The window for a sink, which is created if there is none. Called from streaming threads.
    pub fn acquire(&self) -> Option<u32> {
        let mut open = self.lock();
        if open.is_none() {
            match create(&self.title, self.fullscreen) {
                Ok(new) => *open = Some(new),
                Err(error) => warn!("cannot create a window: {error}"),
            }
        }
        let window = open.as_mut()?;
        window.deadline = None;
        Some(window.id)
    }

    pub fn is_open(&self) -> bool {
        self.lock().is_some()
    }

    /// Nothing is shown any more: the window turns black, and closes after a while. Doing this
    /// again does not extend the time.
    pub fn release(&self) {
        if let Some(window) = self.lock().as_mut() {
            if !self.keep {
                let deadline = Instant::now() + AFTER_STOP;
                window.deadline = Some(window.deadline.map_or(deadline, |old| old.min(deadline)));
            }
            let clear = window.connection.clear_area(false, window.id, 0, 0, 0, 0);
            if clear.is_err() || window.connection.flush().is_err() {
                debug!("the X server is gone");
            }
        }
    }

    /// A video was asked for: if the window is waiting, it waits longer.
    pub fn expect_video(&self) {
        if let Some(window) = self.lock().as_mut()
            && window.deadline.is_some()
        {
            window.deadline = Some(Instant::now() + WHILE_LOADING);
        }
    }

    /// Closes the window. Nothing may be using it.
    pub fn close(&self) {
        if let Some(window) = self.lock().take() {
            let _ = window.connection.destroy_window(window.id);
            let _ = window.connection.flush();
        }
    }

    /// Whether the time of a window that is not in use has passed.
    pub fn is_expired(&self) -> bool {
        let open = self.lock();
        let deadline = open.as_ref().and_then(|window| window.deadline);
        deadline.is_some_and(|deadline| Instant::now() > deadline)
    }

    /// Whether the user asked to close the window, or the X server ended.
    pub fn is_closed_by_user(&self) -> bool {
        let open = self.lock();
        let Some(window) = open.as_ref() else {
            return false;
        };
        loop {
            match window.connection.poll_for_event() {
                Ok(Some(Event::ClientMessage(message))) => {
                    let [what, ..] = message.data.as_data32();
                    if message.format == 32 && what == window.atoms.WM_DELETE_WINDOW {
                        return true;
                    }
                }
                Ok(Some(Event::DestroyNotify(_))) | Err(_) => return true,
                Ok(Some(_)) => {}
                Ok(None) => return false,
            }
        }
    }

    pub fn toggle_fullscreen(&self) {
        if let Some(window) = self.lock().as_mut() {
            window.fullscreen = !window.fullscreen;
            let atoms = &window.atoms;
            let data = [
                u32::from(window.fullscreen),
                atoms._NET_WM_STATE_FULLSCREEN,
                0,
                1,
                0,
            ];
            let message = ClientMessageEvent::new(32, window.id, atoms._NET_WM_STATE, data);
            let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
            let _ = window
                .connection
                .send_event(false, window.root, mask, message);
            let _ = window.connection.flush();
        }
    }
}

fn create(title: &str, fullscreen: bool) -> Result<Open, Box<dyn std::error::Error>> {
    let (connection, screen) = x11rb::connect(None)?;
    let atoms = Atoms::new(&connection)?.reply()?;
    let screen = connection
        .setup()
        .roots
        .get(screen)
        .ok_or("the X server has no screen")?;
    let root = screen.root;
    let id = connection.generate_id()?;
    // Covering everything is for the full screen.
    let part = |side: u16| if fullscreen { side } else { side / 3 * 2 };
    let settings = CreateWindowAux::new()
        .background_pixel(screen.black_pixel)
        .border_pixel(screen.black_pixel)
        .event_mask(EventMask::STRUCTURE_NOTIFY);
    connection.create_window(
        x11rb::COPY_FROM_PARENT as u8,
        id,
        root,
        0,
        0,
        part(screen.width_in_pixels),
        part(screen.height_in_pixels),
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &settings,
    )?;
    let replace = PropMode::REPLACE;
    let string = AtomEnum::STRING;
    // The same as for windows of GStreamer, so that the rules of window managers still apply.
    connection.change_property8(
        replace,
        id,
        AtomEnum::WM_CLASS,
        string,
        b"uxplay\0GStreamer\0",
    )?;
    connection.change_property8(replace, id, AtomEnum::WM_NAME, string, title.as_bytes())?;
    connection.change_property8(
        replace,
        id,
        atoms._NET_WM_NAME,
        atoms.UTF8_STRING,
        title.as_bytes(),
    )?;
    let atom = AtomEnum::ATOM;
    connection.change_property32(
        replace,
        id,
        atoms.WM_PROTOCOLS,
        atom,
        &[atoms.WM_DELETE_WINDOW],
    )?;
    if fullscreen {
        let state = [atoms._NET_WM_STATE_FULLSCREEN];
        connection.change_property32(replace, id, atoms._NET_WM_STATE, atom, &state)?;
    }
    connection.configure_window(id, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
    connection.map_window(id)?;
    connection.flush()?;
    // A sink that draws before the window is there would lose its first picture.
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(500) {
        match connection.poll_for_event()? {
            Some(Event::MapNotify(_)) => break,
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    Ok(Open {
        connection,
        root,
        id,
        atoms,
        fullscreen,
        deadline: None,
    })
}
