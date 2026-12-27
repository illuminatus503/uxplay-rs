//! Pairing: the receiver's identity key, the `pair-setup` / `pair-verify` handshake, and the
//! PIN variant that uses SRP.

use crate::crypto::{self, CtrStream};
use crate::srp;
use ed25519_dalek::pkcs8::{DecodePrivateKey, EncodePrivateKey, spki::der::pem::LineEnding};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha512};
use subtle::ConstantTimeEq;
use x25519_dalek::{PublicKey, StaticSecret};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("malformed pairing message")]
    Malformed,
    #[error("pairing message out of order")]
    OutOfOrder,
    #[error("wrong signature")]
    Signature,
    #[error("the client did not prove that it knows the PIN")]
    Proof,
    #[error("no random numbers: {0}")]
    Random(#[from] getrandom::Error),
}

/// The receiver's long-term Ed25519 key.
#[derive(Clone)]
pub struct Identity(SigningKey);

impl Identity {
    /// Key derived from the device id. It is persistent but, as in UxPlay, not secret.
    pub fn from_device_id(device_id: &str) -> Self {
        let hash = Sha512::new()
            .chain_update(b"UxPlay-Persistent-Not-Secure-Public-Key")
            .chain_update(device_id.as_bytes())
            .finalize();
        let mut seed = [0; 32];
        for (to, from) in seed.iter_mut().zip(hash.iter()) {
            *to = *from;
        }
        Self(SigningKey::from_bytes(&seed))
    }

    pub fn random() -> Result<Self, getrandom::Error> {
        Ok(Self(SigningKey::from_bytes(&crypto::random()?)))
    }

    /// Reads a PKCS#8 PEM file, the format that OpenSSL and UxPlay write.
    pub fn from_pem(pem: &str) -> Option<Self> {
        SigningKey::from_pkcs8_pem(pem).ok().map(Self)
    }

    pub fn to_pem(&self) -> Option<String> {
        // Version 1 of the format (without the public key) is what OpenSSL reads and writes.
        let pair = ed25519_dalek::pkcs8::KeypairBytes {
            secret_key: self.0.to_bytes(),
            public_key: None,
        };
        let pem = pair.to_pkcs8_pem(LineEnding::LF).ok()?;
        Some(pem.as_str().to_owned())
    }

    pub fn public_key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }
}

enum State {
    Initial,
    /// `pair-setup` was done.
    Setup,
    /// First step of `pair-verify` was done.
    Handshake {
        ours: [u8; 32],
        theirs: [u8; 32],
        their_key: [u8; 32],
        secret: [u8; 32],
    },
    Verified {
        secret: [u8; 32],
    },
}

/// Pairing state of one connection.
pub struct Session {
    identity: Identity,
    state: State,
    srp: Option<srp::Server>,
    srp_key: Option<[u8; srp::SESSION_KEY_LEN]>,
    user: String,
    paired_key: Option<[u8; 32]>,
}

impl Session {
    pub fn new(identity: Identity) -> Self {
        Self {
            identity,
            state: State::Initial,
            srp: None,
            srp_key: None,
            user: String::new(),
            paired_key: None,
        }
    }

    /// `POST /pair-setup`: returns our public key.
    pub fn setup(&mut self, body: &[u8]) -> Result<[u8; 32], Error> {
        if body.len() != 32 {
            return Err(Error::Malformed);
        }
        self.state = State::Setup;
        Ok(self.identity.public_key())
    }

    /// First step of `POST /pair-verify` (`body[0] == 1`): key exchange.
    ///
    /// `returning` allows a client that was paired earlier to skip `pair-setup`.
    /// Returns the client's Ed25519 key and the reply.
    pub fn verify_start(
        &mut self,
        body: &[u8],
        returning: bool,
    ) -> Result<([u8; 32], Vec<u8>), Error> {
        let private = crypto::random()?;
        self.verify_start_with(body, returning, private)
    }

