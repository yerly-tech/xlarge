//! A module query on a company-tagged table names the wall (spec 189).
//!
//! The scan reads each module's Rust source, not its tests and not the
//! schema. A query inside a function that does not also name `READ_IN`,
//! `READ_AND` or `write_company` fails here. The exceptions are listed, each
//! with why it was left.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use xlarge_platform::company::TAGGED;

/// A query this scan allows, and why.
struct Exception {
    /// Path ending, from `src/modules/`.
    file: &'static str,
    /// The function, or the const, the query sits in.
    item: &'static str,
    reason: &'static str,
}

/// Reviewed, and left as they are.
const EXCEPTIONS: &[Exception] = &[
    Exception {
        file: "payment/src/engine/pages.rs",
        item: "kept",
        reason: "the token of an iyzico page is kept from every session, so the server reads the row itself, within the companies the caller may read",
    },
    Exception {
        file: "payment/src/engine/pages.rs",
        item: "payment_of",
        reason: "the token of an iyzico page is kept from every session, so the server reads the row itself, within the companies the caller may read",
    },
    Exception {
        file: "payment/src/engine/pages.rs",
        item: "due",
        reason: "the token of an iyzico page is kept from every session, so the server reads the row itself, within the companies the caller may read",
    },
    Exception {
        file: "payment/src/engine/orders.rs",
        item: "opened",
        reason: "a shop cart, a course, an event and a till ask by the id their own record keeps, and that record was read where it belongs; the pass that frees unpaid booths and seats has to find a paid one whatever its company",
    },
    Exception {
        file: "payment/src/engine/orders.rs",
        item: "release_failed",
        reason: "the module that opened the payment drops it by the id its own record keeps, after opened said that it failed",
    },
    Exception {
        file: "sales/src/teams.rs",
        item: "give_old_teams_a_company",
        reason: "the upgrade gives every team named on a record that has no company its own; no person asks",
    },
    Exception {
        file: "sales/src/targets.rs",
        item: "give_old_targets_a_company",
        reason: "the upgrade gives every target that has no company its own; no person asks",
    },
    Exception {
        file: "accounting/src/analytic.rs",
        item: "give_old_distributions_a_company",
        reason: "the upgrade gives every distribution that has no company its own; no person asks",
    },
    Exception {
        file: "repair/src/orders.rs",
        item: "give_old_orders_a_company",
        reason: "the upgrade gives every order that has no company its own; no person asks",
    },
    Exception {
        file: "subcontracting/src/orders.rs",
        item: "give_old_orders_a_company",
        reason: "the upgrade gives every order that has no company its own; no person asks",
    },
    Exception {
        file: "esign/src/company.rs",
        item: "give_old_signatures_a_company",
        reason: "the upgrade gives every signature that has no company its record's; no person asks",
    },
    Exception {
        file: "dealers/src/orders.rs",
        item: "give_old_orders_a_company",
        reason: "the upgrade gives every order that has no company its sales order's; no person asks",
    },
    Exception {
        file: "documents/src/post.rs",
        item: "give_old_dispatches_a_company",
        reason: "the upgrade gives every row that has no company that of what it is about; no person asks",
    },
    Exception {
        file: "documents/src/post.rs",
        item: "stored",
        reason: "the response joins app_user for the sender; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "documents/src/post.rs",
        item: "screen_for",
        reason: "the response joins app_user for the sender; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "stock/src/reorder.rs",
        item: "give_old_rules_a_company",
        reason: "the upgrade gives every rule that has no company to the companies that kept it; no person asks",
    },
    Exception {
        file: "dealers/src/orders.rs",
        item: "made",
        reason: "the dealer's own link has no person and no company; the link is the wall, and it finds every order made through it",
    },
    Exception {
        file: "dealers/src/orders.rs",
        item: "failed",
        reason: "the dealer's own link has no person and no company; the link is the wall, and it finds every order made through it",
    },
    Exception {
        file: "dealers/src/orders.rs",
        item: "one",
        reason: "the dealer's own link has no person and no company; the link is the wall, and it finds every order made through it",
    },
    Exception {
        file: "dealers/src/orders.rs",
        item: "of_link",
        reason: "the dealer's own link has no person and no company; the link is the wall, and it finds every order made through it",
    },
    Exception {
        file: "subcontracting/src/portal.rs",
        item: "orders_for",
        reason: "the subcontractor's own link has no person and no company; the subcontractor it opened is the wall, and every company's order to them is theirs to read",
    },
    Exception {
        file: "subcontracting/src/portal.rs",
        item: "sent_to",
        reason: "the subcontractor's own link has no person and no company; the subcontractor it opened is the wall, and every company's order to them is theirs to read",
    },
    Exception {
        file: "subcontracting/src/portal.rs",
        item: "record_return",
        reason: "sent_to read the order as one sent to this subcontractor just before; the answer hangs from it",
    },
    Exception {
        file: "edocument/src/company.rs",
        item: "give_old_documents_a_company",
        reason: "the upgrade gives every row that has no company its document's; no person asks",
    },
    Exception {
        file: "edocument/src/network.rs",
        item: "record",
        reason: "send_invoice asks write_company for the invoice's company, and receive_from reads it off the file; both hand it to this insert",
    },
    Exception {
        file: "edocument/src/network.rs",
        item: "find_row",
        reason: "the network hands over the whole workspace's documents, and one kept in any company is not kept twice; receive_from answers only the asker's companies' rows",
    },
    Exception {
        file: "edocument/src/actions.rs",
        item: "entered_from",
        reason: "one file is one supplier invoice in the whole workspace; the answer is yes or no and names no company",
    },
    Exception {
        file: "edocument/src/actions.rs",
        item: "by_uuid",
        reason: "it looks in one company, which its callers have from write_company, from an order read in the asker's companies, or off a file the network handed over; receive_from answers only the asker's companies' rows",
    },
    Exception {
        file: "edocument/src/network.rs",
        item: "received_draft",
        reason: "receive_from reads the company off the file and hands it to this insert",
    },
    Exception {
        file: "edocument/src/network.rs",
        item: "kept_by_number",
        reason: "received_draft asks it in the one company receive_from read off the file, before its insert there; receive_from answers only the asker's companies' rows",
    },
    Exception {
        file: "edocument/src/network.rs",
        item: "follow_draft",
        reason: "confirm read the draft and its supplier invoice in the asker's companies; the document moves with the draft",
    },
    Exception {
        file: "payment/src/cards.rs",
        item: "claim",
        reason: "charge asks write_company for the company it is made in and hands it to this insert",
    },
    Exception {
        file: "payment/src/companies.rs",
        item: "give_old_payments_a_company",
        reason: "the upgrade gives every payment that has no company its document's; no person asks",
    },
    Exception {
        file: "payment/src/engine.rs",
        item: "write_the_refund",
        reason: "refund read the payment in the reader's companies and this write keeps the version it read; the company binds are the invoice's own statement's",
    },
    Exception {
        file: "payment/src/engine.rs",
        item: "require_payment",
        reason: "the shop, the course and the order name the payment their own record keeps, and that record was read where it belongs; the check runs inside that record's write",
    },
    Exception {
        file: "payment/src/engine/rows.rs",
        item: "settled",
        reason: "whether it can be finished asks payment_try, which is PERMISSIONS NONE and would answer a company session as an order nothing was given back of; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "credits_not_given",
        reason: "whether it can be finished asks payment_try, which is PERMISSIONS NONE and would answer a company session as an order nothing was given back of; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "finish_what_is_left",
        reason: "whether it can be finished asks payment_try, which is PERMISSIONS NONE and would answer a company session as an order nothing was given back of; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "listed",
        reason: "payment_try is PERMISSIONS NONE and shares the query; the editor list applies THROUGH_PAYMENT to it and READ_AND to the payments",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "dealt",
        reason: "payment_try is PERMISSIONS NONE and the response joins app_user for who dealt with it; the editor list applies THROUGH_PAYMENT and READ_AND",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "order_company",
        reason: "payment_try is PERMISSIONS NONE and shares the query; the editor lookup applies THROUGH_PAYMENT and READ_AND",
    },
    Exception {
        file: "project/src/work/projects.rs",
        item: "project_row",
        reason: "the response joins app_user for the manager; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "project/src/work/projects.rs",
        item: "tasks_of",
        reason: "the response joins app_user for the assignee; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "project/src/work/projects.rs",
        item: "hours_of",
        reason: "the response joins app_user for the writer and worker; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "project/src/work/tasks.rs",
        item: "task_row",
        reason: "the response joins app_user for the assignee; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "project/src/work/hours.rs",
        item: "hours_row",
        reason: "the response joins app_user for the writer and worker; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "project/src/work/hours.rs",
        item: "timesheet",
        reason: "the response joins app_user for the writer and worker; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "project/src/plan.rs",
        item: "assignees_of",
        reason: "the response joins app_user for the assignees; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "work_orders/src/jobs.rs",
        item: "row",
        reason: "the response joins app_user for the job's people; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "work_orders/src/jobs.rs",
        item: "of_card",
        reason: "the response joins app_user for the job's people; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/making/boms.rs",
        item: "bill_row",
        reason: "the response joins the product's display fields; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/making/boms.rs",
        item: "of_product",
        reason: "the response joins the product's display fields; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/making/confirming.rs",
        item: "phantom_of",
        reason: "the response joins the product's display fields; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/published.rs",
        item: "bill",
        reason: "the response joins the product's display fields; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/published.rs",
        item: "active_bills_of",
        reason: "the response joins the product's display fields; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/published.rs",
        item: "named_on_item",
        reason: "the operator and step authors are app_user links hidden from a company session; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/making/ordering.rs",
        item: "order_row",
        reason: "the response joins app_user for the operator and step authors; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/making/ordering.rs",
        item: "load",
        reason: "the response joins app_user for step authors; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/floor.rs",
        item: "run_row",
        reason: "the response joins app_user for who ran the work; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/floor.rs",
        item: "open_run_of",
        reason: "the response joins app_user for who ran the work; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/floor.rs",
        item: "floor",
        reason: "the response joins app_user for who ran each row; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/floor.rs",
        item: "states_between",
        reason: "the response joins app_user for who changed the state; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/floor.rs",
        item: "state_now",
        reason: "the response joins app_user for who changed the state; READ_AND and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "manufacturing/src/floor.rs",
        item: "STATE_ROW",
        reason: "set_state, start and stop validate the centre's company before composing this fragment and bind that company into the state row",
    },
    Exception {
        file: "manufacturing/src/floor.rs",
        item: "a_state_on_a_whole_millisecond_is_inside_the_range",
        reason: "this unit test writes its own editor-owned fixture; no company session or person-facing query is involved",
    },
    Exception {
        file: "project/src/lib.rs",
        item: "seed",
        reason: "the workspace seed creates the single dependency transaction lock on the editor connection; it is not a person's project read",
    },
    Exception {
        file: "project/src/work/hours.rs",
        item: "THE_DAY",
        reason: "log, correct and remove validate the parent company before composing this fragment; the day id and stored company come from that visible parent",
    },
    Exception {
        file: "weighbridge/src/tickets.rs",
        item: "convert_kilograms",
        reason: "the schema migration uses the editor connection to convert every company's existing tickets; person-facing reads remain company-filtered",
    },
    Exception {
        file: "invoice/src/payee.rs",
        item: "backfill",
        reason: "the boot upgrade copies, once, onto every company's issued invoices the seller account their files printed before the copy; no person reads, and each update keeps the invoice's company",
    },
    Exception {
        file: "weighbridge/src/tickets.rs",
        item: "copy_missing_names",
        reason: "the boot migration uses the editor connection to fill every company's stored names; each update keeps the ticket's company",
    },
    Exception {
        file: "equipment/src/actions/register.rs",
        item: "EQUIPMENT_FIELDS",
        reason: "the enclosing instrument read is company-filtered; the nested meter read follows that instrument and cannot see the outer company binds",
    },
    Exception {
        file: "equipment/src/actions/register.rs",
        item: "EQUIPMENT_LIST_FIELDS",
        reason: "the enclosing instrument page is company-filtered; the nested meter read follows that instrument and cannot see the outer company binds",
    },
    Exception {
        file: "equipment/src/actions/doors.rs",
        item: "seed_plan_due_soon",
        reason: "this is a workspace maintenance reminder, not a person's read; each plan keeps its company and the alert reader carries every company",
    },
    Exception {
        file: "equipment/src/bookings.rs",
        item: "BOOKING_FIELDS",
        reason: "the enclosing booking read is company-filtered; its stopping faults follow the same instrument and cannot see the outer company binds",
    },
    Exception {
        file: "equipment/src/bookings.rs",
        item: "booking",
        reason: "the response joins app_user for the booker; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "equipment/src/faults.rs",
        item: "seed_fault_stops_use",
        reason: "this is a workspace fault reminder, not a person's read; every fault keeps its company and the alert reader carries every company",
    },
    // The laboratory's exceptions (lab_results, lab_samples, lab_methods)
    // left with its modules (spec 207 step 2.5); its repository scans them.
    Exception {
        file: "livechat/src/chat/ratings.rs",
        item: "operator_report",
        reason: "livechat_conversation is PERMISSIONS NONE; the editor aggregate applies READ_AND and the company binds before any channel is read",
    },
    Exception {
        file: "livechat/src/chat/conversations.rs",
        item: "opens_since",
        reason: "livechat_conversation is PERMISSIONS NONE; the editor count applies both the source company and READ_AND",
    },
    Exception {
        file: "livechat/src/chat/conversations.rs",
        item: "row",
        reason: "livechat_conversation is PERMISSIONS NONE; the editor read applies READ_AND and validates the returned company before reading its channel",
    },
    Exception {
        file: "livechat/src/chat/conversations.rs",
        item: "row_by_token",
        reason: "livechat_conversation is PERMISSIONS NONE; the public token lookup stays on the editor connection with READ_AND and then validates the stored company",
    },
    Exception {
        file: "livechat/src/chat/conversations.rs",
        item: "conversations",
        reason: "livechat_conversation is PERMISSIONS NONE; the editor list applies READ_AND and its company binds before any channel is read",
    },
    Exception {
        file: "livechat/src/parity.rs",
        item: "open_chats",
        reason: "livechat_conversation is PERMISSIONS NONE; the editor routing count applies both the source company and READ_AND",
    },
    Exception {
        file: "campaigns/src/sending.rs",
        item: "campaign",
        reason: "campaign_recipient is PERMISSIONS NONE; the visible campaign's company is validated and the editor query applies both that company and READ_AND",
    },
    Exception {
        file: "campaigns/src/sending.rs",
        item: "recipient_counts",
        reason: "campaign_recipient is PERMISSIONS NONE; the source campaign's company is validated and the editor aggregate applies both that company and READ_AND",
    },
    Exception {
        file: "campaigns/src/sending/consent.rs",
        item: "withdraw_by_token",
        reason: "campaign_recipient is PERMISSIONS NONE; the public token lookup stays on the editor connection with READ_AND and withdraws only in the recipient's stored company",
    },
    Exception {
        file: "campaigns/src/sending/tracking.rs",
        item: "opened",
        reason: "campaign_recipient is PERMISSIONS NONE; the public token update stays on the editor connection with READ_AND and the trial write keeps the recipient's company",
    },
    Exception {
        file: "campaigns/src/sending/dispatch.rs",
        item: "still_waiting",
        reason: "campaign_recipient is PERMISSIONS NONE; the source campaign's company is validated and the editor count applies both that company and READ_AND",
    },
    Exception {
        file: "campaigns/src/sending/consent.rs",
        item: "consents",
        reason: "contact_consent is PERMISSIONS NONE; the narrow consent action stays on the editor connection and applies READ_AND",
    },
    Exception {
        file: "campaigns/src/sending/consent.rs",
        item: "consent_on",
        reason: "contact_consent is PERMISSIONS NONE; the send decision stays on the editor connection and applies the recipient's company and READ_AND",
    },
    Exception {
        file: "campaigns/src/sms.rs",
        item: "campaign",
        reason: "sms_campaign_recipient is PERMISSIONS NONE; the narrow action validates the campaign company and applies it with READ_AND",
    },
    Exception {
        file: "campaigns/src/mailing.rs",
        item: "members_of",
        reason: "mailing_list_member is PERMISSIONS NONE; the aggregate applies the visible list's company and READ_AND",
    },
    Exception {
        file: "campaigns/src/mailing.rs",
        item: "chosen_from_in",
        reason: "contact_consent and mailing_list_member are PERMISSIONS NONE; the action validates the parent company and applies it with READ_AND",
    },
    Exception {
        file: "campaigns/src/mailing.rs",
        item: "hard_bounced_in",
        reason: "address_bounce is PERMISSIONS NONE; the send decision applies the recipient's company and READ_AND",
    },
    Exception {
        file: "campaigns/src/privacy.rs",
        item: "sweep",
        reason: "all campaign personal tables are PERMISSIONS NONE; the retention sweep applies READ_AND and company binds to every select, update and delete",
    },
    Exception {
        file: "campaigns/src/trial.rs",
        item: "campaign_of_recipient",
        reason: "campaign_recipient is PERMISSIONS NONE; the recipient was marked through READ_AND and this editor read applies READ_IN before returning its stored company",
    },
    Exception {
        file: "recruitment/src/hiring.rs",
        item: "APPLICANT_FIELDS",
        reason: "the enclosing applicant query is company-filtered; its survey and tag subqueries only run for that visible applicant and both children store the applicant's company",
    },
    Exception {
        file: "loyalty/src/actions/document.rs",
        item: "SPEND",
        reason: "apply resolves the document's company through its owner, validates it with write_company, and finds the code only in that company before running this static fragment",
    },
    Exception {
        file: "loyalty/src/actions/document.rs",
        item: "LOWER",
        reason: "apply resolves the document's company through its owner, validates it with write_company, and finds the card only in that company before running this static fragment",
    },
    Exception {
        file: "loyalty/src/actions/document.rs",
        item: "RECORD",
        reason: "apply binds the document's validated company into both rows. The code or card was found only in that company, so the static create cannot cross the wall",
    },
    Exception {
        file: "crm/src/whatsapp.rs",
        item: "kept",
        reason: "crm_whatsapp_secret is PERMISSIONS NONE, so the sealed row is read only on the editor connection after write_company validates its derived company; READ_IN_REF is still applied",
    },
    Exception {
        file: "quality/src/issues.rs",
        item: "CHECK_FIELDS",
        reason: "the enclosing check is company-filtered and its nonconformity is written in the same transaction with that company. SurrealDB 3.3.5 does not see the outer binds inside this subquery",
    },
    Exception {
        file: "quality/src/issues.rs",
        item: "INCIDENT_FIELDS",
        reason: "the enclosing incident is company-filtered and its escalation is written in the same transaction with that company. SurrealDB 3.3.5 does not see the outer binds inside this subquery",
    },
    Exception {
        file: "quality/src/issues.rs",
        item: "point",
        reason: "the response joins app_user for the checker, and that table grants a record session no reads. READ_IN and its binds keep the company wall on the editor connection",
    },
    Exception {
        file: "quality/src/issues.rs",
        item: "check",
        reason: "the response joins app_user for the checker, and that table grants a record session no reads. READ_IN and its binds keep the company wall on the editor connection",
    },
    Exception {
        file: "quality/src/issues.rs",
        item: "nonconformity",
        reason: "the response joins app_user for the owner, and that table grants a record session no reads. READ_IN and its binds keep the company wall on the editor connection",
    },
    Exception {
        file: "quality/src/checklists.rs",
        item: "template",
        reason: "the run response joins app_user for who started it, and that table grants a record session no reads. READ_IN and its binds keep the company wall on the editor connection",
    },
    Exception {
        file: "quality/src/checklists.rs",
        item: "run",
        reason: "the response joins app_user for who started, completed and ticked it, and that table grants a record session no reads. READ_IN and its binds keep the company wall on the editor connection",
    },
    Exception {
        file: "invoice/src/invoices/drafts.rs",
        item: "DRAFT_WRITTEN",
        reason: "a draft's CREATE, shared by a draft written alone and the return invoice a \
                 purchase return writes in its own transaction. Its company is bound by \
                 draft_values, which takes it from write_company",
    },
    Exception {
        file: "invoice/src/down.rs",
        item: "claim",
        reason: "the draft an older build left was read through get, which is company-filtered, \
                 and onto reads it again behind the wall in the same transaction",
    },
    Exception {
        file: "invoice/src/collections/payments.rs",
        item: "PAYMENT_RECORDED",
        reason: "the bank module runs this statement inside its own transaction. \
                 The invoice was already read through get, which is company-filtered. \
                 Binding $xl_open here would break that caller, and this lane does not own bank",
    },
    Exception {
        file: "invoice/src/collections/payments.rs",
        item: "PAYMENT_VOIDED",
        reason: "the same statement the bank runs for a void. The payment's invoice was \
                 already refused when this request cannot see it",
    },
    Exception {
        file: "invoice/src/collections/payments.rs",
        item: "REFUND_RECORDED",
        reason: "the statement a payment's refund runs inside its own transaction. \
                 The payment was already read through payment, which is \
                 company-filtered, and the statement's predicate keeps the wall",
    },
    Exception {
        file: "invoice/src/collections.rs",
        item: "alert_rules",
        reason: "the overdue rule is stored and run by the alert reader, which binds only \
                 $today. It is a workspace rule, so the reader carries every company. \
                 A person's own rule carries only that person's companies. A person's lists are filtered",
    },
    Exception {
        file: "pos/src/counter.rs",
        item: "THROUGH_TILL",
        reason: "the predicate is READ_IN, copied because a const fragment cannot \
                 format another const. Callers bind $xl_open and $xl_companies. \
                 The words are the company wall (spec 189)",
    },
    Exception {
        file: "pos/src/counter.rs",
        item: "THROUGH_SALE",
        reason: "the same copied READ_IN predicate, on the sale instead of the till. \
                 Callers bind $xl_open and $xl_companies (spec 189)",
    },
    Exception {
        file: "pos/src/counter.rs",
        item: "loyalty_discount_statement",
        reason: "loyalty runs this fixed UPDATE inside its own transaction and \
                 binds only $document and $amount. The sale was already read \
                 through a company-filtered get. Binding $xl_open here would \
                 break that caller. The update does not change the company",
    },
    Exception {
        file: "pos/src/approvals.rs",
        item: "definitions",
        reason: "the effect runs inside the approver's transaction, which binds \
                 only $input, $about and $decider. The ask went through discount, \
                 which reads the sale through sale, and that read is company-filtered. \
                 Binding $xl_open here would break the approver. The update does \
                 not change the company",
    },
    Exception {
        file: "pos/src/counter/drafts.rs",
        item: "invoice",
        reason: "the counter stamps pos_sale on the draft it just wrote through the invoice \
                 module, which stored the company. This lane does not own pos",
    },
    Exception {
        file: "accounting/src/statements.rs",
        item: "consolidated_trial_balance",
        reason: "the role is the wall: the owner and a manager read every company's books. \
                 The record session filters by membership, so this read uses the editor connection",
    },
    Exception {
        file: "accounting/src/ledger.rs",
        item: "journal_counts",
        reason: "the migration counts entries for the whole workspace. \
                 Only the decision to repeat the repair leaves the check",
    },
    Exception {
        file: "accounting/src/ledger.rs",
        item: "backfill_ledgers",
        reason: "the schema migration uses the editor connection to bring every company in one \
                 workspace forward; each mirror keeps its source company, and all person-facing \
                 journal reads remain company-filtered",
    },
    Exception {
        file: "sales/src/actions/price.rs",
        item: "loyalty_discount_statement",
        reason: "loyalty runs this statement inside its own transaction, and that crate \
                 binds only the document and the amount. The document was already read \
                 through document_gross, which is company-filtered. This lane does not own loyalty",
    },
    Exception {
        file: "purchase/src/requests.rs",
        item: "get",
        reason: "the answer names who asked and who decided, which no company session reads; READ_IN and its binds keep the wall on the editor connection",
    },
    Exception {
        file: "purchase/src/requests.rs",
        item: "give_old_requests_a_company",
        reason: "the upgrade gives every request that has no company its own; no person asks",
    },
    Exception {
        file: "purchase/src/requests.rs",
        item: "overdue_rule",
        reason: "a workspace alert rule, not a person's read: it tells the person who asked, and the alert reader carries every company",
    },
    Exception {
        file: "purchase/src/published.rs",
        item: "on_order",
        reason: "one statement adds what is asked for to the lines of the open orders, which are reached through their order on the editor connection; READ_IN and its binds keep the wall on the requests",
    },
    Exception {
        file: "purchase/src/approvals.rs",
        item: "definitions",
        reason: "the effect runs inside the approver's transaction, which binds only \
                 $input, $about, $decider and $request_id. The order was submitted \
                 through ask_for_approval, which reads it through row, and that read \
                 is company-filtered. Binding $xl_open here would break the approver",
    },
    Exception {
        file: "purchase/src/payments.rs",
        item: "PAYMENT_RECORDED",
        reason: "the bank module runs this statement inside its own transaction. \
                 The invoice was already read through settled, which is company-filtered. \
                 Binding $xl_open here would break that caller, and this lane does not own bank",
    },
    Exception {
        file: "purchase/src/payments.rs",
        item: "PAYMENT_VOIDED",
        reason: "the same statement the bank runs for a void. The payment's invoice was \
                 already refused when this request cannot see it",
    },
    Exception {
        file: "purchase/src/intercompany.rs",
        item: "find_by_source",
        reason: "the bill is found by the source invoice, in the other company's books. \
                 The issuer need not be a member of that company. get and post are the \
                 company wall",
    },
    Exception {
        file: "purchase/src/intercompany.rs",
        item: "WRITTEN_WITH_THE_ISSUE",
        reason: "the bill is written into the other company's books while the issuer \
                 is working in their own, in the transaction that issues the invoice. \
                 The unique index on the source invoice is the second-bill wall. The \
                 one thing read of the old bill is its version, which goes onto the new \
                 one; nothing is answered to the issuer. \
                 neither_company_is_told_the_other_s_figures checks it",
    },
    Exception {
        file: "purchase/src/intercompany.rs",
        item: "CANCELLED_WITH_THE_INVOICE",
        reason: "cancel_source found this draft by the invoice being cancelled, whose own \
                 row the cancel moves only through READ_IN. It sets the other company's \
                 draft to cancelled and answers nothing of it. \
                 neither_company_is_told_the_other_s_figures checks it",
    },
    Exception {
        file: "invoice/src/intercompany.rs",
        item: "AS_ISSUED",
        reason: "it reads one issued invoice into the bill of the company that invoice is \
                 addressed to, inside the transaction that writes the bill. The issuer \
                 passed the wall on the invoice; the buyer reads the bill through its own, \
                 with what the invoice says to its customer and not the seller's note. \
                 neither_company_is_told_the_other_s_figures checks it",
    },
    Exception {
        file: "invoice/src/intercompany.rs",
        item: "standing",
        reason: "the buyer's bill asks where its invoice stands, and the invoice is the \
                 seller's. It answers the state, the customer and whether figures were \
                 kept, never an amount, and purchase says none of them to the person. \
                 neither_company_is_told_the_other_s_figures checks it",
    },
    Exception {
        file: "payment/src/approvals.rs",
        item: "definitions",
        reason: "the effect runs inside the approver's transaction, which binds only \
                 $input, $about, $asker, $asked_by, $request_id and $decider. The ask went \
                 through settings::save, which checks the company with write_company \
                 and the IBAN against that company's live accounts. Binding $xl_open \
                 here would break the approver. The update keeps the company",
    },
    Exception {
        file: "payment/src/settings.rs",
        item: "iban_for",
        reason: "the IBAN a transfer shows is the one the document's company named, \
                 read for that company by name: a customer's pay page has no company \
                 of its own. The document's company was read through the wall \
                 (engine::document_company), and bank's account_iban checks the \
                 account inside READ_IN",
    },
    Exception {
        file: "stock/src/approvals.rs",
        item: "definitions",
        reason: "the effect runs inside the approver's transaction, which binds only \
                 $input, $about, $asker, $asked_by, $request_id and $decider. The ask went \
                 through ask_to_adjust, which checks the shelf's company with \
                 write_company. Binding $xl_open here would break the approver. \
                 The statement stores the shelf warehouse's company",
    },
    Exception {
        file: "stock/src/hooks.rs",
        item: "refuse_if_it_moved",
        reason: "a product is one record for the workspace. A move in any company \
                 means it has been on a shelf, so turning it into a service is \
                 refused from every move. The editor connection sees every company",
    },
    Exception {
        file: "stock/src/actions/places.rs",
        item: "give_old_outside_places_a_company",
        reason: "the upgrade reads every company's use of a place to say whose it is; no person asks",
    },
    Exception {
        file: "stock/src/actions/moving.rs",
        item: "move_body",
        reason: "the statements of one move, run only inside move_stock_booked and moves_statement's caller, both of which take write_company first and bind its $writer and $restricted, which the statements check on the shelves' company",
    },
    Exception {
        file: "stock/src/worth.rs",
        item: "the_catch_up_costs_a_line_as_the_event_does",
        reason: "this test compares the schema event's words with the catch-up's. \
                 It does not query the table",
    },
    Exception {
        file: "payroll/src/rates.rs",
        item: "last_closed_month",
        reason: "a rate is a shared list, like the chart. A month any company \
                 closed keeps its rates, so this read is not narrowed to the \
                 company the person is working in. The editor connection sees \
                 every run",
    },
    Exception {
        file: "payroll/src/rates.rs",
        item: "take",
        reason: "a rate is a shared list, like the chart. A closed run of any \
                 company used it, as in delete below. The editor connection sees \
                 every run",
    },
    Exception {
        file: "payroll/src/rates.rs",
        item: "delete",
        reason: "a rate is a shared list, like the chart. A closed run of any \
                 company used it, so this read is not narrowed to the company \
                 the person is working in. The editor connection sees every run",
    },
    Exception {
        file: "purchase/src/intercompany_pay.rs",
        item: "of_invoice",
        reason: "the payment is company A's row, and company B's reader of the \
                 bill still lists it. The invoice was already read through settled, \
                 which is company-filtered. The same reason a supplier payment is listed",
    },
    Exception {
        file: "purchase/src/intercompany.rs",
        item: "cancel_source",
        reason: "cancelling the source invoice cancels the other company's draft, or \
                 leaves a posted bill as it is. The issuer need not be a member of \
                 that company. The editor connection is what can write it",
    },
    Exception {
        file: "sales/src/subscriptions.rs",
        item: "renew",
        reason: "the daily job reads every company's subscriptions and writes each \
                 subscription's own order. The list, the row and the figures are the \
                 wall. The job stays open on purpose",
    },
    Exception {
        file: "okr/src/goals.rs",
        item: "FIELDS",
        reason: "the parent objective is company-filtered, and every key result stores \
                 that objective's company when it is created",
    },
    Exception {
        file: "service/src/jobs.rs",
        item: "job_row",
        reason: "READ_IN and its bound companies are the wall. The editor read also \
                 projects the technician's email; the company record session hides \
                 that field and returns null to the job form",
    },
    Exception {
        file: "customer_portal/src/actions.rs",
        item: "open",
        reason: "opening a link runs before a session exists. The unique secret hash \
                 finds the one row and the company it names; every action after that \
                 runs under the narrowed session",
    },
    Exception {
        file: "customer_portal/src/quotes.rs",
        item: "live_link",
        reason: "portal_link is PERMISSIONS NONE, so the row is read on the editor \
                 connection with READ_IN and its company binds. Another company live \
                 link is never returned",
    },
    Exception {
        file: "customer_portal/src/lib.rs",
        item: "give_old_links_a_company",
        reason: "a schema migration before any request. It reads the links that have \
                 no company yet and writes the company the rule gives them",
    },
];

