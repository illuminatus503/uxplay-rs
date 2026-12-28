//! The network side of the receiver: control connections, media streams, and the session state
//! machine between them. It shows nothing itself: see [`player::Player`].
#![cfg_attr(not(test), deny(clippy::indexing_slicing))]
#![forbid(unsafe_code)]

pub mod clock;
pub mod dump;
mod journal;
pub mod player;
pub mod session;
mod streams;

mod server;
pub use server::Server;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Locks a mutex, also if a thread panicked while it held it: one broken connection must not
/// stop the others.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