    /// Like [`Session::verify_start`], with a chosen private key, to check test vectors.
    pub fn verify_start_with(
        &mut self,
        body: &[u8],
        returning: bool,
        private: [u8; 32],
    ) -> Result<([u8; 32], Vec<u8>), Error> {
        let started = matches!(self.state, State::Setup | State::Handshake { .. });
        if !started && !returning {
            return Err(Error::OutOfOrder);
        }
        let keys = body.get(4..).ok_or(Error::Malformed)?;
        let (theirs, their_key) = keys.split_at_checked(32).ok_or(Error::Malformed)?;
        let theirs: [u8; 32] = theirs.try_into().map_err(|_| Error::Malformed)?;
        let their_key: [u8; 32] = their_key.try_into().map_err(|_| Error::Malformed)?;

        let private = StaticSecret::from(private);
        let ours = PublicKey::from(&private).to_bytes();
        let secret = private.diffie_hellman(&PublicKey::from(theirs)).to_bytes();
        let mut signature = self.identity.0.sign(&join(&ours, &theirs)).to_bytes();
        verify_cipher(&secret).apply(&mut signature);
        self.state = State::Handshake {
            ours,
            theirs,
            their_key,
            secret,
        };
        Ok((their_key, [ours.as_slice(), &signature].concat()))
    }

    /// Second step of `POST /pair-verify` (`body[0] == 0`): checks the client's signature.
    pub fn verify_finish(&mut self, body: &[u8]) -> Result<(), Error> {
        let State::Handshake {
            ours,
            theirs,
            their_key,
            secret,
        } = &self.state
        else {
            return Err(Error::OutOfOrder);
        };
        let mut signature: [u8; 64] = body
            .get(4..)
            .and_then(|s| s.try_into().ok())
            .ok_or(Error::Malformed)?;
        let mut cipher = verify_cipher(secret);
        cipher.apply(&mut [0; 64]); // The key stream continues after our own signature.
        cipher.apply(&mut signature);
        VerifyingKey::from_bytes(their_key)
            .and_then(|key| key.verify_strict(&join(theirs, ours), &Signature::from(signature)))
            .map_err(|_| Error::Signature)?;
        self.state = State::Verified { secret: *secret };
        Ok(())
    }

    /// Forgets a key exchange in progress or completed.
    pub fn reset_verify(&mut self) {
        if !matches!(self.state, State::Initial) {
            self.state = State::Setup;
        }
    }

    /// Shared secret of the key exchange, if one was made: it protects the AES key.
    pub fn shared_secret(&self) -> Option<[u8; 32]> {
        match &self.state {
            State::Handshake { secret, .. } | State::Verified { secret } => Some(*secret),
            State::Initial | State::Setup => None,
        }
    }

    /// `pair-setup-pin`, first request. Returns the salt and our SRP public key.
    pub fn pin_start(&mut self, user: &str, pin: &str) -> Result<(Vec<u8>, Vec<u8>), Error> {
        if user.len() > 64 {
            return Err(Error::Malformed);
        }
        let server = srp::Server::new(user, pin)?;
        let reply = (server.salt(), server.public_key());
        self.user = user.to_owned();
        self.srp = Some(server);
        self.srp_key = None;
        Ok(reply)
    }

    /// `pair-setup-pin`, second request. Returns our proof. A PIN can be tried only once.
    pub fn pin_proof(&mut self, client_key: &[u8], proof: &[u8]) -> Result<[u8; 20], Error> {
        let server = self.srp.take().ok_or(Error::OutOfOrder)?;
        let session = server.verify(client_key, proof).ok_or(Error::Proof)?;
        self.srp_key = Some(session.key);
        Ok(session.proof)
    }

