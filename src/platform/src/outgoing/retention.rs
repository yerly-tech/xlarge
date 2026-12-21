use super::*;

/// Clear the address of every mail sent or given up more than 90 days ago —
/// the row stays, for the counts — and let go of an address held back as
/// long: a mailbox that did not exist may exist now. Run on every pass, and by
/// the daily job `mail.forget`. Says how many mails it cleared.
pub async fn forget(handle: &Handle) -> Result<usize> {
    // The links handed out that are past their moment go the same night.
    crate::shared::sweep(handle).await?;
    let mut response = handle
        .guarded(format!(
            "UPDATE mail SET address = NONE, version += 1
             WHERE address != NONE AND state IN ['sent', 'given_up', 'held']
                 AND (sent_at ?? created_at) < time::now() - {KEPT_DAYS}d
             RETURN VALUE record::id(id);
             DELETE mail_held WHERE held_at < time::now() - {KEPT_DAYS}d;"
        ))
        .run()
        .await?;
    let cleared: Vec<String> = response.take(0)?;
    Ok(cleared.len())
}

/// The statement that clears what a mail holds of a person: its address and
/// words. The row stays, for the counts. `person` is a SurrealQL expression
/// naming the person, `table:id`.
pub(crate) fn forget_person_sql(person: &str) -> String {
    format!(
        "UPDATE mail SET address = NONE, body = '', version += 1\n    \
         WHERE for_whom = {person} AND (address != NONE OR body != '');\n"
    )
}

/// Clear what the outbox holds of a person for a module erasing in its own
/// sweep (spec 030, spec 076): the address and the words. The row stays, for
/// the counts.
pub async fn forget_person(handle: &Handle, person: &str) -> Result<()> {
    handle
        .guarded(forget_person_sql("$person"))
        .bind("person", person.to_string())
        .run()
        .await?;
    Ok(())
}
