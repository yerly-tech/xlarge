//! The company boundary (spec 189).
//!
//! A request runs as a role that bypasses table permissions, so the wall is
//! this module. Every read of a company-tagged table adds [`READ_IN`] (or
//! [`READ_AND`] on a query that already has a `WHERE`) and binds
//! [`bound`]. Every write asks [`write_company`] and stores that id. A
//! company the person is not in is refused.

use serde_json::Value;

use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::DEFAULT_COMPANY;

/// The company-tagged tables this round keeps behind the wall. Journal
/// entries, invoices, fixed assets, quotes, sales orders, purchase orders,
/// requests for quotation, supplier invoices, intercompany bills and
/// intercompany payments are the documents a person lists, reads, changes
/// and posts. A line is reached
/// through its parent, which was already filtered: an asset's custody and
/// its depreciation months, an invoice's lines, a quote's or an order's
/// lines, a purchase order's lines and receipts, a request's offers, and an
/// intercompany bill's lines. A bank account carries the company. Its
/// statement lines, the cheques and their physical leaves, the reconcile rules and their matches each
/// store that same company, so the rule applies to them on their own: a
/// person lists those tables without going through the account. A payroll
/// run and an expense claim carry the company they were written in, and
/// closing or approving posts into that company's books. Quality checks,
/// nonconformities, incidents, complaints and checklist runs belong to one
/// company; check points and checklist templates stay shared definitions.
/// A line is reached
/// through that parent. Rates, pay cards, expense categories and company
/// cards stay shared lists. A subscription carries the company its orders
/// belong to. A warehouse belongs to one company. A stock
/// move, a picking and a valuation line follow that warehouse. A landed cost
/// belongs to the company of the receipts it spreads over, and a bill's share
/// of the stock value to the company whose shelf the receipt went onto. A pick list
/// belongs to the company of the transfers it groups. A transfer between
/// shelves belongs to the company of the shelf it leaves, and a stocktake
/// to the company of the shelf it counts; their lines are reached through
/// them. A till
/// belongs to one company, and its sessions and orders follow it. A service
/// job belongs to the company whose number series numbered it. An objective
/// and its key results belong to the company where the objective was written.
/// Menus, cut-off settings, catering and cleaning belong to one company too;
/// meal marks and done rows follow their visible menu or task. A journal
/// draft is one company's books, the same way the entry it becomes is. A
/// deferral is the schedule of one company's books, and recognition posts
/// that company. An attachment belongs to the company of the tagged record it
/// is about, or else to the company its uploader was working in (the
/// security review of 2026-11-27); a scheduled report's file, to the company
/// of the person it was drawn for. An import's dry run, the files its screen
/// keeps and the rows it lists belong to the company it was made in. An
/// outgoing mail belongs to the company of the record it is about, or
/// else to the company its sender was working in. A payment belongs to the
/// company of what it pays, and a charge on a stored card, which names no
/// document, to the company it was made in. A sent e-document belongs to its
/// invoice's company, and a received one to the company it is addressed to;
/// a despatch file is reached through its delivery. A team named on a quote,
/// an order, a lead or a deal, the mark of a purchase document sent to its
/// supplier and the analytic split of a document's line each belong to the
/// company of the document they name by text ([`kept_in`]). A sales target
/// belongs to the company it was set in, whose orders it is weighed against.
/// A signature belongs to the company of the record it is on. A repair and an
/// order to a subcontractor belong to the company of the shelf their goods
/// leave; what hangs from either is reached through it. A dealer's order
/// belongs to its sales order's company, and what was posted or printed to the
/// company of what it is about. A minimum and maximum belongs to the company
/// whose shelves it is measured against. A material request belongs to the
/// company that asks for the goods.
/// The guard reads this same list.
pub const TAGGED: &[&str] = &[
    "journal_entry",
    "invoice",
    "attachment",
    "mail",
    "fixed_asset",
    "quality_check",
    "nonconformity",
    "incident",
    "complaint",
    "checklist_run",
    "quote",
    "sales_order",
    "sales_subscription",
    "sales_target",
    "sales_team_on",
    "purchase_order",
    "purchase_blanket",
    "purchase_sent",
    "material_request",
    "rfq",
    "purchase_invoice",
    "intercompany_bill",
    "intercompany_payment",
    "bank_account",
    "bank_line",
    "cheque",
    "cheque_leaf",
    "bank_reconcile_rule",
    "bank_reconciliation",
    "payment_iban",
    "payment_transaction",
    "card_charge",
    "edocument_draft",
    "account_peppol",
    "erp_import_preview",
    "erp_import_screen",
    "erp_import_report",
    "payroll_run",
    "expense_claim",
    "expense_advance",
    "stock_warehouse",
    "stock_move",
    "stock_picking",
    "stock_move_cost",
    "stock_cost",
    "stock_landed_cost",
    "stock_value_share",
    "stock_pick_batch",
    "stock_transfer",
    "stock_count",
    "stock_reorder_rule",
    "pos_till",
    "pos_session",
    "pos_sale",
    "service_job",
    "repair_order",
    "subcontract_order",
    "dealer_order",
    "dispatch",
    "objective",
    "key_result",
    "menu_day",
    "workplace_settings",
    "catering",
    "cleaning_area",
    "cleaning_task",
    "journal_draft",
    "deferral",
    "analytic_distribution",
    "signature",
    "loyalty_program",
    "loyalty_rule",
    "loyalty_reward",
    "loyalty_card",
    "loyalty_code",
    "loyalty_redemption",
    "loyalty_history",
    "crm_stage",
    "crm_reason",
    "crm_lead",
    "crm_activity",
    "crm_form",
    "crm_form_day",
    "crm_pipeline",
    "crm_recurring_plan",
    "crm_deal",
    "crm_whatsapp",
    "crm_whatsapp_secret",
    "crm_whatsapp_thread",
    "crm_whatsapp_message",
    "crm_whatsapp_reply",
    "crm_whatsapp_intent",
    "crm_whatsapp_receipt",
    "crm_lead_tag",
    "crm_lead_merge",
    "crm_team",
    "crm_team_member",
    "crm_assign_rule",
    "crm_assign_turn",
    "crm_reveal",
    "crm_reveal_rule",
    "crm_reveal_lookup",
    "crm_activity_plan",
    "crm_activity_plan_step",
    "crm_credit_once",
    "job_opening",
    "recruitment_stage",
    "applicant",
    "applicant_move",
    "recruitment_settings",
    "applicant_skill",
    "applicant_source",
    "applicant_tag",
    "applicant_degree",
    "applicant_tag_link",
    "job_interviewer",
    "interview",
    "interview_rating",
    "opening_survey",
    "applicant_survey",
    "applicant_reply",
    "campaign",
    "campaign_recipient",
    "campaign_day",
    "contact_consent",
    "campaign_return",
    "campaigns_settings",
    "campaign_trial",
    "mailing_list",
    "mailing_list_member",
    "mailing_segment",
    "campaign_link",
    "campaign_bounce",
    "address_bounce",
    "sms_campaign",
    "sms_campaign_recipient",
    "ticket",
    "ticket_message",
    "kb_article",
    "kb_revision",
    "helpdesk_settings",
    "portal_link",
    "portal_sign_up_mailed",
    "livechat_setting",
    "livechat_conversation",
    "livechat_rule",
    "livechat_tag",
    "livechat_expertise",
    "livechat_operator_skill",
    "livechat_open_gate",
    "livechat_proof_mailed",
    "analysis_request",
    "sample",
    "sample_custody_event",
    "sample_test",
    "sample_acceptance_rule",
    "analytical_run",
    "analytical_run_line",
    "lab_samples_setting",
    "test_result",
    "returned_result",
    "sample_test_reagent",
    "test_assignment",
    "solution_standardisation",
    "instrument_channel",
    "instrument_reading",
    "instrument_door",
    "test_method",
    "method_authorisation",
    "opinion_authorisation",
    "spec_set",
    "spec_limit",
    "test_panel",
    "test_panel_line",
    "method_formula",
    "formula_input",
    "equipment",
    "equipment_tree",
    "maintenance_plan",
    "maintenance_stage",
    "maintenance_request",
    "equipment_fault",
    "equipment_key",
    "equipment_reading",
    "equipment_booking",
    "maintenance_team",
    "maintenance_team_member",
    "maintenance_part",
    "work_order",
    "weighing",
    "project",
    "project_task",
    "project_hours",
    "project_day",
    "project_sale_line",
    "project_stage",
    "project_tag",
    "project_task_tag",
    "project_task_assignee",
    "project_link",
    "project_task_dependency",
    "project_dependency_lock",
    "project_milestone",
    "project_recurrence",
    "project_template",
    "project_template_line",
    "project_share",
    "project_update",
    "mfg_centre",
    "mfg_bill",
    "mfg_order",
    "mfg_reason",
    "mfg_run",
    "mfg_state",
    "mfg_plan",
    "mfg_batch_procedure",
    "mfg_batch_procedure_step",
    "mfg_batch",
    "mfg_batch_step",
    "mfg_unbuild",
];

