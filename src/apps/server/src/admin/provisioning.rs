use super::*;

/// Bring one workspace's database up to what this build expects: the
/// platform's own tables first, then each module this workspace has been
/// given (spec 154; the door's, since spec 080, with this build's modules).
pub(crate) async fn bring_up_to_date(handle: &xlarge_platform::db::Handle) -> Result<usize> {
    xlarge_door::restore::bring_up_to_date(&modules::XlargeProduct, handle).await
}

/// Remove what the workspace carries and this build does not define (the
/// door's, with this build's modules).
#[cfg(test)]
pub(crate) async fn remove_what_this_build_does_not_define(
    handle: &xlarge_platform::db::Handle,
    moment: xlarge_door::restore::Moment,
) -> Result<usize> {
    xlarge_door::restore::remove_what_this_build_does_not_define(
        &modules::XlargeProduct,
        handle,
        moment,
    )
    .await
}

/// The events, functions and parameters this build defines in a workspace.
#[cfg(test)]
pub(crate) fn defined_by_this_build() -> std::collections::BTreeSet<(&'static str, String)> {
    xlarge_door::restore::defined_by_this_build(&modules::XlargeProduct)
}

/// A module is granted only once everything it depends on is.
///
/// `depends_on` is derived from what a module actually reaches (contract rule
/// 10), so a module granted without its dependencies is a module whose screens
/// open onto another module's action that refuses them: stock's issue screen
/// picks from `products.list`, and a workspace without products would draw an
/// empty picker and call it the data.
pub(crate) async fn dependencies_are_granted(db: &Db, tenant: &str, module: &str) -> Result<()> {
    let Some(manifest) = modules::manifests()?.into_iter().find(|m| m.key == module) else {
        return Ok(());
    };
    let live = entitlement::live(db, tenant).await?;
    for needed in &manifest.depends_on {
        // One this server holds back is nobody's missing dependency.
        if !live.contains(needed) && !entitlement::is_held_back(needed) {
            return Err(AppError::new("entitlement.needs_dependency")
                .with("module", module)
                .with("needs", needed));
        }
    }
    Ok(())
}

/// A module is revoked only while nothing granted depends on it — the other
/// half of the rule above, or revoking products would leave stock granted and
/// broken.
pub(crate) async fn nothing_granted_needs(db: &Db, tenant: &str, module: &str) -> Result<()> {
    let live = entitlement::live(db, tenant).await?;
    for dependent in workspace::dependents(&modules::manifests()?, module) {
        if live.contains(&dependent) {
            return Err(AppError::new("entitlement.needed_by")
                .with("module", module)
                .with("by", dependent));
        }
    }
    Ok(())
}

/// Register a tenant, give it a database and bring the modules it is given
/// up to date (spec 154). This is the one path a tenant comes into existence
/// by, and it is safe to run twice: the previous system had no such path at
/// all.
///
/// A workspace of no particular kind: what the tests that are not about a
/// laboratory start from. The commands always say which kind, if any.
#[cfg(test)]
pub(crate) async fn provision(db: &Db, input: NewTenant) -> Result<(Tenant, usize)> {
    provision_as(db, input, None, None).await
}

/// `provision`, for a kind of business (spec 004, spec 081): the kind's
/// modules and what they depend on are given, and what it starts with is
/// sown — only the laboratory sows anything.
pub(crate) async fn provision_as(
    db: &Db,
    input: NewTenant,
    vertical: Option<&str>,
    country: Option<&str>,
) -> Result<(Tenant, usize)> {
    provision_with_plan(db, input, vertical, country, xlarge_platform::plan::on()).await
}

pub async fn provision_with_plan(
    db: &Db,
    input: NewTenant,
    vertical: Option<&str>,
    country: Option<&str>,
    plans: bool,
) -> Result<(Tenant, usize)> {
    if let Some(key) = vertical
        && !workspace::kinds()?.iter().any(|known| known.key == key)
    {
        return Err(crate::kinds::no_such(key));
    }
    // Refused before the workspace exists. `tr` is the only package.
    let package = accepted_package(country)?;
    // The currency a workspace keeps its books in is one ISO 4217 has, checked
    // against the list this build's `currency` module carries (spec 013). The
    // platform checks three letters and nothing more, on purpose: the list is
    // a module's to keep current.
    if let Some(code) = input.base_currency.as_deref()
        && xlarge_module_currency::iso::find(code).is_none()
    {
        return Err(AppError::new("currency.unknown")
            .with("currency", code)
            .on_field("base_currency"));
    }
    let record = tenant::create(db, input).await?;
    // The server's own hand: defining what a module's schema defines —
    // a sequence, among other things — is not a workspace user's to do.
    let handle = db.tenant_as_server(&record.id()?).await?;
    // The platform's own tables come first: a tenant with modules and no way
    // to sign in is a tenant nobody can use.
    let applied = bring_up_to_date(&handle).await?;
    // Chosen before the grants, so the package loads and the old seeds do
    // not assume Turkiye on their own (spec 186).
    let record = choose_before_the_grants(db, &handle, &record.key, package.as_deref()).await?;

    // Plans (spec 145): a new workspace is the free plan and the core, and
    // its kind is remembered without the modules the kind would have added.
    // A server with no plan grants the community modules, as before.
    if plans {
        workspace::begin_on_free(db, &handle, &record.key, vertical).await?;
    } else {
        grant_community(db, &handle, &record.key, vertical).await?;
    }
    Ok((record, applied))
}

