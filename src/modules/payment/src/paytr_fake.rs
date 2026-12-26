//! PayTR, answered in this process, for a test: its token page, its status
//! page, and the notice its server posts, signed as its pages say. Nothing
//! here opens a socket, and the store it stands for is made up.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use xlarge_platform::egress::{self, Answer, Deliver, Egress, Outgoing, Resolve};
use xlarge_platform::error::AppError;

/// The made-up store.
pub const STORE: &str = "100001";
pub const KEY: &str = "k-1";
pub const SALT: &str = "salt-1";

#[derive(Default)]
struct State {
    /// What the status page answers for an order; `004` for any other.
    known: HashMap<String, String>,
    /// Every order a page was opened for, oldest first.
    opened: Vec<String>,
    /// The body of every call, oldest first.
    sent: Vec<(String, String)>,
    refusing: bool,
    down: bool,
    held: Option<Wait>,
}

/// What an answer waits for.
type Wait = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

/// The stand-in. A clone is the same PayTR.
#[derive(Clone, Default)]
pub struct Fake {
    state: Arc<Mutex<State>>,
}

impl Fake {
    pub fn new() -> Self {
        Self::default()
    }

    fn with<T>(&self, read: impl FnOnce(&mut State) -> T) -> T {
        read(
            &mut self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// The orders a page was opened for, oldest first.
    pub fn opened(&self) -> Vec<String> {
        self.with(|state| state.opened.clone())
    }

    /// What was sent, as the address and the body of each call.
    pub fn sent(&self) -> Vec<(String, String)> {
        self.with(|state| state.sent.clone())
    }

    /// The status page knows this order, and answers with `body`.
    pub fn knows(&self, order: &str, body: &str) {
        self.with(|state| state.known.insert(order.to_string(), body.to_string()));
    }

    /// The token page refuses the next orders, or takes them again.
    pub fn refuses(&self, refusing: bool) {
        self.with(|state| state.refusing = refusing);
    }

    /// Nothing at PayTR's address answers, or it does again.
    pub fn is_down(&self, down: bool) {
        self.with(|state| state.down = down);
    }

    /// The status page answers the next question once this is over.
    pub fn answers_after(&self, wait: impl Future<Output = ()> + Send + 'static) {
        self.with(|state| state.held = Some(Box::pin(wait)));
    }

    pub fn egress(&self) -> Egress {
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let fake = self.clone();
        let send: Deliver = Arc::new(move |outgoing| {
            let fake = fake.clone();
            Box::pin(async move {
                let held = if outgoing.url.ends_with("/odeme/durum-sorgu") {
                    fake.with(|state| state.held.take())
                } else {
                    None
                };
                if let Some(held) = held {
                    held.await;
                }
                fake.answer(&outgoing)
            })
        });
        Egress::stand_in(resolve, send)
    }

    fn answer(&self, outgoing: &Outgoing) -> xlarge_platform::error::Result<Answer> {
        let body = String::from_utf8_lossy(&outgoing.body).into_owned();
        let order = body
            .split('&')
            .find_map(|field| field.strip_prefix("merchant_oid="))
            .unwrap_or_default()
            .to_string();
        let said = self.with(|state| {
            state.sent.push((outgoing.url.clone(), body));
            if state.down {
                return None;
            }
            Some(if outgoing.url.ends_with("/odeme/api/get-token") {
                if state.refusing {
                    r#"{"status":"failed","reason":"made up"}"#.to_string()
                } else {
                    state.opened.push(order.clone());
                    format!(r#"{{"status":"success","token":"page{order}"}}"#)
                }
            } else {
                state.known.get(&order).cloned().unwrap_or_else(|| {
                    r#"{"status":"error","err_no":"004","err_msg":"merchant_oid ile basarili odeme bulunamadi"}"#
                        .to_string()
                })
            })
        });
        said.map(|body| Answer {
            status: 200,
            body: body.into_bytes(),
        })
        .ok_or_else(|| AppError::new("egress.unreachable"))
    }
}

/// The form PayTR posts for one order, signed by the made-up store.
/// `total` is what was collected; `rest` is the unsigned fields, each with
/// its `&`.
pub fn notice(order: &str, status: &str, total: i64, rest: &str) -> Vec<u8> {
    notice_by(KEY, SALT, order, status, total, rest)
}

/// The same, signed by a store of the caller's.
pub fn notice_by(
    key: &str,
    salt: &str,
    order: &str,
    status: &str,
    total: i64,
    rest: &str,
) -> Vec<u8> {
    let hash = base64::engine::general_purpose::STANDARD
        .encode(egress::hmac_sha256(
            key.as_bytes(),
            format!("{order}{salt}{status}{total}").as_bytes(),
        ))
        .replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D");
    let total = total.to_string();
    [
        "merchant_oid=",
        order,
        "&status=",
        status,
        "&total_amount=",
        &total,
        rest,
        "&hash=",
        &hash,
    ]
    .concat()
    .into_bytes()
}

/// A success in lira for all that was asked, in a test store.
pub fn paid(order: &str, amount: i64) -> Vec<u8> {
    notice(
        order,
        "success",
        amount,
        &format!("&payment_amount={amount}&currency=TL&payment_type=card&test_mode=1"),
    )
}

/// A refusal: the payer left PayTR's page, or its time ran out.
pub fn refused(order: &str, amount: i64) -> Vec<u8> {
    notice(
        order,
        "failed",
        amount,
        "&failed_reason_code=6&failed_reason_msg=made+up&test_mode=1",
    )
}
