use super::auditing::audit_line;
use super::*;

/// A throwaway workspace name: the second the check ran and a random tail,
/// so two checks in one second never stand on one another.
pub(super) fn check_name(at: chrono::DateTime<chrono::Utc>) -> String {
    let random: String = xlarge_platform::ids::new_id()
        .to_ascii_lowercase()
        .chars()
        .rev()
        .take(8)
        .collect();
    format!("check_{}_{random}", at.format("%Y%m%d%H%M%S"))
}

/// Restore a takeout under `check` and read it back, removing `check` only
/// when this call made it. An import refused with `tenant.exists` names a
/// workspace somebody else already holds: deleting it would take their data.
pub(crate) async fn check_restore(
    db: &Db,
    store: &Store,
    file: &std::path::Path,
    check: &str,
) -> Result<()> {
    let open = || std::fs::File::open(file).map(std::io::BufReader::new);
    let file_name = file.display().to_string();
    let read = async {
        let to = Landing {
            key: check,
            name: check,
            over_deleted: false,
        };
        let (record, _) = restore_onto(db, store, to, open, &file_name).await?;
        let handle = db.tenant(&record.id()?).await?;
        // Every file the takeout carried is read back through the same
        // guard a reader goes through: a changed file fails the check
        // and is named, even when its row still says it is whole.
        let mut files = 0usize;
        for row in xlarge_platform::files::list(&handle).await? {
            xlarge_platform::files::read(&handle, store, &row.id)
                .await
                .map_err(|err| err.with("file", &row.name))?;
            files += 1;
        }
        let people = identity::list_users(&handle).await?.len();
        let chain = audit_line(&handle).await?;
        Result::Ok((people, files, chain))
    }
    .await;
    // Removed whatever the reading found, a restore that stopped half way
    // included: a check never leaves a workspace it made behind. One the
    // import refused as already there is somebody else and stays.
    let made = !matches!(&read, Err(error) if error.code == "tenant.exists");
    let removed = if made {
        tenant::delete(db, store, check).await.map(|_| ())
    } else {
        Ok(())
    };
    let (people, files, chain) = read?;
    removed?;
    println!(
        "{} restored as {check}: {people} people, {files} files, {chain}; {check} removed",
        file.display()
    );
    Ok(())
}

/// The nightly takeouts in a folder, named as `deploy/server/backup.sh` names
/// them (`<key>-<YYYY-MM-DD>.xlarge`): whose each is, its day, and where. A
/// key may hold a dash; the day is the name's last ten letters.
pub(crate) fn takeouts(dir: &std::path::Path) -> Result<Vec<(String, chrono::NaiveDate, PathBuf)>> {
    let unread = |err: std::io::Error| {
        tracing::error!(error = %err, path = %dir.display(), "cannot read the takeouts' folder");
        AppError::new("tenant.takeouts_not_read").with("path", dir.display())
    };
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(unread)? {
        let entry = entry.map_err(unread)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".xlarge") else {
            continue;
        };
        // A key of one letter or more, a dash, and a day.
        let Some(at) = stem
            .len()
            .checked_sub(11)
            .filter(|at| *at > 0 && stem.is_char_boundary(*at))
        else {
            continue;
        };
        let (key, day) = stem.split_at(at);
        let Some(day) = day
            .strip_prefix('-')
            .and_then(|day| chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
        else {
            continue;
        };
        found.push((key.to_string(), day, entry.path()));
    }
    Ok(found)
}

/// A tenant's newest nightly takeout in a folder; the takeouts of another key
/// that begins with this one are never taken for it.
pub(crate) fn newest_takeout(dir: &std::path::Path, tenant: &str) -> Result<PathBuf> {
    takeouts(dir)?
        .into_iter()
        .filter(|(key, _, _)| key == tenant)
        .max_by_key(|(_, day, _)| *day)
        .map(|(_, _, path)| path)
        .ok_or_else(|| AppError::new("tenant.no_takeout").with("tenant", tenant))
}

/// One of the newest night's takeouts, whoever's, for a check that names no
/// workspace (the hosted service, spec 084): a different one each day, in the
/// order of their keys, so every workspace's comes round.
pub(crate) fn a_newest_takeout(dir: &std::path::Path, today: chrono::NaiveDate) -> Result<PathBuf> {
    use chrono::Datelike as _;
    let found = takeouts(dir)?;
    let Some(night) = found.iter().map(|(_, day, _)| *day).max() else {
        return Err(AppError::new("tenant.no_takeouts").with("path", dir.display()));
    };
    let mut newest: Vec<_> = found
        .into_iter()
        .filter(|(_, day, _)| *day == night)
        .collect();
    newest.sort_by(|a, b| a.0.cmp(&b.0));
    let count = i32::try_from(newest.len()).unwrap_or(i32::MAX);
    let turn = usize::try_from(today.num_days_from_ce().rem_euclid(count)).unwrap_or(0);
    Ok(newest.swap_remove(turn).2)
}

/// Put a workspace back from its takeout, ready to use: the door's restore
/// (spec 080) checks the saved grants against this build and its free list.
/// It returns the names that need the operator's attention.
pub async fn restore_onto<R, F>(
    db: &Db,
    store: &Store,
    to: Landing<'_>,
    open: F,
    from: &str,
) -> Result<(Tenant, xlarge_door::restore::GrantReport)>
where
    R: std::io::BufRead,
    F: Fn() -> std::io::Result<R>,
{
    let restored =
        xlarge_door::restore::restore_onto(&modules::XlargeProduct, db, store, to, open, from)
            .await?;
    // What the takeout uses stays on: the restore granted it, and a plan
    // row keeps a later boot from turning any of it off (spec 145).
    if xlarge_platform::plan::on() {
        xlarge_platform::plan::grandfather_if_unset(db, to.key).await?;
    }
    Ok(restored)
}

/// `restore_onto` a new key, from a takeout held as text.
#[cfg(test)]
pub(crate) async fn restore(
    db: &Db,
    store: &Store,
    key: &str,
    name: &str,
    dump: &str,
    from: &str,
) -> Result<(Tenant, Vec<String>)> {
    let open = || Ok(std::io::Cursor::new(dump.as_bytes()));
    let to = Landing {
        key,
        name,
        over_deleted: false,
    };
    let (record, report) = restore_onto(db, store, to, open, from).await?;
    Ok((record, report.not_granted))
}
