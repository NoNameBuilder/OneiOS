// SPDX-License-Identifier: MIT
//! One session's private socket to the Keystore 2 helper. The bridge dispatcher only enqueues work.

use crate::proto::*;
use std::io::{self, IoSlice};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use xh_core::{fd, loge};
use zeroize::{Zeroize, Zeroizing};

const QUEUE_LIMIT: usize = 7; // plus the one job in service
const REQUEST_TIME: Duration = Duration::from_millis(600); // includes queue time, guest deadline is 750 ms

type Deliver = Box<dyn FnOnce(Instant, &[u8]) + Send>;

struct Job {
    request: Zeroizing<Vec<u8>>,
    pending: Pending,
    deadline: Instant,
    deliver: Deliver,
}

struct Pending {
    header: KeystoreHeader,
    expected: usize,
}

impl Pending {
    fn parse(packet: &[u8]) -> Option<Self> {
        let body = packet.get(KeystoreHeader::SIZE..)?;
        let header = KeystoreHeader::parse(packet)?;
        if header.id == 0 || header.reserved != 0 || header.length as usize != body.len() {
            return None;
        }
        let valid_plain = |len| match header.scope {
            0..=31 => (1..=KEYSTORE_MAX_KEY).contains(&len),
            255 => len == 32,
            _ => false,
        };
        let expected = match (header.code, header.scope) {
            (KEYSTORE_WRAP, 0..=31) | (3, 255) if valid_plain(body.len()) => {
                body.len().next_multiple_of(8) + KEYSTORE_OVERHEAD
            }
            (KEYSTORE_UNWRAP, 0..=31) | (4, 255) if body.len() <= KEYSTORE_MAX_BODY => {
                let aad = body.get(..8)?;
                let len = u16::from_le_bytes([aad[6], aad[7]]) as usize;
                if !valid_plain(len)
                    || body.len() != len.next_multiple_of(8) + KEYSTORE_OVERHEAD
                    || &aad[..4] != KEYSTORE_READY
                    || aad[4..6] != [header.scope, 0]
                {
                    return None;
                }
                len
            }
            _ => return None,
        };
        Some(Self { header, expected })
    }

    fn accepts(&self, reply: &[u8]) -> bool {
        let Some(header) = KeystoreHeader::parse(reply) else { return false };
        let body = &reply[KeystoreHeader::SIZE..];
        header.id == self.header.id
            && header.scope == self.header.scope
            && header.reserved == 0
            && header.length as usize == body.len()
            && match header.code {
                KEYSTORE_OK if body.len() == self.expected && matches!(self.header.code, 1 | 3) => {
                    &body[..4] == KEYSTORE_READY
                        && body[4..6] == [header.scope, 0]
                        && u16::from_le_bytes([body[6], body[7]]) as u32 == self.header.length
                }
                KEYSTORE_OK => body.len() == self.expected,
                KEYSTORE_INVALID | KEYSTORE_FAILED => body.is_empty(),
                _ => false,
            }
    }
}

fn error_reply(header: KeystoreHeader, code: u16) -> Vec<u8> {
    KeystoreHeader { id: header.id, scope: header.scope, code, ..Default::default() }.to_bytes()
}

#[derive(Clone)]
pub struct Endpoint(Arc<Mutex<Option<SyncSender<Job>>>>);

impl Endpoint {
    pub fn ready(&self) -> bool {
        xh_core::thread::lock(&self.0).is_some()
    }

    /// Submits a complete bridge payload, or returns an immediate header-only failure when the ID is usable.
    pub fn submit(&self, packet: &[u8], deliver: impl FnOnce(Instant, &[u8]) + Send + 'static) -> Option<Vec<u8>> {
        let header = KeystoreHeader::parse(packet)?;
        if header.id == 0 {
            return None;
        }
        let Some(pending) = Pending::parse(packet) else { return Some(error_reply(header, KEYSTORE_INVALID)) };
        if let Some(queue) = xh_core::thread::lock(&self.0).as_ref() {
            let job = Job {
                request: Zeroizing::new(packet.to_vec()),
                pending,
                deadline: Instant::now() + REQUEST_TIME,
                deliver: Box::new(deliver),
            };
            if queue.try_send(job).is_ok() {
                return None;
            }
        }
        Some(error_reply(header, KEYSTORE_FAILED))
    }

