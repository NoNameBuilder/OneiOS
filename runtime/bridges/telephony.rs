// SPDX-License-Identifier: MIT
//! The phone's modem (Qualcomm, SM8750) read the way Android's RIL reads it: QMI over QRTR, from a root process
//! beside One UI (no session needed). This is the genuine SIM path: the UICC lives in the modem, and the modem
//! answers UIM/NAS QMI to the application processor; nothing here pretends to be Apple's baseband. What iOS's
//! CommCenter does with SIM state is a separate, guest-side boundary (docs/hardware.md 7j: Apple's BHIDevice
//! protocol); this module only proves and reads the modem side, for simctl and for a future bridge.
//!
//! Read only: allocate a QMI client for a service, ask, release the client. The modem's own clients (rild and
//! friends) are untouched: QMI serves every client its own way, and our socket closing ends our client.
//! [U] The alloc handshake and TLV layouts follow the QMI spec as libqmi implements them; the phone proof is
//! `simctl` beside One UI (its output decides the framing if the modem refuses).

use crate::sensors::qrtr::{Server, Socket};
use std::io;
use std::time::{Duration, Instant};

/// QMI service ids (the QRTR service numbers of the modem's QMI services).
pub const SVC_WDS: u32 = 1;
pub const SVC_DMS: u32 = 2;
pub const SVC_NAS: u32 = 3;
pub const SVC_UIM: u32 = 11;

/// QMICTL messages.
const CTL_ALLOC_CLIENT: u16 = 0x0022;
const CTL_RELEASE_CLIENT: u16 = 0x0023;
/// UIM: Get Card Status.
pub const UIM_GET_CARD_STATUS: u16 = 0x002f;
/// NAS: Get Signal Strength / Get Serving System.
pub const NAS_GET_SIGNAL_STRENGTH: u16 = 0x0020;
pub const NAS_GET_SERVING_SYSTEM: u16 = 0x0024;

const KIND_REQUEST: u8 = 0;
const KIND_RESPONSE: u8 = 2;

/// One QMI message for the modem: ctl_flags (message type in bits 0..2, client id in bits 4..7), txn, id, length,
/// TLVs. The SNS framing (sensors/sns.rs) is the client-id-0 case of this.
pub fn qmi_message(client_id: u8, txn: u16, id: u16, tlvs: &[(u8, &[u8])]) -> Option<Vec<u8>> {
    let mut b = vec![(client_id << 4) | KIND_REQUEST];
    b.extend_from_slice(&txn.to_le_bytes());
    b.extend_from_slice(&id.to_le_bytes());
    b.extend_from_slice(&[0, 0]);
    for (t, v) in tlvs {
        b.push(*t);
        b.extend_from_slice(&u16::try_from(v.len()).ok()?.to_le_bytes());
        b.extend_from_slice(v);
    }
    let len = u16::try_from(b.len() - 7).ok()?;
    b[5..7].copy_from_slice(&len.to_le_bytes());
    Some(b)
}

/// A received QMI message, TLVs already split (a truncated tail ends the list, never panics).
#[derive(Clone, Debug, Default)]
pub struct Message {
    pub id: u16,
    pub txn: u16,
    /// TLV 0x02: (result, error); result 0 is success.
    pub result: Option<(u16, u16)>,
    pub tlvs: Vec<(u8, Vec<u8>)>,
}

impl Message {
    pub fn parse(d: &[u8]) -> Option<Message> {
        if d.len() < 7 || d[0] & 0x07 != KIND_RESPONSE {
            return None;
        }
        let len = usize::from(u16::from_le_bytes([d[5], d[6]])).min(d.len() - 7);
        let mut tlvs = Vec::new();
        let (mut o, end) = (7usize, 7 + len);
        while o + 3 <= end {
            let l = usize::from(u16::from_le_bytes([d[o + 1], d[o + 2]]));
            if o + 3 + l > end {
                break;
            }
            tlvs.push((d[o], d[o + 3..o + 3 + l].to_vec()));
            o += 3 + l;
        }
        let result = tlvs.iter().find(|(t, _)| *t == 0x02).and_then(|(_, v)| {
            (v.len() >= 4).then_some((u16::from_le_bytes([v[0], v[1]]), u16::from_le_bytes([v[2], v[3]])))
        });
        Some(Message {
            id: u16::from_le_bytes([d[3], d[4]]),
            txn: u16::from_le_bytes([d[1], d[2]]),
            result,
            tlvs,
        })
    }

