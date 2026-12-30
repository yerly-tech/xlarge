//! A card terminal at the till through a port this module owns (spec 192,
//! group F): start a payment, read it, reverse it.
//!
//! One adapter, for the terminal the owner names later; this round proves the
//! shape against a fake. Money crosses as whole kurus in both directions.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use xlarge_platform::context::Ctx;
use xlarge_platform::egress::{self, Egress};
use xlarge_platform::error::{AppError, Result};

/// What a terminal is asked to take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub amount_kurus: i64,
    pub reference: String,
}

/// Where a payment stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Payment {
    pub id: String,
    /// `waiting`, `approved`, `declined` or `reversed`.
    pub state: String,
    pub amount_kurus: i64,
    pub reference: Option<String>,
}

/// Start a payment, read it, and reverse it. Boxed so the host or a test can
/// hold one implementation.
pub trait Terminal: Send + Sync {
    fn start<'a>(
        &'a self,
        asked: &'a Asked,
    ) -> Pin<Box<dyn Future<Output = Result<Payment>> + Send + 'a>>;

    fn read<'a>(
        &'a self,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Payment>> + Send + 'a>>;

    fn reverse<'a>(
        &'a self,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Payment>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn Terminal> = OnceLock::new();

/// The host or a test wires one answer. A second call is ignored.
pub fn wire(port: &'static dyn Terminal) {
    let _ = PORT.set(port);
}

/// The wired port, or the adapter this build carries.
pub fn terminal() -> Box<dyn Terminal> {
    match PORT.get().copied() {
        Some(port) => Box::new(Ref(port)),
        None => Box::new(CardTerminal::new()),
    }
}

struct Ref(&'static dyn Terminal);

impl Terminal for Ref {
    fn start<'a>(
        &'a self,
        asked: &'a Asked,
    ) -> Pin<Box<dyn Future<Output = Result<Payment>> + Send + 'a>> {
        self.0.start(asked)
    }

    fn read<'a>(
        &'a self,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Payment>> + Send + 'a>> {
        self.0.read(id)
    }

    fn reverse<'a>(
        &'a self,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Payment>> + Send + 'a>> {
        self.0.reverse(id)
    }
}

pub const BASE: &str = "XLARGE_TERMINAL";
pub const KEY: &str = "XLARGE_TERMINAL_KEY";
pub const DEFAULT_BASE: &str = "https://terminal.example";

/// The terminal adapter, reached over the product's own egress.
pub struct CardTerminal {
    base: String,
    key: Option<String>,
    egress: Egress,
}

impl CardTerminal {
    pub fn new() -> Self {
        Self::at(
            egress::current(),
            std::env::var(BASE)
                .ok()
                .map(|value| value.trim().trim_end_matches('/').to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| DEFAULT_BASE.to_string()),
            std::env::var(KEY)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
        )
    }

    pub fn at(egress: Egress, base: impl Into<String>, key: Option<String>) -> Self {
        Self {
            base: base.into().trim_end_matches('/').to_string(),
            key,
            egress,
        }
    }

    fn required_key(&self) -> Result<&str> {
        self.key
            .as_deref()
            .ok_or_else(|| AppError::new("payment.terminal_no_key"))
    }

    async fn ask(&self, method: &'static str, path: &str, body: Vec<u8>) -> Result<Payment> {
        let key = self.required_key()?;
        let answer = self
            .egress
            .call(
                method,
                &format!("{}{path}", self.base),
                vec![
                    ("accept".into(), "application/json".into()),
                    ("content-type".into(), "application/json".into()),
                    ("authorization".into(), format!("Bearer {key}")),
                    ("user-agent".into(), "xlarge-erp".into()),
                ],
                body,
            )
            .await?;
        if !(200..300).contains(&answer.status) {
            return Err(
                AppError::new("payment.terminal_refused").with("status", answer.status.to_string())
            );
        }
        let paid: Answer = serde_json::from_slice(&answer.body)
            .map_err(|_| AppError::new("payment.terminal_bad_answer"))?;
        Ok(Payment {
            id: paid.id,
            state: paid.state.unwrap_or_else(|| "waiting".into()),
            amount_kurus: paid.amount,
            reference: paid.reference,
        })
    }
}

impl Default for CardTerminal {
    fn default() -> Self {
        Self::new()
    }
}

