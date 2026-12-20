//! Localhost stand-ins for the two timestamp providers. They are not those
//! providers. The password is an argument of the ask and is not written into
//! the request.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rcgen::KeyPair;
use xlarge_qualified::{FakeTimestamp, Provider, Timestamp, granted_response, request_imprint};

use crate::fixture;

/// The laboratory's own timestamp account, for this walk only.
pub(crate) const LAB_USER: &str = "lab-stamp";
pub(crate) const LAB_PASSWORD: &str = "lab-stamp-secret";

/// One stand-in that is listening. The address and the recorded body are
/// read by this crate's test; the server only needs the listener to stay up.
#[allow(dead_code)]
pub(crate) struct Started {
    pub addr: SocketAddr,
    seen: Arc<Mutex<Vec<u8>>>,
}

impl Started {
    /// The request bodies this stand-in was given.
    #[allow(dead_code)]
    pub(crate) fn seen(&self) -> Vec<u8> {
        self.seen.lock().expect("the stamp record").clone()
    }
}

/// Listen on 127.0.0.1 and answer with a real token, or with nothing when
/// `silent` is set. `port` 0 asks the kernel for one. The flag is this
/// listener's own: a later change does not reach a listener started this way.
/// The walk uses [`start_shared`] so one switch moves both providers.
#[cfg(test)]
pub(crate) fn start(port: u16, silent: bool) -> Result<Started, String> {
    start_shared(port, Arc::new(AtomicBool::new(silent)))
}

/// The same listener, reading `silent` on each request. The walk flips one
/// flag and both providers follow, without a second process.
pub(crate) fn start_shared(port: u16, silent: Arc<AtomicBool>) -> Result<Started, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .map_err(|err| format!("the timestamp stand-in could not listen: {err}"))?;
    let addr = listener
        .local_addr()
        .map_err(|err| format!("the timestamp stand-in has no address: {err}"))?;
    let stamp = mint_stamp()?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    std::thread::spawn(move || serve(listener, silent, stamp, recorded));
    Ok(Started { addr, seen })
}

fn mint_stamp() -> Result<FakeTimestamp, String> {
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
        .map_err(|_| "the timestamp key could not be made".to_string())?;
    let cert = fixture::timestamp_certificate(&key)
        .map_err(|err| err.to_string())?
        .der()
        .to_vec();
    FakeTimestamp::with_key(key.serialized_der(), &cert).map_err(|err| err.to_string())
}

fn serve(
    listener: TcpListener,
    silent: Arc<AtomicBool>,
    stamp: FakeTimestamp,
    seen: Arc<Mutex<Vec<u8>>>,
) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let Some(body) = read_body(&mut stream) else {
            continue;
        };
        if let Ok(mut record) = seen.lock() {
            record.extend_from_slice(&body);
        }
        if silent.load(Ordering::Relaxed) {
            let _ = write_response(&mut stream, 503, "Service Unavailable", &[]);
            continue;
        }
        let Some(imprint) = request_imprint(&body) else {
            let _ = write_response(&mut stream, 400, "Bad Request", &[]);
            continue;
        };
        let Ok(token) = stamp.stamp(&imprint) else {
            let _ = write_response(&mut stream, 503, "Service Unavailable", &[]);
            continue;
        };
        let _ = write_response(&mut stream, 200, "OK", &granted_response(&token));
    }
}

fn read_body(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        let Some(end) = header_end(&buf) else {
            if buf.len() > 65_536 {
                return None;
            }
            continue;
        };
        let length = content_length(&buf[..end]);
        if length > 65_536 {
            return None;
        }
        while buf.len() < end + length {
            let n = stream.read(&mut tmp).ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        return Some(buf[end..end + length].to_vec());
    }
}

fn header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|at| at + 4)
}

fn content_length(headers: &[u8]) -> usize {
    let text = String::from_utf8_lossy(headers);
    for line in text.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("content-length") {
            return value.trim().parse().unwrap_or(0);
        }
    }
    0
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/timestamp-reply\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    Ok(())
}

