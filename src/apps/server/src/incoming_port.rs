//! Wires a lead and a ticket into the incoming-mail port the platform owns
//! (ADR 0050). The call lives in this file so `modules.rs` still names each
//! module once.

use std::sync::Arc;

use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, Role};
use xlarge_platform::inbound::KeptFile;
use xlarge_platform::incoming::{Arrived, OpeningMail};

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_platform::incoming::refusal_words_with(|code| match code.split('.').next() {
        Some("partners") => xlarge_module_partners::dictionary,
        Some("helpdesk") => xlarge_module_helpdesk::dictionary,
        Some("crm") => xlarge_module_crm::dictionary,
        Some("recruitment") => xlarge_module_recruitment::dictionary,
        _ => xlarge_platform::i18n::dictionary,
    });
    xlarge_platform::incoming::land_leads_with(Arc::new(|ctx, arrived| {
        Box::pin(async move { land_lead(&ctx, arrived).await })
    }));
    xlarge_platform::incoming::land_tickets_with(Arc::new(|ctx, arrived| {
        Box::pin(async move { land_ticket(&ctx, arrived).await })
    }));
    xlarge_platform::incoming::land_openings_with(Arc::new(|ctx, mail| {
        Box::pin(async move { land_opening(&ctx, mail).await })
    }));
    // An attachment on a webhook letter becomes a document (spec 195).
    xlarge_platform::inbound::keep_documents_with(Arc::new(|ctx, kept| {
        Box::pin(async move { keep_document(&ctx, kept).await })
    }));
}

fn cut(text: &str, most: usize) -> String {
    text.trim().chars().take(most).collect()
}

/// A mail becomes a lead in the first stage, from the address it was sent
/// from. The body is the note. The source is `other`, which the pipeline
/// already accepts.
pub async fn land_lead(ctx: &Ctx, arrived: Arrived) -> Result<String> {
    let title = {
        let title = cut(&arrived.subject, 200);
        if title.is_empty() {
            "Mail".to_string()
        } else {
            title
        }
    };
    let contact = arrived
        .from_name
        .as_deref()
        .map(|name| cut(name, 200))
        .filter(|name| !name.is_empty());
    let email = {
        let email = arrived.from_address.trim();
        (!email.is_empty() && email.len() <= 254).then(|| email.to_string())
    };
    let note = {
        let note = cut(&arrived.body, 2000);
        (!note.is_empty()).then_some(note)
    };
    // Under the letter's own id when it was claimed: a letter read again
    // finds its lead there.
    let id = if arrived.record.is_empty() {
        xlarge_platform::ids::new_id()
    } else {
        arrived.record.clone()
    };
    let row = xlarge_module_crm::pipeline::create_under(
        ctx,
        &id,
        xlarge_module_crm::model::NewLead {
            title,
            company: None,
            contact,
            email,
            phone: None,
            source: Some("other".to_string()),
            salesperson: None,
            worth: None,
            likelihood: None,
            priority: None,
            referred_by: None,
            closes_on: None,
            note,
            partner: None,
            stage: None,
        },
    )
    .await?;
    Ok(row.id)
}

// Until the ticket is written no ticket links this customer to its company.
// Only this claim in this company can recover it on a retry.
async fn ticket_customer(
    ctx: &Ctx,
    ticket: &str,
    company: &str,
    arrived: &Arrived,
    email: String,
) -> Result<String> {
    let customer_id =
        |key: &str| identity::digest_of(&format!("{key}:{company}"))[..32].to_string();
    let mut customer = customer_id(ticket);
    loop {
        match xlarge_module_partners::actions::get(ctx.handle(), &customer).await {
            Ok(row) => {
                if !row.archived
                    && row
                        .email
                        .as_deref()
                        .is_some_and(|address| address.eq_ignore_ascii_case(&email))
                {
                    return Ok(customer);
                }
                // Erased or reassigned. Give the replacement a stable id too.
                customer = customer_id(&customer);
            }
            Err(err) if err.code == "partners.not_found" => break,
            Err(err) => return Err(err),
        }
    }
    let name = arrived
        .from_name
        .as_deref()
        .map(|name| cut(name, 200))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| cut(&email, 200));
    let created = xlarge_module_partners::actions::create_under(
        ctx.handle(),
        customer,
        xlarge_module_partners::model::NewPartner {
            code: None,
            name,
            kind: xlarge_module_partners::model::Kind::Customer,
            tax_number: None,
            email: Some(email),
            phone: None,
            address: None,
            city: None,
            district: None,
            first_name: None,
            family_name: None,
            street: None,
            street_number: None,
            unit: None,
            zip: None,
            country: None,
            province: None,
            gln: None,
            leitweg_id: None,
            endpoint_scheme: None,
            endpoint_id: None,
            latitude: None,
            longitude: None,
            parent: None,
            relation: None,
        },
    )
    .await?;
    Ok(created.id)
}

