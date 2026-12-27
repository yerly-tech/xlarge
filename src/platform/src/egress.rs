//! What this server calls on a person's word, and only where it may (spec
//! 023): a webhook's endpoint, the Central Bank's rates at the address a
//! workspace gives. Never a phone home — the destination is always the
//! customer's own (ADR 0016).
//!
//! Only `https`, only port 443. The name is resolved once and every address it
//! gives is checked; the connection is then made to the address checked, with
//! the name kept for `Host` and SNI, so nothing resolves it again after the
//! check and a name cannot turn into a private address between the two (DNS
//! rebinding). Refused: private, loopback, "this network", shared (CGNAT),
//! link-local with the cloud metadata address, unique local, multicast,
//! broadcast and reserved addresses, and IPv4 carried in IPv6 is judged as the
//! IPv4 it carries (2026-10-03). Redirects are not
//! followed, and an answer has a time limit and a size limit. A connection
//! that is not `https`, a workspace's mailbox, is held to the same rule by
//! [`Egress::check_place`].

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;

use crate::error::{AppError, Result};

/// The most of an answer this server reads.
pub const MOST_BYTES: usize = 2 * 1024 * 1024;
/// How long a call may take, start to end.
pub const TIME_LIMIT: Duration = Duration::from_secs(10);
/// How long a call to a model may take (spec 033): a model thinks for longer
/// than a webhook answers, and a person is waiting on the screen either way.
pub const MODEL_TIME_LIMIT: Duration = Duration::from_secs(120);

/// One call, after its address was checked: where the connection goes, and
/// the name it carries.
#[derive(Debug, Clone)]
pub struct Outgoing {
    pub method: &'static str,
    pub url: String,
    pub host: String,
    pub address: SocketAddr,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// How long it may take, start to end.
    pub time_limit: Duration,
}

/// What came back.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// One call as an observer sees it: started, then answered or not. The result
/// is `None` at the start; when it is cancelled before an answer it never
/// arrives, which is how a harness tells a provider that never answered from
/// a budget that ran out before the call.
#[derive(Debug)]
pub struct Observed {
    pub outgoing: Outgoing,
    pub result: Option<Result<Answer>>,
    pub millis: u64,
}

pub type Observer = Arc<dyn Fn(Observed) + Send + Sync>;

pub type Resolve = Arc<dyn Fn(String) -> BoxFuture<'static, Result<Vec<IpAddr>>> + Send + Sync>;
pub type Deliver = Arc<dyn Fn(Outgoing) -> BoxFuture<'static, Result<Answer>> + Send + Sync>;

/// How this process reaches out: the real network, or a stand-in a test
/// gives, with the same checks in front of either.
#[derive(Clone)]
pub struct Egress {
    resolve: Resolve,
    send: Deliver,
    /// To an address the server's operator named (a model in the building,
    /// spec 033): plain `http` allowed, inside the network allowed, and only
    /// there.
    send_inside: Deliver,
}

static CURRENT: OnceLock<Egress> = OnceLock::new();

tokio::task_local! {
    /// A test's stand-in, scoped to its task so that tests running at the same
    /// moment do not answer one another. The server sets none.
    static TASK: Egress;
}

/// The egress the jobs of this process use: the real network unless a test
/// build said otherwise first.
pub fn current() -> Egress {
    TASK.try_with(Clone::clone)
        .unwrap_or_else(|_| CURRENT.get_or_init(Egress::real).clone())
}

/// Run `work` with `egress` answering every call it makes, for a test. A task
/// that `work` spawns is not covered.
pub async fn stand_in_for_this_task<F: Future>(egress: Egress, work: F) -> F::Output {
    TASK.scope(egress, work).await
}

/// A stand-in for every call this process makes, set before the first one —
/// for a test build, whose tests must not reach the network. The server never
/// calls it; the first caller wins and every later one is told whether it did.
pub fn stand_in_for_this_process(egress: Egress) -> bool {
    CURRENT.set(egress).is_ok()
}

