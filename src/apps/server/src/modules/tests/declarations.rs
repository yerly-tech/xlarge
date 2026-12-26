#![cfg(test)]
//! Personal, reportable and ready-question declarations hold (specs 030, 148).

use super::*;

/// What an action keeps out of the chain as personal and no `[[personal]]`
/// of its module names (spec 030): a field erasure would never clear.
///
/// The action names a field as the wire spells it and the declaration as
/// the schema does, so the two are folded (`taxNumber`, `tax_number`). The
/// platform's own actions answer to the platform's declaration.
/// Fields an action keeps out of the chain that are stored under another
/// name, or not at all, each with where: what erasure clears for them is
/// what that name's declaration says.
const STORED_UNDER_ANOTHER_NAME: [(&str, &str, &str); 32] = [
    (
        "partners.merge_card",
        "one",
        "the partner named first: `partner.name` with its code, \
             which partners' [[personal]] names, read for the card and never \
             kept under this name",
    ),
    (
        "partners.merge_card",
        "other",
        "the partner named second: `partner.name` with its code, \
             which partners' [[personal]] names, read for the card and never \
             kept under this name",
    ),
    (
        "partners.merge_card",
        "kept",
        "the partner that stays: `partner.name` with its code, \
             which partners' [[personal]] names, read for the card and never \
             kept under this name",
    ),
    (
        "partners.list",
        "named",
        "a whole name asked for, compared with `partner.name`, which \
             partners' [[personal]] names, and never kept",
    ),
    (
        "identity.link_ldap_account",
        "account",
        "the address of an account this workspace has, looked up in \
             `app_user` and kept only as `ldap_link.user`, which erasing the \
             account deletes (spec 178, B53)",
    ),
    (
        "esign.sign",
        "password",
        "the signer's password, asked again before a signature and compared \
             with `app_user`'s hash, which the platform keeps; never kept by \
             esign (spec 098)",
    ),
    (
        "esign.sign",
        "appCode",
        "the code from the signer's app, compared with the sealed \
             `authenticator` the platform keeps and never kept by esign \
             (spec 098)",
    ),
    (
        "qms.make_annual_report",
        "password",
        "the quality manager's password, handed to esign's published \
             `sign_bytes` and compared there with `app_user`'s hash, which \
             the platform keeps; never kept by qms or esign (spec 102)",
    ),
    (
        "qms.make_annual_report",
        "appCode",
        "the code from the signer's app, handed to esign's published \
             `sign_bytes` and compared with the sealed `authenticator` the \
             platform keeps; never kept by qms or esign (spec 102)",
    ),
    (
        "quality.people",
        "email",
        "read from `app_user.email`, which the platform's [[personal]] names, and deleted with the account",
    ),
    (
        "quality.people",
        "name",
        "read from `app_user.name`, which the platform's [[personal]] names, and deleted with the account",
    ),
    (
        "notify.broadcast",
        "to",
        "the address of the person a notice is for, read to find their \
             account: the notice is kept by the account (`notification.user`), \
             and erasing them deletes it (spec 080)",
    ),
    (
        "notify.broadcast",
        "title",
        "kept in `notification.params`, which the platform's [[personal]] \
             names (spec 080)",
    ),
    (
        "notify.broadcast",
        "text",
        "kept in `notification.params`, which the platform's [[personal]] \
             names (spec 080)",
    ),
    (
        "campaigns.add_recipients",
        "addresses",
        "the addresses typed, kept one a recipient as \
             `campaign_recipient.address`, which campaigns' [[personal]] names \
             (spec 123)",
    ),
    (
        "pos.enroll_cashier",
        "pin",
        "the PIN a cashier typed, kept only as `pos_cashier.pin_hash`, which \
             pos's [[personal]] names (spec 178, A50)",
    ),
    (
        "pos.sign_in",
        "pin",
        "the PIN a cashier typed, compared with `pos_cashier.pin_hash` and \
             never kept; pos's [[personal]] names that hash (spec 178, A50)",
    ),
    (
        "crm.send_whatsapp",
        "text",
        "the reply a person typed, kept as `crm_whatsapp_reply.body`, which \
             crm's [[personal]] names, and cleared with the lead (spec 175)",
    ),
    (
        "crm.whatsapp_recipient",
        "to",
        "read from `crm_whatsapp_thread`'s profile name and phone or user id, \
             which crm's [[personal]] names; nothing is kept (issue 334)",
    ),
    (
        "notify.subscribe",
        "auth",
        "the browser's auth secret, sealed as `push_auth.sealed`, which the \
             platform's [[personal]] names, and deleted with the account \
             (spec 178, B47)",
    ),
    (
        "mail.groups",
        "members",
        "the addresses on a mailing list, kept one each as \
             `mail_group_member.address`, which the platform's [[personal]] \
             names, and removed with the list (spec 178)",
    ),
    (
        "mail.save_group",
        "members",
        "the addresses on a mailing list, kept one each as \
             `mail_group_member.address`, which the platform's [[personal]] \
             names, and removed with the list (spec 178)",
    ),
    (
        "mail.groups",
        "moderators",
        "the moderators of a mailing list, kept one each as \
             `mail_group_moderator.address`, which the platform's [[personal]] \
             names, and removed with the list (spec 178)",
    ),
    (
        "mail.groups",
        "banned",
        "the banned addresses of a mailing list, kept one each as \
             `mail_group_ban.address`, which the platform's [[personal]] \
             names, and removed with the list (spec 178)",
    ),
    (
        "mail.save_group",
        "moderators",
        "the moderators of a mailing list, kept one each as \
             `mail_group_moderator.address`, which the platform's [[personal]] \
             names, and removed with the list (spec 178)",
    ),
    (
        "mail.save_group",
        "banned",
        "the banned addresses of a mailing list, kept one each as \
             `mail_group_ban.address`, which the platform's [[personal]] \
             names, and removed with the list (spec 178)",
    ),
    (
        "communication.sms_send",
        "to",
        "the number a message went to, kept as `sms_message.phone`, which \
             communication's [[personal]] names (spec 192)",
    ),
    (
        "communication.sms_send_many",
        "to",
        "the numbers a message went to, each kept as `sms_message.phone`, \
             which communication's [[personal]] names (spec 192)",
    ),
    (
        "communication.set_sms_settings",
        "key",
        "the provider's key, sealed as `sms_secret.sealed` and never kept in \
             clear or answered (spec 192)",
    ),
    (
        "campaigns.add_sms_recipients",
        "phones",
        "the numbers typed, kept one each as `sms_campaign_recipient.phone`, \
             which campaigns' [[personal]] names (spec 192)",
    ),
    (
        "pos.sms_receipt",
        "phone",
        "the number a receipt went to, kept as `sms_message.phone`, which \
             communication's [[personal]] names (spec 192)",
    ),
    (
        "mail.receive",
        "body",
        "the letter a provider posted, kept as the words on the record \
             (`talk_message.text`), which the platform's [[personal]] names, \
             and cleared with the conversation (spec 195)",
    ),
];

