//! Update and rollback: the journal of steps, the history of updates, and a
//! resumed or rolled-back run.

use super::*;

impl Native<'_> {
    pub(super) fn update(&self, env: &Env) -> Result<serde_json::Value, Error> {
        if let Some(journal) = Journal::open(&self.places.install)? {
            return self.resume(journal, env);
        }
        let (manifest, _text) = read_signed(env, self.system)?;
        let from = read_current(&self.places.install)?;
        if manifest.version == from {
            return Err(Error::Plan(format!(
                "the stack already runs {from}, which is what this release names"
            )));
        }
        let pins = ordered(&env.next_pins)?;
        // Checksums before the backup, and before a binary is replaced.
        let bytes = fetch_all(self.fetch, &pins)?;
        let from_database = self.database_of(&from);
        let to_database = database_pin(&env.next_pins);
        let moves_store = crate::manifest::store_moves(&from_database, &to_database);
        if moves_store {
            // Refused before maintenance goes on: nothing has changed yet.
            // Maintenance already on says an update did not finish, and the
            // folder may hold the live store.
            let unfinished = self.places.data.join("files").join("maintenance").exists();
            self.nothing_set_aside_as(&from, unfinished)?;
        }
        let mut journal = Journal {
            kind: "native".to_string(),
            open: true,
            install_dir: self.places.install.clone(),
            from_version: from.clone(),
            to_version: manifest.version.clone(),
            backup: String::new(),
            backup_dir: env.backup_dir.clone(),
            steps: Vec::new(),
            failure: None,
            by_hand: false,
            restored: None,
        };
        self.step(&mut journal, "maintenance_on", env, |this| {
            this.maintenance(true)
        })?;
        if moves_store {
            self.step(&mut journal, "drain", env, |this| this.stop_writer())?;
        }
        let backup = self.step(&mut journal, "backup", env, |this| {
            let backup = this.backup(env)?;
            if moves_store {
                crate::erasure_move::save(
                    &backup.folder(&env.backup_dir),
                    backup.clone(),
                    |query| this.host.platform_sql(&this.places.install, query),
                )?;
            }
            Ok(backup)
        })?;
        journal.backup = backup.id.clone();
        journal.save()?;
        self.step(&mut journal, "verify", env, |_this| {
            backup::verify(&backup.folder(&env.backup_dir))
        })?;
        if moves_store {
            // The backup above was taken by the old server on the old
            // SurrealDB. Its store is set aside whole and the new SurrealDB
            // never opens it. The intent is journaled before the rename, so a
            // run killed between the two still puts the store back.
            self.nothing_set_aside_as(&from, false)?;
            journal.steps.push("setting_aside".to_string());
            journal.save()?;
            self.step(&mut journal, "set_aside", env, |this| {
                this.set_store_aside(&from)
            })?;
        }
        self.step(&mut journal, "swap", env, |this| {
            this.lay_down(&manifest, &pins, &bytes, env)?;
            Ok(())
        })?;
        self.step(&mut journal, "start", env, |this| {
            // Stamped before the start: the new SurrealDB writes its format
            // into the store as soon as it opens it.
            this.stamp_store(&to_database)?;
            this.restart()
        })?;
        if moves_store {
            let folder = backup.folder(&env.backup_dir);
            if let Err(error) = self.restore_folder(&folder, || {
                crate::erasure_move::restore(&folder, |query| {
                    self.host.platform_sql(&self.places.install, query)
                })
            }) {
                journal.failure = Some(format!(
                    "the backup did not go into SurrealDB {to_database}'s store: {error}"
                ));
                journal.save()?;
                return self.rollback_journal(journal, env);
            }
            self.step(&mut journal, "carry", env, |_| Ok(()))?;
        }
        let health = self.status_report()?;
        if !health.all_healthy() {
            journal.failure = Some("not healthy. logs: xlarge logs server".to_string());
            journal.save()?;
            return self.rollback_journal(journal, env);
        }
        self.step(&mut journal, "health", env, |_| Ok(()))?;
        self.finish_healthy(journal, env, health)
    }

    fn finish_healthy(
        &self,
        mut journal: Journal,
        env: &Env,
        health: StatusReport,
    ) -> Result<serde_json::Value, Error> {
        if !journal.steps.iter().any(|step| step == "maintenance_off") {
            if !health.all_healthy() {
                return Err(Error::Plan(
                    "the updated stack is no longer healthy. Maintenance is still on".into(),
                ));
            }
            self.step(&mut journal, "maintenance_off", env, |this| {
                this.maintenance(false)
            })?;
        }
        remember(&journal)?;
        journal.open = false;
        journal.save()?;
        stamped(&Updated {
            from: journal.from_version,
            to: journal.to_version,
            backup: journal.backup,
            rolled_back: false,
            detail: None,
            health,
        })
    }

    fn resume(&self, journal: Journal, env: &Env) -> Result<serde_json::Value, Error> {
        if journal.steps.iter().any(|step| step == "health") {
            return self.finish_healthy(journal, env, self.status_report()?);
        }
        // A swap that never reached a healthy start is rolled back. Stopping
        // earlier than that did not change the binaries; the journal says so
        // and the next attempt starts clean only after it is removed.
        if journal
            .steps
            .iter()
            .any(|step| step == "swap" || step == "set_aside" || step == "setting_aside")
            || self.store_is_set_aside(&journal.from_version)
        {
            return self.rollback_journal(journal, env);
        }
        Err(Error::Plan(format!(
            "an update stopped before the binaries changed ({}); remove {} to start again",
            journal.steps.last().map(String::as_str).unwrap_or("start"),
            self.places.install.join(update::JOURNAL_FILE).display()
        )))
    }

    pub(super) fn rollback(&self, env: &Env) -> Result<serde_json::Value, Error> {
        if let Some(journal) = Journal::open(&self.places.install)? {
            return self.resume(journal, env);
        }
        let record = find_record(&self.places.install, env.backup_id.as_deref())?;
        if !env.yes {
            return stamped(&RollbackPlan {
                backup: record.backup.clone(),
                from_version: record.from_version.clone(),
                to_version: record.to_version.clone(),
                steps: rollback_steps(&record),
            });
        }
        // Before the release is stopped, not after.
        backup::verify(&record.backup_dir.join(&record.backup))?;
        if !record.moved_store {
            // The store stays where it is, so it must be one the older
            // SurrealDB can open: nothing is stopped or changed otherwise.
            self.store_opens_on(&record.from_version, &record.to_version)?;
        }
        let mut steps = vec!["swap".to_string()];
        if record.moved_store {
            steps.push("set_aside".to_string());
        }
        let journal = Journal {
            kind: "native".to_string(),
            open: true,
            install_dir: self.places.install.clone(),
            from_version: record.from_version.clone(),
            to_version: record.to_version.clone(),
            backup: record.backup.clone(),
            backup_dir: record.backup_dir.clone(),
            steps,
            failure: Some(format!("restored {}", record.backup)),
            by_hand: true,
            restored: None,
        };
        journal.save()?;
        self.rollback_journal(journal, env)
    }

    fn rollback_journal(
        &self,
        mut journal: Journal,
        env: &Env,
    ) -> Result<serde_json::Value, Error> {
        let _ = env;
        self.maintenance(true)?;
        self.stop()?;
        let moved = journal
            .steps
            .iter()
            .any(|step| step == "set_aside" || step == "setting_aside")
            || self.store_is_set_aside(&journal.from_version);
        // The put-back is journaled before anything else can fail, so a
        // rollback run again does not move the store it put back.
        if moved && !journal.steps.iter().any(|step| step == "put_back") {
            if self.put_store_back(&mut journal)? == PutBack::Empty {
                journal.steps.push("put_back_empty".to_string());
            }
            journal.steps.push("put_back".to_string());
            journal.save()?;
            if halt_after("put_back") {
                return Err(Error::Plan("stopped after put_back".into()));
            }
        }
        // Whatever the journal and the history say, an older SurrealDB never
        // starts on a store a newer major wrote.
        self.store_opens_on(&journal.from_version, &journal.to_version)?;
        let empty = journal.steps.iter().any(|step| step == "put_back_empty");
        if empty {
            // Repeat even after a journaled put-back. Harbor may have stopped
            // between creating the directory as root and handing it over.
            self.prepare_store()?;
        }
        self.publish_version(&journal.from_version)?;
        self.restart()?;
        // A failed move leaves the old store as the old release left it: the
        // backup is not written over it. A rollback by hand restores, as it
        // always has, and so does a store that had to start empty: an empty
        // store never comes up unrestored.
        //
        // A restore is done once. It is journaled, with the backup it put
        // back, before maintenance ends and writes reopen: a run stopped
        // after that never deletes the workspace or imports again.
        let folder = journal.backup_dir.join(&journal.backup);
        let restoring = (!moved || journal.by_hand || empty) && journal.restored.is_none();
        if restoring {
            if journal.steps.iter().any(|s| s == "restoring") {
                // A healthy old workspace alone does not prove the import ran.
                // Without a receipt, keep maintenance on for inspection.
                if !journal.steps.iter().any(|s| s == "restore_applied") {
                    return Err(Error::Restore(format!(
                        "restore of {} was interrupted. Check the workspace and files before recovering manually. Maintenance is still on",
                        journal.backup
                    )));
                }
                self.verify_restored_store(&journal.backup_dir)?;
            } else {
                journal.steps.push("restoring".into());
                journal.save()?;
                self.restore_folder(&folder, || {
                    journal.steps.push("restore_applied".into());
                    journal.save()
                })?;
                if halt_after("restore_returned") {
                    return Err(Error::Plan("stopped after restore_returned".into()));
                }
            }
        }
        // restore_applied is only the tenant receipt. A fresh 3.x store
        // has no platform ledger. Recheck even a journal left at restored
        // by an earlier Harbor, without replaying the tenant import.
        if empty {
            crate::erasure_move::recover(&folder, |query| {
                self.host.platform_sql(&self.places.install, query)
            })?;
        }
        if restoring {
            journal.restored = Some(journal.backup.clone());
            journal.save()?;
            if halt_after("restored") {
                return Err(Error::Plan("stopped after restored".into()));
            }
        }
        let health = self.status_report()?;
        if health.all_healthy() {
            self.maintenance(false)?;
            if halt_after("rollback_maintenance_off") {
                return Err(Error::Plan("stopped after rollback_maintenance_off".into()));
            }
        }
        let detail = journal
            .failure
            .clone()
            .unwrap_or_else(|| format!("restored {}", journal.backup));
        // A move killed between its intent and the end of the set-aside
        // leaves no backup to roll back to: what it went back to is not what
        // its record would say.
        let interrupted_move = !journal.by_hand
            && journal.steps.iter().any(|step| step == "setting_aside")
            && !journal.steps.iter().any(|step| step == "set_aside");
        if !interrupted_move {
            remember(&journal)?;
        }
        journal.open = false;
        journal.failure = Some(detail.clone());
        journal.steps.push("rolled_back".to_string());
        journal.save()?;
        stamped(&Updated {
            from: journal.from_version,
            to: journal.to_version,
            backup: journal.backup,
            rolled_back: true,
            detail: Some(detail),
            health,
        })
    }

    /// The SurrealDB the programs of an installed version run, from that
    /// version's pins. Empty when they cannot be read, which is a move.
    fn database_of(&self, version: &str) -> String {
        let path = self
            .places
            .install
            .join("versions")
            .join(version)
            .join("pins.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<BinaryPin>>(&text).ok())
            .map(|pins| database_pin(&pins))
            .unwrap_or_default()
    }

    /// Writes into the store the SurrealDB version that is about to open it.
    pub(super) fn stamp_store(&self, database: &str) -> Result<(), Error> {
        let store = self.store();
        if database.is_empty() || !store.is_dir() {
            return Ok(());
        }
        install::write(&store.join(STORE_MARKER), &format!("{database}\n"), false)
    }

    /// Refused when the store in place was written by a newer SurrealDB
    /// major than the one `version` runs: that SurrealDB cannot open it, and
    /// a restore into it would write over the newer release's data. A store
    /// without a marker, or a version whose pins cannot be read, is not
    /// refused.
    fn store_opens_on(&self, version: &str, newer: &str) -> Result<(), Error> {
        let store = self.store();
        let wants = self.database_of(version);
        let Ok(text) = std::fs::read_to_string(store.join(STORE_MARKER)) else {
            return Ok(());
        };
        let wrote = text.trim();
        match (major(wrote), major(&wants)) {
            (Some(wrote_major), Some(wants_major)) if wrote_major > wants_major => {}
            _ => return Ok(()),
        }
        let kept = self.kept_store(version);
        let where_kept = if kept.exists() {
            format!(" The store {version} ran on is {}.", kept.display())
        } else {
            String::new()
        };
        Err(Error::Plan(format!(
            "{store} was written by SurrealDB {wrote}, and {version} runs SurrealDB {wants}, \
             which cannot open it: {version} is not started on it and nothing is restored \
             into it.{where_kept} Roll back with a backup taken by the update to {newer} \
             that set that store aside, or leave {store} where it is",
            store = store.display(),
        )))
    }

    /// The store the database service opens.
    fn store(&self) -> PathBuf {
        self.places.data.join("database")
    }

    /// Where the store a version ran on is kept once a move sets it aside.
    fn kept_store(&self, version: &str) -> PathBuf {
        self.places.data.join(format!("database-{version}"))
    }

    /// The store a version ran on is set aside and nothing, or an empty
    /// store, is in its place: what a move killed half way leaves.
    fn store_is_set_aside(&self, version: &str) -> bool {
        self.kept_store(version).exists() && !holds_anything(&self.store())
    }

    /// `unfinished`: an update that did not finish may have set the live
    /// store aside under this name, so the operator is not told to move it.
    fn nothing_set_aside_as(&self, version: &str, unfinished: bool) -> Result<(), Error> {
        let kept = self.kept_store(version);
        if kept.exists() && unfinished {
            return Err(Error::Plan(format!(
                "{kept} may hold the store {version} ran on: an update that did not finish \
                 set it aside, and maintenance is still on. Do not move it away. If {store} \
                 is missing or empty, rename {kept} to {store}, then run the update again",
                kept = kept.display(),
                store = self.store().display(),
            )));
        }
        if kept.exists() {
            return Err(Error::Plan(format!(
                "{} is already a store set aside; move it away before this update moves the database again",
                kept.display()
            )));
        }
        Ok(())
    }

    /// Stop the services and keep the store as it is under another name; the
    /// new SurrealDB starts on an empty one.
    fn set_store_aside(&self, version: &str) -> Result<(), Error> {
        self.stop_except_writer()?;
        let store = self.store();
        if store.exists() {
            rename(&store, &self.kept_store(version))?;
            if halt_after("set_aside_renamed") {
                return Err(Error::Plan("stopped after set_aside_renamed".into()));
            }
        }
        self.prepare_store()
    }

    fn prepare_store(&self) -> Result<(), Error> {
        let store = self.store();
        if matches!(self.places.kind, OsKind::Linux) {
            install::private_folder(&store)?;
            let owner = format!("{SERVICE_USER}:{SERVICE_USER}");
            self.host
                .run("chown", &[&owner, &owned_path(&store)?])
                .map_err(Error::System)?;
            return Ok(());
        }
        std::fs::create_dir_all(&store).map_err(|source| Error::Io {
            path: store,
            source,
        })
    }

    /// The store the move set aside goes back in place. The one the new
    /// SurrealDB wrote is kept beside it, named by the release and the backup.
    ///
    /// What is done is read from the folders and the journal, not guessed: a
    /// store already back is left alone, and a store the new SurrealDB may
    /// have written is never taken for the old one. With the store set aside
    /// gone, that store is kept as `left` and the backup is restored into an
    /// empty one.
    ///
    /// `left` existing proves the store is back only when this rollback's
    /// journal holds `putting_back`, saved before its first rename: an
    /// earlier rollback of the same update leaves a folder of that name too.
    fn put_store_back(&self, journal: &mut Journal) -> Result<PutBack, Error> {
        let store = self.store();
        let kept = self.kept_store(&journal.from_version);
        let left = self.places.data.join(format!(
            "database-{}-{}",
            journal.to_version, journal.backup
        ));
        let putting_back = journal.steps.iter().any(|step| step == "putting_back");
        if !kept.exists() {
            let renamed = journal.steps.iter().any(|step| step == "set_aside");
            // An empty store is never taken for the old one: a rollback
            // killed after it made one restores into it on the next run.
            let holds = holds_anything(&store);
            if holds && ((putting_back && left.exists()) || !renamed) {
                // Already back by this rollback (the new store is kept as
                // `left`), or never set aside (the run stopped before the
                // rename): the store in place is the one the old release ran on.
                return Ok(PutBack::InPlace);
            }
            if holds && left.exists() {
                // `left` was not made by this rollback, so `store` may be the
                // one the new SurrealDB wrote: never taken for the old one.
                return Err(Error::Plan(format!(
                    "{kept} is missing, so {store} may be the store {to} wrote, not the one \
                     {from} ran on; {left} is already there from an earlier rollback, so it \
                     says nothing about this one. Move {left} away, leave {store} where it \
                     is, and run the rollback again",
                    kept = kept.display(),
                    store = store.display(),
                    left = left.display(),
                    from = journal.from_version,
                    to = journal.to_version,
                )));
            }
            self.journal_putting_back(journal)?;
            if holds {
                // The store set aside is gone, and the one in place is the
                // one the new SurrealDB was given: kept, never reopened by
                // the old release.
                rename(&store, &left)?;
            }
            // The store starts empty and the backup is restored into it.
            std::fs::create_dir_all(&store).map_err(|source| Error::Io {
                path: store.clone(),
                source,
            })?;
            if halt_after("put_back_emptied") {
                return Err(Error::Plan("stopped after put_back_emptied".into()));
            }
            return Ok(PutBack::Empty);
        }
        if store.exists() {
            if left.exists() {
                return Err(Error::Plan(format!(
                    "{kept} is the store {from} ran on and {store} is the one {to} wrote, \
                     which the rollback keeps as {left}; {left} is already taken. \
                     Move {left} away, leave {kept} and {store} where they are, \
                     and run the rollback again",
                    kept = kept.display(),
                    store = store.display(),
                    left = left.display(),
                    from = journal.from_version,
                    to = journal.to_version,
                )));
            }
            self.journal_putting_back(journal)?;
            rename(&store, &left)?;
        }
        self.journal_putting_back(journal)?;
        rename(&kept, &store)?;
        Ok(PutBack::Moved)
    }

    /// Saves `putting_back` once, before the first rename of a put-back.
    fn journal_putting_back(&self, journal: &mut Journal) -> Result<(), Error> {
        if journal.steps.iter().any(|step| step == "putting_back") {
            return Ok(());
        }
        journal.steps.push("putting_back".to_string());
        journal.save()
    }

    fn publish_version(&self, version: &str) -> Result<(), Error> {
        let dir = self.places.install.join("versions").join(version);
        let text = std::fs::read_to_string(dir.join("pins.json")).map_err(|source| Error::Io {
            path: dir.join("pins.json"),
            source,
        })?;
        let pins: Vec<BinaryPin> = serde_json::from_str(&text)?;
        for pin in &pins {
            publish(&self.places, &dir, &pin.file_name)?;
        }
        if dir.join("release.json").is_file() {
            std::fs::copy(
                dir.join("release.json"),
                self.places.install.join("release.json"),
            )
            .map_err(|source| Error::Io {
                path: self.places.install.join("release.json"),
                source,
            })?;
        }
        install::write(
            &self.places.install.join("current"),
            &format!("{version}\n"),
            false,
        )?;
        Ok(())
    }

    fn step<T>(
        &self,
        journal: &mut Journal,
        name: &str,
        env: &Env,
        body: impl FnOnce(&Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let _ = env;
        let value = body(self)?;
        journal.steps.push(name.to_string());
        journal.save()?;
        if halt_after(name) {
            return Err(Error::Plan(format!("stopped after {name}")));
        }
        Ok(value)
    }
}

fn rollback_steps(record: &Record) -> Vec<String> {
    let mut steps = vec![
        "turn maintenance on".to_string(),
        "stop the three services".to_string(),
    ];
    if record.moved_store {
        steps.push(format!(
            "put back the store {} ran on, which the update set aside",
            record.from_version
        ));
    }
    steps.extend([
        format!("put {}'s programs back", record.from_version),
        format!("restore {}", record.backup),
        "start the three services and turn maintenance off".to_string(),
    ]);
    steps
}

/// The SurrealDB version the pins name.
fn database_pin(pins: &[BinaryPin]) -> String {
    pins.iter()
        .find(|pin| pin.role == "database")
        .map(|pin| pin.version.clone())
        .unwrap_or_default()
}

/// What [`Native::put_store_back`] found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PutBack {
    /// The store set aside went back in place.
    Moved,
    /// The store in place was already the old release's; nothing moved.
    InPlace,
    /// The store set aside was gone; an empty one was made for the restore,
    /// and the store in place, if any, was kept as the new release's.
    Empty,
}