/// Whether an address is one this server never calls.
pub fn refused(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => refused_v4(v4),
        IpAddr::V6(v6) => {
            // IPv4 carried in IPv6 is the IPv4 it carries.
            if let Some(v4) = v6.to_ipv4_mapped() {
                return refused_v4(v4);
            }
            let segments = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // fe80::/10, link-local.
                || (segments[0] & 0xffc0) == 0xfe80
                // fc00::/7, unique local.
                || (segments[0] & 0xfe00) == 0xfc00
                // ::/96, the old IPv4-compatible form.
                || (segments[..6] == [0, 0, 0, 0, 0, 0])
                // 64:ff9b::/96, NAT64, which reaches IPv4 behind it.
                || (segments[0] == 0x0064 && segments[1] == 0xff9b)
                // 2001:db8::/32, documentation.
                || (segments[0] == 0x2001 && segments[1] == 0x0db8)
        }
    }
}

fn refused_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_documentation()
        // 0.0.0.0/8, "this network".
        || a == 0
        // 100.64.0.0/10, shared address space (CGNAT).
        || (a == 100 && (64..128).contains(&b))
        // 192.0.0.0/24, protocol assignments.
        || (a == 192 && b == 0 && ip.octets()[2] == 0)
        // 198.18.0.0/15, benchmarking.
        || (a == 198 && (b == 18 || b == 19))
        // 240.0.0.0/4, reserved.
        || a >= 240
}

/// Whether an address has the shape this server may call — `https`, port 443,
/// no credentials in it — before anything is resolved: what a form checks when
/// an address is saved (spec 033). The address itself is checked again, name
/// and all, at every call.
pub fn check_https(url: &str) -> Result<()> {
    parsed(url).map(|_| ())
}

