//! What two Pulses tell each other is sealed with a code that a person carries from one PC to the other.
//! Without it nobody can read or change anything, and nothing can be played a second time: every
//! conversation has keys of its own.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key as CipherKey, Nonce};

use crate::sha256::Sha256;

pub type Key = [u8; 32];
/// A number that is used for one conversation only.
pub type Once = [u8; 16];

/// Without letters and digits that look alike.
const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
const LENGTH: usize = 12;
/// Makes trying codes slow. The code has 60 bits, so this is only the belt to the braces.
const ROUNDS: u32 = 60_000;

/// None when the system has no random numbers to give.
pub fn random<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::getrandom(&mut bytes).ok()?;
    Some(bytes)
}

/// "k7mq-3xwe-pd52"
pub fn new_code() -> Option<String> {
    let letters: Vec<char> = random::<LENGTH>()?.iter().map(|byte| LETTERS[usize::from(byte & 31)] as char).collect();
    Some(letters.chunks(4).map(|part| part.iter().collect::<String>()).collect::<Vec<_>>().join("-"))
}

/// The code as it was typed, with or without its lines and in any size of letters. None when it cannot
/// be one.
pub fn read_code(text: &str) -> Option<String> {
    let small: String = text.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_lowercase();
    // there is only one of the three that look alike
    let small = small.replace(['l', '1'], "i");
    let good = small.len() == LENGTH && small.bytes().all(|b| LETTERS.contains(&b));
    good.then(|| [&small[..4], &small[4..8], &small[8..]].join("-"))
}

/// HMAC with SHA-256: a fingerprint that only somebody with the key can make.
struct Hmac {
    inside: Sha256,
    outside: Sha256,
}

