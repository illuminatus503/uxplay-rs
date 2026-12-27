//! Accepts connections and moves requests and responses between them and the session.

use crate::lock;
use crate::player::{Host, Player};
use crate::session::{Config, ConnId, Link, Session};
use crate::streams::listen;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};
use uxplay_protocol::http::{Buffer, Protocol, Response};

/// A client that does not read our answers is disconnected after this time.
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

struct TcpLink(TcpStream);

impl Link for TcpLink {
    fn send(&self, data: &[u8]) -> io::Result<()> {
        (&self.0).write_all(data)
    }

    fn close(&self) {
        // Fails if it is already closed, which is the intention.
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// A running receiver. Dropping it closes all connections.
pub struct Server {
    port: u16,
    session: Arc<Mutex<Session>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Listens on `port` of each address; with port 0, on any free one, the same for all.
    /// Addresses of a family that the system does not have are skipped.
    pub fn start(
        config: Config,
        addresses: &[IpAddr],
        port: u16,
        player: Arc<dyn Player>,
        host: Arc<dyn Host>,
    ) -> io::Result<Self> {
        let mut listeners: Vec<TcpListener> = Vec::new();
        let mut port = port;
        let mut failure = None;
        for address in addresses {
            match listen(SocketAddr::new(*address, port)) {
                Ok(listener) => {
                    port = listener.local_addr()?.port();
                    listener.set_nonblocking(true)?;
                    listeners.push(listener);
                }
                Err(error) => {
                    if error.kind() == io::ErrorKind::AddrInUse {
                        return Err(error);
                    }
                    debug!("cannot listen on {address}: {error}");
                    failure = Some(error);
                }
            }
        }
        if listeners.is_empty() {
            return Err(failure.unwrap_or_else(|| io::ErrorKind::InvalidInput.into()));
        }
        let session = Arc::new(Mutex::new(Session::new(config, port, player, host)));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (session, stop) = (Arc::clone(&session), Arc::clone(&stop));
            thread::Builder::new()
                .name("accept".into())
                .spawn(move || accept_loop(&listeners, &session, &stop))?
        };
        info!("listening on port {port}");
        Ok(Self {
            port,
            session,
            stop,
            thread: Some(thread),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Disconnects the client, for example because the user closed the window.
    pub fn close_clients(&self) {
        lock(&self.session).close_all();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        lock(&self.session).close_all();
    }
}

fn accept_loop(listeners: &[TcpListener], session: &Arc<Mutex<Session>>, stop: &AtomicBool) {
    let mut last_tick = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if last_tick.elapsed() >= Duration::from_millis(200) {
            last_tick = Instant::now();
            lock(session).tick(last_tick);
        }
        let mut fds: Vec<_> = listeners
            .iter()
            .map(|l| PollFd::new(l, PollFlags::IN))
            .collect();
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: 200_000_000,
        };
        if !matches!(poll(&mut fds, Some(&timeout)), Ok(1..)) {
            continue;
        }
        for listener in listeners {
            match listener.accept() {
                Ok((stream, remote)) => {
                    if let Err(error) = start_connection(stream, remote, session) {
                        warn!("a connection failed: {error}");
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => {
                    warn!("cannot accept a connection: {error}");
                    // Usually too many open files: do not spin.
                    thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
}

fn start_connection(
    stream: TcpStream,
    remote: SocketAddr,
    session: &Arc<Mutex<Session>>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let link = Arc::new(TcpLink(stream.try_clone()?));
    let local = stream.local_addr()?;
    let Some(id) = lock(session).connect(link, local, remote) else {
        return Ok(());
    };
    let owned = Arc::clone(session);
    let spawned = thread::Builder::new()
        .name("connection".into())
        .spawn(move || {
            let guard = Registered {
                id,
                session: &owned,
            };
            if let Err(error) = serve(stream, id, &owned) {
                debug!("{id}: {error}");
            }
            drop(guard);
        });
    if let Err(error) = spawned {
        lock(session).disconnect(id);
        return Err(error);
    }
    Ok(())
}

/// Takes a connection out of the session at the end of its thread, also after a panic.
struct Registered<'a> {
    id: ConnId,
    session: &'a Mutex<Session>,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        lock(self.session).disconnect(self.id);
    }
}

fn serve(mut stream: TcpStream, id: ConnId, session: &Mutex<Session>) -> io::Result<()> {
    let mut buffer = Buffer::default();
    let mut chunk = vec![0; 16 * 1024];
    let mut reversed = false;
    loop {
        // Requests that arrived together are answered in order.
        while !reversed {
            let request = match buffer.next_request() {
                Ok(Some(request)) => request,
                Ok(None) => break,
                Err(error) => {
                    let _ = stream.write_all(&Response::bad_request().encode(Protocol::Http));
                    return Err(io::Error::other(error));
                }
            };
            let mut session = lock(session);
            let Some(response) = session.handle(id, &request) else {
                continue;
            };
            reversed = response.status == 101;
            let bytes = response.encode(request.protocol);
            if reversed {
                // Before another thread can send a request on this connection.
                stream.write_all(&bytes)?;
                break;
            }
            drop(session);
            stream.write_all(&bytes)?;
            if response.disconnect {
                stream.shutdown(Shutdown::Both)?;
                return Ok(());
            }
        }
        if reversed {
            while let Some((line, _)) = buffer.next_event().map_err(io::Error::other)? {
                debug!("event channel: {line}");
                lock(session).event_answered(id);
            }
        }
        let n = match stream.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        buffer.push(chunk.get(..n).unwrap_or_default());
    }
}
