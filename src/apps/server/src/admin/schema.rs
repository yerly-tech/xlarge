use super::*;

#[derive(Subcommand)]
pub(crate) enum SchemaAction {
    Apply {
        /// One workspace, including a fresh pass over its completed backfills.
        /// Use --all for a normal upgrade of every workspace.
        #[arg(long, conflicts_with = "all", required_unless_present = "all")]
        tenant: Option<String>,
        /// Every workspace this server knows, in one pass: what a release
        /// does. It stops at the first one that refuses, and says which.
        #[arg(long)]
        all: bool,
    },
}

/// Bring one workspace, or every one of them, up to this build's schema.
///
/// Every workspace in a single process, because two hundred workspaces is one
/// release's work and not two hundred commands an operator types. It stops at
/// the first workspace that refuses, so a release that cannot be applied
/// everywhere is not half applied and called done.
pub(crate) async fn schema_command(db: &Db, tenant: Option<String>, all: bool) -> Result<usize> {
    let keys: Vec<String> = match (all, tenant) {
        (true, _) => {
            // The registry is where the workspaces are written down, and a
            // database that has never been used has none yet.
            tenant::migrate(db).await?;
            // A deleted workspace is skipped, and the skip is the point: its
            // database is gone, and `DEFINE TABLE` on a database that is not
            // there makes it (measured on surrealdb 3.2.4). A pass over every
            // workspace used to raise every deleted one from the dead, with
            // its tables, and nothing would ever clean it up again because a
            // deleted record can never leave that state.
            tenant::list(db)
                .await?
                .into_iter()
                .filter(|t| {
                    t.state()
                        .map(|state| state != State::Deleted)
                        .unwrap_or(false)
                })
                .map(|t| t.key)
                .collect()
        }
        (false, Some(tenant)) => {
            // Naming one workspace asks the registry too. Without this, the
            // arm above refused to raise a deleted workspace and this one did
            // it instead: a per-workspace release loop, or a typo in
            // `--tenant`, ran `DEFINE TABLE` on a database that is not there
            // and so made it, with every table — while the `--all` pass goes
            // on skipping that key for ever and a deleted record can never
            // leave that state, so nothing would ever clean it up. The same
            // arm made `t_<anything>` out of a key nobody registered. Read
            // before any handle is opened, because opening one makes the
            // database as surely as writing to it does.
            tenant::migrate(db).await?;
            if tenant::get(db, &tenant).await?.state()? == State::Deleted {
                return Err(AppError::new("tenant.deleted").on_field("tenant"));
            }
            vec![tenant]
        }
        (false, None) => return Err(AppError::new("tenant.not_named").on_field("tenant")),
    };
    let mut total = 0;
    for key in &keys {
        let id = TenantId::parse(key.clone())?;
        let handle = db.tenant_as_server(&id).await?;
        if !all {
            // An explicit repair may be the first command on an old database.
            xlarge_platform::schema::current_version(&handle, "identity").await?;
            xlarge_platform::schema::reset_backfills(&handle).await?;
        }
        let applied = bring_up_to_date(&handle).await?;
        // An existing workspace with no country moves onto Turkiye, and the
        // package loads in that same pass. The mark stays in the platform
        // and still does not rename a book (spec 186).
        mark_existing_and_load(db, &handle, key).await?;
        workspace::arrivals(db, &handle, key).await?;
        total += applied;
        if !all {
            println!("{applied} schema(s) applied to {}", id.database());
        }
    }
    if all {
        println!("{total} schema(s) applied over {} workspace(s)", keys.len());
    }
    Ok(total)
}
