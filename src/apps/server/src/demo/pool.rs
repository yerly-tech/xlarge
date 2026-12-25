//! A single producer prepares one workspace per requested kind and language.
//! A hit only removes a key under the inventory lock. It never waits for a
//! different kind's samples, and no session token lives in this pool.

use super::*;
use crate::serve::Stopping;
use tokio::sync::{Mutex as AsyncMutex, Notify};

const MAX_READY: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Choice {
    pub kind: String,
    pub language: &'static str,
}

struct Ready {
    choice: Choice,
    key: TenantId,
    day: chrono::NaiveDate,
}

#[derive(Default)]
struct Inventory {
    wanted: Vec<Choice>,
    ready: Vec<Ready>,
}

impl Inventory {
    fn request(&mut self, choice: &Choice, cap: usize) {
        self.wanted.retain(|other| other != choice);
        self.wanted.insert(0, choice.clone());
        self.wanted.truncate(cap.min(MAX_READY));
    }

    fn take(&mut self, choice: &Choice, today: chrono::NaiveDate) -> Option<TenantId> {
        let index = self
            .ready
            .iter()
            .position(|r| r.choice == *choice && r.day == today)?;
        Some(self.ready.swap_remove(index).key)
    }

    fn obsolete(&mut self, today: chrono::NaiveDate) -> Option<TenantId> {
        let index = self
            .ready
            .iter()
            .position(|r| r.day != today || !self.wanted.contains(&r.choice))?;
        Some(self.ready.swap_remove(index).key)
    }
}

#[derive(Default)]
pub(super) struct Pool {
    inventory: AsyncMutex<Inventory>,
    building: AsyncMutex<()>,
    pub(super) removing: AsyncMutex<()>,
    pub(super) refill: Notify,
    #[cfg(test)]
    prepared: Notify,
}

async fn build(db: &Db, store: &Store, key: &TenantId, choice: &Choice) -> Result<()> {
    tenant::release_sandbox(db, key.as_str()).await?;
    tenant::reserve_demo(db, key, demo_name_of(&choice.kind, choice.language)).await?;
    if let Err(err) = prepare(db, store, key, &choice.kind, choice.language).await {
        discard(db, store, key).await?;
        return Err(err);
    }
    Ok(())
}

async fn discard(db: &Db, store: &Store, key: &TenantId) -> Result<()> {
    tenant::delete(db, store, key.as_str()).await?;
    tenant::release_sandbox(db, key.as_str()).await
}

/// The periodic sweep and a cold start must not both remove the same
/// expired workspace while its address is being handed out again.
pub(crate) async fn scheduled_sweep(demo: Option<&Demo>, db: &Db, store: &Store) -> Result<usize> {
    let Some(demo) = demo else {
        return sweep(db, store).await;
    };
    let _guard = demo.pool.removing.lock().await;
    let removed = sweep(db, store).await?;
    if removed != 0 {
        demo.pool.refill.notify_one();
    }
    Ok(removed)
}

impl Demo {
    /// Once the server is stopping, no next sandbox is built; the one being
    /// built is finished, and the loop ends (#32).
    pub(crate) async fn start_pool(
        &self,
        db: &Db,
        store: &Store,
        stopping: Stopping,
    ) -> Result<tokio::task::JoinHandle<()>> {
        // Only this process can own a pending slot. A restart discards
        // incomplete builds and unclaimed days, preserving live visitors.
        for record in tenant::list(db).await? {
            if record.demo_pending == Some(true) {
                discard(db, store, &record.id()?).await?;
            }
        }
        let kinds = crate::workspace::kinds()?;
        let general = front_door_of(&kinds);
        let mut inventory = self.pool.inventory.lock().await;
        for language in ["tr", "en"] {
            for kind in &kinds {
                if inventory.wanted.len() == self.cap.min(MAX_READY) {
                    break;
                }
                if kind.key == general || crate::kinds::own(&kind.key).is_some() {
                    inventory.wanted.push(Choice {
                        kind: kind.key.clone(),
                        language,
                    });
                }
            }
        }
        drop(inventory);
        let (demo, db, store) = (self.clone(), db.clone(), store.clone());
        Ok(tokio::spawn(async move {
            let mut beat = tokio::time::interval(std::time::Duration::from_secs(
                crate::background::TICK_SECONDS,
            ));
            while !stopping.asked() {
                match demo.replenish(&db, &store).await {
                    Ok(true) => continue,
                    Ok(false) => (),
                    Err(err) => tracing::error!(error = %err, "demo preparation failed"),
                }
                // A whole beat from now, as the sleep this was.
                beat.reset();
                tokio::select! {
                    _ = demo.pool.refill.notified() => (),
                    go_on = crate::background::next_beat(&mut beat, &stopping) => {
                        if !go_on {
                            break;
                        }
                    }
                }
            }
            tracing::info!("the demo pool has stopped");
        }))
    }