/// The file in the store naming the SurrealDB version that last opened it.
const STORE_MARKER: &str = ".xlarge-surrealdb";

/// The major of a version such as `4.1.2`.
fn major(version: &str) -> Option<u64> {
    version.split('.').next()?.trim().parse().ok()
}

/// A folder that exists and holds at least one entry.
fn holds_anything(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some())
}

fn rename(from: &Path, to: &Path) -> Result<(), Error> {
    std::fs::rename(from, to).map_err(|source| Error::Io {
        path: to.to_path_buf(),
        source,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    kind: String,
    open: bool,
    install_dir: PathBuf,
    from_version: String,
    to_version: String,
    backup: String,
    backup_dir: PathBuf,
    steps: Vec<String>,
    failure: Option<String>,
    /// `xlarge rollback`, not a failed update: the backup is restored even
    /// over a store a move set aside.
    #[serde(default)]
    by_hand: bool,
    /// The backup this rollback restored, saved once the import is done and
    /// before maintenance ends: a run resumed after it restores nothing.
    #[serde(default)]
    restored: Option<String>,
}

impl Journal {
    fn path(install: &Path) -> PathBuf {
        install.join(update::JOURNAL_FILE)
    }

    fn open(install: &Path) -> Result<Option<Self>, Error> {
        let path = Self::path(install);
        if !path.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path).map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?;
        let journal: Self = serde_json::from_str(&text)?;
        if journal.kind != "native" || !journal.open {
            return Ok(None);
        }
        Ok(Some(journal))
    }

    fn save(&self) -> Result<(), Error> {
        let path = Self::path(&self.install_dir);
        let text = serde_json::to_string_pretty(self)? + "\n";
        install::write(&path, &text, false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct History {
    entries: Vec<Record>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    backup: String,
    backup_dir: PathBuf,
    from_version: String,
    to_version: String,
    /// The update moved the database to a new store and set the old one aside.
    #[serde(default)]
    moved_store: bool,
}

fn remember(journal: &Journal) -> Result<(), Error> {
    let path = journal.install_dir.join(HISTORY_FILE);
    let mut history = if path.is_file() {
        let text = std::fs::read_to_string(&path).map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?;
        serde_json::from_str(&text)?
    } else {
        History::default()
    };
    if history.entries.first().is_some_and(|entry| {
        entry.backup == journal.backup && entry.from_version == journal.from_version
    }) {
        return Ok(());
    }
    history.entries.insert(
        0,
        Record {
            backup: journal.backup.clone(),
            backup_dir: journal.backup_dir.clone(),
            from_version: journal.from_version.clone(),
            to_version: journal.to_version.clone(),
            // The intent, not the end of the set-aside: a move that began
            // may have renamed the store.
            moved_store: journal
                .steps
                .iter()
                .any(|step| step == "set_aside" || step == "setting_aside"),
        },
    );
    history.entries.truncate(update::ROLLBACK_KEEP);
    install::write(
        &path,
        &(serde_json::to_string_pretty(&history)? + "\n"),
        false,
    )
}

fn find_record(install: &Path, id: Option<&str>) -> Result<Record, Error> {
    let path = install.join(HISTORY_FILE);
    let text = std::fs::read_to_string(&path).map_err(|source| Error::Io {
        path: path.clone(),
        source,
    })?;
    let history: History = serde_json::from_str(&text)?;
    let record = match id {
        Some(id) => history
            .entries
            .iter()
            .find(|entry| entry.backup == id)
            .ok_or_else(|| {
                Error::Plan(format!(
                    "{id} is not one of the last {} updates",
                    update::ROLLBACK_KEEP
                ))
            })?,
        None => history
            .entries
            .first()
            .ok_or_else(|| Error::Plan("there is no update to roll back".into()))?,
    };
    Ok(record.clone())
}
