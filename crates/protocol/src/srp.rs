//! SRP-6a server for PIN pairing: 2048-bit group of RFC 5054, SHA-1, and Apple's session key of
//! two interleaved hashes. Follows `lib/srp.c` of UxPlay (MIT, Tom Cocagne and F. Duncanh).

use crate::crypto;
use crypto_bigint::modular::ConstMontyParams;
use crypto_bigint::{U256, U2048, const_monty_form, const_monty_params};
use sha1::{Digest, Sha1};
use subtle::ConstantTimeEq;

pub const SESSION_KEY_LEN: usize = 40;

const N_HEX: &str = "\
    AC6BDB41324A9A9BF166DE5E1389582FAF72B6651987EE07FC3192943DB56050A37329CBB4A099ED\
    8193E0757767A13DD52312AB4B03310DCD7F48A9DA04FD50E8083969EDB767B0CF6095179A163AB3\
    661A05FBD5FAAAE82918A9962F0B93B855F97993EC975EEAA80D740ADBF4FF747359D041D5C33EA7\
    1D281E446B14773BCA97B43A23FB801676BD207A436C6481F1D2B9078717461A5B9D32E688F87748\
    544523B524B0D57D5EA77A2775D2ECFA032CFBDBF52FB3786160279004E57AE6AF874E7303CE5329\
    9CCC041C7BC308D82A5698F3A8D0C38271AE35F8E9DBFBB694B5C803D89F7AE435DE236D525F5475\
    9B65E372FCD68EF20FA7111F9E4AFF73\
";

const_monty_params!(Group, U2048, N_HEX);
const_monty_form!(Element, Group);

const G: Element = Element::new(&U2048::from_u8(2));

type Hash = [u8; 20];

fn sha1(parts: &[&[u8]]) -> Hash {
    let mut hash = Sha1::new();
    for part in parts {
        hash.update(part);
    }
    hash.finalize().into()
}

fn bytes(number: &U2048) -> Vec<u8> {
    number.to_be_bytes().as_slice().to_vec()
}

/// The protocol hashes numbers without their leading zeros.
fn trim(bytes: &[u8]) -> &[u8] {
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    bytes.get(zeros..).unwrap_or_default()
}

fn exponent(hash: &Hash) -> U256 {
    let mut wide = [0; 32];
    for (to, from) in wide.iter_mut().skip(12).zip(hash) {
        *to = *from;
    }
    U256::from_be_slice(&wide)
}

fn number(bytes: &[u8]) -> Option<U2048> {
    let bytes = trim(bytes);
    let mut wide = [0; 256];
    let start = wide.len().checked_sub(bytes.len())?;
    wide.get_mut(start..)?.copy_from_slice(bytes);
    Some(U2048::from_be_slice(&wide))
}

fn modulus() -> Vec<u8> {
    bytes(Group::PARAMS.modulus().as_ref())
}

/// Hash of two numbers padded to the size of the modulus (RFC 5054).
fn hash_padded(a: &U2048, b: &U2048) -> U256 {
    exponent(&sha1(&[&bytes(a), &bytes(b)]))
}

fn multiplier() -> Element {
    let k = hash_padded(Group::PARAMS.modulus().as_ref(), &G.retrieve());
    Element::new(&k.resize())
}

fn private_key(user: &str, pin: &str, salt: &[u8]) -> U256 {
    let identity = sha1(&[user.as_bytes(), b":", pin.as_bytes()]);
    exponent(&sha1(&[trim(salt), &identity]))
}

/// What both sides compute from the shared secret.
struct Shared {
    key: [u8; SESSION_KEY_LEN],
    client_proof: Hash,
    server_proof: Hash,
}

impl Shared {
    fn new(user: &str, salt: &[u8], a: &U2048, b: &U2048, secret: &U2048) -> Self {
        let secret = bytes(secret);
        let half = |n: u8| sha1(&[trim(&secret), &[0, 0, 0, n]]);
        let mut key = [0; SESSION_KEY_LEN];
        for (to, from) in key.iter_mut().zip(half(0).into_iter().chain(half(1))) {
            *to = from;
        }
        let mut group = sha1(&[&modulus()]);
        for (to, from) in group.iter_mut().zip(sha1(&[&[2]])) {
            *to ^= from;
        }
        let (a, b) = (bytes(a), bytes(b));
        let user = sha1(&[user.as_bytes()]);
        let client_proof = sha1(&[&group, &user, trim(salt), trim(&a), trim(&b), &key]);
        let server_proof = sha1(&[trim(&a), &client_proof, &key]);
        Self {
            key,
            client_proof,
            server_proof,
        }
    }
}