    /// One build per turn. Never evict a live workspace for the pool.
    async fn replenish(&self, db: &Db, store: &Store) -> Result<bool> {
        let _builder = self.pool.building.lock().await;
        let day = db.clock().today("Europe/Istanbul").date;
        let mut inventory = self.pool.inventory.lock().await;
        if let Some(key) = inventory.obsolete(day) {
            drop(inventory);
            discard(db, store, &key).await?;
            return Ok(true);
        }
        let Some(choice) = inventory
            .wanted
            .iter()
            .find(|choice| !inventory.ready.iter().any(|r| &r.choice == *choice))
            .cloned()
        else {
            return Ok(false);
        };
        drop(inventory);
        let Some(key) = free_address(&tenant::sandboxes(db).await?, self.cap) else {
            return Ok(false);
        };
        if let Err(err) = build(db, store, &key, &choice).await {
            // A broken sample set should not starve every other sector.
            let mut inventory = self.pool.inventory.lock().await;
            if let Some(index) = inventory.wanted.iter().position(|item| item == &choice) {
                inventory.wanted.remove(index);
                inventory.wanted.push(choice);
            }
            return Err(err);
        }
        tracing::info!(
            tenant = key.as_str(),
            kind = choice.kind,
            language = choice.language,
            "demo sandbox ready"
        );
        self.pool
            .inventory
            .lock()
            .await
            .ready
            .push(Ready { key, choice, day });
        #[cfg(test)]
        self.pool.prepared.notify_one();
        Ok(true)
    }

    async fn acquire(&self, db: &Db, store: &Store, choice: &Choice) -> Result<TenantId> {
        let today = || db.clock().today("Europe/Istanbul").date;
        {
            let mut inventory = self.pool.inventory.lock().await;
            inventory.request(choice, self.cap);
            if let Some(key) = inventory.take(choice, today()) {
                return Ok(key);
            }
        }
        // The background worker could already be making this exact day.
        let _builder = self.pool.building.lock().await;
        if let Some(key) = self.pool.inventory.lock().await.take(choice, today()) {
            return Ok(key);
        }
        scheduled_sweep(Some(self), db, store).await?;
        let key = match free_address(&tenant::sandboxes(db).await?, self.cap) {
            Some(key) => key,
            None => {
                // An idle day of another kind must not cost a visitor a slot.
                let idle = self
                    .pool
                    .inventory
                    .lock()
                    .await
                    .ready
                    .pop()
                    .ok_or_else(|| AppError::too_many("demo.full"))?;
                discard(db, store, &idle.key).await?;
                idle.key
            }
        };
        build(db, store, &key, choice).await?;
        Ok(key)
    }

    pub(super) async fn checkout(
        &self,
        api: &Api,
        choice: Choice,
        modules: &[String],
    ) -> Result<Sandbox> {
        let key = self.acquire(&api.db, &api.files, &choice).await?;
        self.pool.refill.notify_one();
        self.forget_codes(key.as_str());
        let result = self.handoff(api, &key, modules).await;
        if result.is_err() {
            discard(&api.db, &api.files, &key).await?;
            self.pool.refill.notify_one();
        }
        result
    }