/// The parts of an address this server may call.
fn parsed(url: &str) -> Result<(String, String)> {
    let refused = || AppError::new("egress.address_refused").on_field("url");
    let parsed = reqwest::Url::parse(url.trim()).map_err(|_| refused())?;
    if parsed.scheme() != "https" {
        return Err(AppError::new("egress.https_only").on_field("url"));
    }
    if parsed.port().is_some_and(|port| port != 443) {
        return Err(AppError::new("egress.port_443_only").on_field("url"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(refused());
    }
    let host = parsed.host_str().ok_or_else(refused)?.to_string();
    Ok((parsed.to_string(), host))
}

impl Egress {
    /// The real network, through `reqwest` pinned to the address checked.
    pub fn real() -> Self {
        Self {
            resolve: Arc::new(|host| {
                Box::pin(async move {
                    let found = tokio::net::lookup_host((host.as_str(), 443))
                        .await
                        .map_err(|_| AppError::new("egress.name_not_found").on_field("url"))?;
                    Ok(found.map(|address| address.ip()).collect())
                })
            }),
            send: Arc::new(|outgoing| Box::pin(send_for_real(outgoing, true))),
            send_inside: Arc::new(|outgoing| Box::pin(send_for_real(outgoing, false))),
        }
    }

    /// The real network, with one name answered in this process and never
    /// resolved: a debug build's walk, whose single sign-on provider is a
    /// fake one (spec 074). The name is given a public documentation address,
    /// so every check in front of a call passes or refuses as it would for a
    /// real provider.
    pub fn real_but(host: String, answer: Deliver) -> Self {
        let real = Self::real();
        let resolve_for_real = real.resolve.clone();
        let named = host.clone();
        Self {
            resolve: Arc::new(move |name| {
                if name == named {
                    Box::pin(async { Ok(vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))]) })
                } else {
                    resolve_for_real(name)
                }
            }),
            send: Arc::new(move |outgoing| {
                if outgoing.host == host {
                    answer(outgoing)
                } else {
                    Box::pin(send_for_real(outgoing, true))
                }
            }),
            send_inside: real.send_inside,
        }
    }

    /// The same egress, with one more name answered in this process and never
    /// resolved: the walk's fakes, one name each (spec 074, spec 175).
    pub fn also_answering(self, host: String, answer: Deliver) -> Self {
        let Egress {
            resolve,
            send,
            send_inside,
        } = self;
        let named = host.clone();
        Self {
            resolve: Arc::new(move |name| {
                if name == named {
                    Box::pin(async { Ok(vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))]) })
                } else {
                    resolve(name)
                }
            }),
            send: Arc::new(move |outgoing| {
                if outgoing.host == host {
                    answer(outgoing)
                } else {
                    send(outgoing)
                }
            }),
            send_inside,
        }
    }

    /// A stand-in: names resolved by `resolve`, calls answered by `send`,
    /// those to an operator's address included.
    pub fn stand_in(resolve: Resolve, send: Deliver) -> Self {
        Self {
            resolve,
            send_inside: send.clone(),
            send,
        }
    }

    /// The same egress, with every call first handed to `tap` and then made as
    /// before (spec 148, test 3): the evaluation sees the exact bytes that
    /// left for a model without standing in for the network.
    pub fn tapped(self, tap: Deliver) -> Self {
        let send = self.send;
        let send_inside = self.send_inside;
        let watched = Arc::new(tap);
        let one = watched.clone();
        let two = watched;
        let send: Deliver = Arc::new(move |outgoing| {
            let tap = one.clone();
            let next = send.clone();
            Box::pin(async move {
                tap(outgoing.clone()).await?;
                next(outgoing).await
            })
        });
        let send_inside: Deliver = Arc::new(move |outgoing| {
            let tap = two.clone();
            let next = send_inside.clone();
            Box::pin(async move {
                tap(outgoing.clone()).await?;
                next(outgoing).await
            })
        });
        Self {
            resolve: self.resolve,
            send,
            send_inside,
        }
    }

    /// The same egress, with every call reported before it is made and after
    /// it ends (spec 148, test 3): the elapsed time, the status, whether any
    /// byte came back, and the model the request named. A call the ask's own
    /// deadline cancelled is seen once, started and never answered.
    pub fn observed(self, observe: Observer) -> Self {
        let wrap = |next: Deliver, observe: Observer| -> Deliver {
            Arc::new(move |outgoing| {
                let next = next.clone();
                let observe = observe.clone();
                Box::pin(async move {
                    observe(Observed {
                        outgoing: outgoing.clone(),
                        result: None,
                        millis: 0,
                    });
                    let started = Instant::now();
                    let result = next(outgoing.clone()).await;
                    observe(Observed {
                        outgoing,
                        result: Some(result.clone()),
                        millis: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    });
                    result
                })
            })
        };
        Self {
            resolve: self.resolve,
            send: wrap(self.send, observe.clone()),
            send_inside: wrap(self.send_inside, observe),
        }
    }

    /// The address checked, or why it may not be called.
    pub async fn check(&self, url: &str) -> Result<(String, String, SocketAddr)> {
        let (url, host) = parsed(url)?;
        let addresses = self.addresses(&host).await?;
        // Every address the name gives, not only the first: a name that also
        // points inside is refused outright.
        if addresses.iter().any(|ip| refused(*ip)) {
            return Err(AppError::new("egress.address_refused").on_field("url"));
        }
        Ok((url, host, SocketAddr::new(addresses[0], 443)))
    }

    /// Where a connection that is not `https` may go, a host and a port the
    /// person named: a workspace's mailbox, read over IMAP (spec 178). The
    /// rule is the one [`Egress::check`] keeps: every address the name gives is
    /// checked, and the connection is made to the address answered, so the
    /// name is not resolved again after the check.
    pub async fn check_place(&self, host: &str, port: u16) -> Result<SocketAddr> {
        let addresses = self.addresses(host).await?;
        if addresses.iter().any(|ip| refused(*ip)) {
            return Err(AppError::new("egress.address_refused"));
        }
        Ok(SocketAddr::new(addresses[0], port))
    }

    /// A place the server's operator allowed inside the network on purpose: a
    /// mail server in the building. Resolved and pinned as
    /// [`Egress::check_place`] does, and not held to its rule.
    pub async fn place_inside(&self, host: &str, port: u16) -> Result<SocketAddr> {
        let addresses = self.addresses(host).await?;
        Ok(SocketAddr::new(addresses[0], port))
    }

    /// The addresses a host is: itself when it is one, or every address its
    /// name gives. Never none.
    async fn addresses(&self, host: &str) -> Result<Vec<IpAddr>> {
        let literal = host.trim_start_matches('[').trim_end_matches(']');
        let addresses = match literal.parse::<IpAddr>() {
            Ok(ip) => vec![ip],
            Err(_) => (self.resolve)(host.to_string()).await?,
        };
        if addresses.is_empty() {
            return Err(AppError::new("egress.name_not_found").on_field("url"));
        }
        Ok(addresses)
    }

    /// Call an address on a person's word, after checking it.
    pub async fn call(
        &self,
        method: &'static str,
        url: &str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Result<Answer> {
        self.call_within(method, url, headers, body, TIME_LIMIT)
            .await
    }

    /// The same, with a time limit of its own: a model's (spec 033).
    pub async fn call_within(
        &self,
        method: &'static str,
        url: &str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        time_limit: Duration,
    ) -> Result<Answer> {
        let (url, host, address) = self.check(url).await?;
        (self.send)(Outgoing {
            method,
            url,
            host,
            address,
            headers,
            body,
            time_limit,
        })
        .await
    }

    /// Call an address the server's operator named, and nothing else: a model
    /// in the building (spec 033). It is not checked against the inside of the
    /// network, which is where the operator put it; it is checked to be under
    /// `base`, so no part of a request can send it elsewhere.
    pub async fn call_inside(
        &self,
        base: &str,
        method: &'static str,
        url: &str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Result<Answer> {
        let refused = || AppError::new("egress.address_refused").on_field("url");
        let base = reqwest::Url::parse(base.trim()).map_err(|_| refused())?;
        let parsed = reqwest::Url::parse(url.trim()).map_err(|_| refused())?;
        let under = parsed.scheme() == base.scheme()
            && parsed.host_str() == base.host_str()
            && parsed.port_or_known_default() == base.port_or_known_default()
            && parsed.path().starts_with(base.path().trim_end_matches('/'))
            && parsed.username().is_empty()
            && parsed.password().is_none();
        if !under || !matches!(parsed.scheme(), "http" | "https") {
            return Err(refused());
        }
        let host = parsed.host_str().ok_or_else(refused)?.to_string();
        let port = parsed.port_or_known_default().ok_or_else(refused)?;
        let literal = host.trim_start_matches('[').trim_end_matches(']');
        let ip = match literal.parse::<IpAddr>() {
            Ok(ip) => ip,
            Err(_) => *(self.resolve)(host.clone())
                .await?
                .first()
                .ok_or_else(|| AppError::new("egress.name_not_found").on_field("url"))?,
        };
        (self.send_inside)(Outgoing {
            method,
            url: parsed.to_string(),
            host,
            address: SocketAddr::new(ip, port),
            headers,
            body,
            time_limit: MODEL_TIME_LIMIT,
        })
        .await
    }
}

/// One client per address that was checked, not per call. The key is the
/// name, the address, whether plain `http` is allowed, and the time limit:
/// those are everything `.resolve` and the builder were given.
fn pinned_client(
    host: &str,
    address: SocketAddr,
    https_only: bool,
    timeout: Duration,
) -> std::result::Result<Arc<reqwest::Client>, reqwest::Error> {
    #[derive(Eq, PartialEq, Hash)]
    struct Key {
        host: String,
        address: SocketAddr,
        https_only: bool,
        timeout: Duration,
    }
    static CACHE: std::sync::LazyLock<std::sync::Mutex<HashMap<Key, Arc<reqwest::Client>>>> =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));
    let key = Key {
        host: host.to_string(),
        address,
        https_only,
        timeout,
    };
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(client) = cache.get(&key) {
        return Ok(Arc::clone(client));
    }
    let client = Arc::new(
        reqwest::Client::builder()
            .resolve(host, address)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            // The Anthropic SDK enables reqwest gzip for the whole workspace.
            // Keep the pinned transport's headers and response bytes unchanged.
            .no_gzip()
            .https_only(https_only)
            .timeout(timeout)
            .build()?,
    );
    // A scan of many names must not keep a client for each. The calls this
    // server makes are a model's address and a few webhooks.
    if cache.len() >= 32 {
        cache.clear();
    }
    cache.insert(key, Arc::clone(&client));
    Ok(client)
}