const FILTERED_FIRST_REASON: &str = "the id was read through a company-filtered helper before \
     this statement; the statement keeps that id and does not change its company";
const FILTERED_FIRST: &[(&str, &[&str])] = &[
    (
        "payment/src/engine.rs",
        &[
            "collect",
            "confirm",
            "finish_for",
            "settle_or_mark",
            "settle_the_order",
            "mark_unrecorded",
            "write_the_invoice_payment",
        ],
    ),
    ("payment/src/engine/paytr.rs", &["returned", "write"]),
    ("edocument/src/actions.rs", &["confirm", "set_archived"]),
    ("edocument/src/network.rs", &["send_invoice", "respond"]),
    ("payment/src/engine/checkout.rs", &["checkout", "webhook"]),
    ("payment/src/cards.rs", &["release"]),
    (
        "okr/src/goals.rs",
        &[
            "update",
            "move_to",
            "add_key_result",
            "record_value",
            "remove_key_result",
        ],
    ),
    (
        "service/src/jobs.rs",
        &["update", "reschedule", "start", "cancel", "invoice"],
    ),
    (
        "repair/src/orders.rs",
        &["update", "step", "add", "remove_line", "repair", "invoice"],
    ),
    ("subcontracting/src/orders.rs", &["mark", "receive"]),
    (
        "service/src/jobs/completion.rs",
        &["completion_state", "completion_write", "complete"],
    ),
    ("service/src/jobs/lines.rs", &["add", "remove_line"]),
    ("workplace/src/cafeteria.rs", &["update"]),
    ("workplace/src/catering.rs", &["update", "delete"]),
    (
        "workplace/src/cleaning.rs",
        &["create_task", "update_task", "archive_task"],
    ),
];

