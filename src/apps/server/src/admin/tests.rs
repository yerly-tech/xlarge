use super::auditing::{audit_head, audit_line};
use super::backups::check_name;
use super::tenants::parse_lifetime;
use super::*;

#[cfg(test)]
mod lifetimes {
    #[test]
    fn a_lifetime_is_hours_or_days_and_nothing_else() {
        assert_eq!(
            super::parse_lifetime("24h"),
            Ok(chrono::Duration::hours(24))
        );
        assert_eq!(super::parse_lifetime(" 7d "), Ok(chrono::Duration::days(7)));
        for wrong in ["", "h", "0h", "-3d", "24", "24m", "24µ", "µ"] {
            assert!(super::parse_lifetime(wrong).is_err(), "{wrong}");
        }
    }
}

#[cfg(test)]
mod checks {
    use super::*;
    use xlarge_platform::db::Handle;

    async fn empty_chain() -> Result<Handle> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        identity::migrate(&handle).await?;
        Ok(handle)
    }

    async fn append(handle: &Handle) -> Result<audit::Entry> {
        note_in_the_chain_by_the_machine(handle, "acme", "test.write", serde_json::json!({}))
            .await?;
        Ok(audit::head(handle).await?.expect("just appended"))
    }

    #[tokio::test]
    async fn audit_line_names_the_newest_entry() -> Result<()> {
        let handle = empty_chain().await?;
        append(&handle).await?;
        let last = append(&handle).await?;
        assert_eq!(
            audit_line(&handle).await?,
            format!(
                "the chain is whole: 2 entries, head #{} {}",
                last.seq, last.hash
            )
        );
        Ok(())
    }

    #[tokio::test]
    async fn audit_line_rejects_a_head_that_moved_after_verification() -> Result<()> {
        let handle = empty_chain().await?;
        let first = append(&handle).await?;
        let second = append(&handle).await?;
        for (entries, head) in [(0, Some(first)), (1, Some(second)), (1, None)] {
            let error = audit_head(entries, head).expect_err("the two reads disagree");
            assert_eq!(error.code, "db.conflict");
        }
        Ok(())
    }

    #[tokio::test]
    async fn audit_line_changes_when_the_end_is_cut_off() -> Result<()> {
        let handle = empty_chain().await?;
        let first = append(&handle).await?;
        let last = append(&handle).await?;
        let before = audit_line(&handle).await?;
        handle
            .conn()
            .query(
                "REMOVE EVENT audit_is_append_only ON TABLE audit; DELETE audit WHERE seq = $seq",
            )
            .bind(("seq", last.seq))
            .await?
            .check()?;
        let after = audit_line(&handle).await?;
        assert!(before.ends_with(&format!("head #{} {}", last.seq, last.hash)));
        assert!(after.ends_with(&format!("head #{} {}", first.seq, first.hash)));

        // The saved head can be replaced even when the chain grows past it.
        let lookup = "SELECT VALUE hash FROM audit WHERE seq = 2;";
        let missing: Vec<String> = handle.conn().query(lookup).await?.take(0)?;
        assert!(missing.is_empty());
        note_in_the_chain_by_the_machine(
            &handle,
            "acme",
            "test.replacement",
            serde_json::json!({}),
        )
        .await?;
        let newest = append(&handle).await?;
        assert_eq!(newest.seq, 3);
        assert!(audit_line(&handle).await?.ends_with(&newest.hash));
        let hashes: Vec<String> = handle.conn().query(lookup).await?.take(0)?;
        assert_eq!(hashes.len(), 1);
        assert_ne!(hashes[0], last.hash);
        Ok(())
    }

    #[tokio::test]
    async fn audit_line_for_an_empty_chain() -> Result<()> {
        let handle = empty_chain().await?;
        assert_eq!(
            audit_line(&handle).await?,
            "the chain is whole: 0 entries, no head"
        );
        Ok(())
    }

    #[test]
    fn a_check_name_has_the_second_and_a_random_tail() {
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-04T10:11:12Z")
            .expect("a moment")
            .with_timezone(&chrono::Utc);
        let first = check_name(at);
        let second = check_name(at);
        assert!(first.starts_with("check_20261204101112_"), "{first}");
        assert_ne!(first, second);
        assert!(first.len() <= 40, "{first}");
        assert!(xlarge_platform::db::TenantId::parse(first).is_ok());
    }
}
