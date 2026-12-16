//! Move stored rows and permission grants from the names earlier builds used.

use crate::db::Handle;
use crate::error::{AppError, Result};
use serde_json::Value;

async fn tables_in(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?;
    let info: Option<Value> = response.take(0).map_err(AppError::from)?;
    Ok(info
        .as_ref()
        .and_then(|db| db["tables"].as_object())
        .map(|tables| tables.keys().cloned().collect())
        .unwrap_or_default())
}

async fn earlier_prefix(
    handle: &Handle,
    tables: &[String],
    new_key: &str,
) -> Result<Option<String>> {
    for table in tables {
        if let Some(prefix) = table.strip_suffix("_preview")
            && prefix != new_key
            && tables.iter().any(|name| name == &format!("{prefix}_link"))
        {
            return Ok(Some(prefix.to_string()));
        }
    }
    if tables.iter().any(|name| name == "app_user") {
        let mut response = handle
            .conn()
            .query("SELECT added FROM app_user WHERE added != NONE")
            .await
            .map_err(AppError::from)?;
        let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
        for row in rows {
            if let Some(entries) = row["added"].as_array() {
                for entry in entries {
                    if let Some(prefix) = entry
                        .as_str()
                        .and_then(|permission| permission.strip_suffix(".load"))
                        && prefix != new_key
                    {
                        return Ok(Some(prefix.to_string()));
                    }
                }
            }
        }
    }
    Ok(None)
}

async fn move_rows(handle: &Handle, old: &str, new: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE id FROM type::table($table) LIMIT 1")
        .bind(("table", old.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Value> = response.take(0).map_err(AppError::from)?;
    if found.is_empty() {
        return Ok(false);
    }
    handle
        .conn()
        .query(
            "LET $rows = (SELECT * FROM type::table($old));
             FOR $row IN $rows {
                 LET $id = record::id($row.id);
                 DELETE type::record($new, $id);
                 CREATE type::record($new, $id) CONTENT (SELECT * OMIT id FROM type::table($old) WHERE id = $row.id)[0];
             };
             DELETE type::table($old);",
        )
        .bind(("old", old.to_string()))
        .bind(("new", new.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(true)
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value.as_array().map(|list| {
        list.iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    })
}

async fn move_permissions(handle: &Handle, old: &str, new_key: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, added, modules FROM app_user WHERE added != NONE OR modules != NONE")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let old_permission = format!("{old}.load");
    let mut moved = false;
    for row in rows {
        let Some(id) = row.get("id").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        let added = strings(&row["added"]);
        let modules = strings(&row["modules"]);
        let new_added = added.as_ref().map(|list| {
            let mut next: Vec<String> = list
                .iter()
                .map(|one| {
                    if one == &old_permission {
                        format!("{new_key}.load")
                    } else {
                        one.clone()
                    }
                })
                .collect();
            next.sort();
            next.dedup();
            next
        });
        let new_modules = modules.as_ref().map(|list| {
            let mut next: Vec<String> = list
                .iter()
                .map(|one| {
                    if one == old {
                        new_key.to_string()
                    } else {
                        one.clone()
                    }
                })
                .collect();
            next.sort();
            next.dedup();
            next
        });
        let added_changed = new_added != added;
        let modules_changed = new_modules != modules;
        if !added_changed && !modules_changed {
            continue;
        }
        let set_added = if added_changed { new_added } else { added };
        let set_modules = if modules_changed {
            new_modules
        } else {
            modules
        };
        handle
            .conn()
            .query("UPDATE type::record(\"app_user\", $id) SET added = $added, modules = $modules")
            .bind(("id", id))
            .bind(("added", set_added))
            .bind(("modules", set_modules))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        moved = true;
    }
    Ok(moved)
}

async fn move_seed_note(handle: &Handle, old: &str, new_key: &str) -> Result<()> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE id FROM type::record(\"_seeded\", $old)")
        .bind(("old", old.to_string()))
        .await
        .map_err(AppError::from)?;
    let earlier: Vec<Value> = response.take(0).map_err(AppError::from)?;
    if earlier.is_empty() {
        return Ok(());
    }
    let mut response = handle
        .conn()
        .query("SELECT * FROM type::record(\"_seeded\", $new)")
        .bind(("new", new_key.to_string()))
        .await
        .map_err(AppError::from)?;
    let present: Option<Value> = response.take(0).map_err(AppError::from)?;
    if present.is_none() {
        handle
            .conn()
            .query("CREATE type::record(\"_seeded\", $new) SET module = $new, rows = (SELECT VALUE rows FROM type::record(\"_seeded\", $old))[0], sown_at = (SELECT VALUE sown_at FROM type::record(\"_seeded\", $old))[0]")
            .bind(("old", old.to_string()))
            .bind(("new", new_key.to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    handle
        .conn()
        .query("DELETE type::record(\"_seeded\", $old)")
        .bind(("old", old.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

pub async fn move_earlier_names(handle: &Handle, new_key: &str) -> Result<bool> {
    let tables = tables_in(handle).await?;
    let Some(old) = earlier_prefix(handle, &tables, new_key).await? else {
        return Ok(false);
    };
    let mut moved = false;
    for suffix in ["_link", "_preview", "_screen", "_report"] {
        let earlier = format!("{old}{suffix}");
        if tables.iter().any(|table| table == &earlier) {
            let now = format!("{new_key}{suffix}");
            if move_rows(handle, &earlier, &now).await? {
                moved = true;
            }
        }
    }
    if tables.iter().any(|table| table == "app_user")
        && move_permissions(handle, &old, new_key).await?
    {
        moved = true;
    }
    if tables.iter().any(|table| table == "_schema_version") {
        let old_extends = format!("{old}__extends");
        handle
            .conn()
            .query("DELETE _schema_version WHERE module IN [$one, $two]")
            .bind(("one", old.clone()))
            .bind(("two", old_extends))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    if tables.iter().any(|table| table == "_seeded") {
        move_seed_note(handle, &old, new_key).await?;
    }
    Ok(moved)
}