/// A sign-up on a server with plans (spec 145): the tenant starts in `trial`,
/// and the apps the visitor chose are what the trial turns on first. The
/// kind is remembered. An operator's `tenant create` does not come here.
pub async fn provision_trial(
    db: &Db,
    mut input: NewTenant,
    vertical: Option<&str>,
    country: Option<&str>,
    apps: &[String],
    language: &str,
) -> Result<(Tenant, usize)> {
    if let Some(key) = vertical
        && !workspace::kinds()?.iter().any(|known| known.key == key)
    {
        return Err(crate::kinds::no_such(key));
    }
    let package = accepted_package(country)?;
    if let Some(code) = input.base_currency.as_deref()
        && xlarge_module_currency::iso::find(code).is_none()
    {
        return Err(AppError::new("currency.unknown")
            .with("currency", code)
            .on_field("base_currency"));
    }
    input.state = Some(State::Trial);
    let record = tenant::create(db, input).await?;
    let handle = db.tenant_as_server(&record.id()?).await?;
    let applied = bring_up_to_date(&handle).await?;
    let record = choose_before_the_grants(db, &handle, &record.key, package.as_deref()).await?;
    workspace::begin_on_trial(db, &handle, &record.key, vertical, apps, language).await?;
    Ok((record, applied))
}

/// `tr` after trimming, or nothing when the opener left the country out.
/// Anything else is `country.unknown` and no workspace is made.
fn accepted_package(country: Option<&str>) -> Result<Option<String>> {
    country.map(xlarge_platform::country::accept).transpose()
}

/// Write the package on the workspace and on the registry, before the
/// module seeds run. An empty choice leaves both as they are. A registry
/// write that still refuses removes a choice this call has just written.
async fn choose_before_the_grants(
    db: &Db,
    handle: &xlarge_platform::db::Handle,
    key: &str,
    package: Option<&str>,
) -> Result<Tenant> {
    let Some(package) = package else {
        return tenant::get(db, key).await;
    };
    xlarge_platform::country::commit_choice(db, handle, key, package).await?;
    tenant::get(db, key).await
}

/// Load the country package when this grant is one of the three the
/// package fills, and a country is already chosen. The package skips a
/// module whose schema is absent, and a second load adds nothing.
///
/// The call lives here so `modules.rs` still names each module once.
pub(crate) async fn load_country_package_after_grant(
    handle: &xlarge_platform::db::Handle,
    key: &str,
) -> Result<()> {
    if !matches!(key, "accounting" | "tax" | "invoice") {
        return Ok(());
    }
    if xlarge_platform::country::chosen(handle).await?.is_none() {
        return Ok(());
    }
    xlarge_module_country::seed(handle).await?;
    Ok(())
}

/// Mark an existing workspace as Turkiye and, when that mark writes the
/// choice, load the package in the same pass. The mark stays in the
/// platform. It still does not rename a book (spec 186).
pub(crate) async fn mark_existing_and_load(
    db: &Db,
    handle: &xlarge_platform::db::Handle,
    key: &str,
) -> Result<bool> {
    let marked = xlarge_platform::country::mark_existing(db, handle, key).await?;
    if marked {
        xlarge_module_country::seed(handle).await?;
    }
    Ok(marked)
}

/// Grant what a workspace's kind wants, or every community module but the
/// verticals' own where it is no kind, and name the enterprise modules that were
/// not granted (`workspace::grant_kinds`, spec 081).
///
/// An installed kind can also grant modules outside the community edition.
///
/// **The handle is passed in rather than opened here**, because provisioning is
/// not a request. This used to call `tenant_handle`, which goes through
/// `context::door` and refuses any state that is not trial or active — so
/// `tenant create --state prospect` applied all nine schemas and then died with
/// `tenant.not_served`: no entitlement row, no `tenant.create` entry in the
/// chain, no owner invited, and nothing that would ever run this again. The
/// operator followed the refusal's own advice, set the state to active, invited
/// an owner, and every module screen answered `entitlement.not_enabled`.
pub(crate) async fn grant_community(
    db: &Db,
    handle: &xlarge_platform::db::Handle,
    tenant: &str,
    vertical: Option<&str>,
) -> Result<Vec<String>> {
    workspace::grant_kinds(db, handle, tenant, vertical).await
}