async fn send_for_real(outgoing: Outgoing, https_only: bool) -> Result<Answer> {
    let failed = |err: reqwest::Error| {
        tracing::warn!(error = %err, host = outgoing.host, "an outgoing call failed");
        AppError::new("egress.unreachable").on_field("url")
    };
    // Pinned to the address already checked, and shared with every later call
    // to that same address. A different address is a different client, so a
    // name cannot be moved after the check. Building a client per call gave
    // every turn in flight its own copy of the same certificate store (spec 154).
    let client = pinned_client(
        &outgoing.host,
        outgoing.address,
        https_only,
        outgoing.time_limit,
    )
    .map_err(failed)?;
    let method = reqwest::Method::from_bytes(outgoing.method.as_bytes())
        .map_err(|_| AppError::internal("egress.bad_method"))?;
    let mut request = client
        .request(method, &outgoing.url)
        .body(outgoing.body.clone());
    for (name, value) in &outgoing.headers {
        request = request.header(name, value);
    }
    let mut response = request.send().await.map_err(failed)?;
    let status = response.status().as_u16();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if body.len() + chunk.len() > MOST_BYTES {
            return Err(AppError::new("egress.answer_too_large").on_field("url"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Answer { status, body })
}

/// HMAC-SHA256, from the standard (RFC 2104) over the SHA-256 this crate
/// already has.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|byte| byte ^ 0x36));
    inner.update(message);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(block.map(|byte| byte ^ 0x5c));
    outer.update(inner);
    outer.finalize().into()
}

/// Two byte strings compared in time that does not depend on where they
/// differ.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |left, (x, y)| left | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolving(to: &'static [&'static str]) -> Resolve {
        Arc::new(move |_| {
            Box::pin(async move {
                Ok(to
                    .iter()
                    .map(|ip| ip.parse().expect("an address"))
                    .collect())
            })
        })
    }

    #[test]
    fn the_default_provider_offers_the_post_quantum_group_first() {
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        assert_eq!(
            provider.kx_groups.first().map(|group| group.name()),
            Some(rustls::NamedGroup::X25519MLKEM768),
            "outgoing TLS should offer X25519MLKEM768 first"
        );
    }

    #[test]
    fn one_pinned_client_serves_one_address() {
        let address: SocketAddr = "127.0.0.1:9".parse().unwrap();
        let one = pinned_client("stub.test", address, false, Duration::from_secs(120)).unwrap();
        let two = pinned_client("stub.test", address, false, Duration::from_secs(120)).unwrap();
        assert!(Arc::ptr_eq(&one, &two));
        let other: SocketAddr = "127.0.0.1:10".parse().unwrap();
        let three = pinned_client("stub.test", other, false, Duration::from_secs(120)).unwrap();
        assert!(!Arc::ptr_eq(&one, &three));
        let http = pinned_client("stub.test", address, true, Duration::from_secs(120)).unwrap();
        assert!(
            !Arc::ptr_eq(&one, &http),
            "plain http and https-only do not share a client"
        );
    }

    /// A mailbox's place (spec 178): a host and a port, not `https`, held to
    /// the same rule as an address, every address a name gives included, and
    /// the connection pinned to the address checked.
    #[tokio::test]
    async fn a_place_inside_is_never_connected_to() {
        for (resolved, host) in [
            (&["127.0.0.1"][..], "imap.example.com"),
            (&["93.184.216.34", "10.0.0.5"][..], "imap.example.com"),
            (&["::ffff:192.168.1.1"][..], "imap.example.com"),
            (&["93.184.216.34"][..], "127.0.0.1"),
            (&["93.184.216.34"][..], "169.254.169.254"),
            (&["93.184.216.34"][..], "[::1]"),
        ] {
            let egress = Egress::stand_in(resolving(resolved), answering());
            let refused = egress
                .check_place(host, 993)
                .await
                .expect_err("an address inside");
            assert_eq!(
                refused.code, "egress.address_refused",
                "{host} {resolved:?}"
            );
        }
        let outside = Egress::stand_in(resolving(&["93.184.216.34"]), answering());
        assert_eq!(
            outside.check_place("imap.example.com", 993).await.unwrap(),
            "93.184.216.34:993".parse::<SocketAddr>().unwrap()
        );
        let nowhere = Egress::stand_in(resolving(&[]), answering());
        assert_eq!(
            nowhere
                .check_place("imap.example.com", 993)
                .await
                .unwrap_err()
                .code,
            "egress.name_not_found"
        );
        // A place the operator allowed is resolved the same way, pinned, and
        // not held to the rule.
        let inside = Egress::stand_in(resolving(&["10.0.0.5"]), answering());
        assert_eq!(
            inside.place_inside("mail.internal", 143).await.unwrap(),
            "10.0.0.5:143".parse::<SocketAddr>().unwrap()
        );
    }

    fn answering() -> Deliver {
        Arc::new(|outgoing| {
            Box::pin(async move {
                Ok(Answer {
                    status: 200,
                    body: outgoing.address.to_string().into_bytes(),
                })
            })
        })
    }

    /// The company's cases, and the address a call goes to is the
    /// one checked.
    #[tokio::test]
    async fn an_address_inside_is_never_called() {
        let to_localhost = Egress::stand_in(resolving(&["127.0.0.1"]), answering());
        for (egress, url, code) in [
            (
                &to_localhost,
                "https://hooks.example.com/in",
                "egress.address_refused",
            ),
            (
                &to_localhost,
                "https://169.254.169.254/latest/meta-data",
                "egress.address_refused",
            ),
            (
                &to_localhost,
                "https://[::ffff:10.0.0.1]/in",
                "egress.address_refused",
            ),
            (&to_localhost, "https://[::1]/in", "egress.address_refused"),
            (
                &to_localhost,
                "https://[fe80::1]/in",
                "egress.address_refused",
            ),
            (
                &to_localhost,
                "https://[fd00::1]/in",
                "egress.address_refused",
            ),
            (
                &to_localhost,
                "https://100.64.0.1/in",
                "egress.address_refused",
            ),
            (
                &to_localhost,
                "https://0.0.0.1/in",
                "egress.address_refused",
            ),
            (
                &to_localhost,
                "http://hooks.example.com/in",
                "egress.https_only",
            ),
            (
                &to_localhost,
                "https://hooks.example.com:8443/in",
                "egress.port_443_only",
            ),
            (
                &to_localhost,
                "https://user:pw@hooks.example.com/in",
                "egress.address_refused",
            ),
        ] {
            let err = egress
                .call("POST", url, vec![], vec![])
                .await
                .expect_err(url);
            assert_eq!(err.code, code, "{url}");
        }
        // One address of a name inside is enough to refuse it.
        let half_inside = Egress::stand_in(resolving(&["93.184.216.34", "10.0.0.5"]), answering());
        let err = half_inside
            .call("POST", "https://hooks.example.com/in", vec![], vec![])
            .await
            .expect_err("a name that also points inside");
        assert_eq!(err.code, "egress.address_refused");
        // A public name: called at the address checked, on 443.
        let public = Egress::stand_in(resolving(&["93.184.216.34"]), answering());
        let answer = public
            .call("POST", "https://hooks.example.com/in", vec![], vec![])
            .await
            .expect("called");
        assert_eq!(
            String::from_utf8(answer.body).expect("text"),
            "93.184.216.34:443"
        );
    }

    /// HMAC-SHA256 as RFC 4231's second test case has it.
    #[test]
    fn the_signature_is_the_standard_s() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex::encode(mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"ab"));
    }
}
