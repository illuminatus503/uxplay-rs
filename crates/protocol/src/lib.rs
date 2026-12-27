//! AirPlay protocol logic: pure functions and state machines that turn bytes into values and
//! back. Nothing here opens a socket, starts a thread, reads a clock or plays media, so all of
//! it can be tested and fuzzed alone.
#![cfg_attr(not(test), deny(clippy::indexing_slicing))]
#![forbid(unsafe_code)]

pub mod audio;
pub mod bytes;
pub mod crypto;
pub mod digest;
pub mod dmap;
pub mod fairplay;
pub mod fcup;
pub mod hls;
pub mod http;
pub mod info;
pub mod mirror;
pub mod ntp;
pub mod pairing;
pub mod plists;
pub mod service;
pub mod srp;

/// The device that the receiver presents itself as.
pub const MODEL: &str = "AppleTV3,2";
/// AirPlay version of that device.
pub const SOURCE_VERSION: &str = "220.68";
/// `pi` value (UUID) advertised by UxPlay.
pub const PUBLIC_ID: &str = "2e388006-13ba-4041-9a67-25dd4a43d536";
