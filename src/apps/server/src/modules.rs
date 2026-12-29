//! Which modules this build contains.
//!
//! One line per module, and that is the only hand-written list in the system.
//! Everything else the module offers, its actions, screens, navigation,
//! permissions and schema, is read from its manifest. The previous system kept
//! three separate module vocabularies that disagreed with one another.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::registry::Registry;

mod bring_up;
mod declared;
mod own_text;
mod product;
mod screens;
mod wiring;
mod words;

use bring_up::{bring_up_in_this_build, modules_on, move_renamed, remember_granted};
pub(crate) use bring_up::{brought_up, key_now, move_renamed_grants};
use declared::declared_in_this_build;
pub use own_text::product_text;
pub use product::XlargeProduct;
use screens::{WORKSPACE_HELP, WORKSPACE_SURFACES, guide_files, screens_in_this_build};
pub use screens::{calendar_entries, filled, import_targets, own_field_kinds, surface};
use wiring::wiring_in_this_build;
use words::{
    FromModules, merged_dictionary, shares_the_shell, shell_dictionaries, word_bundles,
    words_in_this_build,
};

/// **The list.** One line per module, and the only place a module is named.
///
/// Everything below is derived from it: the manifests, the schema migration,
/// the actions, the screens and the dictionaries. Adding a module used to cost
/// seven hand edits across two manifests and five functions, and
/// `docs/module-contract.md` promised two — so five of them are now this macro's
/// job. What is left is the two the contract names: a line in
/// `src/apps/server/Cargo.toml`, and a line here.
///
/// A module left out of this list is not in this build. That is the whole of
/// what "this build contains" means, and it is one line long on purpose.
macro_rules! modules_in_this_build {
    ($($module:ident),* $(,)?) => {
        declared_in_this_build!($($module),*);
        bring_up_in_this_build!($($module),*);
        wiring_in_this_build!($($module),*);
        screens_in_this_build!($($module),*);
        words_in_this_build!($($module),*);
    };
}

