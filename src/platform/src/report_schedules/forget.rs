use super::*;

/// The files of runs past their seven days removed, and runs past their year
/// (the job `reports.forget`). A file still waiting in the outbox stays until
/// its mail has gone or been given up. Says how many files went.
pub async fn forget(ctx: &Ctx) -> Result<usize> {
    #[derive(Debug, Deserialize, SurrealValue)]
    struct Old {
        id: String,
        files: Vec<String>,
    }
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, files FROM report_run
             WHERE array::len(files) > 0 AND at < time::now() - {KEPT_DAYS}d
               AND {{ LET $run = $this.id;
                   LET $about = 'report_run:' + record::id($run);
                   count(SELECT id FROM mail WHERE about = $about
                       AND state IN ['waiting', 'sending', 'draft']) = 0 }}
             ORDER BY id LIMIT 200"
        ))
        .await
        .map_err(AppError::from)?;
    let old: Vec<Old> = found.take(0).map_err(AppError::from)?;
    let mut removed = 0;
    for run in old {
        for file in &run.files {
            match crate::files::remove(ctx.handle(), ctx.files(), file).await {
                Ok(()) => removed += 1,
                Err(err) if err.status == 404 => {}
                Err(err) => return Err(err),
            }
        }
        ctx.handle()
            .guarded("UPDATE type::record('report_run', $id) SET files = [];")
            .bind("id", run.id.as_str())
            .run()
            .await?;
    }
    ctx.handle()
        .guarded(format!(
            "DELETE report_run WHERE at < time::now() - {RUNS_KEPT_DAYS}d
                 OR record::exists(schedule) = false;"
        ))
        .run()
        .await?;
    Ok(removed)
}

/// Whether a kept file is one a run of a schedule keeps and its link may
/// open: a link names the file, and opens only that.
pub async fn is_a_run_s_file(handle: &Handle, file: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM report_run WHERE $file IN files ORDER BY id LIMIT 1",
        )
        .bind(("file", file.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}
