//! Safe wrapper around the PlayFair C sources, which recover the AES key that an
//! AirPlay client wraps in the first `SETUP` request.
//!
//! The C code is table-driven and obfuscated, so it is kept as it is (see
//! `csrc/LICENSE.md`, GPL-3.0) instead of being ported.

/// Length of the third FairPlay handshake message.
pub const KEY_MESSAGE_LEN: usize = 164;
/// Length of the wrapped key (`ekey`).
pub const WRAPPED_KEY_LEN: usize = 72;

unsafe extern "C" {
    fn playfair_decrypt(message3: *mut u8, cipher_text: *mut u8, key_out: *mut u8);
}

/// Unwraps the AES key of a session.
///
/// Returns `None` if the mode byte of the handshake message is not one of the four
/// that the C code has tables for.
pub fn decrypt_key(
    message: &[u8; KEY_MESSAGE_LEN],
    wrapped: &[u8; WRAPPED_KEY_LEN],
) -> Option<[u8; 16]> {
    // The C code uses this byte as an unchecked index into 4-entry tables.
    if message[12] >= 4 {
        return None;
    }
    let mut message = Aligned(*message);
    let mut wrapped = Aligned(*wrapped);
    let mut key = Aligned([0u8; 16]);
    // SAFETY: the pointers are valid for the sizes the function uses (164, 72 and 16
    // bytes), they are aligned for its `uint32_t` accesses, the mode index was checked,
    // and the function keeps no pointer and no mutable global state.
    unsafe {
        playfair_decrypt(
            message.0.as_mut_ptr(),
            wrapped.0.as_mut_ptr(),
            key.0.as_mut_ptr(),
        );
    }
    Some(key.0)
}

#[repr(align(8))]
struct Aligned<const N: usize>([u8; N]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_mode() {
        let mut message = [0u8; KEY_MESSAGE_LEN];
        message[12] = 4;
        assert_eq!(decrypt_key(&message, &[0; WRAPPED_KEY_LEN]), None);
    }

    #[test]
    fn is_deterministic_for_every_mode() {
        for mode in 0..4 {
            let mut message = [0x5a; KEY_MESSAGE_LEN];
            message[12] = mode;
            let first = decrypt_key(&message, &[7; WRAPPED_KEY_LEN]);
            assert!(first.is_some());
            assert_eq!(first, decrypt_key(&message, &[7; WRAPPED_KEY_LEN]));
        }
    }
}
