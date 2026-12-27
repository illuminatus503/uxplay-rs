//! FairPlay handshake (`/fp-setup`), version 3.

use uxplay_playfair::{KEY_MESSAGE_LEN, WRAPPED_KEY_LEN};

include!("fairplay_replies.rs");

/// Start of the reply to the second message.
const HEADER: [u8; 12] = [0x46, 0x50, 0x4c, 0x59, 3, 1, 4, 0, 0, 0, 0, 0x14];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("message of {0} bytes")]
    Length(usize),
    #[error("FairPlay version {0} is not supported")]
    Version(u8),
    #[error("unknown FairPlay mode {0}")]
    Mode(u8),
}

/// State of the handshake on one connection.
#[derive(Default)]
pub struct FairPlay {
    key_message: Option<[u8; KEY_MESSAGE_LEN]>,
}

impl FairPlay {
    /// Answers one of the two messages of the client.
    pub fn handle(&mut self, message: &[u8]) -> Result<Vec<u8>, Error> {
        let byte = |at: usize| message.get(at).copied().unwrap_or(0);
        if !matches!(message.len(), 16 | KEY_MESSAGE_LEN) {
            return Err(Error::Length(message.len()));
        }
        if byte(4) != 3 {
            return Err(Error::Version(byte(4)));
        }
        self.key_message = None;
        if let Ok(message) = <[u8; KEY_MESSAGE_LEN]>::try_from(message) {
            if byte(12) >= 4 {
                return Err(Error::Mode(byte(12)));
            }
            self.key_message = Some(message);
            let tail = message.iter().skip(KEY_MESSAGE_LEN - 20);
            return Ok(HEADER.iter().chain(tail).copied().collect());
        }
        let mode = byte(14);
        let reply = REPLIES.get(usize::from(mode)).ok_or(Error::Mode(mode))?;
        Ok(reply.to_vec())
    }

    /// Recovers the AES key of the session. `None` before a complete handshake.
    pub fn unwrap_key(&self, wrapped: &[u8; WRAPPED_KEY_LEN]) -> Option<[u8; 16]> {
        uxplay_playfair::decrypt_key(self.key_message.as_ref()?, wrapped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake() {
        let mut fairplay = FairPlay::default();
        assert_eq!(fairplay.unwrap_key(&[0; 72]), None);
        for mode in 0..4 {
            let mut first = [0u8; 16];
            first[4] = 3;
            first[14] = mode;
            let reply = fairplay.handle(&first).unwrap();
            assert_eq!((reply.len(), reply[13]), (142, mode));
        }
        let mut second = [9u8; 164];
        second[4] = 3;
        second[12] = 2;
        let reply = fairplay.handle(&second).unwrap();
        assert_eq!(reply[..12], HEADER);
        assert_eq!(reply[12..], second[144..]);
        assert!(fairplay.unwrap_key(&[0; 72]).is_some());
    }

    #[test]
    fn bad_messages() {
        let mut fairplay = FairPlay::default();
        assert_eq!(fairplay.handle(&[0; 5]), Err(Error::Length(5)));
        assert_eq!(fairplay.handle(&[2; 16]), Err(Error::Version(2)));
        assert_eq!(fairplay.handle(&[3; 164]).map(|r| r.len()), Ok(32));
        let mut message = [3u8; 164];
        message[12] = 4;
        assert_eq!(fairplay.handle(&message), Err(Error::Mode(4)));
        assert_eq!(fairplay.unwrap_key(&[0; 72]), None);
        let mut message = [3u8; 16];
        message[14] = 200;
        assert_eq!(fairplay.handle(&message), Err(Error::Mode(200)));
    }
}