fn modules() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../modules")
}

fn sources() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![modules()];
    while let Some(dir) = stack.pop() {
        let entries =
            std::fs::read_dir(&dir).unwrap_or_else(|_| panic!("readable: {}", dir.display()));
        for entry in entries {
            let path = entry.expect("an entry").path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if name != "target" && name != "tests" {
                    stack.push(path);
                }
            } else if name.ends_with(".rs")
                && path.components().any(|part| part.as_os_str() == "src")
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn step(text: &str, at: usize) -> usize {
    at + text[at..].chars().next().map_or(1, |c| c.len_utf8())
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

fn commented(text: &str, at: usize) -> bool {
    let start = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
    text[start..].trim_start().starts_with("//")
}

struct Item {
    name: String,
    start: usize,
    end: usize,
}

/// Functions, and the consts a query can sit in when it is not inside one.
fn items(text: &str) -> Vec<Item> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if commented(text, at) {
            at = text[at..].find('\n').map_or(text.len(), |n| at + n + 1);
            continue;
        }
        if let Some(header) = starts_fn(text, at) {
            let open = text[at + header.len()..]
                .find('{')
                .map(|n| at + header.len() + n);
            let Some(open) = open else {
                at += header.len();
                continue;
            };
            let end = close_brace(text, open);
            out.push(Item {
                name: header
                    .rsplit([' ', '\n'])
                    .next()
                    .unwrap_or(header)
                    .to_string(),
                start: at,
                end,
            });
            at = open + 1;
            continue;
        }
        if let Some(header) = starts_const(text, at) {
            let end = const_end(text, at + header.len());
            out.push(Item {
                name: header
                    .rsplit([' ', '\n'])
                    .next()
                    .unwrap_or(header)
                    .to_string(),
                start: at,
                end,
            });
            at = end + 1;
            continue;
        }
        at = step(text, at);
    }
    out
}

