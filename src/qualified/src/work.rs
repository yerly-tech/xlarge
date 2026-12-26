//! How much work one file may cost.
//!
//! Each size and each count has a limit of its own. This is the limit of
//! their sum, so that many small things that are each allowed do not keep a
//! server busy together. It is counted and not timed: the same file is
//! refused on every machine or on none.

use std::cell::Cell;

use crate::check::Refusal;
use crate::messages;

/// About the time it takes to hash one byte.
type Unit = u64;

/// Checking one signature, in units.
pub(crate) const SIGNATURE: Unit = 250_000;
/// Reading one byte of a signature that may be written in many small pieces,
/// one inside the other, in units.
pub(crate) const PIECES: Unit = 48;
/// Copying or comparing one value of a PDF, in units.
pub(crate) const VALUE: Unit = 50;
/// One question about one file: about a second and a half.
const LIMIT: Unit = 1_500_000_000;

/// What is left of it.
#[derive(Debug)]
pub(crate) struct Work(Cell<Unit>);

impl Work {
    pub(crate) fn new() -> Self {
        Self(Cell::new(LIMIT))
    }

    /// Spend before the work is done. Once it is used up, all is refused.
    pub(crate) fn spend(&self, units: Unit) -> Result<(), Refusal> {
        let left = self.0.get().checked_sub(units);
        self.0.set(left.unwrap_or(0));
        match left {
            Some(_) => Ok(()),
            None => Err(Refusal::new(messages::TOO_LARGE)),
        }
    }

    pub(crate) fn bytes(&self, count: usize) -> Result<(), Refusal> {
        self.spend(count as Unit)
    }

    pub(crate) fn values(&self, count: usize) -> Result<(), Refusal> {
        self.spend((count as Unit).saturating_mul(VALUE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_that_is_used_up_stays_used_up() {
        let work = Work::new();
        work.spend(LIMIT - 1).expect("within the limit");
        assert!(work.values(1).is_err());
        assert!(work.bytes(1).is_err(), "what is left is not handed on");
    }
}