/// The access method a person's company session signs in through (spec 189).
pub const ACCESS: &str = "company_scope";

/// `DEFINE ACCESS` for [`ACCESS`]. The server writes it when it makes a
/// database, and a server-level migrate writes it again: a takeout carries
/// no access method. `OVERWRITE`, so the second write is the same method.
pub fn access_statement() -> String {
    format!(
        "DEFINE ACCESS OVERWRITE {ACCESS} ON DATABASE TYPE RECORD \
         SIGNIN ( SELECT * FROM company_actor WHERE user = type::record('app_user', $user) ) \
         DURATION FOR TOKEN 12h, FOR SESSION 12h"
    )
}

/// The database rule on a company-tagged table (spec 189), measured on
/// surrealdb 3.3.5. A row with no company yet is `company:the`, the same
/// reading the application filter uses. The alert reader is the other record
/// session. Its record carries `companies`, as a person's `company_actor`
/// does, and this same clause is what it may read (spec 189). A rule a
/// person wrote sets that list to the person's companies before the query.
/// A rule with no person is the workspace's, and the list is every company.
pub const RULE: &str = "PERMISSIONS FOR select, create, update, delete \
     WHERE (company ?? type::record('company', 'the')) IN $auth.companies";

/// The same rule for a table whose existing `company` field is business text,
/// not the legal company. CRM keeps its boundary in `company_ref` (spec 199).
pub const RULE_REF: &str = "PERMISSIONS FOR select, create, update, delete \
     WHERE (company_ref ?? type::record('company', 'the')) IN $auth.companies";

