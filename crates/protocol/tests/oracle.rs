//! Compares this crate with the C code of UxPlay, by means of the vectors that
//! `oracle/build.sh` generated.

#![allow(clippy::unwrap_used)]

use uxplay_protocol::hls::{self, Languages};
use uxplay_protocol::pairing::{Identity, Session};
use uxplay_protocol::{crypto, srp};

struct Vectors(Vec<(&'static str, &'static str)>);

fn vectors() -> Vectors {
    let lines = include_str!("data/vectors.txt").lines();
    Vectors(lines.map(|line| line.split_once(' ').unwrap()).collect())
}

fn unhex(text: &str) -> Vec<u8> {
    let digits = text.as_bytes().chunks(2);
    digits
        .map(|d| u8::from_str_radix(std::str::from_utf8(d).unwrap(), 16).unwrap())
        .collect()
}

impl Vectors {
    fn all(&self, name: &str) -> Vec<Vec<u8>> {
        let found = self.0.iter().filter(|(n, _)| *n == name);
        let found: Vec<_> = found.map(|(_, value)| unhex(value)).collect();
        assert!(!found.is_empty(), "{name}");
        found
    }

    fn get(&self, name: &str) -> Vec<u8> {
        self.all(name).remove(0)
    }

    fn array<const N: usize>(&self, name: &str) -> [u8; N] {
        self.get(name).try_into().unwrap()
    }
}

#[test]
fn pair_verify() {
    let v = vectors();
    let identity = Identity::from_device_id("02:00:5E:10:20:30");
    assert_eq!(identity.public_key().to_vec(), v.get("server_ed25519"));
    let mut session = Session::new(identity);
    let client = v.get("client_ed25519");
    session.setup(&client).unwrap();
    let first = [vec![1, 0, 0, 0], v.get("client_x25519"), client].concat();
    let (_, reply) = session
        .verify_start_with(&first, false, [0x21; 32])
        .unwrap();
    assert_eq!(
        reply,
        [v.get("server_x25519"), v.get("server_signature")].concat()
    );
    assert_eq!(session.shared_secret(), Some(v.array("ecdh_secret")));
    let second = [vec![0; 4], v.get("client_proof")].concat();
    session.verify_finish(&second).unwrap();
}

#[test]
fn pin_pairing() {
    let v = vectors();
    let server = srp::Server::with_secrets("client-id", "0123", [0x33; 16], &[0x5b; 32]);
    assert_eq!(server.salt(), v.get("srp_salt"));
    assert_eq!(server.public_key(), v.get("srp_b_public"));
    let proof = v.get("srp_client_proof");
    let proven = server.verify(&v.get("srp_a_public"), &proof).unwrap();
    assert_eq!(proven.proof.to_vec(), v.get("srp_server_proof"));
    assert_eq!(proven.key.to_vec(), v.get("srp_key"));

    let key = crypto::derive(b"Pair-Setup-AES-Key", &proven.key);
    let mut iv = crypto::derive(b"Pair-Setup-AES-IV", &proven.key);
    iv[15] = iv[15].wrapping_add(1);
    let mut epk = v.get("pin_client_epk");
    assert!(crypto::gcm_decrypt(
        &key,
        &iv,
        &mut epk,
        &v.array("pin_client_tag")
    ));
    assert_eq!(epk, [0x42; 32]);
    iv[15] = iv[15].wrapping_add(1);
    let mut epk = v.get("server_ed25519");
    let tag = crypto::gcm_encrypt(&key, &iv, &mut epk).unwrap();
    assert_eq!(epk, v.get("pin_server_epk"));
    assert_eq!(tag.to_vec(), v.get("pin_server_tag"));
}

#[test]
fn stream_decryption() {
    let v = vectors();
    let (key, iv) = (v.array("stream_key"), v.array("stream_iv"));
    let id = 13_246_886_412_897_462_953_u64;
    let mut mirror = crypto::CtrStream::new(
        &crypto::derive(format!("AirPlayStreamKey{id}").as_bytes(), &key),
        &crypto::derive(format!("AirPlayStreamIV{id}").as_bytes(), &key),
    );
    for (mut data, plain) in v
        .all("mirror_encrypted")
        .into_iter()
        .zip(v.all("mirror_plain"))
    {
        mirror.apply(&mut data);
        assert_eq!(data, plain);
    }
    for (mut data, plain) in v
        .all("audio_encrypted")
        .into_iter()
        .zip(v.all("audio_plain"))
    {
        crypto::cbc_decrypt_packet(&key, &iv, &mut data);
        assert_eq!(data, plain);
    }
}

#[test]
fn playfair() {
    let v = vectors();
    let messages = v.all("playfair_message").into_iter();
    let keys = v
        .all("playfair_ekey")
        .into_iter()
        .zip(v.all("playfair_key"));
    for (message, (wrapped, key)) in messages.zip(keys) {
        let message = message.try_into().unwrap();
        let wrapped = wrapped.try_into().unwrap();
        let found = uxplay_playfair::decrypt_key(&message, &wrapped).unwrap();
        assert_eq!(found.to_vec(), key);
    }
}

#[test]
fn playlists() {
    let v = vectors();
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    let list = |tags: &str| -> Vec<String> {
        let tags = tags.split(':').filter(|t| !t.is_empty());
        tags.map(str::to_owned).collect()
    };
    let languages = [
        ("", "", "es-ES:en"),
        ("fr:en", "", "es"),
        ("", "en", "de"),
        ("de", "", "ja"),
        ("", "", "ja"),
    ];
    let mut chosen = v.all("hls_language").into_iter().map(text);
    let mut rewritten = v.all("hls_rewritten").into_iter().map(text);
    let mut uris = v.all("hls_uri").into_iter().map(text);
    let profiles = ["AVC:1080;HEVC:0;VP9:0;AV1:0", "AVC:1080,720;VP9:1440"];
    for (profile, expected) in profiles.iter().zip(v.all("hls_filtered")) {
        let limits = profile.parse().unwrap();
        let filtered = hls::filter_codecs(include_str!("data/master.m3u8"), &limits);
        assert_eq!(filtered, text(expected));
        for (audio, subtitles, system) in languages {
            let wanted = Languages {
                audio: list(audio),
                subtitles: list(subtitles),
                system: list(system),
            };
            let master = hls::select_languages(&filtered, &wanted);
            assert_eq!(master, chosen.next().unwrap(), "{wanted:?}");
            for uri in hls::media_uris(&master, "mlhls://localhost") {
                assert_eq!(uri, uris.next().unwrap());
            }
            let local = master.replace("mlhls://localhost", "http://localhost:7301");
            assert_eq!(local, rewritten.next().unwrap());
        }
    }
    let condensed = include_str!("data/condensed.m3u8");
    assert_eq!(
        hls::expand_condensed(condensed),
        Some(text(v.get("hls_expanded")))
    );
}