impl Hmac {
    fn new(key: &[u8]) -> Hmac {
        let mut block = [0u8; 64];
        if key.len() > 64 {
            let mut hash = Sha256::default();
            hash.add(key);
            block[..32].copy_from_slice(&hash.digest());
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let padded = |with: u8| {
            let mut hash = Sha256::default();
            hash.add(&block.map(|byte| byte ^ with));
            hash
        };
        Hmac { inside: padded(0x36), outside: padded(0x5c) }
    }

    fn of(&self, parts: &[&[u8]]) -> Key {
        let mut inside = self.inside.clone();
        parts.iter().for_each(|part| inside.add(part));
        let mut outside = self.outside.clone();
        outside.add(&inside.digest());
        outside.digest()
    }
}

/// PBKDF2 for one block of the result.
fn stretched(password: &[u8], salt: &[u8], rounds: u32) -> Key {
    let hmac = Hmac::new(password);
    let mut last = hmac.of(&[salt, &1u32.to_be_bytes()]);
    let mut sum = last;
    for _ in 1..rounds {
        last = hmac.of(&[&last]);
        sum.iter_mut().zip(last).for_each(|(sum, byte)| *sum ^= byte);
    }
    sum
}

/// The key that belongs to a code; it takes a moment on purpose.
pub fn key_of(code: &str) -> Key {
    stretched(code.as_bytes(), b"Pulse, several PCs, 1", ROUNDS)
}

pub fn hex(key: &Key) -> String {
    key.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn from_hex(text: &str) -> Option<Key> {
    let mut key = [0u8; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (byte, at) in key.iter_mut().zip((0..64).step_by(2)) {
        *byte = u8::from_str_radix(&text[at..at + 2], 16).ok()?;
    }
    Some(key)
}

/// Seals or opens the messages of one direction, one after the other. A message that is missing, was
/// changed or comes twice does not open.
pub struct Seal {
    cipher: ChaCha20Poly1305,
    count: u64,
}

impl Seal {
    fn next(&mut self) -> Nonce {
        let mut nonce = [0u8; 12];
        nonce[4..].copy_from_slice(&self.count.to_le_bytes());
        self.count += 1;
        nonce.into()
    }

    pub fn close(&mut self, text: &[u8]) -> Option<Vec<u8>> {
        let nonce = self.next();
        self.cipher.encrypt(&nonce, text).ok()
    }

    pub fn open(&mut self, sealed: &[u8]) -> Option<Vec<u8>> {
        let nonce = self.next();
        self.cipher.decrypt(&nonce, sealed).ok()
    }
}

/// The seals for the way there and the way back, made from the key and a number of each side.
pub fn conversation(key: &Key, asker: &Once, answerer: &Once) -> [Seal; 2] {
    let hmac = Hmac::new(key);
    [&b"to the PC that shows itself"[..], b"to the PC that looks"].map(|way| {
        let own = hmac.of(&[way, asker, answerer]);
        Seal { cipher: ChaCha20Poly1305::new(CipherKey::from_slice(&own)), count: 0 }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_read_the_way_people_type_them() {
        let code = new_code().unwrap();
        assert_eq!(code.len(), 14, "{code}");
        assert_eq!(read_code(&code).as_deref(), Some(code.as_str()));
        assert_eq!(read_code(&format!("  {} ", code.to_uppercase().replace('-', " "))), Some(code.clone()));
        assert_ne!(new_code().unwrap(), code);
        assert_eq!(read_code("1bcd-efgh-ijkm"), read_code("ibcd efgh ijkm"));
        for wrong in ["", "abcd-efgh", "abcd-efgh-ijkm-npqr", "abcd-efgh-ij!m", "äbcd-efgh-ijkm"] {
            assert_eq!(read_code(wrong), None, "{wrong}");
        }
    }

    /// The examples of RFC 4231 and RFC 7914.
    #[test]
    fn fingerprints_are_the_known_ones() {
        assert_eq!(hex(&Hmac::new(&[0x0b; 20]).of(&[b"Hi ", b"There"])), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        let long = Hmac::new(&[0xaa; 131]).of(&[b"Test Using Larger Than Block-Size Key - Hash Key First"]);
        assert_eq!(hex(&long), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
        assert_eq!(hex(&stretched(b"passwd", b"salt", 1)), "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc");
        assert_eq!(hex(&stretched(b"Password", b"NaCl", 80_000)), "4ddcd8f60b98be21830cee5ef22701f9641a4418d04c0414aeff08876b34ab56");
        let key = key_of("k7mq-3xwe-pd52");
        assert_eq!(from_hex(&hex(&key)), Some(key));
        assert_eq!((from_hex("12"), from_hex(&"zz".repeat(32)), from_hex(&"\u{e4}".repeat(32))), (None, None, None));
    }

    #[test]
    fn only_the_same_code_opens_a_conversation() {
        let (key, a, b) = ([7u8; 32], [1u8; 16], [2u8; 16]);
        let [mut there, mut back] = conversation(&key, &a, &b);
        let [mut there_other_side, mut back_other_side] = conversation(&key, &a, &b);
        let first = there.close(b"hello").unwrap();
        let second = there.close(b"hello").unwrap();
        assert_ne!(first, second);
        assert_eq!(there_other_side.open(&first).as_deref(), Some(&b"hello"[..]));
        // the first one once more is refused, and so is a message of the other direction
        assert_eq!(there_other_side.open(&first), None);
        let answer = back.close(b"yes").unwrap();
        assert_eq!(there_other_side.open(&answer), None);
        assert_eq!(back_other_side.open(&answer).as_deref(), Some(&b"yes"[..]));
        // a changed letter, another key, another conversation
        let mut changed = back.close(b"yes").unwrap();
        changed[0] ^= 1;
        assert_eq!(back_other_side.open(&changed), None);
        for (key, a) in [([8u8; 32], a), (key, [9u8; 16])] {
            let [mut stranger, _] = conversation(&key, &a, &b);
            assert_eq!(stranger.open(&first), None);
        }
    }
}