    /// `pair-setup-pin`, third request: exchange of the encrypted Ed25519 keys.
    pub fn pin_finish(&mut self, epk: &[u8], tag: &[u8]) -> Result<([u8; 32], [u8; 16]), Error> {
        let secret = self.srp_key.take().ok_or(Error::OutOfOrder)?;
        let mut client: [u8; 32] = epk.try_into().map_err(|_| Error::Malformed)?;
        let tag: [u8; 16] = tag.try_into().map_err(|_| Error::Malformed)?;
        let key = crypto::derive(b"Pair-Setup-AES-Key", &secret);
        let mut iv = crypto::derive(b"Pair-Setup-AES-IV", &secret);
        let mut advance_iv = || {
            if let Some(last) = iv.last_mut() {
                *last = last.wrapping_add(1);
            }
            iv
        };
        if !crypto::gcm_decrypt(&key, &advance_iv(), &mut client, &tag) {
            return Err(Error::Proof);
        }
        let mut ours = self.identity.public_key();
        let tag = crypto::gcm_encrypt(&key, &advance_iv(), &mut ours).ok_or(Error::Malformed)?;
        self.paired_key = Some(client);
        self.state = State::Setup;
        Ok((ours, tag))
    }

    /// Device id and key that completed `pair-setup-pin` on this connection.
    pub fn pin_paired(&self) -> Option<(&str, [u8; 32])> {
        self.paired_key.map(|key| (self.user.as_str(), key))
    }

    /// Whether `key` is the one that completed `pair-setup-pin` on this connection.
    pub fn is_pin_paired(&self, key: &[u8; 32]) -> bool {
        self.paired_key
            .is_some_and(|paired| paired.ct_eq(key).into())
    }
}

fn join(first: &[u8; 32], second: &[u8; 32]) -> Vec<u8> {
    [first.as_slice(), second].concat()
}

fn verify_cipher(secret: &[u8; 32]) -> CtrStream {
    CtrStream::new(
        &crypto::derive(b"Pair-Verify-AES-Key", secret),
        &crypto::derive(b"Pair-Verify-AES-IV", secret),
    )
}

/// The key of the streams: the FairPlay key hashed with the pairing secret.
pub fn hash_stream_key(key: &crypto::Key, shared_secret: &[u8; 32]) -> crypto::Key {
    crypto::derive(key, shared_secret)
}

/// The client's side of the handshake, for tests of this and other crates.
pub mod client {
    use super::*;

    pub struct Client {
        key: SigningKey,
        private: StaticSecret,
        cipher: Option<CtrStream>,
        pub secret: [u8; 32],
        reply_keys: Vec<u8>,
    }

    impl Client {
        pub fn new(seed: [u8; 32]) -> Self {
            Self {
                key: SigningKey::from_bytes(&seed),
                private: StaticSecret::from(seed),
                cipher: None,
                secret: [0; 32],
                reply_keys: Vec::new(),
            }
        }

        pub fn public_key(&self) -> [u8; 32] {
            self.key.verifying_key().to_bytes()
        }

        pub fn first_message(&self) -> Vec<u8> {
            let ours = PublicKey::from(&self.private).to_bytes();
            [&[1u8, 0, 0, 0], ours.as_slice(), &self.public_key()].concat()
        }

        /// Checks the server's reply and returns the second message.
        pub fn second_message(&mut self, reply: &[u8], server_key: &[u8; 32]) -> Option<Vec<u8>> {
            let (theirs, signature) = reply.split_at_checked(32)?;
            let theirs: [u8; 32] = theirs.try_into().ok()?;
            let mut signature: [u8; 64] = signature.try_into().ok()?;
            let ours = PublicKey::from(&self.private).to_bytes();
            self.secret = self
                .private
                .diffie_hellman(&PublicKey::from(theirs))
                .to_bytes();
            let mut cipher = verify_cipher(&self.secret);
            cipher.apply(&mut signature);
            VerifyingKey::from_bytes(server_key)
                .ok()?
                .verify_strict(&join(&theirs, &ours), &Signature::from(signature))
                .ok()?;
            self.reply_keys = join(&ours, &theirs);
            let mut proof = self.key.sign(&self.reply_keys).to_bytes();
            cipher.apply(&mut proof);
            self.cipher = Some(cipher);
            Some([&[0u8, 0, 0, 0], proof.as_slice()].concat())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session::new(Identity::from_device_id("AA:BB:CC:DD:EE:FF"))
    }