fn personal_nobody_declares<'a>(
    actions: impl IntoIterator<Item = &'a xlarge_platform::ActionDef>,
    manifests: &[xlarge_platform::ModuleManifest],
) -> Vec<String> {
    use xlarge_platform::entitlement::{is_platform, module_of};
    use xlarge_platform::registry::folded;
    let mut wrong = Vec::new();
    for def in actions {
        let module = module_of(def.name);
        let owner = if is_platform(module) {
            "platform"
        } else {
            module
        };
        let declared: std::collections::BTreeSet<String> = manifests
            .iter()
            .filter(|manifest| manifest.key == owner)
            .flat_map(|manifest| manifest.personal.iter())
            .flat_map(|decl| decl.fields.iter())
            .map(|field| folded(field))
            .collect();
        for field in def.personal {
            let stored_otherwise = STORED_UNDER_ANOTHER_NAME
                .iter()
                .any(|(action, named, _)| *action == def.name && *named == *field);
            if !declared.contains(&folded(field)) && !stored_otherwise {
                wrong.push(format!(
                    "{} keeps `{field}` out of the chain as personal, and no [[personal]] \
                         of {owner} names it, so erasing the person would leave it",
                    def.name
                ));
            }
        }
    }
    wrong
}

fn every_manifest() -> Vec<xlarge_platform::ModuleManifest> {
    let mut all = manifests().expect("the manifests");
    all.push(xlarge_platform::manifest().expect("the platform's manifest"));
    all
}