    fn close(&self) {
        xh_core::thread::lock(&self.0).take();
    }
}

pub struct Link {
    socket: Arc<OwnedFd>,
    endpoint: Endpoint,
}

impl Link {
    /// Takes the connected socket, requiring the exact readiness frame before creating an endpoint.
    pub fn connect(socket: OwnedFd, startup_timeout: Duration) -> io::Result<Self> {
        let mut ready = Zeroizing::new([0; KEYSTORE_READY.len()]);
        let len = receive(socket.as_fd(), &mut *ready, Instant::now() + startup_timeout)?;
        if len != ready.len() || &*ready != KEYSTORE_READY {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid helper readiness packet"));
        }
        let (tx, rx) = mpsc::sync_channel(QUEUE_LIMIT);
        let endpoint = Endpoint(Arc::new(Mutex::new(Some(tx))));
        let socket = Arc::new(socket);
        let worker_socket = socket.clone();
        let worker_endpoint = endpoint.clone();
        std::thread::Builder::new()
            .name("oneios-keystore".into())
            .spawn(move || work(worker_socket.as_fd(), rx, worker_endpoint))?;
        Ok(Self { socket, endpoint })
    }

    pub fn endpoint(&self) -> Endpoint {
        self.endpoint.clone()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.endpoint.close(); // wakes an idle worker, including while the device still holds a clone
        shutdown(self.socket.as_fd()); // wakes a worker waiting for the helper
    }
}

fn shutdown(socket: BorrowedFd<'_>) {
    // SAFETY: this is our live Unix socket. Shutdown does not release its descriptor.
    unsafe { libc::shutdown(socket.as_raw_fd(), libc::SHUT_RDWR) };
}

fn wait_io<T>(
    socket: BorrowedFd<'_>,
    events: libc::c_short,
    deadline: Instant,
    mut op: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        let mut pfd = libc::pollfd { fd: socket.as_raw_fd(), events, revents: 0 };
        let ms = remaining.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        // SAFETY: pfd is one initialized pollfd for the duration of this call.
        match unsafe { libc::poll(&mut pfd, 1, ms) } {
            0 => return Err(io::Error::from(io::ErrorKind::TimedOut)),
            n if n < 0 => {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err(err);
                }
            }
            _ if pfd.revents & events == 0 => return Err(io::Error::from(io::ErrorKind::BrokenPipe)),
            _ => match op() {
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                result => return result,
            },
        }
    }
}

