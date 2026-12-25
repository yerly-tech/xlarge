//! Deals and pipelines (spec 174). A deal is not a lead: a customer, an
//! amount, a salesperson and a stage. The stage's pipeline is the deal's.
//! The stage robot runs under its own name through the script door, granted
//! only the three writes below. It has no clock: the job counts the
//! workspace's day and hands the deal to one action.

mod moving;
mod opening;
mod pipelines;
mod reading;
mod robot;
#[cfg(test)]
mod tests;

pub use moving::{lose_deal, move_deal, reopen_deal, set_stage_robot, win_deal};
pub(crate) use opening::lead_quote_key;
pub use opening::{from_lead, open_deal};
pub(crate) use pipelines::pipeline_company;
pub use pipelines::{
    add_pipeline, carry, first_of, open_of, pipelines, require_pipeline, sales_id,
};
pub use reading::{deal, deal_row, deals, figures, open_deal_stages};
pub(crate) use reading::{deal_company, shown_row};
pub use robot::{
    ROBOT_GRANTS, ROBOT_NAME, ROBOT_SOURCE, robot_quote, robot_remind, robot_todo, stage_robot,
};

#[cfg(test)]
use reading::a_sum;