    async fn handoff(&self, api: &Api, key: &TenantId, modules: &[String]) -> Result<Sandbox> {
        let host = api
            .served
            .address_of(key)
            .ok_or_else(|| AppError::internal("demo.no_address"))?;
        let handle = api.db.tenant(key).await?;
        let user = identity::get_user(&handle, VISITOR).await?;
        let identity::Opened::Session(grant) =
            identity::sign_in_vouched_for(&handle, &user).await?
        else {
            return Err(AppError::internal("demo.second_step"));
        };
        if !modules.is_empty() {
            let ctx = xlarge_platform::context::Ctx::open(
                &api.db,
                &api.files,
                key.as_str(),
                &grant.token,
            )
            .await?;
            crate::workspace::add_to_demo(&ctx, modules).await?;
        }
        let now = api.db.clock().now();
        let expires_at = now + self.lifetimes.first;
        tenant::start_demo(&api.db, key, now, expires_at).await?;
        tracing::info!(tenant = key.as_str(), %expires_at, "a sandbox was opened");
        Ok(Sandbox {
            host,
            session: grant.token,
            expires_at,
        })
    }
}

#[cfg(test)]
impl Demo {
    pub(crate) async fn wait_ready(&self, kind: &str, language: &str) -> TenantId {
        tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, async {
            loop {
                if let Some(slot) = self
                    .pool
                    .inventory
                    .lock()
                    .await
                    .ready
                    .iter()
                    .find(|slot| slot.choice.kind == kind && slot.choice.language == language)
                {
                    return slot.key.clone();
                }
                self.pool.prepared.notified().await;
            }
        })
        .await
        .expect("the producer prepared a workspace")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pool_keeps_recent_choices_and_hands_each_day_out_once() {
        let mut pool = Inventory::default();
        let tr = Choice {
            kind: FRONT_DOOR.into(),
            language: "tr",
        };
        let en = Choice {
            language: "en",
            ..tr.clone()
        };
        let other = Choice {
            kind: "cafe".into(),
            language: "tr",
        };
        let day = chrono::Utc::now().date_naive();
        let key = TenantId::parse("demo_1").expect("a key");
        pool.ready.push(Ready {
            choice: tr.clone(),
            key: key.clone(),
            day,
        });
        for choice in [&tr, &en, &tr, &other] {
            pool.request(choice, 2);
        }
        assert_eq!(pool.wanted, [other.clone(), tr.clone()]);
        assert_eq!(pool.take(&en, day), None);
        assert_eq!(pool.take(&other, day), None);
        assert_eq!(pool.take(&tr, day + chrono::Days::new(1)), None);
        assert_eq!(pool.take(&tr, day), Some(key));
        assert_eq!(pool.take(&tr, day), None);
    }

    /// Once the server is stopping, the pool builds no next sandbox, and its
    /// loop ends rather than waiting for its next beat (#32).
    #[tokio::test]
    async fn the_pool_builds_no_new_sandbox_once_the_server_is_stopping() {
        let db = Db::in_memory().await.expect("database");
        tenant::migrate(&db).await.expect("platform");
        let files = Store::in_memory();
        let ends = std::time::Duration::from_secs(10);

        // Asked before the pool starts: nothing is built, and the loop ends.
        let (stop, stopping) = crate::serve::stopping();
        stop.send(true).expect("the loop listens");
        let pool = Demo::new(2)
            .start_pool(&db, &files, stopping)
            .await
            .expect("the pool starts");
        tokio::time::timeout(ends, pool)
            .await
            .expect("a stopping pool ends at once")
            .expect("the pool's task");
        assert!(
            tenant::list(&db).await.expect("the workspaces").is_empty(),
            "a stopping pool built a sandbox"
        );

        // Waiting for work, it ends once asked, not at its next beat.
        let (stop, stopping) = crate::serve::stopping();
        let idle = Demo::new(0)
            .start_pool(&db, &files, stopping)
            .await
            .expect("the pool starts");
        tokio::task::yield_now().await;
        stop.send(true).expect("the loop listens");
        tokio::time::timeout(ends, idle)
            .await
            .expect("a waiting pool ends once asked")
            .expect("the pool's task");
    }

    #[test]
    fn the_pricing_picker_expands_apps_without_losing_or_repeating_modules() {
        let mut ask = Starting {
            apps: Some("accounting,accounting".into()),
            modules: Some("bank, project".into()),
            ..Starting::default()
        };
        assert_eq!(
            ask.selection().expect("a selection"),
            ["accounting", "bank", "project"]
        );
        ask.apps = Some("unknown".into());
        assert!(ask.selection().is_err());
    }
}