/// A mail becomes a ticket for the partner that address already is in the
/// mailbox's own company, or a new customer of that name when that company
/// knows nobody at it: never a partner another company serves.
/// A sender the receiving server did not prove is marked on the
/// ticket for staff to see. The ticket is written under the letter's own id,
/// so a letter read again opens no second one.
pub async fn land_ticket(ctx: &Ctx, arrived: Arrived) -> Result<String> {
    let email = arrived.from_address.trim().to_string();
    if email.is_empty() {
        return Err(AppError::new("mail.incoming_no_address"));
    }
    let company = xlarge_platform::company::write_company(ctx.handle(), None)?;
    let id = if arrived.record.is_empty() {
        xlarge_platform::ids::new_id()
    } else {
        arrived.record.clone()
    };
    let partner =
        match xlarge_module_helpdesk::desk::partner_for_mail(ctx.handle(), &email, &company).await?
        {
            Some(id) => id,
            None => ticket_customer(ctx, &id, &company, &arrived, email).await?,
        };
    let title = {
        let title = cut(&arrived.subject, 200);
        if title.is_empty() {
            "Mail".to_string()
        } else {
            title
        }
    };
    let body = {
        let body = cut(&arrived.body, 8000);
        (!body.is_empty()).then_some(body)
    };
    xlarge_module_helpdesk::desk::create_from_mail(
        ctx,
        &id,
        xlarge_module_helpdesk::model::NewTicket {
            partner,
            title,
            priority: Some("normal".to_string()),
            body,
        },
        !arrived.sender_proved,
    )
    .await
}

/// A file on an inbound letter becomes a document. The caller is a person
/// when a manager takes the letter. A machine finds the first owner, because
/// a document names a real account. A file a document already holds is not
/// made a second one: a delivery that finishes a letter hands it over again.
async fn keep_document(ctx: &Ctx, kept: KeptFile) -> Result<()> {
    if xlarge_module_documents::documents::holds_file(ctx.handle(), &kept.attachment).await? {
        return Ok(());
    }
    let actor = if ctx.principal().is_system() {
        let owner = identity::list_users(ctx.handle())
            .await?
            .into_iter()
            .find(|user| user.role().ok() == Some(Role::Owner) && user.state == "active")
            .ok_or_else(|| AppError::new("mail.inbound_no_owner"))?;
        ctx.as_scheduled_by(&owner.id).await?
    } else {
        ctx.clone()
    };
    let title = {
        let title = cut(&kept.name, 200);
        if title.is_empty() {
            "attachment".to_string()
        } else {
            title
        }
    };
    let note = {
        let note = cut(&kept.about, 500);
        (!note.is_empty()).then_some(note)
    };
    xlarge_module_documents::documents::register(
        &actor,
        xlarge_module_documents::model::NewDocument {
            title,
            category: None,
            partner: None,
            note,
            reference: None,
            file: Some(kept.attachment),
            review_on: None,
        },
    )
    .await?;
    Ok(())
}

