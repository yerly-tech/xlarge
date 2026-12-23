use super::*;

/// A workspace, as the operator at the server's own command line, and the
/// registry to act through. A command that changes people goes through the
/// same check and leaves the same entry as a button does, and the entry says
/// the operator did it. Before, the command line wrote straight to the tables,
/// and somebody with a shell could make themselves an owner while the chain
/// said nothing had happened.
pub(crate) async fn as_the_machine(
    db: &Db,
    store: &Store,
    tenant: &str,
) -> Result<(Ctx, xlarge_platform::registry::Registry)> {
    tenant::migrate(db).await?;
    let ctx = Ctx::operator(db, store, tenant).await?;
    Ok((ctx, modules::registry()?))
}

/// Something the command line did that is not an action, written to the chain
/// anyway: handing out a way in, and a workspace's own lifecycle. The entry
/// names the operator, who typed the command.
pub(crate) async fn note_in_the_chain(
    handle: &xlarge_platform::db::Handle,
    tenant: &str,
    action: &str,
    input: serde_json::Value,
) -> Result<()> {
    note_in_the_chain_as(
        &identity::Principal::operator(),
        handle,
        tenant,
        action,
        input,
    )
    .await
}

/// The machine's own work that is not an action, written to the chain anyway:
/// the workspace a sign-up just made.
pub(crate) async fn note_in_the_chain_by_the_machine(
    handle: &xlarge_platform::db::Handle,
    tenant: &str,
    action: &str,
    input: serde_json::Value,
) -> Result<()> {
    note_in_the_chain_as(
        &identity::Principal::system(),
        handle,
        tenant,
        action,
        input,
    )
    .await
}

async fn note_in_the_chain_as(
    principal: &identity::Principal,
    handle: &xlarge_platform::db::Handle,
    tenant: &str,
    action: &str,
    input: serde_json::Value,
) -> Result<()> {
    audit::write(
        handle,
        audit::Record {
            // Not about one record of a module's (spec 008).
            subject: None,
            tenant,
            action,
            principal,
            input: Some(input),
            before: None,
            after: None,
        },
    )
    .await
    .map(|_| ())
}

/// Walk one workspace's chain and say whether it adds up.
///
/// Opened straight, not through the door a request goes through. The door
/// asks whether a workspace is open for business, and reading the record of
/// what happened is a different question: a suspended workspace has had its
/// writes closed, often over a dispute, which is exactly when somebody wants
/// the chain checked — and the refusal told the operator to let writes back in
/// first, the opposite of the advice printed when a chain does not add up. An
/// exported workspace, kept for archiving, could never have it checked at all,
/// because the lifecycle lets that state out to nothing but deletion.
/// Anybody with a copy of the database can run this, and should be able to: an
/// audit trail only its owner can check is not one.
///
/// Only a deleted workspace is refused, and the registry is read before any
/// handle is opened, because opening one makes the database that deletion took
/// away.
pub(crate) async fn audit_command(db: &Db, tenant: &str) -> Result<()> {
    tenant::migrate(db).await?;
    if tenant::get(db, tenant).await?.state()? == State::Deleted {
        return Err(AppError::new("tenant.deleted").on_field("tenant"));
    }
    let handle = db.tenant(&TenantId::parse(tenant)?).await?;
    println!("{}", audit_line(&handle).await?);
    Ok(())
}

pub(super) async fn audit_line(handle: &xlarge_platform::db::Handle) -> Result<String> {
    match audit::verify(handle).await? {
        audit::Verdict::Whole { entries } => {
            let unit = if entries == 1 { "entry" } else { "entries" };
            let head = audit_head(entries, audit::head(handle).await?)?;
            Ok(format!("the chain is whole: {entries} {unit}, {head}"))
        }
        audit::Verdict::Changed { seq } => Err(AppError::new("audit.changed").with("seq", seq)),
        audit::Verdict::Broken { seq, expected } => Err(AppError::new("audit.broken")
            .with("seq", seq)
            .with("expected", expected)),
    }
}

pub(super) fn audit_head(entries: usize, head: Option<audit::Entry>) -> Result<String> {
    // Verification numbers entries from one. A different end means the
    // chain moved between verification and the head read.
    match (entries, head) {
        (0, None) => Ok("no head".to_owned()),
        (1.., Some(entry)) if usize::try_from(entry.seq) == Ok(entries) => {
            Ok(format!("head #{} {}", entry.seq, entry.hash))
        }
        _ => Err(AppError::new("db.conflict")),
    }
}