/// [`RULE`] for a table the server alone writes: a company session reads its
/// companies' rows and creates, changes and deletes none. For a record whose
/// move must do something else in the same transaction, as closing a payroll
/// run tells the books.
pub const RULE_READ_ONLY: &str = "PERMISSIONS FOR select \
     WHERE (company ?? type::record('company', 'the')) IN $auth.companies, \
     FOR create, update, delete NONE";

/// The company predicate, for a filter list that adds its own `WHERE`.
/// A row with no company yet is the workspace's first company, `company:the`.
pub const READ_IN: &str =
    "($xl_open = true OR record::id(company ?? type::record('company', 'the')) IN $xl_companies)";

/// The same predicate, for a query that already says `WHERE`.
pub const READ_AND: &str = " AND ($xl_open = true OR record::id(company ?? type::record('company', 'the')) IN $xl_companies)";

/// [`READ_IN`] for a table that keeps its legal company in `company_ref`.
pub const READ_IN_REF: &str = "($xl_open = true OR record::id(company_ref ?? type::record('company', 'the')) IN $xl_companies)";

/// [`READ_AND`] for a table that keeps its legal company in `company_ref`.
pub const READ_AND_REF: &str = " AND ($xl_open = true OR record::id(company_ref ?? type::record('company', 'the')) IN $xl_companies)";

