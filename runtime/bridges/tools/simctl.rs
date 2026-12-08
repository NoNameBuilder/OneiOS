// SPDX-License-Identifier: MIT
//! simctl: the phone's real SIM and cellular state, read from the Qualcomm modem over QRTR/QMI beside One UI
//! (root, no session, no guest). Read only: it allocates its own QMI clients for UIM and NAS, asks, and releases
//! them; the modem's own clients (rild) are not touched, and nothing is written to the SIM or the modem.
//!   simctl            every QMI service the modem offers this process (wds, dms, nas, uim), then UIM Get Card
//!                     Status (SIM present/absent and the raw status bytes) and NAS signal strength + serving
//!                     system (registration, attach, radio, RSSI).
//! Ends with "ok" when the card status answered, else "failed" (the per-service lines say how far it got).

use onebridges::log::{set_sink, Level, Sink};
use onebridges::sensors::qrtr::Socket;
use onebridges::telephony::{self, Client, ASK, NAS_GET_SERVING_SYSTEM, NAS_GET_SIGNAL_STRENGTH, UIM_GET_CARD_STATUS};
use std::sync::Arc;
use std::time::Duration;

fn main() {
    set_sink(Sink::Custom(Arc::new(|level: Level, line: &str| {
        println!("  {}{line}", if level == Level::Error { "error: " } else { "" })
    })));
    let timeout = Duration::from_secs(3);
    let socket = match Socket::open() {
        Ok(s) => s,
        Err(e) => {
            println!(
                "sim: socket(AF_QIPCRTR): {} ({}): this process cannot reach QRTR",
                telephony::io_text(&e),
                e.raw_os_error().unwrap_or(0)
            );
            println!("failed");
            std::process::exit(1);
        }
    };
    println!("sim: local node {}, our port {:#x}", socket.node, socket.port);
    let list = match socket.lookup(0, timeout) {
        Ok(l) => l,
        Err(e) => {
            println!("sim: the name server did not answer a lookup: {}", telephony::io_text(&e));
            println!("failed");
            std::process::exit(1);
        }
    };
    let mut rc = 1;
    for (svc, name) in ASK {
        match list.iter().find(|s| s.service == svc) {
            Some(s) => println!(
                "sim: {name} (service {svc}): offered at node {} port {:#x} (version {}, instance {})",
                s.node,
                s.port,
                s.version(),
                s.instance_id()
            ),
            None => println!("sim: {name} (service {svc}): not offered to this process"),
        }
    }
    // UIM: the SIM itself.
    if let Some(s) = list.iter().find(|s| s.service == telephony::SVC_UIM).copied() {
        let sock = match Socket::open() {
            Ok(s2) => s2,
            Err(e) => {
                println!("sim: uim: socket: {}", telephony::io_text(&e));
                println!("failed");
                std::process::exit(1);
            }
        };
        match Client::alloc(sock, s, telephony::SVC_UIM, timeout) {
            Ok(mut c) => {
                println!("sim: uim: client {} allocated", c.client_id);
                match c.ask(UIM_GET_CARD_STATUS, &[], timeout) {
                    Ok(r) => {
                        rc = 0;
                        match r.get(0x01) {
                            Some(v) => println!("sim: uim: card status: {}", telephony::describe_card_status(v)),
                            None => println!("sim: uim: card status answered with no TLV 0x01: {:?}", r.tlvs),
                        }
                    }
                    Err(why) => println!("sim: uim: get card status: {why}"),
                }
                c.release();
            }
            Err(why) => println!("sim: uim: {why}"),
        }
    }
    // NAS: registration and signal.
    if let Some(s) = list.iter().find(|s| s.service == telephony::SVC_NAS).copied() {
        match Socket::open().map_err(|e| telephony::io_text(&e)).and_then(|sock| {
            Client::alloc(sock, s, telephony::SVC_NAS, timeout).map_err(|why| why)
        }) {
            Ok(mut c) => {
                println!("sim: nas: client {} allocated", c.client_id);
                match c.ask(NAS_GET_SIGNAL_STRENGTH, &[], timeout) {
                    Ok(r) => println!("sim: nas: signal: {}", telephony::describe_signal(&r)),
                    Err(why) => println!("sim: nas: get signal strength: {why}"),
                }
                match c.ask(NAS_GET_SERVING_SYSTEM, &[], timeout) {
                    Ok(r) => println!("sim: nas: serving: {}", telephony::describe_serving(&r)),
                    Err(why) => println!("sim: nas: get serving system: {why}"),
                }
                c.release();
            }
            Err(why) => println!("sim: nas: {why}"),
        }
    }
    println!("{}", if rc == 0 { "ok" } else { "failed" });
    std::process::exit(rc);
}