/// A const ends at the `;` that is not inside a brace or a string. A query
/// stored in the string has its own semicolons, and those do not end the const.
fn const_end(text: &str, from: usize) -> usize {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    let mut at = from;
    while at < bytes.len() {
        let byte = bytes[at];
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
        } else {
            match byte {
                b'"' => in_string = true,
                b'{' => depth += 1,
                b'}' => depth -= 1,
                b';' if depth == 0 => return at,
                _ => {}
            }
        }
        at += 1;
    }
    text.len()
}

fn starts_fn(text: &str, at: usize) -> Option<&str> {
    let rest = &text[at..];
    for prefix in ["async fn ", "fn "] {
        if rest.starts_with(prefix) && (at == 0 || text.as_bytes()[at - 1].is_ascii_whitespace()) {
            let name_at = prefix.len();
            let name_end = rest[name_at..]
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .map_or(rest.len(), |n| name_at + n);
            if name_end > name_at {
                return Some(&rest[..name_end]);
            }
        }
    }
    None
}

fn starts_const(text: &str, at: usize) -> Option<&str> {
    let rest = &text[at..];
    if rest.starts_with("const ") && (at == 0 || text.as_bytes()[at - 1].is_ascii_whitespace()) {
        let name_at = "const ".len();
        let name_end = rest[name_at..]
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .map_or(rest.len(), |n| name_at + n);
        if name_end > name_at {
            return Some(&rest[..name_end]);
        }
    }
    None
}