/// Where a row keeps its company when its table has no company field of its
/// own: through the record it hangs from. For a read whose table is declared
/// by a module; a module's own query names its parent itself.
const THROUGH: &[(&str, &str)] = &[
    ("company", "id"),
    ("calibration", "equipment.company"),
    ("calibration_record", "calibration.equipment.company"),
    ("edocument_draft_line", "draft.company"),
    ("invoice_payment", "invoice.company"),
    ("invoice_refund", "invoice.company"),
    ("pos_table", "till.company"),
    ("purchase_invoice_term", "invoice.company"),
    ("quote_extra_page", "quote.company"),
    ("repair_quote", "repair_order.company"),
    ("repair_removed", "repair_order.company"),
    ("stock_location", "warehouse.company"),
    ("stock_on_hand", "location.warehouse.company"),
    ("stock_operation_type", "warehouse.company"),
    ("stock_route", "warehouse.company"),
];

/// The company predicate of any table, for a read that takes its table from a
/// declaration. None is a table every company shares. Read it on [`reading`]
/// and bind [`bound`].
pub(crate) fn wall(table: &str) -> Option<String> {
    wall_at(table, "")
}

/// [`wall`] for a row that holds a link to the record: `record.` goes before
/// the path to its company. Read it on the editor connection.
pub(crate) fn wall_at(table: &str, link: &str) -> Option<String> {
    let path = if !TAGGED.contains(&table) {
        THROUGH.iter().find(|(child, _)| *child == table)?.1
    } else if table.starts_with("crm_") {
        "company_ref"
    } else {
        "company"
    };
    let own = format!(
        "($xl_open = true OR record::id({link}{path} ?? type::record('company', 'the')) IN $xl_companies)"
    );
    // The places outside the stock (suppliers, goods on their way) that stand on
    // the first company's warehouse have been used by every company, so what is
    // in them is added up over all: it is shown to somebody of every company.
    // Those of another company are its own alone.
    Some(if table == "stock_on_hand" {
        format!(
            "{own} AND ($xl_open = true OR {link}location.kind = 'internal' \
             OR ({link}location.warehouse.company ?? type::record('company', 'the')) != type::record('company', 'the') \
             OR array::len((SELECT VALUE id FROM company WHERE record::id(id) NOT IN $xl_companies)) = 0)"
        )
    } else {
        own
    })
}

/// Whether a table's own records say their company.
pub(crate) fn tagged(table: &str) -> bool {
    TAGGED.contains(&table)
}

/// The connection [`wall`] is read on. A tagged table is read on the person's
/// company session. A row reached through its parent stays on the editor: that
/// session cannot see another company's parent, so the company comes back
/// empty and the fallback to `company:the` would let the row through.
pub(crate) fn reading(handle: &Handle, table: &str) -> Handle {
    if tagged(table) {
        handle.company_read()
    } else {
        handle.clone()
    }
}

/// Whether this request sees every company, and the companies it belongs to
/// when it does not. Bind these as `$xl_open` and `$xl_companies`. An open
/// request binds `true` and an empty list; a narrowed one binds `false` and
/// its ids. An empty list with `false` matches nothing.
pub fn bound(handle: &Handle) -> (bool, Vec<String>) {
    let scope = handle.company_scope();
    if scope.restricted {
        (false, scope.companies)
    } else {
        (true, Vec::new())
    }
}

/// Whether this request may see records of more than one company, so that
/// which one a record belongs to is worth asking. Somebody of one company has
/// that one open.
pub fn several(handle: &Handle) -> bool {
    let scope = handle.company_scope();
    !scope.restricted || scope.companies.len() > 1
}