fn receive(socket: BorrowedFd<'_>, buf: &mut [u8], deadline: Instant) -> io::Result<usize> {
    wait_io(socket, libc::POLLIN, deadline, || {
        let msg = fd::recv_with_fds(socket, buf, 0, libc::MSG_DONTWAIT)?;
        if msg.truncated {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        if msg.length == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        Ok(msg.length)
    })
}

fn exchange(socket: BorrowedFd<'_>, job: &mut Job, reply: &mut [u8]) -> io::Result<usize> {
    let sent = wait_io(socket, libc::POLLOUT, job.deadline, || {
        fd::send_with_fds(socket, &[IoSlice::new(&job.request)], &[], libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL)
    })?;
    if sent != job.request.len() {
        return Err(io::Error::from(io::ErrorKind::WriteZero));
    }
    job.request.zeroize();
    let len = receive(socket, reply, job.deadline)?;
    if !job.pending.accepts(&reply[..len]) {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(len)
}

fn work(socket: BorrowedFd<'_>, rx: Receiver<Job>, endpoint: Endpoint) {
    let mut reply = Zeroizing::new([0; KEYSTORE_MAX_PACKET]);
    while let Ok(mut job) = rx.recv() {
        if !endpoint.ready() {
            break;
        }
        if Instant::now() >= job.deadline {
            // Expired before the helper saw it. Leave the transport available for newer requests.
            continue;
        }
        match exchange(socket, &mut job, &mut *reply) {
            Ok(n) => {
                (job.deliver)(job.deadline, &reply[..n]);
                reply[..n].zeroize();
            }
            Err(err) => {
                reply.zeroize();
                job.request.zeroize();
                if endpoint.ready() {
                    endpoint.close();
                    shutdown(socket);
                    loge!("keystore-tee: helper transport closed ({})", err);
                    (job.deliver)(job.deadline, &error_reply(job.pending.header, KEYSTORE_FAILED));
                    // close() dropped the only sender. Fail remaining live requests without using the socket.
                    for mut job in rx {
                        job.request.zeroize();
                        (job.deliver)(job.deadline, &error_reply(job.pending.header, KEYSTORE_FAILED));
                    }
                }
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sockets() -> (OwnedFd, OwnedFd) {
        fd::socket_pair(libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC).unwrap()
    }

    fn send(socket: &OwnedFd, data: &[u8]) {
        assert_eq!(
            fd::send_with_fds(socket.as_fd(), &[IoSlice::new(data)], &[], libc::MSG_NOSIGNAL).unwrap(),
            data.len()
        );
    }

    fn wrap(id: u64) -> Vec<u8> {
        let mut request = KeystoreHeader { id, code: 1, scope: 6, reserved: 0, length: 32 }.to_bytes();
        request.extend_from_slice(&[4; 32]);
        request
    }

    fn packet(header: KeystoreHeader, body: &[u8]) -> Vec<u8> {
        let mut out = header.to_bytes();
        out.extend_from_slice(body);
        out
    }

    fn wrap_reply(id: u64) -> Vec<u8> {
        let mut body = vec![7; 32usize.next_multiple_of(8) + KEYSTORE_OVERHEAD];
        body[..4].copy_from_slice(KEYSTORE_READY);
        body[4] = 6;
        body[5] = 0;
        body[6..8].copy_from_slice(&32u16.to_le_bytes());
        packet(KeystoreHeader { id, code: KEYSTORE_OK, scope: 6, reserved: 0, length: body.len() as u32 }, &body)
    }

    fn unwrap_request(id: u64) -> Vec<u8> {
        let mut envelope = vec![9; 32 + KEYSTORE_OVERHEAD];
        envelope[..4].copy_from_slice(KEYSTORE_READY);
        envelope[4] = 6;
        envelope[5] = 0;
        envelope[6..8].copy_from_slice(&32u16.to_le_bytes());
        packet(KeystoreHeader { id, code: 2, scope: 6, reserved: 0, length: envelope.len() as u32 }, &envelope)
    }

    #[test]
    fn requires_exact_ready_packet() {
        let (host, helper) = sockets();
        send(&helper, b"OKS\x01x");
        assert_eq!(Link::connect(host, Duration::from_secs(1)).err().unwrap().kind(), io::ErrorKind::InvalidData);
        let (host, _helper) = sockets();
        assert_eq!(Link::connect(host, Duration::ZERO).err().unwrap().kind(), io::ErrorKind::TimedOut);
        // Right length, wrong contents; and EOF before any packet.
        let (host, helper) = sockets();
        send(&helper, b"OKS\x02");
        assert_eq!(Link::connect(host, Duration::from_secs(1)).err().unwrap().kind(), io::ErrorKind::InvalidData);
        let (host, helper) = sockets();
        drop(helper);
        assert_eq!(Link::connect(host, Duration::from_secs(1)).err().unwrap().kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn queue_saturates_and_a_mismatched_reply_closes_the_endpoint() {
        let (host, helper) = sockets();
        send(&helper, KEYSTORE_READY);
        let link = Link::connect(host, Duration::from_secs(1)).unwrap();
        let endpoint = link.endpoint();
        let (tx, rx) = mpsc::channel();
        let submit = |id| {
            let tx = tx.clone();
            endpoint.submit(&wrap(id), move |_, reply| tx.send(KeystoreHeader::read_from(reply)).unwrap())
        };
        assert!(submit(1).is_none());
        let mut buf = [0; KEYSTORE_MAX_PACKET];
        let len = receive(helper.as_fd(), &mut buf, Instant::now() + Duration::from_secs(1)).unwrap();
        assert_eq!(&buf[..len], wrap(1));
        for id in 2..=8 {
            assert!(submit(id).is_none());
        }
        let busy = submit(9).unwrap();
        assert_eq!(KeystoreHeader::read_from(&busy).code, KEYSTORE_FAILED);

        send(&helper, &error_reply(KeystoreHeader { id: 99, scope: 6, ..Default::default() }, KEYSTORE_FAILED));
        for id in 1..=8 {
            let failed = rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!((failed.id, failed.code), (id, KEYSTORE_FAILED));
        }
        assert!(!endpoint.ready());
        assert!(submit(10).is_some());
    }

    #[test]
    fn a_valid_unwrap_reply_is_delivered_and_carries_only_its_plaintext() {
        let (host, helper) = sockets();
        send(&helper, KEYSTORE_READY);
        let link = Link::connect(host, Duration::from_secs(1)).unwrap();
        let endpoint = link.endpoint();
        let mut envelope = [0; 32 + KEYSTORE_OVERHEAD];
        envelope[..4].copy_from_slice(KEYSTORE_READY);
        envelope[4] = 6;
        envelope[6] = 32;
        let header = KeystoreHeader { id: 5, code: 2, scope: 6, reserved: 0, length: envelope.len() as u32 };
        let mut request = header.to_bytes();
        request.extend_from_slice(&envelope);
        let (tx, rx) = mpsc::channel();
        assert!(endpoint.submit(&request, move |_, reply| tx.send(reply.to_vec()).unwrap()).is_none());

        let mut buf = [0; KEYSTORE_MAX_PACKET];
        let len = receive(helper.as_fd(), &mut buf, Instant::now() + Duration::from_secs(1)).unwrap();
        assert_eq!(&buf[..len], request);
        let mut reply = KeystoreHeader { code: KEYSTORE_OK, length: 32, ..header }.to_bytes();
        reply.extend_from_slice(&[7; 32]);
        send(&helper, &reply);
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), reply);
        assert!(endpoint.ready());
    }

    #[test]
    fn dropping_link_disconnects_the_socket_despite_an_endpoint_clone() {
        let (host, helper) = sockets();
        send(&helper, KEYSTORE_READY);
        let link = Link::connect(host, Duration::from_secs(1)).unwrap();
        let endpoint = link.endpoint();
        assert!(endpoint.ready());
        drop(link);
        assert!(!endpoint.ready());
        let mut buf = [0; 4];
        assert_eq!(
            receive(helper.as_fd(), &mut buf, Instant::now() + Duration::from_secs(1)).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn submit_rejects_unusable_packets_before_the_queue() {
        let (host, helper) = sockets();
        send(&helper, KEYSTORE_READY);
        let link = Link::connect(host, Duration::from_secs(1)).unwrap();
        let endpoint = link.endpoint();
        let invalid = |packet: &[u8]| {
            let reply = endpoint.submit(packet, |_, _| {}).expect("usable id gets an immediate reply");
            (KeystoreHeader::read_from(&reply).id, KeystoreHeader::read_from(&reply).code)
        };
        // No parseable header or a zero id: no reply can be addressed.
        assert!(endpoint.submit(&[1, 2, 3], |_, _| {}).is_none());
        assert!(endpoint
            .submit(&packet(KeystoreHeader { id: 0, code: 1, scope: 6, reserved: 0, length: 32 }, &[4; 32]), |_, _| {})
            .is_none());
        // Header fields that disagree with the body or the scope rules.
        assert_eq!(
            invalid(&packet(KeystoreHeader { id: 1, code: 1, scope: 6, reserved: 1, length: 32 }, &[4; 32])),
            (1, KEYSTORE_INVALID)
        );
        assert_eq!(
            invalid(&packet(KeystoreHeader { id: 1, code: 1, scope: 6, reserved: 0, length: 31 }, &[4; 32])),
            (1, KEYSTORE_INVALID)
        );
        assert_eq!(
            invalid(&packet(KeystoreHeader { id: 1, code: 1, scope: 32, reserved: 0, length: 32 }, &[4; 32])),
            (1, KEYSTORE_INVALID)
        );
        assert_eq!(
            invalid(&packet(KeystoreHeader { id: 1, code: 1, scope: 255, reserved: 0, length: 32 }, &[4; 32])),
            (1, KEYSTORE_INVALID)
        );
        assert_eq!(
            invalid(&packet(KeystoreHeader { id: 1, code: 3, scope: 255, reserved: 0, length: 16 }, &[4; 16])),
            (1, KEYSTORE_INVALID)
        );
        // Unwrap envelopes: truncated AAD, wrong magic, wrong AAD scope byte.
        assert_eq!(
            invalid(&packet(KeystoreHeader { id: 1, code: 2, scope: 6, reserved: 0, length: 4 }, &[4; 4])),
            (1, KEYSTORE_INVALID)
        );
        let mut bad_magic = unwrap_request(1);
        bad_magic[KeystoreHeader::SIZE] = 0;
        assert_eq!(invalid(&bad_magic), (1, KEYSTORE_INVALID));
        let mut bad_aad_scope = unwrap_request(1);
        bad_aad_scope[KeystoreHeader::SIZE + 4] = 7;
        assert_eq!(invalid(&bad_aad_scope), (1, KEYSTORE_INVALID));
        assert!(endpoint.ready());
    }

    #[test]
    fn accepts_validates_every_reply_field() {
        let pending = Pending::parse(&wrap(1)).unwrap();
        let ok = wrap_reply(1);
        let body = &ok[KeystoreHeader::SIZE..];
        assert!(pending.accepts(&ok));
        let reply = |id, code, scope, reserved, length: u32, body: &[u8]| {
            packet(KeystoreHeader { id, code, scope, reserved, length }, body)
        };
        assert!(!pending.accepts(&reply(2, KEYSTORE_OK, 6, 0, 68, body)));
        assert!(!pending.accepts(&reply(1, KEYSTORE_OK, 5, 0, 68, body)));
        assert!(!pending.accepts(&reply(1, KEYSTORE_OK, 6, 1, 68, body)));
        assert!(!pending.accepts(&reply(1, KEYSTORE_OK, 6, 0, 67, body)));
        assert!(!pending.accepts(&reply(1, KEYSTORE_OK, 6, 0, 67, &body[..67])));
        let mut bad_magic = body.to_vec();
        bad_magic[0] = 0;
        assert!(!pending.accepts(&reply(1, KEYSTORE_OK, 6, 0, 68, &bad_magic)));
        let mut bad_envelope_scope = body.to_vec();
        bad_envelope_scope[4] = 7;
        assert!(!pending.accepts(&reply(1, KEYSTORE_OK, 6, 0, 68, &bad_envelope_scope)));
        let mut bad_envelope_len = body.to_vec();
        bad_envelope_len[6..8].copy_from_slice(&16u16.to_le_bytes());
        assert!(!pending.accepts(&reply(1, KEYSTORE_OK, 6, 0, 68, &bad_envelope_len)));
        // Matching error replies carry no body; anything else is refused.
        assert!(pending.accepts(&reply(1, KEYSTORE_INVALID, 6, 0, 0, &[])));
        assert!(pending.accepts(&reply(1, KEYSTORE_FAILED, 6, 0, 0, &[])));
        assert!(!pending.accepts(&reply(1, KEYSTORE_INVALID, 6, 0, 1, &[0])));
        assert!(!pending.accepts(&reply(1, 9, 6, 0, 0, &[])));
        // Unwrap replies are plaintext of the AAD-declared length.
        let unwrap = Pending::parse(&unwrap_request(5)).unwrap();
        assert!(unwrap.accepts(&reply(5, KEYSTORE_OK, 6, 0, 32, &[7; 32])));
        assert!(!unwrap.accepts(&reply(5, KEYSTORE_OK, 6, 0, 31, &[7; 31])));
    }

    #[test]
    fn expired_job_is_skipped_and_the_transport_lives_on() {
        let (host, helper) = sockets();
        send(&helper, KEYSTORE_READY);
        let link = Link::connect(host, Duration::from_secs(1)).unwrap();
        let endpoint = link.endpoint();
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let expired_tx = tx.clone();
        let expired = Job {
            request: Zeroizing::new(wrap(2)),
            pending: Pending::parse(&wrap(2)).unwrap(),
            deadline: Instant::now() - Duration::from_secs(1),
            deliver: Box::new(move |_, _| {
                expired_tx.send(vec![0xff]).unwrap();
            }),
        };
        xh_core::thread::lock(&endpoint.0).as_ref().unwrap().try_send(expired).unwrap();
        let live_tx = tx.clone();
        assert!(endpoint.submit(&wrap(3), move |_, reply| live_tx.send(reply.to_vec()).unwrap()).is_none());
        let mut buf = [0; KEYSTORE_MAX_PACKET];
        let len = receive(helper.as_fd(), &mut buf, Instant::now() + Duration::from_secs(1)).unwrap();
        assert_eq!(&buf[..len], wrap(3));
        send(&helper, &wrap_reply(3));
        assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), wrap_reply(3));
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(endpoint.ready());
    }

    #[test]
    fn helper_eof_fails_the_in_flight_job_and_closes_the_endpoint() {
        let (host, helper) = sockets();
        send(&helper, KEYSTORE_READY);
        let link = Link::connect(host, Duration::from_secs(1)).unwrap();
        let endpoint = link.endpoint();
        let (tx, rx) = mpsc::channel();
        assert!(endpoint
            .submit(&wrap(1), move |_, reply| tx.send(KeystoreHeader::read_from(reply)).unwrap())
            .is_none());
        let mut buf = [0; KEYSTORE_MAX_PACKET];
        let len = receive(helper.as_fd(), &mut buf, Instant::now() + Duration::from_secs(1)).unwrap();
        assert_eq!(&buf[..len], wrap(1));
        drop(helper);
        let failed = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!((failed.id, failed.code), (1, KEYSTORE_FAILED));
        assert!(!endpoint.ready());
    }

    #[test]
    fn exchange_zeroizes_the_request_after_sending() {
        let (host, helper) = sockets();
        let mut job = Job {
            request: Zeroizing::new(wrap(1)),
            pending: Pending::parse(&wrap(1)).unwrap(),
            deadline: Instant::now() + Duration::from_secs(5),
            deliver: Box::new(|_, _| {}),
        };
        let responder = std::thread::spawn(move || {
            let mut buf = [0; KEYSTORE_MAX_PACKET];
            let len = receive(helper.as_fd(), &mut buf, Instant::now() + Duration::from_secs(5)).unwrap();
            assert_eq!(&buf[..len], wrap(1));
            send(&helper, &wrap_reply(1));
        });
        let mut reply = [0; KEYSTORE_MAX_PACKET];
        let n = exchange(host.as_fd(), &mut job, &mut reply).unwrap();
        assert_eq!(&reply[..n], &wrap_reply(1)[..]);
        assert!(job.request.iter().all(|&byte| byte == 0));
        responder.join().unwrap();
    }
}