    pub fn get(&self, t: u8) -> Option<&[u8]> {
        self.tlvs.iter().find(|(x, _)| *x == t).map(|(_, v)| v.as_slice())
    }
}

/// A QMI client of one modem service, on our QRTR socket.
pub struct Client {
    socket: Socket,
    server: Server,
    service: u32,
    pub client_id: u8,
    txn: u16,
}

impl Client {
    /// Allocates a client for `service` at `server` (from a QRTR lookup). The modem answers on that server's
    /// port; replies from elsewhere are ignored while waiting.
    pub fn alloc(socket: Socket, server: Server, service: u32, timeout: Duration) -> Result<Client, String> {
        let mut c = Client { socket, server, service, client_id: 0, txn: 0 };
        let req_tlv = [service as u8, 0];
        let r = c.request(CTL_ALLOC_CLIENT, &[(0x01, &req_tlv[..])], 0, timeout)?;
        c.check(&r, "allocate client")?;
        c.client_id = r
            .get(0x10)
            .and_then(|v| v.first().copied())
            .ok_or_else(|| "allocate client: no client id (TLV 0x10) in the answer".to_string())?;
        Ok(c)
    }

    fn check(&self, r: &Message, what: &str) -> Result<(), String> {
        match r.result {
            Some((0, _)) => Ok(()),
            Some((result, error)) => Err(format!("{what}: QMI result {result} error {error:#x}")),
            None => Err(format!("{what}: the answer carries no result TLV")),
        }
    }

    /// One request and its response (any client id but the allocated one is passed as 0 by the caller).
    pub fn request(
        &mut self,
        id: u16,
        tlvs: &[(u8, &[u8])],
        client_id: u8,
        timeout: Duration,
    ) -> Result<Message, String> {
        let txn = self.txn.wrapping_add(1).max(1);
        self.txn = txn;
        let msg = qmi_message(client_id, txn, id, tlvs).ok_or("request too long")?;
        self.socket
            .send(self.server.node, self.server.port, &msg)
            .map_err(|e| format!("send: {}", xh_core::sys::error_text(&e)))?;
        let deadline = Instant::now() + timeout;
        let mut buf = vec![0u8; 4096];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("no answer to message {id:#06x}"));
            }
            let Some(p) = self.socket.recv(&mut buf, Some(left)).map_err(|e| xh_core::sys::error_text(&e))? else {
                continue;
            };
            if p.port != self.server.port || p.node != self.server.node {
                continue;
            }
            let Some(r) = Message::parse(&buf[..p.len]) else { continue };
            if r.id == id && r.txn == txn {
                return Ok(r);
            }
        }
    }

    /// Asks `id` as our allocated client and requires QMI success.
    pub fn ask(&mut self, id: u16, tlvs: &[(u8, &[u8])], timeout: Duration) -> Result<Message, String> {
        let cid = self.client_id;
        let r = self.request(id, tlvs, cid, timeout)?;
        self.check(&r, "request")?;
        Ok(r)
    }

    /// Releases our client (best effort: the socket closing ends it anyway).
    pub fn release(&mut self) {
        let cid = self.client_id;
        let tlv = [self.service as u8, cid];
        let _ = self.request(CTL_RELEASE_CLIENT, &[(0x01, &tlv[..])], 0, Duration::from_millis(300));
    }
}

pub fn hex(v: &[u8]) -> String {
    v.iter().map(|b| format!("{b:02x}")).collect()
}

/// UIM Get Card Status, TLV 0x01 decoded as far as the spec is certain: card_state, pin state and retries, then
/// the app count; the rest is shown raw so a wrong offset is visible on the phone, not hidden.
pub fn describe_card_status(v: &[u8]) -> String {
    if v.len() < 6 {
        return format!("short ({} bytes): {}", v.len(), hex(v));
    }
    let state = match v[0] {
        0 => "absent",
        1 => "present",
        2 => "error",
        _ => "?", 
    };
    format!(
        "card_state {} ({state}), next bytes {:?} (raw: {})",
        v[0],
        &v[1..v.len().min(10)],
        hex(&v[..v.len().min(48)])
    )
}