/// Append `$xl_open` and `$xl_companies` to the binds a paged read takes.
pub fn extend_binds(handle: &Handle, binds: &mut Vec<(&'static str, Value)>) {
    let (open, companies) = bound(handle);
    binds.push(("xl_open", Value::Bool(open)));
    binds.push(("xl_companies", Value::from(companies)));
}

/// The company a write may store.
///
/// A narrowed request may name only a company it belongs to: the one it
/// asked for, or the one it is working in. An open request may name any
/// company, and stores `company:the` when nobody named one. A company the
/// person is not in is `identity.not_in_company`.
pub fn write_company(handle: &Handle, asked: Option<&str>) -> Result<String> {
    let scope = handle.company_scope();
    let asked = asked.map(str::trim).filter(|text| !text.is_empty());
    let chosen = asked
        .map(str::to_string)
        .or_else(|| scope.current.clone())
        .unwrap_or_else(|| DEFAULT_COMPANY.to_string());
    if scope.restricted && !scope.companies.contains(&chosen) {
        return Err(AppError::forbidden("identity.not_in_company").with("company", chosen));
    }
    Ok(chosen)
}

/// The company of a row that hangs from a record it names by text: the
/// record's, where this request may read it. A record that is not there and
/// one of another company both leave the row in the company it is written in,
/// so what is written does not tell them apart.
pub fn kept_in(handle: &Handle, record: Option<String>) -> Result<String> {
    let (open, mine) = bound(handle);
    let readable = record.filter(|company| open || mine.contains(company));
    write_company(handle, readable.as_deref())
}

/// Lines a person reaches only through a company-tagged record, as the module
/// that owns them reads them: the line's table, its link, and where that points.
/// The parent is tagged, or reached through in turn: the walk climbs as many
/// steps as the list draws. A line that hangs on nothing is
/// `company:the`, as every read of it takes it: a shelf with no warehouse.
/// A parent `company` is the company itself, on a table the server alone
/// writes and no company session opens.
///
/// Every table of a build is in [`TAGGED`], here, or in the server's list of
/// what the workspace shares; its walk refuses one that is in none
/// (`company_reads_walks.rs`).
const REACHED_THROUGH: &[(&str, &str, &str)] = &[
    ("account_peppol_response", "document", "account_peppol"),
    ("accrual", "company", "company"),
    ("accrual_line", "company", "company"),
    ("approval_request", "company", "company"),
    ("approval_step", "request", "approval_request"),
    ("asset_custody", "asset", "fixed_asset"),
    ("asset_depreciation", "asset", "fixed_asset"),
    ("asset_review", "asset", "fixed_asset"),
    ("calibration", "equipment", "equipment"),
    ("calibration_record", "calibration", "calibration"),
    ("checklist_run_item", "run", "checklist_run"),
    ("cleaning_done", "task", "cleaning_task"),
    ("complaint_message", "complaint", "complaint"),
    ("deferral_slice", "deferral", "deferral"),
    ("edocument_despatch", "stock_delivery", "stock_delivery"),
    ("edocument_draft_line", "draft", "edocument_draft"),
    ("expense_advance_use", "advance", "expense_advance"),
    ("expense_line", "claim", "expense_claim"),
    ("expense_reinvoice", "claim", "expense_claim"),
    ("import_job", "file", "attachment"),
    ("import_row", "job", "import_job"),
    ("intercompany_bill_line", "bill", "intercompany_bill"),
    ("invoice_down_deduction", "invoice", "invoice"),
    ("invoice_down_payment", "invoice", "invoice"),
    ("invoice_line", "invoice", "invoice"),
    ("invoice_note", "company", "company"),
    ("invoice_note_line", "invoice", "invoice"),
    ("invoice_of_order", "invoice", "invoice"),
    ("invoice_payment", "invoice", "invoice"),
    ("invoice_payment_line", "invoice", "invoice"),
    ("invoice_product_sent", "invoice", "invoice"),
    ("invoice_refund", "invoice", "invoice"),
    ("invoice_return", "invoice", "invoice"),
    ("invoice_return_line", "invoice", "invoice"),
    ("invoice_sent", "invoice", "invoice"),
    ("iys_evidence", "company", "company"),
    ("key_result_value", "key_result", "key_result"),
    ("meal_mark", "menu", "menu_day"),
    ("payment_try", "payment", "payment_transaction"),
    ("payroll_line", "run", "payroll_run"),
    ("payroll_month", "company", "company"),
    ("portal_code", "link", "portal_link"),
    ("portal_code_claim", "link", "portal_link"),
    ("portal_code_use", "code", "portal_code"),
    ("pos_display", "till", "pos_till"),
    ("pos_guest_order", "till", "pos_till"),
    ("pos_kiosk_code", "till", "pos_till"),
    ("pos_kiosk_number", "till", "pos_till"),
    ("pos_kitchen_ticket", "sale", "pos_sale"),
    ("pos_late_cash", "company", "company"),
    ("pos_menu_code", "table", "pos_table"),
    ("pos_offline_key", "till", "pos_till"),
    ("pos_pay_link", "sale", "pos_sale"),
    ("pos_quick_key", "till", "pos_till"),
    ("pos_table", "till", "pos_till"),
    ("pos_z", "session_id", "pos_session"),
    ("posting_intake", "company", "company"),
    ("posting_wait", "company", "company"),
    ("purchase_blanket_draw", "order_line", "purchase_order_line"),
    ("purchase_blanket_line", "blanket", "purchase_blanket"),
    ("purchase_debit_note", "company", "company"),
    ("purchase_invoice_receipt", "invoice", "purchase_invoice"),
    ("purchase_invoice_term", "invoice", "purchase_invoice"),
    (
        "purchase_invoice_term_line",
        "term",
        "purchase_invoice_term",
    ),
    ("purchase_order_line", "purchase_order", "purchase_order"),
    ("purchase_payment", "invoice", "purchase_invoice"),
    ("purchase_receipt", "order_line", "purchase_order_line"),
    ("purchase_return", "receipt", "purchase_receipt"),
    ("quote_extra_page", "quote", "quote"),
    ("quote_line", "quote", "quote"),
    ("quote_line_choice", "quote", "quote"),
    ("rfq_quote", "rfq", "rfq"),
    ("sales_order_line", "sales_order", "sales_order"),
    ("sales_payment_intent", "quote", "quote"),
    ("sales_subscription_period", "sales_order", "sales_order"),
    ("statement_year", "company", "company"),
    ("stock_count_line", "count", "stock_count"),
    ("stock_delivery", "sales_order", "sales_order"),
    ("stock_delivery_line", "delivery", "stock_delivery"),
    ("stock_despatch_file", "delivery", "stock_delivery"),
    ("stock_landed_cost_line", "landed", "stock_landed_cost"),
    ("stock_location", "warehouse", "stock_warehouse"),
    ("stock_on_hand", "location", "stock_location"),
    ("stock_counter_sale", "company", "company"),
    ("stock_day", "company", "company"),
    ("stock_operation_type", "warehouse", "stock_warehouse"),
    ("repair_goods", "repair_order", "repair_order"),
    ("repair_quote", "repair_order", "repair_order"),
    ("repair_removed", "repair_order", "repair_order"),
    ("stock_order_shipping", "sales_order", "sales_order"),
    ("stock_package", "location", "stock_location"),
    ("stock_package_line", "package", "stock_package"),
    ("stock_pick_batch_line", "batch", "stock_pick_batch"),
    ("stock_picking_line", "picking", "stock_picking"),
    ("stock_procurement", "warehouse", "stock_warehouse"),
    ("stock_putaway_rule", "location", "stock_location"),
    ("stock_reservation", "sales_order", "sales_order"),
    ("stock_route", "warehouse", "stock_warehouse"),
    ("stock_rule", "route", "stock_route"),
    ("stock_transfer_line", "transfer", "stock_transfer"),
    ("subcontract_return", "order", "subcontract_order"),
    ("supplier_bill_draft", "company", "company"),
    ("tax_tag_pending", "company", "company"),
    ("tax_tag_rewrite", "company", "company"),
];

/// Kinds of record a write says it is about (spec 008) that are not the name
/// of the table the record lives in.
const NAMED: &[(&str, &str)] = &[("livechat", "livechat_conversation")];

/// The link a line hangs by and the table it leads to, when this table is
/// reached through another one.
pub fn reached_through(table: &str) -> Option<(&'static str, &'static str)> {
    REACHED_THROUGH
        .iter()
        .find(|(line, _, _)| *line == table)
        .map(|(_, link, parent)| (*link, *parent))
}

/// The company of one record, when its table is behind the company wall and
/// the record is there: its own, or that of the record it is reached through.
/// A record with no company stored yet is `company:the`, as every read of
/// that table takes it. CRM keeps its legal company in `company_ref`
/// (spec 199).
pub(crate) async fn of_record(handle: &Handle, table: &str, id: &str) -> Result<Option<String>> {
    let mut table = table;
    let mut id = id.to_string();
    // Each step goes up to another table of the list, so the walk ends.
    for _ in 0..=REACHED_THROUGH.len() {
        let Some((link, parent)) = reached_through(table) else {
            return of_tagged(handle, table, &id).await;
        };
        let up = handle
            .conn()
            .query(
                "SELECT VALUE (IF $this[$link] THEN record::id($this[$link]) ELSE '' END)
                 FROM type::record($table, $id)",
            )
            .bind(("link", link))
            .bind(("table", table.to_string()))
            .bind(("id", id))
            .await
            .and_then(|mut response| response.take(0));
        match first_if_there(up)? {
            None => return Ok(None),
            Some(up) if up.is_empty() => return Ok(Some(DEFAULT_COMPANY.to_string())),
            Some(up) if parent == "company" => return Ok(Some(up)),
            Some(up) => {
                table = parent;
                id = up;
            }
        }
    }
    Err(AppError::internal("company.reached_through_a_loop").with("table", table))
}

/// [`of_record`] for a table that carries the company itself.
async fn of_tagged(handle: &Handle, table: &str, id: &str) -> Result<Option<String>> {
    if !TAGGED.contains(&table) {
        return Ok(None);
    }
    let found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(
                 (IF $by_ref THEN company_ref ELSE company END) ?? type::record('company', 'the'))
             FROM type::record($table, $id)",
        )
        .bind(("by_ref", table.starts_with("crm_")))
        .bind(("table", table.to_string()))
        .bind(("id", id.to_string()))
        .await
        .and_then(|mut response| response.take(0));
    first_if_there(found)
}