/// A provider that posts the timestamp request and returns the body when the
/// stand-in answers. The username and the password are not sent and not logged.
pub(crate) struct HttpStamp {
    url: String,
}

impl HttpStamp {
    pub(crate) fn new(url: impl Into<String>) -> Self {
        Self { url: url.into() }
    }
}

impl Provider for HttpStamp {
    fn ask(&self, username: &str, password: &str, request: &[u8]) -> Option<Vec<u8>> {
        if username.is_empty() || password.is_empty() {
            return None;
        }
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .no_gzip()
            .timeout(Duration::from_secs(2))
            .build()
            .ok()?;
        let response = client.post(&self.url).body(request.to_vec()).send().ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.bytes().ok().map(|body| body.to_vec())
    }
}

#[cfg(test)]
#[path = "../../../http_settings.rs"]
mod http_settings;

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_qualified::{Account, Desk, Servers};

    #[test]
    fn a_localhost_stamp_answers_and_silence_and_a_missing_account_refuse() {
        let answering = start(0, false).expect("a stamp");
        let quiet_a = start(0, true).expect("a silent stamp");
        let quiet_b = start(0, true).expect("another silent stamp");
        let account = Account::self_hosted(LAB_USER, LAB_PASSWORD).expect("the laboratory account");
        let turk = HttpStamp::new(format!("http://127.0.0.1:{}/", answering.addr.port()));
        let etu = HttpStamp::new(format!("http://127.0.0.1:{}/", quiet_a.addr.port()));
        let desk = Desk::on_box(
            &account,
            Servers {
                turktrust: &turk,
                etugra: &etu,
            },
        );
        let token = desk.stamp(&[7u8; 32]).expect("a token");
        assert!(!token.is_empty());
        assert_eq!(token[0], 0x30);
        assert!(
            !answering
                .seen()
                .windows(LAB_PASSWORD.len())
                .any(|window| window == LAB_PASSWORD.as_bytes()),
            "the timestamp request carried the password"
        );

        let silent_a = HttpStamp::new(format!("http://127.0.0.1:{}/", quiet_a.addr.port()));
        let silent_b = HttpStamp::new(format!("http://127.0.0.1:{}/", quiet_b.addr.port()));
        let desk = Desk::on_box(
            &account,
            Servers {
                turktrust: &silent_a,
                etugra: &silent_b,
            },
        );
        assert_eq!(
            desk.stamp(&[7u8; 32]).expect_err("silence"),
            "neither timestamp provider returned a stamp"
        );

        let desk = Desk::missing(Servers {
            turktrust: &turk,
            etugra: &etu,
        });
        assert_eq!(
            desk.stamp(&[8u8; 32]).expect_err("missing"),
            "the timestamp account is missing"
        );
        assert!(desk.asked().is_empty());
    }

    #[test]
    fn a_shared_stamp_reads_silence_on_each_request() {
        let flag = Arc::new(AtomicBool::new(false));
        let started = start_shared(0, Arc::clone(&flag)).expect("a stamp");
        let url = format!("http://127.0.0.1:{}/", started.addr.port());
        let account = Account::self_hosted(LAB_USER, LAB_PASSWORD).expect("the laboratory account");
        let ask = |url: &str| {
            let turk = HttpStamp::new(url);
            let etu = HttpStamp::new(url);
            Desk::on_box(
                &account,
                Servers {
                    turktrust: &turk,
                    etugra: &etu,
                },
            )
            .stamp(&[9u8; 32])
        };
        assert!(!ask(&url).expect("a token").is_empty());
        flag.store(true, Ordering::Relaxed);
        assert_eq!(
            ask(&url).expect_err("silence"),
            "neither timestamp provider returned a stamp"
        );
    }

    #[tokio::test]
    async fn http_settings_are_explicit() {
        super::http_settings::check(async |url| {
            tokio::task::spawn_blocking(move || {
                let _ = HttpStamp::new(url).ask(LAB_USER, LAB_PASSWORD, b"request");
            })
            .await
            .unwrap();
        })
        .await;
    }
}
