//! What the modules of this build need of each other, and whose each table is.
//!
//! The platform keeps the grants and knows no module: the list is the
//! binary's. So the product is asked for it, once, the way the platform asks it
//! how long a session lasts (`identity::sessions_last`). A process that serves
//! no product, a module's own tests among them, has said nothing, and there
//! every grant stands by itself.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use crate::error::Result;

/// One module of the build, as far as a grant has to know it.
#[derive(Debug, Clone)]
pub struct ModuleFact {
    pub key: String,
    /// The modules it cannot work without, as its manifest names them.
    pub depends_on: Vec<String>,
    /// The tables its own schema file defines.
    pub tables: Vec<String>,
}

#[derive(Debug, Default)]
struct Build {
    /// What each module names as its needs, of those the build offers.
    direct: BTreeMap<String, Vec<String>>,
    /// Everything each module needs, however many steps away.
    needs: BTreeMap<String, BTreeSet<String>>,
    owner: BTreeMap<String, String>,
}

static ASKED: OnceLock<fn() -> Result<Vec<ModuleFact>>> = OnceLock::new();
static BUILD: OnceLock<Build> = OnceLock::new();

/// Say how to ask the product for its modules. Read at the first question
/// rather than here, because a build may still be adding to its list at boot.
pub fn ask_the_build(modules: fn() -> Result<Vec<ModuleFact>>) {
    let _ = ASKED.set(modules);
}

/// The build's modules, or nothing where no product has said.
fn build() -> Result<Option<&'static Build>> {
    if let Some(build) = BUILD.get() {
        return Ok(Some(build));
    }
    let Some(ask) = ASKED.get() else {
        return Ok(None);
    };
    let read = Build::of(ask()?);
    Ok(Some(BUILD.get_or_init(|| read)))
}

impl Build {
    fn of(facts: Vec<ModuleFact>) -> Self {
        // A need this build does not offer cannot be granted by anybody: a
        // product that carries invoices for their tables alone offers none.
        let offered: BTreeSet<String> = facts.iter().map(|fact| fact.key.clone()).collect();
        let mut owner = BTreeMap::new();
        let mut direct: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for fact in facts {
            for table in fact.tables {
                owner.insert(table, fact.key.clone());
            }
            direct.insert(
                fact.key,
                fact.depends_on
                    .into_iter()
                    .filter(|need| offered.contains(need))
                    .collect(),
            );
        }
        let needs = direct
            .keys()
            .map(|module| (module.clone(), needed(&direct, module, &BTreeSet::new())))
            .collect();
        Self {
            direct,
            needs,
            owner,
        }
    }

    fn whole(&self, granted: &BTreeSet<String>, held: &BTreeSet<String>) -> BTreeSet<String> {
        granted
            .iter()
            .filter(|module| {
                self.needs.get(*module).is_none_or(|needs| {
                    needs.is_subset(granted)
                        || (!needs.is_disjoint(held)
                            && needed(&self.direct, module, held).is_subset(granted))
                })
            })
            .cloned()
            .collect()
    }
}

/// Everything `module` needs, however many steps away, but none of `held` and
/// nothing that only those need.
fn needed(
    direct: &BTreeMap<String, Vec<String>>,
    module: &str,
    held: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    let mut next = vec![module];
    while let Some(one) = next.pop() {
        for need in direct.get(one).into_iter().flatten() {
            if !held.contains(need) && all.insert(need.clone()) {
                next.push(need);
            }
        }
    }
    all
}

/// Of these modules, the ones whose every need is among them too. What this
/// server holds back is nobody's missing need.
pub(super) fn with_all_they_need(
    granted: BTreeSet<String>,
    held: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    Ok(match build()? {
        Some(build) => build.whole(&granted, held),
        None => granted,
    })
}

/// Which of `modules` owns one of `tables`, if any does.
pub(crate) fn owner_among(
    tables: &BTreeSet<String>,
    modules: &BTreeSet<String>,
) -> Result<Option<String>> {
    Ok(build()?.and_then(|build| {
        tables
            .iter()
            .filter_map(|table| build.owner.get(table))
            .find(|owner| modules.contains(*owner))
            .cloned()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(key: &str, depends_on: &[&str]) -> ModuleFact {
        ModuleFact {
            key: key.into(),
            depends_on: depends_on.iter().map(ToString::to_string).collect(),
            tables: vec![format!("{key}_row")],
        }
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_module_stands_only_with_all_it_needs_however_far_away() {
        let build = Build::of(vec![
            fact("ground", &[]),
            fact("middle", &["ground"]),
            fact("top", &["middle"]),
            fact("beside", &[]),
        ]);
        assert_eq!(
            build.whole(&set(&["ground", "middle", "top", "beside"]), &set(&[])),
            set(&["ground", "middle", "top", "beside"])
        );
        assert_eq!(
            build.whole(&set(&["middle", "top", "beside"]), &set(&[])),
            set(&["beside"]),
            "two steps away is still needed"
        );
        assert_eq!(
            build.whole(&set(&["ground", "top"]), &set(&[])),
            set(&["ground"])
        );
    }

    /// A need held back closes nothing, and neither does what only it needs. What
    /// is needed beside it still is.
    #[test]
    fn a_need_held_back_is_not_missing_nor_is_what_only_it_needs() {
        let build = Build::of(vec![
            fact("ground", &[]),
            fact("shelf", &[]),
            fact("till", &["ground", "shelf"]),
            fact("points", &["ground", "till"]),
        ]);
        let held = set(&["till"]);
        assert_eq!(
            build.whole(&set(&["ground", "points"]), &held),
            set(&["ground", "points"])
        );
        assert_eq!(
            build.whole(&set(&["shelf", "points"]), &held),
            set(&["shelf"])
        );
        assert_eq!(
            build.whole(&set(&["ground", "points"]), &set(&[])),
            set(&["ground"]),
            "the till is offered and this workspace has none"
        );
    }

    #[test]
    fn a_need_the_build_does_not_offer_and_a_module_it_does_not_know_close_nothing() {
        let build = Build::of(vec![fact("books", &["carried"])]);
        assert_eq!(
            build.whole(&set(&["books", "unknown"]), &set(&[])),
            set(&["books", "unknown"])
        );
    }

    #[test]
    fn two_modules_that_need_each_other_end_the_walk() {
        let build = Build::of(vec![fact("one", &["two"]), fact("two", &["one"])]);
        assert_eq!(
            build.whole(&set(&["one", "two"]), &set(&[])),
            set(&["one", "two"])
        );
        assert_eq!(build.whole(&set(&["one"]), &set(&[])), set(&[]));
    }
}