/// The first value a query answered. A table this workspace does not have yet
/// holds no record: the same reading as an activity's parent (`activities.rs`).
fn first_if_there(found: surrealdb::Result<Vec<String>>) -> Result<Option<String>> {
    match found {
        Ok(found) => Ok(found.into_iter().next()),
        Err(err) if crate::activities::missing_table(&err.to_string()) => Ok(None),
        Err(err) => Err(AppError::from(err)),
    }
}

/// The company whose people may read a record of this kind: its own, or that
/// of the record it is reached through. None when the kind belongs to every
/// company, and `Some(None)` when it belongs to one but the record is gone.
pub async fn reads_record(handle: &Handle, kind: &str, id: &str) -> Result<Option<Option<String>>> {
    if !places(kind) {
        return Ok(None);
    }
    Ok(Some(of_record(handle, table_of(kind), id).await?))
}

/// The company of each of these records of one tagged kind, read at once, for
/// an upgrade that gives rows the company of what they name by text. A record
/// that is gone, or whose table this workspace does not have, is not in the
/// answer.
pub async fn of_records(
    handle: &Handle,
    kind: &str,
    ids: Vec<String>,
) -> Result<Vec<(String, String)>> {
    let table = table_of(kind);
    if ids.is_empty() || !TAGGED.contains(&table) || table.starts_with("crm_") {
        return Ok(Vec::new());
    }
    let found: surrealdb::Result<Vec<Value>> = handle
        .conn()
        .query(
            "LET $rows = array::map($ids, |$id| type::record($table, $id));
             SELECT record::id(id) AS id,
                    record::id(company ?? type::record('company', 'the')) AS company
             FROM $rows;",
        )
        .bind(("table", table.to_string()))
        .bind(("ids", ids))
        .await
        .and_then(|mut response| response.take(1));
    let rows = match found {
        Ok(rows) => rows,
        Err(err) if crate::activities::missing_table(&err.to_string()) => Vec::new(),
        Err(err) => return Err(AppError::from(err)),
    };
    Ok(rows
        .iter()
        .filter_map(|row| {
            Some((
                row["id"].as_str()?.to_string(),
                row["company"].as_str()?.to_string(),
            ))
        })
        .collect())
}