    #[test]
    fn handshake_with_client() {
        let mut server = session();
        let mut client = client::Client::new([7; 32]);
        let server_key = server.setup(&client.public_key()).unwrap();
        let (key, reply) = server.verify_start(&client.first_message(), false).unwrap();
        assert_eq!(key, client.public_key());
        let proof = client.second_message(&reply, &server_key).unwrap();
        server.verify_finish(&proof).unwrap();
        assert_eq!(server.shared_secret(), Some(client.secret));
        assert!(matches!(
            server.verify_finish(&proof),
            Err(Error::OutOfOrder)
        ));
    }

    #[test]
    fn wrong_signature_and_order() {
        let mut server = session();
        let client = client::Client::new([7; 32]);
        assert!(matches!(
            server.verify_start(&client.first_message(), false),
            Err(Error::OutOfOrder)
        ));
        assert!(server.setup(&[0; 31]).is_err());
        server.setup(&[0; 32]).unwrap();
        assert!(server.verify_start(&[1; 67], false).is_err());
        assert!(server.verify_start(&[1; 69], false).is_err());
        assert!(server.verify_start(&[1], false).is_err());
        server.verify_start(&client.first_message(), false).unwrap();
        assert!(matches!(
            server.verify_finish(&[0; 68]),
            Err(Error::Signature)
        ));
        assert!(matches!(
            server.verify_finish(&[0; 10]),
            Err(Error::Malformed)
        ));
    }

    #[test]
    fn pem_round_trip() {
        let identity = Identity::random().unwrap();
        let pem = identity.to_pem().unwrap();
        let again = Identity::from_pem(&pem).unwrap();
        assert_eq!(again.public_key(), identity.public_key());
        assert!(Identity::from_pem("nonsense").is_none());
    }

    #[test]
    fn pin_pairing() {
        let mut server = session();
        let (salt, public) = server.pin_start("client-id", "0123").unwrap();
        let client = srp::client::Client::new("client-id", "0123", &salt, &public, &[5; 32]);
        let proof = server.pin_proof(&client.public_key, &client.proof).unwrap();
        assert_eq!(proof, client.expected_server_proof);

        let key = crypto::derive(b"Pair-Setup-AES-Key", &client.key);
        let mut iv = crypto::derive(b"Pair-Setup-AES-IV", &client.key);
        iv[15] = iv[15].wrapping_add(1);
        let mut epk = [0x42; 32];
        let tag = crypto::gcm_encrypt(&key, &iv, &mut epk).unwrap();
        let (mut ours, tag) = server.pin_finish(&epk, &tag).unwrap();
        iv[15] = iv[15].wrapping_add(1);
        assert!(crypto::gcm_decrypt(&key, &iv, &mut ours, &tag));
        assert_eq!(ours, server.identity.public_key());
        assert!(server.is_pin_paired(&[0x42; 32]));
        assert!(!server.is_pin_paired(&[0x43; 32]));
        assert!(server.pin_finish(&epk, &tag).is_err());
    }

    #[test]
    fn wrong_pin() {
        let mut server = session();
        let (salt, public) = server.pin_start("client-id", "0123").unwrap();
        let client = srp::client::Client::new("client-id", "3210", &salt, &public, &[5; 32]);
        assert!(server.pin_proof(&client.public_key, &client.proof).is_err());
        assert!(matches!(
            server.pin_proof(&client.public_key, &client.proof),
            Err(Error::OutOfOrder)
        ));
    }
}
