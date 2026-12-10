// SPDX-License-Identifier: MIT
use onebridges::proto::{
    KeystoreHeader, Wire, KEYSTORE_FAILED, KEYSTORE_INVALID, KEYSTORE_MAX_BODY, KEYSTORE_MAX_KEY, KEYSTORE_MAX_PACKET,
    KEYSTORE_OK, KEYSTORE_READY,
};
use zeroize::Zeroizing;

pub const HEADER: usize = KeystoreHeader::SIZE;
const ENVELOPE_HEADER: usize = 8;
pub const NONCE_SIZE: usize = 12;
pub const TAG_SIZE: usize = 16;
pub const OVERHEAD: usize = ENVELOPE_HEADER + NONCE_SIZE + TAG_SIZE;
pub const MAX_KEY: usize = KEYSTORE_MAX_KEY;
pub const MAX_ENVELOPE: usize = KEYSTORE_MAX_BODY;
pub const MAX_PACKET: usize = KEYSTORE_MAX_PACKET;
const MASTER: u8 = 255;
const MAGIC: &[u8; 4] = KEYSTORE_READY;

#[derive(Debug)]
pub enum Error {
    Invalid,
    Backend,
}

pub trait Backend {
    fn healthy(&self) -> bool {
        true
    }

    fn seal(&self, aad: &[u8], plain: &[u8]) -> Result<([u8; NONCE_SIZE], Vec<u8>), Error>;
    fn open(&self, aad: &[u8], nonce: &[u8; NONCE_SIZE], cipher: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error>;
}

pub fn handle(backend: &impl Backend, packet: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let header = KeystoreHeader::parse(packet)?;
    let input = &packet[HEADER..];
    if header.id == 0 {
        return None;
    }
    let scope = header.scope;
    let length = header.length as usize;
    let result = if length != input.len() || length > MAX_ENVELOPE || header.reserved != 0 {
        Err(Error::Invalid)
    } else {
        match header.code {
            1 if scope < 32 => seal(backend, scope, input),
            2 if scope < 32 => open(backend, scope, input),
            3 if scope == MASTER => seal(backend, scope, input),
            4 if scope == MASTER => open(backend, scope, input),
            _ => Err(Error::Invalid),
        }
    };
    let (status, body) = match result {
        Ok(body) => (KEYSTORE_OK, body),
        Err(Error::Invalid) => (KEYSTORE_INVALID, Zeroizing::default()),
        Err(Error::Backend) => (KEYSTORE_FAILED, Zeroizing::default()),
    };
    let mut reply = Zeroizing::new(Vec::with_capacity(HEADER + body.len()));
    reply.resize(HEADER, 0);
    KeystoreHeader { id: header.id, code: status, scope, reserved: 0, length: body.len() as u32 }.write_to(&mut reply);
    reply.extend_from_slice(&body);
    Some(reply)
}

fn valid_length(scope: u8, length: usize) -> bool {
    if scope == MASTER {
        length == 32
    } else {
        (1..=MAX_KEY).contains(&length)
    }
}

fn envelope_header(scope: u8, length: usize) -> [u8; ENVELOPE_HEADER] {
    let mut header = [0; ENVELOPE_HEADER];
    header[..4].copy_from_slice(MAGIC);
    header[4] = scope;
    header[6..8].copy_from_slice(&(length as u16).to_le_bytes());
    header
}

fn seal(backend: &impl Backend, scope: u8, input: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    if !valid_length(scope, input.len()) {
        return Err(Error::Invalid);
    }
    let header = envelope_header(scope, input.len());
    let mut plain = Zeroizing::new(vec![0; input.len().next_multiple_of(8)]);
    plain[..input.len()].copy_from_slice(input);
    let (nonce, cipher) = backend.seal(&header, &plain)?;
    if cipher.len() != plain.len() + TAG_SIZE {
        return Err(Error::Backend);
    }
    let mut out = Zeroizing::new(Vec::with_capacity(OVERHEAD + plain.len()));
    out.extend_from_slice(&header);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&cipher);
    Ok(out)
}