/// Whether the wall says whose a record of this kind is: its table is
/// tagged, or reached through a tagged record. Every kind a write is about is
/// placed here or shared on purpose; the server's walk of its registry
/// refuses one that is neither (`company_reads_walks.rs`).
pub fn places(kind: &str) -> bool {
    let table = table_of(kind);
    TAGGED.contains(&table) || reached_through(table).is_some()
}

/// The table a record of this kind lives in.
pub fn table_of(kind: &str) -> &str {
    NAMED
        .iter()
        .find(|(named, _)| *named == kind)
        .map_or(kind, |(_, table)| table)
}

/// Whether this request may read a record of this kind, as far as companies
/// go. A record that is gone no longer says whose it was, so only somebody in
/// every company of the workspace reads what is left of it.
pub async fn may_read_record(handle: &Handle, kind: &str, id: &str) -> Result<bool> {
    let (open, mine) = bound(handle);
    if open {
        return Ok(true);
    }
    match reads_record(handle, kind, id).await? {
        None => Ok(true),
        Some(Some(company)) => Ok(mine.contains(&company)),
        Some(None) => Ok(crate::identity::companies(handle)
            .await?
            .iter()
            .all(|company| mine.contains(company))),
    }
}

/// The company of the one record with this id, whichever table behind the wall
/// it is in, tagged or reached through a tagged one: an approval names what it
/// is about by a bare id. None when no such record is there, and when two in
/// different companies are.
pub async fn of_bare_id(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle.conn().query("INFO FOR DB").await?;
    let known: Option<Value> = response.take(0)?;
    let here = |table: &&str| {
        known
            .as_ref()
            .is_some_and(|db| db["tables"].get(*table).is_some())
    };
    let tables: Vec<&str> = TAGGED.iter().copied().filter(here).collect();
    let lines: Vec<&str> = REACHED_THROUGH
        .iter()
        .map(|(line, _, _)| *line)
        .filter(here)
        .collect();
    let mut response = handle
        .conn()
        .query(
            "LET $rows = array::map($tables, |$table| type::record($table, $id));
             RETURN array::distinct((SELECT VALUE record::id(
                 (IF string::starts_with(record::tb(id), 'crm_') THEN company_ref ELSE company END)
                     ?? type::record('company', 'the'))
                 FROM $rows));
             LET $under = array::map($lines, |$table| type::record($table, $id));
             RETURN (SELECT VALUE record::tb(id) FROM $under WHERE record::exists(id));",
        )
        .bind(("tables", tables))
        .bind(("lines", lines))
        .bind(("id", id.to_string()))
        .await?;
    let mut found: Vec<String> = response.take(1)?;
    let lines: Vec<String> = response.take(3)?;
    for line in lines {
        if let Some(company) = reads_record(handle, &line, id).await?.flatten()
            && !found.contains(&company)
        {
            found.push(company);
        }
    }
    match found.as_slice() {
        [only] => Ok(Some(only.clone())),
        _ => Ok(None),
    }
}

/// The series a company numbers from (spec 189).
///
/// The workspace's first company keeps the key already printed, so the next
/// number follows it. Another company counts on its own key, from one.
pub fn series_key(base: &str, company: &str) -> String {
    if company == DEFAULT_COMPANY {
        base.to_string()
    } else {
        format!("{base}.{company}")
    }
}