/// A mail to an opening's address becomes an applicant there. The files,
/// the CV among them, are kept by recruitment.
pub async fn land_opening(ctx: &Ctx, mail: OpeningMail) -> Result<String> {
    xlarge_module_recruitment::mail::land(ctx, mail).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::context::Ctx;
    use xlarge_platform::db::{Db, TenantId};
    use xlarge_platform::entitlement;
    use xlarge_platform::files::Store;
    use xlarge_platform::identity::{self, NewUser, Role};
    use xlarge_platform::incoming::Arrived;
    use xlarge_platform::tenant::{self, NewTenant};

    use crate::walk_helpers::{Fixture, ready};

    const PASSWORD: &str = "a long enough password";

    async fn owner() -> Ctx {
        let db = Db::in_memory().await.expect("a database");
        tenant::create(
            &db,
            NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await
        .expect("a tenant");
        for app in ["partners", "helpdesk"] {
            entitlement::grant(&db, "acme", app, None, None)
                .await
                .expect("granted");
        }
        let handle = db
            .tenant(&TenantId::parse("acme").expect("the key"))
            .await
            .expect("the handle");
        identity::migrate(&handle).await.expect("identity");
        xlarge_module_partners::migrate(&handle)
            .await
            .expect("partners");
        xlarge_module_crm::migrate(&handle).await.expect("crm");
        xlarge_module_helpdesk::migrate(&handle)
            .await
            .expect("helpdesk");
        xlarge_module_crm::seed(&handle).await.expect("stages");
        identity::create_user(
            &handle,
            NewUser {
                email: "owner@acme.test".into(),
                name: "Owner".into(),
                role: Role::Owner,
                password: Some(PASSWORD.into()),
            },
        )
        .await
        .expect("the owner");
        let grant = identity::sign_in(&handle, "owner@acme.test", PASSWORD)
            .await
            .expect("signed in");
        Ctx::open(&db, &Store::in_memory(), "acme", &grant.token)
            .await
            .expect("a context")
    }

    fn arrived(name: &str, email: &str, subject: &str, body: &str) -> Arrived {
        Arrived {
            from_address: email.into(),
            from_name: Some(name.into()),
            subject: subject.into(),
            body: body.into(),
            message_id: "m@example.com".into(),
            record: String::new(),
            sender_proved: true,
        }
    }

    async fn customer(ctx: &Ctx, name: &str, email: &str) -> String {
        xlarge_module_partners::actions::create(
            ctx.handle(),
            serde_json::from_value(
                serde_json::json!({ "name": name, "kind": "customer", "email": email }),
            )
            .expect("a partner"),
        )
        .await
        .expect("the partner")
        .id
    }

    /// A letter is filed under a partner the mailbox's own company serves,
    /// never under one another company serves because the From line names
    /// that partner's address; and a ticket whose sender the receiving server
    /// did not prove says so to staff.
    #[tokio::test]
    async fn a_letter_is_filed_only_under_a_partner_of_its_own_company_and_says_when_unproved() {
        wire();
        let ctx = owner().await;
        // One company: every partner is its own.
        let bea = customer(&ctx, "Bea", "bea@example.com").await;
        let first = land_ticket(
            &ctx,
            arrived("Bea", "bea@example.com", "Door", "It sticks."),
        )
        .await
        .expect("a ticket");
        let first = xlarge_module_helpdesk::desk::ticket(&ctx, &first)
            .await
            .expect("the ticket");
        assert_eq!(first.row.partner, bea);
        assert!(!first.row.sender_unproved, "a proved sender is not marked");

        // A second company, serving Cem: Cem's address names no partner of
        // the mailbox's company.
        ctx.handle()
            .conn()
            .query("CREATE company:south SET name = 'South'")
            .await
            .expect("a second company")
            .check()
            .expect("the company");
        let cem = customer(&ctx, "Cem", "cem@example.com").await;
        ctx.handle()
            .conn()
            .query(
                "CREATE ticket SET company = company:south, code = 'S-1',
                     partner = type::record('partner', $cem), title = 'Old', due_on = '2026-01-01'",
            )
            .bind(("cem", cem.clone()))
            .await
            .expect("a ticket of the south")
            .check()
            .expect("the south's ticket");
        let mut forged = arrived("Cem", "cem@example.com", "Pay me", "New bank details.");
        forged.sender_proved = false;
        let filed = land_ticket(&ctx, forged).await.expect("a ticket");
        let filed = xlarge_module_helpdesk::desk::ticket(&ctx, &filed)
            .await
            .expect("the ticket");
        assert_ne!(
            filed.row.partner, cem,
            "a letter was filed under a partner another company serves"
        );
        assert!(
            filed.row.sender_unproved,
            "an unproved sender is shown to staff"
        );

        // Bea has a ticket in this company, so a letter from her still finds her.
        let again = land_ticket(&ctx, arrived("Bea", "bea@example.com", "Again", "Still."))
            .await
            .expect("a ticket");
        let again = xlarge_module_helpdesk::desk::ticket(&ctx, &again)
            .await
            .expect("the ticket");
        assert_eq!(again.row.partner, bea);
    }

    #[tokio::test]
    async fn a_mail_becomes_a_lead_and_a_ticket() {
        wire();
        assert!(xlarge_platform::incoming::leads_are_wired());
        assert!(xlarge_platform::incoming::tickets_are_wired());
        assert!(xlarge_platform::incoming::openings_are_wired());
        let ctx = owner().await;
        let lead = land_lead(
            &ctx,
            arrived("Ada", "ada@example.com", "A press", "Please call me."),
        )
        .await
        .expect("a lead");
        let mut found = ctx
            .handle()
            .conn()
            .query("SELECT title, email, source, note FROM type::record('crm_lead', $id)")
            .bind(("id", lead))
            .await
            .expect("read");
        let row: Option<serde_json::Value> = found.take(0).expect("a row");
        let row = row.expect("the lead");
        assert_eq!(row["title"], "A press");
        assert_eq!(row["email"], "ada@example.com");
        assert_eq!(row["source"], "other");
        assert_eq!(row["note"], "Please call me.");

        let ticket = land_ticket(
            &ctx,
            arrived(
                "Bea",
                "bea@example.com",
                "The door sticks",
                "It will not close.",
            ),
        )
        .await
        .expect("a ticket");
        let mut found = ctx
            .handle()
            .conn()
            .query(
                "SELECT title, partner.email AS email FROM type::record('ticket', $id);
                 SELECT VALUE body FROM ticket_message WHERE ticket = type::record('ticket', $id);",
            )
            .bind(("id", ticket))
            .await
            .expect("read");
        let row: Option<serde_json::Value> = found.take(0).expect("the ticket");
        let row = row.expect("the ticket row");
        assert_eq!(row["title"], "The door sticks");
        assert_eq!(row["email"], "bea@example.com");
        let bodies: Vec<String> = found.take(1).expect("the thread");
        assert_eq!(bodies, vec!["It will not close.".to_string()]);
    }

    /// One action, as a screen calls it.
    async fn asked(
        server: &Fixture,
        token: &str,
        action: &str,
        context: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        server
            .post(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                Some(token),
            )
            .await
    }

    /// One action that has to work.
    async fn done(
        server: &Fixture,
        token: &str,
        action: &str,
        context: serde_json::Value,
    ) -> serde_json::Value {
        let (status, body) = asked(server, token, action, context).await;
        assert_eq!(status, 200, "{action}: {body}");
        body
    }

    async fn alias(server: &Fixture, token: &str, local: &str, target: &str) {
        done(
            server,
            token,
            "mail.set_alias",
            serde_json::json!({ "local": local, "target": target }),
        )
        .await;
    }

    async fn close(server: &Fixture, module: &str) {
        let platform = server.db.platform().await.expect("the platform");
        entitlement::mark_read_only(&platform, server.tenant.as_str(), &[module.to_string()])
            .await
            .expect("read-only");
    }

    async fn open_again(server: &Fixture, module: &str) {
        let platform = server.db.platform().await.expect("the platform");
        entitlement::clear_read_only_in(&platform, server.tenant.as_str(), &[module.to_string()])
            .await
            .expect("open again");
    }

    /// How many rows a table of the workspace holds.
    async fn rows(server: &Fixture, table: &str) -> usize {
        let handle = server.db.tenant(&server.tenant).await.expect("a handle");
        let mut found = handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM type::table($table)")
            .bind(("table", table.to_string()))
            .await
            .expect("read");
        let ids: Vec<String> = found.take(0).expect("the ids");
        ids.len()
    }

    /// Whether a letter waits with nobody holding it: claimed once, given
    /// back, and not remembered as done.
    async fn waits_free(server: &Fixture, message_id: &str) -> bool {
        let handle = server.db.tenant(&server.tenant).await.expect("a handle");
        let mut found = handle
            .conn()
            .query(
                "SELECT VALUE done = false AND claim = NONE AND claimed_at = NONE
                 FROM mail_fetched WHERE message_id = $id",
            )
            .bind(("id", message_id.to_string()))
            .await
            .expect("read");
        let found: Vec<bool> = found.take(0).expect("the letter");
        found == [true]
    }

    /// A letter as a provider's webhook posts it, in `mail.receive`'s input.
    /// Each file is its name and its bytes in base64.
    fn posted(to: &str, id: &str, files: &[(&str, &str)]) -> serde_json::Value {
        let files: Vec<serde_json::Value> = files
            .iter()
            .map(|(name, content)| {
                serde_json::json!({
                    "Name": name, "ContentType": "text/plain",
                    "Content": content,
                })
            })
            .collect();
        let body = serde_json::json!({
            "From": "Ada <ada@example.com>", "To": format!("{to}@acme.test"),
            "Subject": "A press", "TextBody": "Please call me.", "MessageID": id,
            "Attachments": files,
        });
        serde_json::json!({ "body": body.to_string() })
    }

    /// A letter to an alias whose app the workspace left read-only opens
    /// nothing there and waits; delivered again once the app is open, it
    /// opens its one record.
    #[tokio::test]
    async fn a_letter_to_a_closed_app_lands_nothing_and_waits() {
        let server = ready().await;
        let token = server.owner().await;
        alias(&server, &token, "sales", "lead").await;
        close(&server, "crm").await;

        let letter = posted("sales", "closed-1@example.com", &[]);
        let (status, refused) = asked(&server, &token, "mail.receive", letter.clone()).await;
        assert_eq!(
            refused["code"], "entitlement.read_only",
            "{status} {refused}"
        );
        assert_eq!(refused["params"]["module"], "crm", "{refused}");
        assert_eq!(
            rows(&server, "crm_lead").await,
            0,
            "a closed app was written"
        );
        assert!(waits_free(&server, "closed-1@example.com").await);

        open_again(&server, "crm").await;
        let landed = done(&server, &token, "mail.receive", letter.clone()).await;
        assert_eq!(landed["target"], "lead", "{landed}");
        assert_eq!(rows(&server, "crm_lead").await, 1);
        let again = done(&server, &token, "mail.receive", letter).await;
        assert_eq!(again["target"], "none", "{again}");
        assert_eq!(rows(&server, "crm_lead").await, 1);
    }

    /// A letter to an alias whose app the workspace does not have opens
    /// nothing: no ticket, and no partner for its sender either.
    #[tokio::test]
    async fn a_letter_to_an_app_the_workspace_does_not_have_lands_nothing() {
        let server = ready().await;
        let token = server.owner().await;
        alias(&server, &token, "help", "ticket").await;
        entitlement::revoke(&server.db, server.tenant.as_str(), "helpdesk")
            .await
            .expect("switched off");
        let partners = rows(&server, "partner").await;

        let letter = posted("help", "absent-1@example.com", &[]);
        let (status, refused) = asked(&server, &token, "mail.receive", letter).await;
        assert_eq!(
            refused["code"], "entitlement.not_enabled",
            "{status} {refused}"
        );
        assert_eq!(refused["params"]["module"], "helpdesk", "{refused}");
        assert_eq!(rows(&server, "ticket").await, 0, "a closed app was written");
        assert_eq!(rows(&server, "partner").await, partners);
        assert!(waits_free(&server, "absent-1@example.com").await);

        // A ticket may open a partner for its sender, so a read-only
        // partners app keeps the letter waiting too.
        entitlement::grant(&server.db, server.tenant.as_str(), "helpdesk", None, None)
            .await
            .expect("switched on");
        close(&server, "partners").await;
        let letter = posted("help", "absent-1@example.com", &[]);
        let (status, refused) = asked(&server, &token, "mail.receive", letter.clone()).await;
        assert_eq!(
            refused["code"], "entitlement.read_only",
            "{status} {refused}"
        );
        assert_eq!(rows(&server, "partner").await, partners);
        open_again(&server, "partners").await;
        let landed = done(&server, &token, "mail.receive", letter).await;
        assert_eq!(landed["target"], "ticket", "{landed}");
        assert_eq!(rows(&server, "ticket").await, 1);
    }

    /// Speaks just enough IMAP to list these letters and hand them over, for
    /// as many connections as the test opens.
    async fn a_mailbox(letters: Vec<String>) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let port = listener.local_addr().expect("an address").port();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let letters = letters.clone();
                tokio::spawn(async move { speak(socket, &letters).await });
            }
        });
        port
    }

    async fn speak(socket: tokio::net::TcpStream, letters: &[String]) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let (read, mut write) = socket.into_split();
        let mut lines = BufReader::new(read).lines();
        let _ = write.write_all(b"* OK IMAP4rev1 Service Ready\r\n").await;
        while let Ok(Some(line)) = lines.next_line().await {
            let mut words = line.split_whitespace();
            let tag = words.next().unwrap_or("A").to_string();
            let command = words.next().unwrap_or("").to_ascii_uppercase();
            let mut answer = String::new();
            if command == "SELECT" {
                answer.push_str(&format!("* {} EXISTS\r\n", letters.len()));
            } else if command == "FETCH" {
                let set = words.next().unwrap_or("1");
                let (first, last) = set.split_once(':').unwrap_or((set, set));
                let first: usize = first.parse().expect("a number");
                let last: usize = last.parse().expect("a number");
                for number in first..=last {
                    let letter = &letters[number - 1];
                    if line.contains("RFC822.SIZE") {
                        let header = letter
                            .lines()
                            .find(|line| line.starts_with("Message-ID:"))
                            .expect("an id");
                        answer.push_str(&format!(
                            "* {number} FETCH (RFC822.SIZE {} INTERNALDATE \"14-Nov-2026 08:00:00 +0000\" BODY[HEADER.FIELDS (MESSAGE-ID)] {{{}}}\r\n{header}\r\n\r\n)\r\n",
                            letter.len(),
                            header.len() + 4
                        ));
                    } else {
                        answer.push_str(&format!(
                            "* {number} FETCH (BODY[] {{{}}}\r\n{letter})\r\n",
                            letter.len()
                        ));
                    }
                }
            }
            answer.push_str(&format!("{tag} OK {command} completed\r\n"));
            let _ = write.write_all(answer.as_bytes()).await;
        }
    }

    fn mailed(to: &str, id: &str) -> String {
        format!(
            "From: Ada <ada@example.com>\r\nTo: {to}@acme.test\r\nSubject: A press\r\nMessage-ID: <{id}>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nPlease call.\r\n"
        )
    }

    async fn ticket_mailbox(letters: Vec<String>) -> Result<Ctx> {
        use xlarge_platform::incoming;
        crate::walk_helpers::no_network();
        crate::modules::install();
        wire();
        let ctx = owner().await;
        let handle = ctx.handle();
        incoming::set_alias(
            handle,
            incoming::AliasSetting {
                local: "help".into(),
                target: "ticket".into(),
                record: None,
            },
        )
        .await?;
        let port = a_mailbox(letters).await;
        incoming::allow_inside(&format!("127.0.0.1:{port}"))?;
        incoming::set(
            handle,
            incoming::BoxSetting {
                host: "127.0.0.1".into(),
                port: serde_json::json!(port),
                security: "none".into(),
                account: "inbox@acme.test".into(),
                password: Some("a mailbox password".into()),
                auth: None,
                folder: None,
                version: None,
            },
        )
        .await?;
        Ok(ctx)
    }

    #[tokio::test]
    async fn a_bad_address_waits_while_the_next_ticket_lands() -> Result<()> {
        let ctx = ticket_mailbox(vec![
            mailed("help", "bad@example.com").replace("ada@example.com", "bad@host..com"),
            mailed("help", "good@example.com"),
        ])
        .await?;
        let read = xlarge_platform::incoming::fetch(&ctx).await?;
        assert_eq!((read.failed, read.landed), (1, 1));
        let mut found = ctx.handle().conn().query(
            "SELECT VALUE refusal FROM mail_fetched WHERE message_id = 'bad@example.com' AND done = false AND review = 'refused' AND claim = NONE;
             SELECT VALUE partner.email FROM ticket;"
        ).await?;
        let codes: Vec<String> = found.take(0)?;
        assert_eq!(codes, ["field.not_an_email"]);
        let addresses: Vec<String> = found.take(1)?;
        assert_eq!(addresses, ["ada@example.com"]);
        Ok(())
    }

    #[tokio::test]
    async fn a_mailed_ticket_and_its_customer_can_receive_replies() -> Result<()> {
        use xlarge_platform::{inbound, incoming, talk};
        let ctx = ticket_mailbox(vec![mailed("help", "first@example.com")]).await?;
        assert_eq!(incoming::fetch(&ctx).await?.landed, 1);
        let handle = ctx.handle();
        let mut found = handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM ticket")
            .await?;
        let ids: Vec<String> = found.take(0)?;
        let ticket = &ids[0];
        let customer = xlarge_module_helpdesk::desk::ticket(&ctx, ticket)
            .await?
            .row
            .partner;
        assert!(talk::Id::parse(&talk::on_record("partner", &customer)).is_some());
        assert_eq!(customer.len(), 32);
        assert!(customer.chars().all(|c| c.is_ascii_hexdigit()));
        let token = inbound::reply_token(handle, "partner", &customer)?;
        assert_eq!(
            inbound::reply_of(handle, &token),
            Some(("partner".into(), customer))
        );
        let token = inbound::reply_token(handle, "ticket", ticket)?;
        let reply = posted(&format!("reply+{token}"), "reply@example.com", &[]);
        let filed = inbound::receive(
            &ctx,
            &inbound::Webhook,
            reply["body"].as_str().unwrap().as_bytes(),
        )
        .await?;
        assert_eq!(filed.target, "reply");
        assert_eq!(filed.id.as_ref(), Some(ticket));
        let mut found = handle
            .conn()
            .query("SELECT VALUE talk.about FROM talk_message")
            .await?;
        let threads: Vec<String> = found.take(0)?;
        assert_eq!(threads, [format!("ticket:{ticket}")]);
        Ok(())
    }

    async fn interrupted_ticket() -> Result<(Ctx, String)> {
        use xlarge_platform::incoming;
        let ctx = ticket_mailbox(vec![mailed("help", "retry@example.com")]).await?;
        let handle = ctx.handle();
        handle.conn().query("CREATE company:south SET name = 'South';
            DEFINE EVENT refuse ON TABLE ticket WHEN $event = 'CREATE' THEN { THROW 'write failed' };")
            .await?.check()?;
        let first = incoming::fetch(&ctx).await;
        let customers =
            || xlarge_module_partners::published::ids_for_email(handle, "ada@example.com");
        let created = customers().await?;
        assert_eq!(created.len(), 1, "{first:?}");
        assert!(first.is_err(), "{first:?}");
        handle
            .conn()
            .query("REMOVE EVENT refuse ON TABLE ticket")
            .await?
            .check()?;
        Ok((ctx, created[0].clone()))
    }

    #[tokio::test]
    async fn retrying_a_ticket_reuses_the_partner_created_before_the_write_failed() -> Result<()> {
        let (ctx, created) = interrupted_ticket().await?;
        assert_eq!(xlarge_platform::incoming::fetch(&ctx).await?.landed, 1);
        let customers =
            xlarge_module_partners::published::ids_for_email(ctx.handle(), "ada@example.com")
                .await?;
        assert_eq!(customers, [created]);
        Ok(())
    }

    #[tokio::test]
    async fn retrying_a_ticket_never_reuses_an_erased_customer() -> Result<()> {
        let (ctx, erased) = interrupted_ticket().await?;
        ctx.handle().conn().query("UPDATE type::record('partner', $id) SET email = NONE, name = 'Erased', version += 1")
            .bind(("id", erased.clone())).await?.check()?;
        assert_eq!(xlarge_platform::incoming::fetch(&ctx).await?.landed, 1);
        let mut found = ctx
            .handle()
            .conn()
            .query("SELECT VALUE record::id(partner) FROM ticket")
            .await?;
        let partners: Vec<String> = found.take(0)?;
        assert_ne!(partners[0], erased);
        assert_eq!(
            xlarge_module_partners::published::email_of(ctx.handle(), &partners[0])
                .await?
                .as_deref(),
            Some("ada@example.com")
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_mailbox_read_goes_past_a_letter_to_a_closed_app() {
        let server = ready().await;
        let token = server.owner().await;
        alias(&server, &token, "sales", "lead").await;
        alias(&server, &token, "help", "ticket").await;
        let port = a_mailbox(vec![
            mailed("sales", "night-1@example.com"),
            mailed("help", "night-2@example.com"),
        ])
        .await;
        xlarge_platform::incoming::allow_inside(&format!("127.0.0.1:{port}")).expect("allowed");
        done(
            &server,
            &token,
            "mail.set_box",
            serde_json::json!({
                "host": "127.0.0.1", "port": port, "security": "none",
                "account": "inbox@acme.test", "password": "a mailbox password",
                "folder": "INBOX",
            }),
        )
        .await;
        close(&server, "crm").await;

        for night in 1..=2 {
            let fetched = done(&server, &token, "mail.fetch", serde_json::json!({})).await;
            assert_eq!(fetched["waiting"], 1, "night {night}: {fetched}");
            assert_eq!(fetched["landed"], i32::from(night == 1), "{fetched}");
            assert_eq!(fetched["skipped"], i32::from(night == 2), "{fetched}");
            assert_eq!(
                rows(&server, "crm_lead").await,
                0,
                "a closed app was written"
            );
            assert_eq!(rows(&server, "ticket").await, 1);
            assert!(waits_free(&server, "night-1@example.com").await);
        }

        open_again(&server, "crm").await;
        let fetched = done(&server, &token, "mail.fetch", serde_json::json!({})).await;
        assert_eq!(fetched["landed"], 1, "{fetched}");
        assert_eq!(fetched["waiting"], 0, "{fetched}");
        assert_eq!(rows(&server, "crm_lead").await, 1);
        assert_eq!(rows(&server, "ticket").await, 1);
    }

    /// Files on a letter make no document where the documents app is closed.
    /// The record and every file on it are kept, the letter waits, and the
    /// delivery after the app is open makes the documents on that record.
    #[tokio::test]
    async fn a_file_on_a_letter_makes_no_document_in_a_closed_documents_app() {
        let server = ready().await;
        let token = server.owner().await;
        alias(&server, &token, "sales", "lead").await;
        close(&server, "documents").await;
        let documents = rows(&server, "document").await;
        let files = rows(&server, "attachment").await;

        let letter = posted(
            "sales",
            "files-1@example.com",
            &[("one.txt", "b25l"), ("two.txt", "dHdv")],
        );
        let (status, refused) = asked(&server, &token, "mail.receive", letter.clone()).await;
        assert_eq!(
            refused["code"], "entitlement.read_only",
            "{status} {refused}"
        );
        assert_eq!(refused["params"]["module"], "documents", "{refused}");
        assert_eq!(rows(&server, "document").await, documents);
        assert_eq!(rows(&server, "crm_lead").await, 1);
        assert_eq!(
            rows(&server, "attachment").await,
            files + 2,
            "a file was lost"
        );
        assert!(waits_free(&server, "files-1@example.com").await);

        open_again(&server, "documents").await;
        done(&server, &token, "mail.receive", letter).await;
        assert_eq!(rows(&server, "document").await, documents + 2);
        assert_eq!(rows(&server, "attachment").await, files + 2);
        assert_eq!(rows(&server, "crm_lead").await, 1);
    }
}
