//! TURN orders local work. The lease orders processes, including when two
//! see no index yet. Its three-part key can never stand for a completed
//! fingerprint. The database clock decides expiry. Only a live owner renews.

use super::{Handle, IndexStatement, Result, ended};
use crate::db::again_on_conflict;

pub(super) struct Lease<'a> {
    handle: &'a Handle,
    index: &'a IndexStatement,
    wanted: &'a str,
    owner: String,
}

impl<'a> Lease<'a> {
    pub(super) fn new(handle: &'a Handle, index: &'a IndexStatement, wanted: &'a str) -> Self {
        Self {
            handle,
            index,
            wanted,
            owner: crate::ids::new_id(),
        }
    }

    /// Serialize even different definitions of the same named index.
    /// A waiter checks the finished fingerprint against its own file.
    pub(super) async fn claim(&self) -> Result<bool> {
        let sql = "LET $key = type::record('_index_fingerprint', ['building', $table, $name]);
             IF !schema::table::exists($table) OR !schema::table::exists('_index_fingerprint') {
                 RETURN 'gone';
             } ELSE IF $key.expires > time::now() AND $key.expires <= time::now() + 30s {
                 RETURN 'busy';
             } ELSE {
                 UPSERT $key SET owner = $owner, fingerprint = $wanted, expires = time::now() + 30s;
                 RETURN 'claimed';
             };";
        let claim: Option<String> = again_on_conflict(|| async {
            let mut response = self
                .handle
                .conn()
                .query(sql)
                .bind(("table", self.index.table.clone()))
                .bind(("name", self.index.name.clone()))
                .bind(("owner", self.owner.clone()))
                .bind(("wanted", self.wanted.to_owned()))
                .await?
                .check()?;
            Ok(response.take(1)?)
        })
        .await?;
        match claim.as_deref() {
            Some("claimed") => Ok(true),
            Some("busy") => Ok(false),
            _ => Err(ended()),
        }
    }

    pub(super) async fn keep_alive(&self) -> Result<()> {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            self.renew().await?;
        }
    }

    pub(super) async fn renew(&self) -> Result<()> {
        self.update(true, None).await
    }

    /// Publish and release in one statement. A replaced owner or a watch
    /// outliving its table cannot stamp another build as ready.
    pub(super) async fn release(&self, shown: Option<&str>) -> Result<()> {
        self.update(false, shown).await
    }

    async fn update(&self, renew: bool, shown: Option<&str>) -> Result<()> {
        let sql = "LET $key = type::record('_index_fingerprint', ['building', $table, $name]);
             IF $key.owner != $owner OR !schema::table::exists($table) {
                 RETURN false;
             } ELSE IF $renew {
                 UPDATE $key SET expires = time::now() + 30s;
                 RETURN true;
             } ELSE {
                 IF $shown != NONE {
                     UPSERT type::record('_index_fingerprint', [$table, $name])
                        SET fingerprint = $wanted, shown = $shown;
                 };
                 DELETE $key;
                 RETURN true;
             };";
        let owned: Option<bool> = again_on_conflict(|| async {
            let mut response = self
                .handle
                .conn()
                .query(sql)
                .bind(("table", self.index.table.clone()))
                .bind(("name", self.index.name.clone()))
                .bind(("owner", self.owner.clone()))
                .bind(("wanted", self.wanted.to_owned()))
                .bind(("renew", renew))
                .bind(("shown", shown.map(str::to_owned)))
                .await?
                .check()?;
            Ok(response.take(1)?)
        })
        .await?;
        if owned != Some(true) {
            return Err(ended());
        }
        Ok(())
    }
}