/// A PIN offered to one client.
pub struct Server {
    user: String,
    salt: [u8; 16],
    verifier: Element,
    private: U256,
    public: U2048,
}

/// Result of a successful proof.
pub struct Proven {
    pub key: [u8; SESSION_KEY_LEN],
    /// Our proof, for the client to check.
    pub proof: Hash,
}

impl Server {
    pub fn new(user: &str, pin: &str) -> Result<Self, getrandom::Error> {
        Ok(Self::with_secrets(
            user,
            pin,
            crypto::random()?,
            &crypto::random()?,
        ))
    }

    /// Like [`Server::new`], with chosen random values, to check test vectors.
    pub fn with_secrets(user: &str, pin: &str, salt: [u8; 16], private: &[u8; 32]) -> Self {
        let private = U256::from_be_slice(private);
        let verifier = G.pow(&private_key(user, pin, &salt));
        let public = multiplier().mul(&verifier).add(&G.pow(&private)).retrieve();
        Self {
            user: user.to_owned(),
            salt,
            verifier,
            private,
            public,
        }
    }

    pub fn salt(&self) -> Vec<u8> {
        trim(&self.salt).to_vec()
    }

    pub fn public_key(&self) -> Vec<u8> {
        trim(&bytes(&self.public)).to_vec()
    }

    /// Checks the client's public key and proof. `None` if the PIN was wrong.
    pub fn verify(&self, client_public: &[u8], proof: &[u8]) -> Option<Proven> {
        let a = number(client_public)?;
        // A multiple of the modulus would make the shared secret independent of the PIN.
        if a == U2048::ZERO || a >= *Group::PARAMS.modulus().as_ref() {
            return None;
        }
        let u = hash_padded(&a, &self.public);
        let base = Element::new(&a).mul(&self.verifier.pow(&u));
        let secret = base.pow(&self.private).retrieve();
        let shared = Shared::new(&self.user, &self.salt, &a, &self.public, &secret);
        bool::from(shared.client_proof.ct_eq(proof)).then_some(Proven {
            key: shared.key,
            proof: shared.server_proof,
        })
    }
}

/// The client's side, for tests of this and other crates.
pub mod client {
    use super::*;

    pub struct Client {
        pub public_key: Vec<u8>,
        pub proof: Hash,
        pub expected_server_proof: Hash,
        pub key: [u8; SESSION_KEY_LEN],
    }

    impl Client {
        pub fn new(user: &str, pin: &str, salt: &[u8], server: &[u8], private: &[u8; 32]) -> Self {
            let private = U256::from_be_slice(private);
            let a = G.pow(&private).retrieve();
            let b = number(server).unwrap_or(U2048::ZERO);
            let u = hash_padded(&a, &b);
            let x = private_key(user, pin, salt);
            // S = (B - k * g^x) ^ (a + u * x), split to keep the exponents within 256 bits.
            let base = Element::new(&b).sub(&multiplier().mul(&G.pow(&x)));
            let secret = base.pow(&private).mul(&base.pow(&u).pow(&x)).retrieve();
            let shared = Shared::new(user, salt, &a, &b, &secret);
            Self {
                public_key: trim(&bytes(&a)).to_vec(),
                proof: shared.client_proof,
                expected_server_proof: shared.server_proof,
                key: shared.key,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_public_keys() {
        let server = Server::new("user", "1234").unwrap();
        assert!(server.verify(&[], &[0; 20]).is_none());
        assert!(server.verify(&[0; 256], &[0; 20]).is_none());
        assert!(server.verify(&modulus(), &[0; 20]).is_none());
        assert!(server.verify(&[0xff; 256], &[0; 20]).is_none());
        assert!(server.verify(&[1; 257], &[0; 20]).is_none());
        assert!(server.verify(&[1; 5000], &[]).is_none());
    }
}
