use super::*;

/// The sown stages, each once: what the module's seed writes.
pub async fn sow(handle: &Handle) -> Result<usize> {
    let company = company::write_company(handle, None)?;
    let mut sown = 0;
    for (key, kind, position) in SOWN {
        let id = stage_id(&company, key);
        let made: Vec<String> = handle
            .company_read()
            .conn()
            .query(
                "IF !record::exists(type::record('recruitment_stage', $key)) {
                     CREATE type::record('recruitment_stage', $key)
                         SET company = type::record('company', $company),
                             kind = $kind, position = $position RETURN VALUE record::id(id);
                 };",
            )
            .bind(("key", id))
            .bind(("company", company.clone()))
            .bind(("kind", kind.to_string()))
            .bind(("position", position))
            .await
            .map_err(AppError::from)?
            .take(0)
            .unwrap_or_default();
        sown += made.len();
    }
    Ok(sown)
}

pub async fn stages(handle: &Handle) -> Result<Vec<Stage>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {STAGE_FIELDS} FROM recruitment_stage WHERE {READ_IN} ORDER BY position, id"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Stage> = found.take(0).map_err(AppError::from)?;
    for row in &mut rows {
        row.label = label(&row.id, row.name.as_deref());
    }
    Ok(rows)
}

/// The first open stage an applicant starts in.
pub(crate) async fn first_open_stage(handle: &Handle, company_id: &str) -> Result<String> {
    open_stages_in(handle, company_id)
        .await?
        .into_iter()
        .next()
        .map(|stage| stage.id)
        .ok_or_else(|| AppError::new("recruitment.no_open_stage"))
}

async fn open_stages(handle: &Handle) -> Result<Vec<Stage>> {
    Ok(stages(handle)
        .await?
        .into_iter()
        .filter(|stage| stage.kind == "open" && !stage.archived)
        .collect())
}

pub(super) async fn open_stages_in(handle: &Handle, company_id: &str) -> Result<Vec<Stage>> {
    company::write_company(handle, Some(company_id))?;
    Ok(open_stages(handle)
        .await?
        .into_iter()
        .filter(|stage| stage.company == company_id)
        .collect())
}

/// An open stage of the owner's, after the last one.
pub async fn add_stage(ctx: &Ctx, input: NewStage) -> Result<Vec<Stage>> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("recruitment.admin_only"));
    }
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(AppError::new("recruitment.say_the_stage").on_field("name"));
    }
    let last = open_stages(ctx.handle())
        .await?
        .iter()
        .map(|stage| stage.position)
        .max()
        .unwrap_or(0);
    let company_id = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .guarded(
            "CREATE type::record('recruitment_stage', $key)
                 SET company = type::record('company', $company),
                     kind = 'open', name = $name, position = $position;",
        )
        .bind("company", company_id)
        .bind("key", xlarge_platform::ids::new_id().to_lowercase())
        .bind("name", name)
        .bind("position", (last + 10).min(899))
        .run()
        .await?;
    stages(ctx.handle()).await
}

/// A stage renamed or moved, at the version read; an open one stays among the
/// open ones.
pub async fn update_stage(ctx: &Ctx, change: StageChange) -> Result<Vec<Stage>> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("recruitment.admin_only"));
    }
    let name = tidy(change.name);
    if name
        .as_deref()
        .is_some_and(|name| name.chars().count() > 60)
    {
        return Err(AppError::new("recruitment.say_the_stage").on_field("name"));
    }
    if change
        .position
        .is_some_and(|position| !(1..=899).contains(&position))
    {
        return Err(AppError::new("recruitment.bad_position").on_field("position"));
    }
    let version = match change.version {
        Some(version) => version,
        None => stages(ctx.handle())
            .await?
            .into_iter()
            .find(|stage| stage.id == change.id.trim())
            .map(|stage| stage.version)
            .ok_or_else(|| AppError::not_found("recruitment.no_such_stage").on_field("id"))?,
    };
    let company_id = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('recruitment_stage', $id)
                 SET name = $name ?? name,
                     position = IF kind = 'open' AND ($position ?? NONE) != NONE
                         THEN $position ELSE position END,
                     version = version + 1
                 WHERE version = $version AND company = type::record('company', $company)
                 RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("company", company_id)
        .bind("id", change.id.trim())
        .bind("version", version)
        .bind("name", name)
        .bind("position", change.position)
        .run()
        .await?;
    stages(ctx.handle()).await
}

/// An open stage put away or brought back; hired and rejected stay.
pub async fn archive_stage(ctx: &Ctx, at: At, archived: bool) -> Result<Vec<Stage>> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("recruitment.admin_only"));
    }
    let company_id = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .guarded(format!(
            "LET $done = (UPDATE type::record('recruitment_stage', $id)
                 SET archived = $archived, version = version + 1
                 WHERE version = $version AND kind = 'open'
                   AND company = type::record('company', $company) RETURN VALUE id);
             IF array::len($done) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("company", company_id)
        .bind("id", at.id.trim())
        .bind("version", at.version)
        .bind("archived", archived)
        .run()
        .await?;
    stages(ctx.handle()).await
}