impl Terminal for CardTerminal {
    fn start<'a>(
        &'a self,
        asked: &'a Asked,
    ) -> Pin<Box<dyn Future<Output = Result<Payment>> + Send + 'a>> {
        Box::pin(async move {
            if asked.amount_kurus <= 0 {
                return Err(AppError::new("payment.terminal_bad_amount").on_field("amountKurus"));
            }
            let body = serde_json::json!({
                "amount": asked.amount_kurus,
                "currency": TAKES,
                "reference": asked.reference,
            })
            .to_string();
            self.ask("POST", "/payments", body.into_bytes()).await
        })
    }

    fn read<'a>(
        &'a self,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Payment>> + Send + 'a>> {
        Box::pin(async move {
            self.ask("GET", &format!("/payments/{}", encode(id)), Vec::new())
                .await
        })
    }

    fn reverse<'a>(
        &'a self,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Payment>> + Send + 'a>> {
        Box::pin(async move {
            self.ask(
                "POST",
                &format!("/payments/{}/reverse", encode(id)),
                Vec::new(),
            )
            .await
        })
    }
}

#[derive(Deserialize)]
struct Answer {
    id: String,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    amount: i64,
    #[serde(default)]
    reference: Option<String>,
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// What a person starts: how many kurus, and what it is for.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Starting {
    pub amount_kurus: i64,
    pub reference: String,
}

/// What a person reads or reverses: the terminal's payment id.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
}

/// The currency the one adapter asks a terminal for, in whole kurus.
const TAKES: &str = "TRY";

pub(crate) async fn check_currency(ctx: &Ctx) -> Result<()> {
    let currency = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    if !currency.eq_ignore_ascii_case(TAKES) {
        return Err(crate::units::not_taken("terminal", &currency));
    }
    Ok(())
}

pub(crate) fn available() -> bool {
    PORT.get().is_some() || CardTerminal::new().required_key().is_ok()
}

/// Start a payment on the terminal. The adapter names the lira, so a till in
/// another currency is refused before the terminal is asked: its amount would
/// be taken as so many kurus.
pub async fn start(ctx: &Ctx, asked: Starting) -> Result<Payment> {
    check_currency(ctx).await?;
    terminal()
        .start(&Asked {
            amount_kurus: asked.amount_kurus,
            reference: asked.reference,
        })
        .await
}

pub async fn read(id: &str) -> Result<Payment> {
    terminal().read(id).await
}

pub async fn reverse(id: &str) -> Result<Payment> {
    terminal().reverse(id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};
    use xlarge_platform::egress::{Answer as Wire, Deliver, Outgoing, Resolve};

    fn at(status: u16, body: &str, seen: Arc<Mutex<Vec<Outgoing>>>) -> CardTerminal {
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let body = body.as_bytes().to_vec();
        let send: Deliver = Arc::new(move |outgoing| {
            seen.lock().expect("seen").push(outgoing);
            let body = body.clone();
            Box::pin(async move { Ok(Wire { status, body }) })
        });
        CardTerminal::at(
            Egress::stand_in(resolve, send),
            DEFAULT_BASE,
            Some("t-1".into()),
        )
    }

    #[tokio::test]
    async fn a_start_a_poll_and_a_reversal_keep_whole_kurus() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = at(
            200,
            r#"{"id":"t1","state":"waiting","amount":12345,"reference":"POS-1"}"#,
            seen.clone(),
        );
        let paid = port
            .start(&Asked {
                amount_kurus: 12345,
                reference: "POS-1".into(),
            })
            .await?;
        assert_eq!(paid.amount_kurus, 12345);
        assert_eq!(paid.state, "waiting");
        {
            let calls = seen.lock().expect("seen");
            let body: serde_json::Value = serde_json::from_slice(&calls[0].body).expect("json");
            assert_eq!(body["amount"], 12345);
        }

        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = at(
            200,
            r#"{"id":"t1","state":"approved","amount":12345}"#,
            seen.clone(),
        );
        assert_eq!(port.read("t1").await?.state, "approved");

        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = at(
            200,
            r#"{"id":"t1","state":"reversed","amount":12345}"#,
            seen.clone(),
        );
        let reversed = port.reverse("t1").await?;
        assert_eq!(reversed.state, "reversed");
        assert_eq!(reversed.amount_kurus, 12345);
        assert!(
            seen.lock().expect("seen")[0]
                .url
                .ends_with("/payments/t1/reverse")
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_missing_key_makes_no_call() -> Result<()> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let resolve: Resolve =
            Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
        let captured = seen.clone();
        let send: Deliver = Arc::new(move |outgoing| {
            captured.lock().expect("seen").push(outgoing);
            Box::pin(async {
                Ok(Wire {
                    status: 200,
                    body: b"{}".to_vec(),
                })
            })
        });
        let port = CardTerminal::at(Egress::stand_in(resolve, send), DEFAULT_BASE, None);
        assert_eq!(
            port.start(&Asked {
                amount_kurus: 100,
                reference: "POS-1".into(),
            })
            .await
            .expect_err("no key")
            .code,
            "payment.terminal_no_key"
        );
        assert!(seen.lock().expect("seen").is_empty());
        Ok(())
    }
}
