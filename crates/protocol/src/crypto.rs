//! Key derivation and the symmetric ciphers used by AirPlay.

use aes::Aes128;
use aes::cipher::{BlockModeDecrypt, KeyIvInit, StreamCipher};
use aes_gcm::aead::consts::U16;
use aes_gcm::aead::{AeadInOut, KeyInit, Tag};
use sha2::{Digest, Sha512};

pub type Key = [u8; 16];

/// First 16 bytes of `SHA512(label || secret)`: how AirPlay derives every key and IV.
pub fn derive(label: &[u8], secret: &[u8]) -> Key {
    let hash = Sha512::new()
        .chain_update(label)
        .chain_update(secret)
        .finalize();
    let mut key = [0; 16];
    for (to, from) in key.iter_mut().zip(hash.iter()) {
        *to = *from;
    }
    key
}

/// AES-128-CTR key stream that continues from one call to the next.
pub struct CtrStream(ctr::Ctr128BE<Aes128>);

impl CtrStream {
    pub fn new(key: &Key, iv: &Key) -> Self {
        Self(ctr::Ctr128BE::new(&(*key).into(), &(*iv).into()))
    }

    /// Encrypts or decrypts in place.
    pub fn apply(&mut self, data: &mut [u8]) {
        self.0.apply_keystream(data);
    }
}

/// Decrypts the whole 16-byte blocks of one audio packet with AES-128-CBC. A shorter tail is
/// sent in clear and is left alone.
pub fn cbc_decrypt_packet(key: &Key, iv: &Key, data: &mut [u8]) {
    let mut cipher = cbc::Decryptor::<Aes128>::new(&(*key).into(), &(*iv).into());
    let (blocks, _tail) = aes::Block::slice_as_chunks_mut(data);
    cipher.decrypt_blocks(blocks);
}

type Gcm = aes_gcm::AesGcm<Aes128, U16>;

/// AES-128-GCM with the 16-byte IV that Apple uses. Returns the tag.
pub fn gcm_encrypt(key: &Key, iv: &Key, data: &mut [u8]) -> Option<[u8; 16]> {
    let tag = Gcm::new(&(*key).into())
        .encrypt_inout_detached(&(*iv).into(), b"", data.into())
        .ok()?;
    Some(tag.into())
}

/// Returns `false`, with `data` unspecified, if the tag is wrong.
#[must_use]
pub fn gcm_decrypt(key: &Key, iv: &Key, data: &mut [u8], tag: &[u8; 16]) -> bool {
    let tag: Tag<Gcm> = (*tag).into();
    Gcm::new(&(*key).into())
        .decrypt_inout_detached(&(*iv).into(), b"", data.into(), &tag)
        .is_ok()
}

/// Random bytes from the operating system.
pub fn random<const N: usize>() -> Result<[u8; N], getrandom::Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes)?;
    Ok(bytes)
}
