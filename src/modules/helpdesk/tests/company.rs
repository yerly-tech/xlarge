//! Helpdesk tickets, messages and knowledge stay behind the company wall (spec 199).

use xlarge_module_helpdesk::desk;
use xlarge_module_helpdesk::model::{
    ArticleFilter, ArticleWriting, Assigning, At, Linking, Moving, NewTicket, PortalOpening,
    PortalWriting, Replying, SettingsChange, TicketFilter,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

const TABLES: &[&str] = &[
    "ticket",
    "ticket_message",
    "kb_article",
    "kb_revision",
    "helpdesk_settings",
];

struct World {
    db: Db,
    handle: Handle,
    a: Ctx,
    b: Ctx,
    multi: Ctx,
    user: String,
    partner: String,
}

struct Filled {
    ticket: String,
    article: String,
}

async fn person(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    open_again(db, handle, email).await
}

async fn open_again(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["helpdesk", "partners"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_helpdesk::migrate(&handle).await?;

    let owner = person(&db, &handle, "owner@example.com").await?;
    let user = owner.principal().user.clone();
    let session = owner.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "the").await?;
    let multi = open_again(&db, &handle, "owner@example.com").await?;
    person(&db, &handle, "a@example.com").await?;
    person(&db, &handle, "b@example.com").await?;
    let a_user = identity::get_user(&handle, "a@example.com").await?.id;
    let b_user = identity::get_user(&handle, "b@example.com").await?.id;
    identity::add_company_member(&handle, "the", &a_user).await?;
    identity::add_company_member(&handle, "south", &b_user).await?;
    let a = open_again(&db, &handle, "a@example.com").await?;
    let b = open_again(&db, &handle, "b@example.com").await?;
    let partner = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({
            "name": "Shared customer", "kind": "customer"
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    Ok(World {
        db,
        handle,
        a,
        b,
        multi,
        user,
        partner,
    })
}

async fn fill(ctx: &Ctx, partner: &str, title: &str, reopen_days: i64) -> Result<Filled> {
    desk::set_settings(
        ctx,
        SettingsChange {
            id: None,
            version: 0,
            reopen_days: Some(reopen_days),
            portal_articles: Some(true),
            hours_low: None,
            hours_normal: None,
            hours_high: None,
            hours_urgent: None,
        },
    )
    .await?;
    let ticket = desk::create(
        ctx,
        NewTicket {
            partner: partner.into(),
            title: title.into(),
            priority: Some("normal".into()),
            body: Some(format!("{title} private message")),
        },
    )
    .await?;
    desk::reply(
        ctx,
        Replying {
            id: ticket.row.id.clone(),
            body: format!("{title} internal note"),
            internal: true,
            file: None,
        },
    )
    .await?;
    let article = desk::write_article(
        ctx,
        ArticleWriting {
            id: None,
            version: None,
            title: Some(format!("{title} article")),
            category: Some("Private".into()),
            tags: None,
            body: Some(format!("{title} knowledge")),
        },
    )
    .await?;
    desk::publish(
        ctx,
        At {
            id: article.id.clone(),
            version: article.version,
        },
    )
    .await?;
    Ok(Filled {
        ticket: ticket.row.id,
        article: article.id,
    })
}

async fn portal(db: &Db, handle: &Handle, partner: &str) -> Result<Ctx> {
    let (token, _) = identity::open_portal_session(handle, partner).await?;
    Ctx::open(db, &Store::in_memory(), "acme", &token).await
}

#[tokio::test]
async fn one_company_cannot_read_change_or_reference_anothers_helpdesk() -> Result<()> {
    let world = ready().await?;
    let a = fill(&world.a, &world.partner, "A ticket", 14).await?;
    let b = fill(&world.b, &world.partner, "B ticket", 30).await?;

    let a_tickets = desk::tickets(&world.a, TicketFilter::default()).await?;
    assert_eq!(a_tickets.rows.len(), 1);
    assert_eq!(a_tickets.rows[0].company, "the");
    assert_eq!(
        desk::tickets(&world.multi, TicketFilter::default())
            .await?
            .rows
            .len(),
        2
    );
    assert!(desk::ticket(&world.a, &b.ticket).await.is_err());
    assert!(desk::row(world.a.handle(), &b.ticket).await.is_err());
    assert_eq!(
        desk::ticket(&world.multi, &b.ticket).await?.row.company,
        "south"
    );
    assert!(
        desk::reply(
            &world.a,
            Replying {
                id: b.ticket.clone(),
                body: "Stolen".into(),
                internal: true,
                file: None,
            }
        )
        .await
        .is_err()
    );
    assert!(
        desk::move_to(
            &world.a,
            Moving {
                id: b.ticket.clone(),
                version: 1,
                to: "in_progress".into(),
            }
        )
        .await
        .is_err()
    );
    assert!(
        desk::assign(
            &world.a,
            Assigning {
                id: b.ticket.clone(),
                version: 1,
                assignee: None,
            }
        )
        .await
        .is_err()
    );

    let a_articles = desk::articles(world.a.handle(), ArticleFilter::default(), false).await?;
    assert_eq!(a_articles.rows.len(), 1);
    assert_eq!(a_articles.rows[0].company, "the");
    assert_eq!(
        desk::articles(world.multi.handle(), ArticleFilter::default(), false)
            .await?
            .rows
            .len(),
        2
    );
    assert!(
        desk::article_row(world.a.handle(), &b.article)
            .await
            .is_err()
    );
    assert!(
        desk::write_article(
            &world.a,
            ArticleWriting {
                id: Some(b.article.clone()),
                version: Some(2),
                title: Some("Stolen".into()),
                category: None,
                tags: None,
                body: None,
            }
        )
        .await
        .is_err()
    );
    assert!(
        desk::publish(
            &world.a,
            At {
                id: b.article.clone(),
                version: 2,
            }
        )
        .await
        .is_err()
    );
    assert!(
        desk::link_article(
            &world.multi,
            Linking {
                id: a.ticket.clone(),
                version: 1,
                article: b.article.clone(),
            }
        )
        .await
        .is_err()
    );
    assert_eq!(desk::settings(world.a.handle()).await?.reopen_days, 14);
    assert_eq!(desk::settings(world.b.handle()).await?.reopen_days, 30);

    let portal_a = portal(&world.db, world.a.handle(), &world.partner).await?;
    let portal_b = portal(&world.db, world.b.handle(), &world.partner).await?;
    let a_mine = desk::portal_tickets(&portal_a, &Page::default()).await?;
    let b_mine = desk::portal_tickets(&portal_b, &Page::default()).await?;
    assert_eq!(a_mine.rows.len(), 1);
    assert_eq!(a_mine.rows[0].company, "the");
    assert_eq!(b_mine.rows.len(), 1);
    assert_eq!(b_mine.rows[0].company, "south");
    assert!(desk::portal_ticket(&portal_a, &b.ticket).await.is_err());
    assert!(
        desk::portal_write(
            &portal_a,
            PortalWriting {
                id: b.ticket.clone(),
                body: "Stolen".into(),
            }
        )
        .await
        .is_err()
    );
    let b_articles = desk::portal_articles(&portal_b, ArticleFilter::default()).await?;
    assert_eq!(b_articles.rows.len(), 1);
    assert_eq!(b_articles.rows[0].company, "south");
    assert_eq!(
        desk::portal_articles(&portal_a, ArticleFilter::default())
            .await?
            .rows
            .len(),
        1
    );
    let opened = desk::portal_open(
        &portal_b,
        PortalOpening {
            title: "B portal ticket".into(),
            body: "From the customer portal".into(),
        },
    )
    .await?;
    assert_eq!(opened.row.company, "south");
    assert!(desk::ticket(&world.a, &opened.row.id).await.is_err());
    assert_eq!(
        desk::ticket(&world.multi, &opened.row.id)
            .await?
            .messages
            .len(),
        1
    );

    let reading = world.a.handle().company_read();
    for table in TABLES {
        let mut response = reading
            .conn()
            .query(format!(
                "SELECT VALUE record::id(company ?? type::record('company', 'the')) FROM {table}"
            ))
            .await
            .map_err(AppError::from)?;
        let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert!(!companies.is_empty(), "{table}");
        assert!(companies.iter().all(|company| company == "the"), "{table}");
    }
    reading
        .conn()
        .query("UPDATE type::record('ticket', $id) SET title = 'Stolen', version = version + 1")
        .bind(("id", b.ticket.clone()))
        .await
        .ok();
    reading
        .conn()
        .query("DELETE type::record('kb_article', $id)")
        .bind(("id", b.article.clone()))
        .await
        .ok();
    let mut raw_create = reading
        .conn()
        .query(
            "CREATE ticket SET company = company:south, code = 'DST-2026-9999',
                 partner = type::record('partner', $partner), title = 'Stolen', due_on = '2026-11-21'",
        )
        .bind(("partner", world.partner.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let created: Vec<serde_json::Value> = raw_create.take(0).map_err(AppError::from)?;
    assert!(created.is_empty());
    assert_eq!(
        desk::ticket(&world.b, &b.ticket).await?.row.title,
        "B ticket"
    );
    assert_eq!(
        desk::article_row(world.b.handle(), &b.article).await?.title,
        "B ticket article"
    );
    Ok(())
}

#[tokio::test]
async fn old_helpdesk_rows_migrate_to_the_first_company() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS company ON ticket;
             REMOVE FIELD IF EXISTS company ON ticket_message;
             REMOVE FIELD IF EXISTS company ON kb_article;
             REMOVE FIELD IF EXISTS company ON kb_revision;
             REMOVE FIELD IF EXISTS company ON helpdesk_settings;
             CREATE ticket:old SET code = 'DST-2026-0001',
                 partner = type::record('partner', $partner), title = 'Old', due_on = '2026-11-21';
             CREATE ticket_message:old SET ticket = ticket:old,
                 partner = type::record('partner', $partner), body = 'Old private message';
             CREATE kb_article:old SET title = 'Old article', body = 'Old knowledge';
             CREATE kb_revision:old SET article = kb_article:old, revision = 1,
                 title = 'Old article', body = 'Old knowledge', by = type::record('app_user', $by);
             CREATE helpdesk_settings:the SET reopen_days = 14, portal_articles = true;
             UPDATE _schema_version:helpdesk SET fingerprint = NONE;",
        )
        .bind(("partner", world.partner.clone()))
        .bind(("by", world.user.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_helpdesk::migrate(&world.handle).await?;
    for table in TABLES {
        let mut response = world
            .handle
            .conn()
            .query(format!("SELECT VALUE record::id(company) FROM {table}"))
            .await
            .map_err(AppError::from)?;
        let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert_eq!(companies, vec!["the"], "{table}");
    }
    assert_eq!(desk::row(world.a.handle(), "old").await?.company, "the");
    assert!(desk::row(world.b.handle(), "old").await.is_err());
    assert_eq!(
        desk::article_row(world.a.handle(), "old").await?.company,
        "the"
    );
    assert!(desk::article_row(world.b.handle(), "old").await.is_err());
    assert!(desk::settings(world.a.handle()).await?.portal_articles);
    Ok(())
}

/// A ticket is given to somebody of its own company, and the picker offers
/// nobody else.
#[tokio::test]
async fn a_ticket_is_given_to_the_people_of_its_own_company() -> Result<()> {
    let world = ready().await?;
    let ticket = fill(&world.b, &world.partner, "B ticket", 30).await?.ticket;
    let version = desk::row(world.b.handle(), &ticket).await?.version;
    let assigning = |person: &Ctx| Assigning {
        id: ticket.clone(),
        version,
        assignee: Some(person.actor().to_string()),
    };
    let refused = desk::assign(&world.multi, assigning(&world.a))
        .await
        .expect_err("somebody of the first company alone");
    assert_eq!(refused.code, "helpdesk.no_such_person");
    desk::assign(&world.multi, assigning(&world.b)).await?;
    let offered = desk::people(
        world.multi.handle(),
        &Page::default(),
        identity::WorkOf {
            id: Some(ticket.clone()),
        },
    )
    .await?;
    let mut offered: Vec<String> = offered.rows.into_iter().map(|row| row.email).collect();
    offered.sort();
    assert_eq!(offered, ["b@example.com", "owner@example.com"]);
    Ok(())
}
