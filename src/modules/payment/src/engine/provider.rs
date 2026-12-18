//! The provider trait and the four providers this build knows: demo, transfer,
//! iyzico and the hosted ones.

use xlarge_platform::error::{AppError, Result};

use crate::settings::kind_of;

use super::script::next_step;

/// What a provider did with one attempt. The fee is not part of `paid`.
#[derive(Debug, Clone, Copy)]
pub struct Taken {
    pub paid: bool,
    pub fee_kurus: i64,
}

/// What `take` did. A transfer does not settle by being asked.
pub enum Reply {
    Settled(Taken),
    /// The money is not taken by asking. A transfer waits for a person.
    /// iyzico waits for a signed notice.
    Holding,
}

/// A provider this build can ask. The module owns the trait (ADR 0050).
pub trait Provider {
    fn kind(&self) -> &'static str;
    fn allows(&self, currency: &str) -> bool;
    fn take(&self, amount_kurus: i64) -> Result<Reply>;
    fn give_back(&self, still_kurus: i64, asked_kurus: i64) -> Result<i64>;
}

/// Demo: the script, then a payment with no fee. No key and no socket.
pub struct Demo;

impl Provider for Demo {
    fn kind(&self) -> &'static str {
        "demo"
    }

    fn allows(&self, currency: &str) -> bool {
        currency.len() == 3 && currency.chars().all(|c| c.is_ascii_alphabetic())
    }

    fn take(&self, amount_kurus: i64) -> Result<Reply> {
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        let step = next_step();
        if !step.paid {
            return Ok(Reply::Settled(Taken {
                paid: false,
                fee_kurus: 0,
            }));
        }
        if step.fee_kurus < 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(Reply::Settled(Taken {
            paid: true,
            fee_kurus: step.fee_kurus,
        }))
    }

    fn give_back(&self, still_kurus: i64, asked_kurus: i64) -> Result<i64> {
        if asked_kurus <= 0 || asked_kurus > still_kurus {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(asked_kurus)
    }
}

/// Havale/EFT. Asking it does not take the money: a person confirms, and a
/// refund is that person recording the minor units returned.
pub struct Transfer;

impl Provider for Transfer {
    fn kind(&self) -> &'static str {
        "transfer"
    }

    fn allows(&self, currency: &str) -> bool {
        currency.len() == 3 && currency.chars().all(|c| c.is_ascii_alphabetic())
    }

    fn take(&self, amount_kurus: i64) -> Result<Reply> {
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(Reply::Holding)
    }

    fn give_back(&self, still_kurus: i64, asked_kurus: i64) -> Result<i64> {
        if asked_kurus <= 0 || asked_kurus > still_kurus {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(asked_kurus)
    }
}

/// iyzico. `initialize` sends TRY, so nothing else is allowed. Asking does
/// not finish the payment: checkout and a signed notice do. No refund call
/// is documented, so giving money back is refused here.
pub struct Iyzico;

impl Provider for Iyzico {
    fn kind(&self) -> &'static str {
        "iyzico"
    }

    fn allows(&self, currency: &str) -> bool {
        currency == "TRY"
    }

    fn take(&self, amount_kurus: i64) -> Result<Reply> {
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(Reply::Holding)
    }

    fn give_back(&self, _still_kurus: i64, _asked_kurus: i64) -> Result<i64> {
        Err(AppError::new("payment.refund_not_with_iyzico"))
    }
}

/// A hosted provider whose start, refund and webhook are
/// [`crate::providers`]'s. The engine holds a payment for its signed answer.
pub struct Hosted(&'static str);

impl Provider for Hosted {
    fn kind(&self) -> &'static str {
        self.0
    }

    fn allows(&self, currency: &str) -> bool {
        currency == "TRY"
            || (currency.len() == 3 && currency.chars().all(|c| c.is_ascii_alphabetic()))
    }

    fn take(&self, amount_kurus: i64) -> Result<Reply> {
        if amount_kurus <= 0 {
            return Err(AppError::new("payment.refund_state"));
        }
        Ok(Reply::Holding)
    }

    fn give_back(&self, still_kurus: i64, asked_kurus: i64) -> Result<i64> {
        if asked_kurus <= 0 || asked_kurus > still_kurus {
            return Err(AppError::new("payment.refund_state"));
        }
        Err(AppError::new("payment.refund_at_provider"))
    }
}

pub(super) fn provider_for(kind: &str) -> Result<Box<dyn Provider>> {
    match kind_of(kind)? {
        "demo" => Ok(Box::new(Demo)),
        "transfer" => Ok(Box::new(Transfer)),
        "iyzico" => Ok(Box::new(Iyzico)),
        other => Ok(Box::new(Hosted(other))),
    }
}
