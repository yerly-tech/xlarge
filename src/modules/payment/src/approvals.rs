//! What this module does only once somebody else has approved it.
//!
//! An **effect** is the work itself, written as SurrealQL, and it runs inside
//! the approving transaction. That is the whole point: the decision and the
//! thing decided land together or neither lands. A module that did its work
//! after the decision returned would have a window in which the request says
//! approved and nothing has happened.
//!
//! The body is handed three things and nothing else: `$input`, the JSON the
//! asker sent, `$about`, the row the request names, and `$decider`, the person
//! who said yes. It never sees the asker's session, because the asker is not
//! the one acting.
//!
//! An effect names the one `subject` it may be approved under. The subject is
//! what chose the policy deciding it, so a request raised under any other
//! subject — however gentle its policy — cannot run this work.
//!
//! Every effect here must also be listed in `module.toml` under
//! `[extends] approvals`, and its `action` must be an action this build has.
//! Both are checked.

use xlarge_platform::approval::EffectDef;

pub fn definitions() -> Vec<EffectDef> {
    vec![EffectDef {
        action: "payment.save",
        subject: "payment.iban",
        summary: "Point a company's transfer IBAN for one currency at another of its accounts",
        // Asked by `settings::save` once the person was
        // found in the company with `write_company` and the IBAN a live
        // account of that company and currency. A transfer already prepared
        // keeps the IBAN copied onto it; this reaches only the next ones, and
        // `settings::iban_for` checks the account is still live each time.
        //
        // A yes to a request asked against an IBAN that has changed since is
        // stale: the approver weighed a replacement of something gone.
        body: "
            LET $company = type::record('company', $input.company);
            LET $was = (SELECT id, iban, version FROM payment_iban
                WHERE (company ?? type::record('company', 'the')) = $company
                      AND currency = $input.currency)[0];
            IF $was = NONE OR $was.iban != $input.was {
                THROW '{\"code\":\"payment.stale\",\"field\":\"iban\"}'
            };
            UPDATE payment_iban SET company = $company, iban = $input.iban,
                    version = version + 1
                WHERE (company ?? type::record('company', 'the')) = $company
                      AND currency = $input.currency;
        ",
        stopped: "",
    }]
}