fn open(backend: &impl Backend, scope: u8, input: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    if !(OVERHEAD + 8..=MAX_ENVELOPE).contains(&input.len()) {
        return Err(Error::Invalid);
    }
    let aad = &input[..ENVELOPE_HEADER];
    let length = usize::from(u16::from_le_bytes([aad[6], aad[7]]));
    if !valid_length(scope, length)
        || aad != envelope_header(scope, length)
        || input.len() != length.next_multiple_of(8) + OVERHEAD
    {
        return Err(Error::Invalid);
    }
    let (nonce, cipher) = input[ENVELOPE_HEADER..].split_at(NONCE_SIZE);
    let mut plain = backend.open(aad, nonce.try_into().map_err(|_| Error::Invalid)?, cipher)?;
    if plain.len() != length.next_multiple_of(8) || plain[length..].iter().any(|&byte| byte != 0) {
        return Err(Error::Backend);
    }
    plain.truncate(length); // the truncated bytes are all zero
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use aes_gcm::Aes256Gcm;
    use std::cell::Cell;

    #[derive(Default)]
    struct Fake(Cell<u32>);
    impl Backend for Fake {
        fn seal(&self, aad: &[u8], plain: &[u8]) -> Result<([u8; NONCE_SIZE], Vec<u8>), Error> {
            let mut nonce = [0; NONCE_SIZE];
            let next = self.0.get();
            self.0.set(next + 1);
            nonce[..4].copy_from_slice(&next.to_le_bytes());
            let aes = Aes256Gcm::new(&[1; 32].into());
            let cipher = aes.encrypt(&nonce.into(), Payload { msg: plain, aad }).map_err(|_| Error::Backend)?;
            Ok((nonce, cipher))
        }

        fn open(&self, aad: &[u8], nonce: &[u8; NONCE_SIZE], cipher: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
            let aes = Aes256Gcm::new(&[1; 32].into());
            aes.decrypt(nonce.into(), Payload { msg: cipher, aad }).map(Zeroizing::new).map_err(|_| Error::Backend)
        }
    }

    #[test]
    fn every_guest_key_length_round_trips_and_has_a_distinct_length_from_legacy() {
        let backend = Fake::default();
        for length in 1..=MAX_KEY {
            let plain = vec![0x51; length];
            let wrapped = seal(&backend, 6, &plain).unwrap();
            assert_eq!(wrapped.len(), length.next_multiple_of(8) + OVERHEAD);
            assert_eq!(wrapped.len() % 8, 4);
            assert_eq!(*open(&backend, 6, &wrapped).unwrap(), plain);
        }
    }

    #[test]
    fn nonce_class_and_header_are_authenticated() {
        let backend = Fake::default();
        let blob = seal(&backend, 6, &[0x55; 32]).unwrap();
        assert_ne!(blob, seal(&backend, 6, &[0x55; 32]).unwrap());
        assert!(open(&backend, 7, &blob).is_err());
        for offset in [4, 6, 8, ENVELOPE_HEADER + NONCE_SIZE, blob.len() - 1] {
            let mut changed = blob.clone();
            changed[offset] ^= 1;
            assert!(open(&backend, changed[4], &changed).is_err());
        }
        assert!(open(&backend, 6, &blob[..blob.len() - 1]).is_err());
    }

    #[test]
    fn master_and_class_scopes_are_separate() {
        let backend = Fake::default();
        let blob = seal(&backend, MASTER, &[3; 32]).unwrap();
        assert_eq!(*open(&backend, MASTER, &blob).unwrap(), [3; 32]);
        assert!(open(&backend, 31, &blob).is_err());
        assert!(seal(&backend, MASTER, &[3; 31]).is_err());
    }

    pub(super) fn packet(op: u16, scope: u8, body: &[u8]) -> Vec<u8> {
        let mut request = 42u64.to_le_bytes().to_vec();
        request.extend_from_slice(&op.to_le_bytes());
        request.extend_from_slice(&[scope, 0]);
        request.extend_from_slice(&(body.len() as u32).to_le_bytes());
        request.extend_from_slice(body);
        request
    }

    #[test]
    fn validates_framing_before_calling_backend() {
        let backend = Fake::default();
        let request = packet(1, 6, &[7; 32]);
        assert!(handle(&backend, &request[..HEADER - 1]).is_none());
        let reply = handle(&backend, &request).unwrap();
        assert_eq!(&reply[..12], &[42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 0]);
        assert_eq!(reply.len(), HEADER + 32 + OVERHEAD);
        for invalid in [&request[..HEADER], &packet(99, 6, &[7; 32]), &packet(3, 6, &[7; 32]), &packet(1, 32, &[7; 32])]
        {
            assert_eq!(&handle(&backend, invalid).unwrap()[8..10], &[1, 0]);
        }
        let mut invalid = request.clone();
        invalid[11] = 1;
        assert_eq!(&handle(&backend, &invalid).unwrap()[8..10], &[1, 0]);
        assert_eq!(backend.0.get(), 1);
        let round_trip = handle(&backend, &packet(2, 6, &reply[HEADER..])).unwrap();
        assert_eq!(&round_trip[HEADER..], &[7; 32]);
    }

    #[test]
    fn envelope_header_bytes_and_overhead_are_pinned() {
        assert_eq!((ENVELOPE_HEADER, NONCE_SIZE, TAG_SIZE, OVERHEAD), (8, 12, 16, 36));
        let backend = Fake::default();
        let first = seal(&backend, 6, &[0x55; 32]).unwrap();
        assert_eq!(&first[..4], b"OKS\x01");
        assert_eq!(&first[4..8], &[6, 0, 32, 0]);
        assert_eq!(&first[8..20], &[0; NONCE_SIZE]);
        let second = seal(&backend, 6, &[0x55; 32]).unwrap();
        assert_eq!(&second[8..12], &1u32.to_le_bytes());
        assert_eq!(&second[12..20], &[0; 8]);
    }

    #[test]
    fn seal_and_open_reject_out_of_range_lengths() {
        struct PadBackend;
        impl Backend for PadBackend {
            fn seal(&self, _aad: &[u8], _plain: &[u8]) -> Result<([u8; NONCE_SIZE], Vec<u8>), Error> {
                Err(Error::Backend)
            }
            fn open(
                &self,
                _aad: &[u8],
                _nonce: &[u8; NONCE_SIZE],
                _cipher: &[u8],
            ) -> Result<Zeroizing<Vec<u8>>, Error> {
                Ok(Zeroizing::new(vec![1; 40]))
            }
        }
        let backend = Fake::default();
        assert!(matches!(seal(&backend, 6, &[]), Err(Error::Invalid)));
        assert!(matches!(seal(&backend, 6, &vec![0; MAX_KEY + 1]), Err(Error::Invalid)));
        assert!(matches!(seal(&backend, MASTER, &[0; 33]), Err(Error::Invalid)));
        assert!(matches!(seal(&backend, MASTER, &vec![0; MAX_KEY]), Err(Error::Invalid)));
        assert!(matches!(open(&backend, 6, &vec![0; MAX_ENVELOPE + 1]), Err(Error::Invalid)));
        let mut blob = seal(&backend, 6, &[0x55; 33]).unwrap();
        assert!(matches!(open(&backend, 6, &blob[..OVERHEAD + 7]), Err(Error::Invalid)));
        blob[5] = 1;
        assert!(matches!(open(&backend, 6, &blob), Err(Error::Invalid)));
        let blob = seal(&backend, 6, &[0x55; 33]).unwrap();
        assert!(matches!(open(&PadBackend, 6, &blob), Err(Error::Backend)));
    }

    #[test]
    fn handle_zero_id_failure_bodies_and_master_codes() {
        struct FailBackend;
        impl Backend for FailBackend {
            fn seal(&self, _aad: &[u8], _plain: &[u8]) -> Result<([u8; NONCE_SIZE], Vec<u8>), Error> {
                Err(Error::Backend)
            }
            fn open(
                &self,
                _aad: &[u8],
                _nonce: &[u8; NONCE_SIZE],
                _cipher: &[u8],
            ) -> Result<Zeroizing<Vec<u8>>, Error> {
                Err(Error::Backend)
            }
        }
        struct ShortBackend;
        impl Backend for ShortBackend {
            fn seal(&self, _aad: &[u8], plain: &[u8]) -> Result<([u8; NONCE_SIZE], Vec<u8>), Error> {
                Ok(([0; NONCE_SIZE], vec![0; plain.len()]))
            }
            fn open(
                &self,
                _aad: &[u8],
                _nonce: &[u8; NONCE_SIZE],
                _cipher: &[u8],
            ) -> Result<Zeroizing<Vec<u8>>, Error> {
                Err(Error::Backend)
            }
        }
        let backend = Fake::default();
        let mut zero_id = packet(1, 6, &[7; 32]);
        zero_id[..8].copy_from_slice(&0u64.to_le_bytes());
        assert!(handle(&backend, &zero_id).is_none());
        // Framing and length rejections: header-only INVALID replies, backend untouched.
        for oversized in [packet(1, 6, &vec![7; MAX_ENVELOPE + 1]), packet(1, 6, &vec![7; MAX_KEY + 1])] {
            let reply = handle(&backend, &oversized).unwrap();
            let header = KeystoreHeader::parse(&reply).unwrap();
            assert_eq!((reply.len(), header.id, header.code, header.length), (HEADER, 42, KEYSTORE_INVALID, 0));
        }
        assert_eq!(backend.0.get(), 0);
        // Backend failures: header-only FAILED replies, from the backend and from a short cipher.
        for reply in [
            handle(&FailBackend, &packet(1, 6, &[7; 32])).unwrap(),
            handle(&ShortBackend, &packet(1, 6, &[7; 32])).unwrap(),
        ] {
            let header = KeystoreHeader::parse(&reply).unwrap();
            assert_eq!((reply.len(), header.code, header.length), (HEADER, KEYSTORE_FAILED, 0));
        }
        // Master seal/open through handle; a class blob does not open as master.
        let sealed = handle(&backend, &packet(3, MASTER, &[3; 32])).unwrap();
        assert_eq!(sealed.len(), HEADER + 32 + OVERHEAD);
        let opened = handle(&backend, &packet(4, MASTER, &sealed[HEADER..])).unwrap();
        assert_eq!(&opened[HEADER..], &[3; 32]);
        let class_blob = handle(&backend, &packet(1, 6, &[3; 32])).unwrap();
        let wrong_scope = handle(&backend, &packet(4, MASTER, &class_blob[HEADER..])).unwrap();
        assert_eq!(KeystoreHeader::parse(&wrong_scope).unwrap().code, KEYSTORE_INVALID);
    }
}