/// Every `[[personal]]` and `[[keeps]]` in this build holds against its
/// schema, every personal field an action names is one erasure clears, and
/// a table erased another way names an action this build has (spec 030).
#[test]
fn every_personal_declaration_holds() {
    let catalog = match super::read_personal() {
        Ok(catalog) => catalog,
        Err(wrong) => panic!(
            "{} personal declaration(s) do not hold:\n{}",
            wrong.len(),
            wrong.join("\n")
        ),
    };
    // The laboratory's `analysis_request` left with it (spec 207 step 2.5).
    for table in ["partner", "employees", "app_user"] {
        assert!(
            catalog.table(table).is_some(),
            "{table} holds a person and declares nothing"
        );
    }
    let built = registry().expect("the registry");
    for personal in &catalog.personal {
        if let Some(action) = &personal.erased_by {
            assert!(
                built.get(action).is_ok(),
                "{} is erased by {action}, which this build does not have",
                personal.table
            );
        }
    }
    let wrong = personal_nobody_declares(built.iter(), &every_manifest());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Every `[[reportable]]` in this build holds against its schema (spec 148,
/// part D), and the core's first sources are declared where they live: an
/// unknown table, an unknown field or a kind the schema does not bear out
/// fails the build here rather than a person's report later. A vertical's
/// own source is the vertical's to name (spec 207 step 2.4).
#[test]
fn every_reportable_declaration_holds() {
    let catalog = match super::read_reportable() {
        Ok(catalog) => catalog,
        Err(wrong) => panic!(
            "{} reportable declaration(s) do not hold:\n{}",
            wrong.len(),
            wrong.join("\n")
        ),
    };
    for (source, module) in [
        ("partners", "partners"),
        ("invoice", "invoice"),
        ("payments", "invoice"),
        ("products", "products"),
        ("stock", "stock"),
        ("sales", "sales"),
        ("purchase", "purchase"),
        ("appointment", "appointment"),
        ("employees", "employees"),
    ] {
        let found = catalog.source(source).unwrap_or_else(|| {
            panic!("{source} is not a reportable source");
        });
        assert_eq!(found.module, module, "{source}");
        assert!(!found.fields.is_empty(), "{source} names no field");
        assert!(found.date.is_some(), "{source} names no date field");
    }
    // A personal field is personal because erasure says so, not a second time.
    let partners = catalog.source("partners").expect("partners");
    assert!(partners.field("name").expect("name").personal);
    assert!(!partners.field("code").expect("code").personal);
    let employees = catalog.source("employees").expect("employees");
    assert!(employees.field("phone").expect("phone").personal);
}

/// The check above is a check: a field an action keeps out of the chain
/// that no declaration names is reported, under the module it belongs to.
#[test]
fn a_personal_field_no_declaration_names_fails_the_build() {
    let birthday = xlarge_platform::ActionDef {
        name: "employees.set_birthday",
        permission: "employees.write",
        kind: xlarge_platform::ActionKind::Write,
        confirm: false,
        script_safe: false,
        summary: "Remember a birthday",
        personal: &["birthday", "phone"],
        handler: |_, _| Box::pin(async { Ok(serde_json::Value::Null) }),
    };
    let wrong = personal_nobody_declares([&birthday], &every_manifest());
    assert_eq!(wrong.len(), 1, "{wrong:?}");
    assert!(
        wrong[0].contains("`birthday`") && wrong[0].contains("of employees"),
        "{wrong:?}"
    );
}

/// Every ready question the bubble offers on the demo ends at a tool this
/// build has (spec 148, part B): `report.run` names a source a module
/// declares, a `.similar` is one a module declares, and any other names an
/// action in the registry. It also checks that every screen of every demo
/// kind is offered four to six questions, and never more.
#[test]
fn every_ready_question_names_a_tool_this_build_has() {
    let drafts = xlarge_platform::agents::drafts::all().expect("the ready questions");
    let manifests = manifests().expect("the manifests");
    let registry = registry().expect("the registry");
    let sources: Vec<&str> = manifests
        .iter()
        .flat_map(|manifest| {
            manifest
                .reportable
                .iter()
                .map(|source| source.name.as_str())
        })
        .collect();
    for draft in &drafts {
        if draft.tool == xlarge_platform::report_run::NAME {
            let source = draft.source.as_deref().unwrap_or_default();
            assert!(
                sources.contains(&source),
                "{}: report.run has no source {source}",
                draft.id
            );
            continue;
        }
        if let Some(module) = draft.tool.strip_suffix(".similar") {
            let declares = manifests
                .iter()
                .any(|manifest| manifest.key == module && manifest.similar.len() == 1);
            assert!(declares, "{}: {module} declares no .similar", draft.id);
            continue;
        }
        assert!(
            registry.get(&draft.tool).is_ok(),
            "{}: no action {}",
            draft.id,
            draft.tool
        );
    }
    for kind in xlarge_platform::agents::drafts::DEMO_KINDS {
        for screen in manifests
            .iter()
            .map(|manifest| manifest.key.as_str())
            .chain(["shell"])
        {
            let shown =
                xlarge_platform::agents::drafts::for_screen(kind, &format!("{screen}.list"), "tr")
                    .expect("the ready questions");
            assert!((4..=6).contains(&shown.len()), "{kind} {screen}: {shown:?}");
        }
    }
}