fn close_brace(text: &str, open: usize) -> usize {
    let mut depth = 0usize;
    for (at, byte) in text.bytes().enumerate().skip(open) {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return at;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// Where each table is queried in one source, by the table's name. The source
/// is read once for all of them: one reading for each of two hundred tables is
/// minutes of work in a debug build.
fn queries(text: &str) -> HashMap<&str, Vec<usize>> {
    let mut found: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut line = 0;
    for whole in text.split_inclusive('\n') {
        if !commented(text, line) {
            for (at, _) in whole.char_indices() {
                if let Some(table) = queried_at(text, line + at) {
                    found.entry(table).or_default().push(line + at);
                }
            }
        }
        line += whole.len();
    }
    found
}

/// The table queried by the words that start here: `table: "invoice"` of a
/// paged read, `type::record('invoice'` after a verb, or a verb and the name.
fn queried_at(text: &str, at: usize) -> Option<&str> {
    let rest = &text[at..];
    if let Some(name) = rest.strip_prefix("table: \"") {
        let table = named(name);
        return name[table.len()..].starts_with('"').then_some(table);
    }
    if let Some(name) = rest.strip_prefix("type::record('") {
        let table = named(name);
        return (name[table.len()..].starts_with('\'') && verb_before(text, at)).then_some(table);
    }
    let verb = verb_at(text, at)?;
    Some(named(rest[verb.len()..].trim_start()))
}

/// The name these words begin with, empty when they begin with none.
fn named(text: &str) -> &str {
    let end = text
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(text.len());
    &text[..end]
}

fn verb_at(text: &str, at: usize) -> Option<&str> {
    const VERBS: [&str; 5] = ["FROM ", "UPDATE ", "CREATE ", "DELETE ", "UPSERT "];
    let rest = &text[at..];
    let before_ok = at == 0 || !text.as_bytes()[at - 1].is_ascii_alphanumeric();
    if !before_ok {
        return None;
    }
    VERBS.into_iter().find(|verb| rest.starts_with(verb))
}

/// `UPDATE type::record('invoice'` and `FROM type::record('invoice'`.
/// `invoice = type::record('invoice'` is a foreign key, not a query on the table.
fn verb_before(text: &str, at: usize) -> bool {
    let before = text[..at].trim_end();
    ["FROM", "UPDATE", "CREATE", "DELETE", "UPSERT"]
        .into_iter()
        .any(|verb| before.ends_with(verb))
}

fn walled(body: &str) -> bool {
    ["READ_IN", "READ_AND", "write_company"]
        .into_iter()
        .any(|token| body.contains(token))
}

/// A read that names the helper also runs on the person's company session
/// (spec 189). A paged read does that inside `page::read`, which this scan
/// does not see, so naming `extend_binds` is the same promise. A write that
/// shares its transaction with the number series stays on `.guarded(`, which
/// is the editor connection: the series table grants select only.
fn on_the_session(body: &str) -> bool {
    let reads = body.contains("READ_IN") || body.contains("READ_AND");
    if !reads || !body.contains(".conn()") {
        return true;
    }
    body.contains("company_read") || body.contains("extend_binds") || body.contains(".guarded(")
}

/// Tables with no company of their own whose module reads them by themselves,
/// not only under a parent it has read: the wall goes through the parent, or
/// through the row's own link to the company.
const LISTED_THROUGH: &[&str] = &[
    "account_peppol_response",
    "calibration",
    "calibration_record",
    "payment_try",
    "posting_intake",
];

/// Queries on those tables that name no wall, and why.
const THROUGH_EXCEPTIONS: &[Exception] = &[
    Exception {
        file: "accounting/src/analytic.rs",
        item: "give_old_distributions_a_company",
        reason: "the upgrade asks which company each document was posted in; no person asks",
    },
    Exception {
        file: "edocument/src/network.rs",
        item: "write_response",
        reason: "the document was read in the asker's companies just before",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "claim",
        reason: "the payment was read by its link in the request's companies just before; the new order hangs from it",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "ask_for_the_page",
        reason: "the order is the one claim wrote just before",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "lapse",
        reason: "the order was read through its payment's company, or claim wrote it",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "not_believed",
        reason: "PayTR signed the notice for this order; the server writes it down and no person reads it here",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "refused",
        reason: "the order's payment was read in the request's companies just before",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "returned",
        reason: "the order comes from the open ones, which were read through their payment's company",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "write",
        reason: "the order's payment was read in the request's companies just before",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "unnoted",
        reason: "the server reads what the audit chain is still owed of the order whose notice it stored",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "noted",
        reason: "the server marks what the audit chain now says of the order whose notice it stored",
    },
    Exception {
        file: "payment/src/engine/paytr.rs",
        item: "ask_later",
        reason: "the order comes from the open ones, which were read through their payment's company",
    },
    Exception {
        file: "calibration/src/actions/programmes.rs",
        item: "enrol",
        reason: "the instrument was read by its code in the request's companies just before; the new row hangs from it",
    },
    Exception {
        file: "calibration/src/actions/readings.rs",
        item: "reissue",
        reason: "the reading was read through its programme's instrument just before; both ids come from that row",
    },
    Exception {
        file: "calibration/src/actions/seed.rs",
        item: "seed",
        reason: "a workspace alert rule, not a person's read; the alert reader carries every company",
    },
    Exception {
        file: "calibration/src/actions/seed.rs",
        item: "seed_due_soon",
        reason: "a workspace alert rule, not a person's read; the alert reader carries every company",
    },
    Exception {
        file: "accounting/src/intake.rs",
        item: "keep",
        reason: "the server keeps the one document it was posting, by its id; no person reads it here",
    },
];

/// The words of a wall that goes through a parent.
fn walled_through(body: &str) -> bool {
    walled(body) || body.contains("THROUGH_") || body.contains(".company ?? type::record(")
}

#[test]
fn every_query_on_a_table_reached_through_another_names_the_wall() {
    let mut missed = Vec::new();
    for path in sources() {
        let text = std::fs::read_to_string(&path).expect("source");
        let file = path.display().to_string();
        let owned = items(&text);
        let asked = queries(&text);
        for table in LISTED_THROUGH {
            assert!(
                xlarge_platform::company::reached_through(table).is_some(),
                "{table} is reached through nothing"
            );
            for &at in asked.get(table).into_iter().flatten() {
                let item = owned
                    .iter()
                    .filter(|item| item.start <= at && at <= item.end)
                    .min_by_key(|item| item.end - item.start);
                let walled = item.is_some_and(|item| {
                    walled_through(&text[item.start..=item.end])
                        || THROUGH_EXCEPTIONS
                            .iter()
                            .any(|left| file.ends_with(left.file) && left.item == item.name)
                });
                if !walled {
                    missed.push(format!(
                        "{file}:{} in {} queries {table} without its parent's company",
                        line_of(&text, at),
                        item.map_or("no function", |item| item.name.as_str())
                    ));
                }
            }
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

fn allowed(file: &str, item: &str) -> bool {
    EXCEPTIONS
        .iter()
        .any(|exception| file.ends_with(exception.file) && exception.item == item)
        || FILTERED_FIRST
            .iter()
            .any(|(path, items)| file.ends_with(path) && items.contains(&item))
}

#[test]
fn every_tagged_query_names_the_company_wall() {
    let mut missed = Vec::new();
    let sources = sources();
    for path in &sources {
        let text = std::fs::read_to_string(path).expect("source");
        let file = path.display().to_string();
        let owned = items(&text);
        let asked = queries(&text);
        for table in TAGGED {
            for &at in asked.get(table).into_iter().flatten() {
                let item = owned
                    .iter()
                    .filter(|item| item.start <= at && at <= item.end)
                    .min_by_key(|item| item.end - item.start);
                let Some(item) = item else {
                    missed.push(format!(
                        "{file}:{} sits outside a function and is not an exception",
                        line_of(&text, at)
                    ));
                    continue;
                };
                let body = &text[item.start..=item.end];
                if !walled(body) && !allowed(&file, &item.name) {
                    missed.push(format!(
                        "{file}:{} in {} queries {table} without READ_IN, READ_AND or write_company",
                        line_of(&text, at),
                        item.name
                    ));
                    continue;
                }
                if !on_the_session(body) && !allowed(&file, &item.name) {
                    missed.push(format!(
                        "{file}:{} in {} reads {table} through the helper but not on the company session",
                        line_of(&text, at),
                        item.name
                    ));
                }
            }
        }
    }
    assert!(
        missed.is_empty(),
        "a company-tagged query is missing the wall:\n{}",
        missed.join("\n")
    );
    assert!(!FILTERED_FIRST_REASON.is_empty());
    for exception in EXCEPTIONS {
        assert!(!exception.reason.is_empty(), "an exception needs a reason");
        assert!(
            sources
                .iter()
                .any(|path| path.display().to_string().ends_with(exception.file)),
            "exception {} no longer has a file",
            exception.file
        );
    }
}