/// NAS Get Signal Strength: TLV 0x01 is the serving radio's RSSI (dBm, signed) on current techs.
pub fn describe_signal(r: &Message) -> String {
    match r.get(0x01).and_then(|v| v.first()) {
        Some(b) => format!("rssi {} dBm", i8::from_le_bytes([*b])),
        None => "no RSSI TLV".to_string(),
    }
}

/// NAS Get Serving System, TLV 0x02: registration, CS/PS attach, selected network, radio list.
pub fn describe_serving(r: &Message) -> String {
    let Some(v) = r.get(0x02) else { return "no serving TLV (0x02)".to_string() };
    if v.len() < 5 {
        return format!("short ({} bytes): {}", v.len(), hex(v));
    }
    let reg = match v[0] {
        0 => "not registered",
        1 => "registered (home)",
        2 => "searching",
        3 => "denied",
        5 => "roaming",
        _ => "?",
    };
    format!(
        "registration {} ({}), cs_attach {}, ps_attach {}, selected_network {}, radios {:?} (raw: {})",
        v[0],
        reg,
        v[1],
        v[2],
        v[3],
        &v[5..5 + usize::from(v[4]).min(v.len().saturating_sub(5))],
        hex(&v[..v.len().min(32)])
    )
}

/// The modem services simctl asks about, with their names.
pub const ASK: [(u32, &str); 4] = [(SVC_WDS, "wds"), (SVC_DMS, "dms"), (SVC_NAS, "nas"), (SVC_UIM, "uim")];

pub fn io_text(e: &io::Error) -> String {
    xh_core::sys::error_text(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(id: u16, txn: u16, tlvs: &[(u8, &[u8])], client_id: u8) -> Vec<u8> {
        let mut b = vec![(client_id << 4) | KIND_RESPONSE];
        b.extend_from_slice(&txn.to_le_bytes());
        b.extend_from_slice(&id.to_le_bytes());
        b.extend_from_slice(&[0, 0]);
        for (t, v) in tlvs {
            b.push(*t);
            b.extend_from_slice(&(v.len() as u16).to_le_bytes());
            b.extend_from_slice(v);
        }
        let len = (b.len() - 7) as u16;
        b[5..7].copy_from_slice(&len.to_le_bytes());
        b
    }

    #[test]
    fn message_roundtrip_and_result() {
        let ok = response(0x0022, 7, &[(0x02, &[0, 0, 0, 0]), (0x10, &[42])], 0);
        let m = Message::parse(&ok).unwrap();
        assert_eq!((m.id, m.txn, m.result), (0x0022, 7, Some((0, 0))));
        assert_eq!(m.get(0x10), Some(&[42][..]));
        // a request kind and a truncated tail are refused or cut, never a panic
        let mut req = ok.clone();
        req[0] = 0;
        assert!(Message::parse(&req).is_none());
        let cut = &ok[..ok.len() - 2];
        let m = Message::parse(cut).unwrap();
        assert_eq!(m.result, Some((0, 0)));
        assert!(Message::parse(&ok[..5]).is_none());
    }

    #[test]
    fn request_framing_carries_client_id() {
        let m = qmi_message(42, 9, UIM_GET_CARD_STATUS, &[]).unwrap();
        assert_eq!(m[0], (42 << 4) | KIND_REQUEST);
        assert_eq!(u16::from_le_bytes([m[3], m[4]]), UIM_GET_CARD_STATUS);
    }

    #[test]
    fn card_status_and_serving_decode() {
        // card_state present, upin verified-ish bytes, 1 app follows
        let s = describe_card_status(&[1, 0, 3, 3, 10, 0, 5, 1, 2, 0]);
        assert!(s.contains("present") && s.contains("card_state 1"), "{s}");
        let r = Message::parse(&response(NAS_GET_SERVING_SYSTEM, 1, &[(0x02, &[1, 1, 1, 0, 2, 16, 14])], 3)).unwrap();
        let d = describe_serving(&r);
        assert!(d.contains("registered (home)") && d.contains("[16, 14]"), "{d}");
        let sig = Message::parse(&response(NAS_GET_SIGNAL_STRENGTH, 1, &[(0x01, &[0xd8])], 3)).unwrap();
        assert_eq!(describe_signal(&sig), "rssi -40 dBm");
    }
}