// In the order a workspace takes them: a module comes after everything its
// `depends_on` names, so the table it links to exists before its schema says
// `record<…>` of it. Alphabetical put `uom` last, after `products` that counts
// in it; nothing noticed because a record link does not need its table to exist
// at definition time — a rule in an event that asked the other table would
// have, the first time it ran on a new workspace.
// `the_build_migrates_a_module_after_everything_it_depends_on` holds the order.
modules_in_this_build!(
    xlarge_module_departments,
    xlarge_module_partners,
    xlarge_module_uom,
    xlarge_module_tax,
    xlarge_module_currency,
    xlarge_module_products,
    // Spec 112, before employees since spec 178: a contract names a working
    // calendar where the workspace has attendance; manufacturing reads a work
    // centre's day from that calendar too.
    xlarge_module_attendance,
    xlarge_module_employees,
    xlarge_module_sales,
    // Spec 021: documents and contracts, over partners. Before invoice since
    // spec 192: an issued invoice's screen reads the dispatches documents keeps.
    xlarge_module_documents,
    // After sales since spec 020: a draft is written from a sales order.
    xlarge_module_invoice,
    // After sales since spec 015: a reservation and a delivery note are
    // against a sales order's lines. After invoice since spec 163: the note's
    // file reads the fiscal identity where the workspace has invoices.
    xlarge_module_stock,
    // After stock since spec 178: a part taken on a request leaves a shelf
    // where the workspace has stock. Calibration follows the instrument.
    xlarge_module_equipment,
    xlarge_module_calibration,
    // Before purchase since spec 142: a payment asks the ledger whether the
    // month is closed. The ledger still posts what the others issued through
    // the books, and it depends on neither stock nor purchase (spec 079).
    xlarge_module_accounting,
    // Spec 186: the country package calls the chart, the tax seed and the
    // export position, so it comes after the ledger, the taxes and invoices.
    xlarge_module_country,
    // After stock since spec 019: a receipt is one of stock's moves; after
    // invoice since spec 025: a return to a supplier writes its invoice.
    xlarge_module_purchase,
    // After purchase since spec 184: a draft is confirmed onto a purchase order.
    xlarge_module_edocument,
    // Spec 022: quality. A laboratory's out-of-specification event opens a
    // nonconformity where a build carries one.
    xlarge_module_quality,
    // Spec 207 step 3.B: the shared quality tools from the old commercial
    // tier. Each depends on nothing: a signature reads a report through the
    // source a host wires, and a gauge study keeps its own readings.
    xlarge_module_esign,
    xlarge_module_procedures,
    xlarge_module_stats,
    // Spec 028: banks and cheques, after the ledger and the invoices whose
    // payments a statement line records.
    xlarge_module_bank,
    // Spec 185: a workspace's own payment providers, after the bank whose
    // IBAN a transfer shows.
    xlarge_module_payment,
    // Spec 086: dealers, over partners, products and sales, reading the
    // invoices a dealer owes where the workspace has them.
    xlarge_module_dealers,
    // Spec 089: projects and timesheets, billing hours through sales where
    // the workspace has it. The portal follows it (spec 178, C54): a customer
    // reads a shared project's tasks through project's door.
    xlarge_module_project,
    xlarge_module_customer_portal,
    // Spec 090: field service, its parts off stock's places and told to the
    // books, its invoice where the workspace has invoices.
    xlarge_module_service,
    // Spec 158: inspections, after the staff and the customers it names.
    xlarge_module_inspection,
    // Spec 091: leads and the pipeline, a won one's quote through sales where
    // the workspace has it.
    xlarge_module_crm,
    // Spec 092: bills of materials and manufacturing orders, over products and
    // stock's places, their conversion cost told to the books.
    xlarge_module_manufacturing,
    // Spec 094: repairs, their spare parts off stock's places into
    // production and told to the books, their invoice where there are
    // invoices.
    xlarge_module_repair,
    // Spec 110: jobs given to people, closed by another, named by quality's
    // records where the workspace has quality.
    xlarge_module_work_orders,
    // Spec 111: teams of people who sign in, and the company's events with
    // who is coming.
    xlarge_module_teams,
    xlarge_module_company_events,
    // Spec 192: the announcement board, and SMS through one port. After the
    // people it addresses, and before campaigns and the till, which send
    // through it where the workspace has it.
    xlarge_module_communication,
    // Spec 088: the counter sale, over products, stock and sales' prices.
    xlarge_module_pos,
    // Spec 178, A54: loyalty, over the customer, the product and the two
    // documents a code is written on.
    xlarge_module_loyalty,
    // Spec 113: expense claims, approved by another, paid, told to the books.
    xlarge_module_expense,
    // Spec 114: the fixed-asset register and its depreciation, and the fleet.
    xlarge_module_assets,
    xlarge_module_vehicles,
    // Spec 115: incidents, their investigation and actions, the risk register.
    xlarge_module_ohs,
    // Spec 117: work sent to a subcontractor and the goods back.
    xlarge_module_subcontracting,
    // Spec 118: what a staff card does not keep, and the week's birthdays.
    xlarge_module_personnel,
    // Spec 119: job openings, applicants and hiring.
    xlarge_module_recruitment,
    // Spec 120: trainings, certificates and badges.
    xlarge_module_trainings,
    // Spec 207 step 3.C: quality management and recall, the last two shared
    // modules from the old commercial tier. A CAPA follows quality's records
    // and the annual report is signed with esign and counts this year's
    // trainings; a recall traces a lot through stock, purchase,
    // manufacturing and sales. Neither wires a vertical's lookup or evidence.
    xlarge_module_qms,
    xlarge_module_recall,
    // Spec 121: tickets, the portal's side of them, the knowledge base.
    xlarge_module_helpdesk,
    // Spec 122: ready texts filled from the record a box is about.
    xlarge_module_content_templates,
    // Spec 123: e-mail campaigns to those who consented, and their return.
    xlarge_module_campaigns,
    // Spec 178 B42: a site visitor's chat, on the channel the staff already
    // use.
    xlarge_module_livechat,
    // Spec 124: the register of meetings and their action items.
    xlarge_module_meetings,
    // Spec 124: objectives and their key results.
    xlarge_module_okr,
    // Spec 125: appointment types, their slots and bookings, in the portal too.
    xlarge_module_appointment,
    // Spec 126: emergency plans, drills, contacts and the crisis centre.
    xlarge_module_emergency,
    // Spec 127: reception's visitors, and the weighbridge's tickets.
    xlarge_module_visitors,
    xlarge_module_weighbridge,
    // Spec 129: the cafeteria, catering and cleaning; suggestions and surveys.
    xlarge_module_workplace,
    // Spec 178 C49: the lunch order, its supplier and the balance.
    xlarge_module_lunch,
    xlarge_module_feedback,
    // Spec 130: payroll, on the rates the owner accepted.
    xlarge_module_payroll,
    // Spec 164: an export from another ERP, read on this side of the door.
    xlarge_module_erp_import,
    // Spec 179: the public site. It depends on nothing.
    xlarge_module_website
);

/// The modules a vertical brings and this build does not carry: a module of
/// the build uses them where the workspace has them (spec 081), and none of
/// the build is one (spec 207 step 2.5: a quote's test panel, the portal's
/// samples). A screen's picker, fill or reference into one of them is the
/// vertical's to walk; the door leaves a picker of one off a workspace
/// without it.
#[cfg(test)]
pub(crate) fn not_carried_but_used() -> std::collections::BTreeSet<String> {
    let manifests = manifests().expect("the manifests");
    let carried: std::collections::BTreeSet<&str> = manifests
        .iter()
        .map(|manifest| manifest.key.as_str())
        .collect();
    manifests
        .iter()
        .flat_map(|manifest| manifest.uses.iter())
        .filter(|used| !carried.contains(used.as_str()))
        .cloned()
        .collect()
}

#[cfg(test)]
thread_local! {
    static REGISTRIES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many registries this thread has built, for a test that a path asked
/// often does not build one each time.
#[cfg(test)]
pub(crate) fn registries_built() -> usize {
    REGISTRIES_BUILT.with(std::cell::Cell::get)
}

/// Say which product this process serves, once; every fixture may say it.
pub fn install() {
    xlarge_door::install(XlargeProduct);
}

#[cfg(test)]
use screens::hang;

#[cfg(test)]
mod tests;
