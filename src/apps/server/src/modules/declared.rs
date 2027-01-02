//! What the modules of this build declare: their manifests, help, schemas, and
//! the personal, reportable and similar catalogs read from them.

/// The part of `modules_in_this_build!` that reads the declarations.
macro_rules! declared_in_this_build {
    ($($module:ident),* $(,)?) => {
        pub fn manifests() -> Result<Vec<ModuleManifest>> {
            let mut all = vec![$($module::manifest()?),*];
            for extra in crate::extras::all() {
                all.push(extra.manifest()?);
            }
            Ok(all)
        }

        /// Every help article this build ships (spec 036): the platform's,
        /// then each module's, from the `help/` folder beside its screens.
        pub fn help() -> Vec<&'static str> {
            let mut all: Vec<&'static str> = Vec::new();
            all.extend(xlarge_platform::HELP.iter().copied());
            all.extend(WORKSPACE_HELP.iter().copied());
            $(all.extend($module::HELP.iter().copied());)*
            for extra in crate::extras::all() {
                all.extend(extra.help().iter().copied());
            }
            all
        }

        /// Every schema and extension file this build applies to a workspace,
        /// as the binary carries them.
        pub fn schema_texts() -> Vec<&'static str> {
            let mut all = vec![$($module::SCHEMA, $module::EXTENDS),*];
            all.push(xlarge_module_accounting::BACKFILL_INDEXES);
            all.push(xlarge_platform::books::WAIT_NOTICES.as_str());
            for extra in crate::extras::all() {
                all.push(extra.schema());
                all.push(extra.extends());
            }
            all
        }

        /// Each module's key, build schema version and own schema file, so
        /// boot can leave a newer module's tables alone.
        pub fn module_schemas() -> Result<Vec<(String, u32, &'static str)>> {
            let mut all = vec![$({
                let manifest = $module::manifest()?;
                (manifest.key, manifest.schema_version, $module::SCHEMA)
            }),*];
            for extra in crate::extras::all() {
                let manifest = extra.manifest()?;
                all.push((manifest.key, manifest.schema_version, extra.schema()));
            }
            Ok(all)
        }

        /// Every person this build holds (spec 030): the platform's and each
        /// module's `[[personal]]`, read against the schema each applies, with
        /// every way one is wrong.
        pub fn read_personal(
        ) -> std::result::Result<xlarge_platform::erasure::Catalog, Vec<String>> {
            use xlarge_platform::erasure::{Catalog, Source};
            let parsed = |found: Result<ModuleManifest>| {
                found.map_err(|err| vec![format!("a manifest does not parse: {err:?}")])
            };
            let platform = parsed(xlarge_platform::manifest())?;
            let modules = vec![$(
                (parsed($module::manifest())?, [$module::SCHEMA, $module::EXTENDS])
            ),*];
            let extra_manifests: Vec<ModuleManifest> = crate::extras::all()
                .iter()
                .map(|extra| parsed(extra.manifest()))
                .collect::<std::result::Result<_, _>>()?;
            let mut sources = vec![Source {
                manifest: &platform,
                schema: vec![xlarge_platform::identity::SCHEMA],
            }];
            sources.extend(modules.iter().map(|(manifest, schema)| Source {
                manifest,
                schema: schema.to_vec(),
            }));
            for (manifest, extra) in extra_manifests.iter().zip(crate::extras::all()) {
                sources.push(Source {
                    manifest,
                    schema: vec![extra.schema(), extra.extends()],
                });
            }
            Catalog::read(&sources)
        }

        /// `read_personal`, once for the life of the process.
        ///
        /// A declaration the schema does not bear out is refused before a
        /// build ships, by `every_personal_declaration_holds`; here it stops
        /// whatever asked, with the reasons in the log.
        pub fn personal() -> Result<&'static xlarge_platform::erasure::Catalog> {
            static CATALOG: std::sync::OnceLock<
                std::result::Result<xlarge_platform::erasure::Catalog, Vec<String>>,
            > = std::sync::OnceLock::new();
            CATALOG.get_or_init(read_personal).as_ref().map_err(|wrong| {
                for line in wrong {
                    tracing::error!(wrong = %line, "a personal declaration does not hold");
                }
                AppError::internal("erasure.declarations_do_not_hold")
            })
        }

        /// Every source a report may read (spec 148, part D): each module's
        /// `[[reportable]]`, read against the schema it applies, with every
        /// unknown table, field or kind said at once.
        pub fn read_reportable(
        ) -> std::result::Result<xlarge_platform::reportable::Catalog, Vec<String>> {
            use xlarge_platform::reportable::{Catalog, SourceSchema};
            let parsed = |found: Result<ModuleManifest>| {
                found.map_err(|err| vec![format!("a manifest does not parse: {err:?}")])
            };
            let modules = vec![$(
                (parsed($module::manifest())?, [$module::SCHEMA, $module::EXTENDS])
            ),*];
            let extra_manifests: Vec<ModuleManifest> = crate::extras::all()
                .iter()
                .map(|extra| parsed(extra.manifest()))
                .collect::<std::result::Result<_, _>>()?;
            let mut sources: Vec<SourceSchema> = modules
                .iter()
                .map(|(manifest, schema)| SourceSchema {
                    manifest,
                    schema: schema.to_vec(),
                })
                .collect();
            for (manifest, extra) in extra_manifests.iter().zip(crate::extras::all()) {
                sources.push(SourceSchema {
                    manifest,
                    schema: vec![extra.schema(), extra.extends()],
                });
            }
            Catalog::read(&sources)
        }

        /// `read_reportable`, once for the life of the process.
        pub fn reportable() -> Result<&'static xlarge_platform::reportable::Catalog> {
            static CATALOG: std::sync::OnceLock<
                std::result::Result<xlarge_platform::reportable::Catalog, Vec<String>>,
            > = std::sync::OnceLock::new();
            CATALOG.get_or_init(read_reportable).as_ref().map_err(|wrong| {
                for line in wrong {
                    tracing::error!(wrong = %line, "a reportable declaration does not hold");
                }
                AppError::internal("report.declarations_do_not_hold")
            })
        }

        /// Every similar source a person may compare (spec 148, part E): each
        /// module's `[[similar]]`, read against the schema it applies.
        pub fn read_similar(
        ) -> std::result::Result<xlarge_platform::similar::Catalog, Vec<String>> {
            use xlarge_platform::similar::{Catalog, SourceSchema};
            let parsed = |found: Result<ModuleManifest>| {
                found.map_err(|err| vec![format!("a manifest does not parse: {err:?}")])
            };
            let modules = vec![$(
                (parsed($module::manifest())?, [$module::SCHEMA, $module::EXTENDS])
            ),*];
            let extra_manifests: Vec<ModuleManifest> = crate::extras::all()
                .iter()
                .map(|extra| parsed(extra.manifest()))
                .collect::<std::result::Result<_, _>>()?;
            let mut sources: Vec<SourceSchema> = modules
                .iter()
                .map(|(manifest, schema)| SourceSchema {
                    manifest,
                    schema: schema.to_vec(),
                })
                .collect();
            for (manifest, extra) in extra_manifests.iter().zip(crate::extras::all()) {
                sources.push(SourceSchema {
                    manifest,
                    schema: vec![extra.schema(), extra.extends()],
                });
            }
            Catalog::read(&sources)
        }

        /// `read_similar`, once for the life of the process.
        pub fn similar() -> Result<&'static xlarge_platform::similar::Catalog> {
            static CATALOG: std::sync::OnceLock<
                std::result::Result<xlarge_platform::similar::Catalog, Vec<String>>,
            > = std::sync::OnceLock::new();
            CATALOG.get_or_init(read_similar).as_ref().map_err(|wrong| {
                for line in wrong {
                    tracing::error!(wrong = %line, "a similar declaration does not hold");
                }
                AppError::internal("similar.declarations_do_not_hold")
            })
        }
    };
}
pub(super) use declared_in_this_build;
