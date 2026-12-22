use super::*;

/// The product's words as gettext (spec 195). Export writes one PO file per
/// module per language. Import puts a PO file back into that language and
/// refuses a key the product does not have.
#[derive(Subcommand)]
pub(crate) enum WordsCommand {
    /// Write `{module}.{language}.po` for tr, en and de
    Export {
        /// The tree whose `i18n` folders are read
        #[arg(long)]
        root: std::path::PathBuf,
        /// Where the PO files are written
        #[arg(long)]
        out: std::path::PathBuf,
    },
    /// Put one PO file back into one language
    Import {
        /// The tree whose `i18n` folders are written
        #[arg(long)]
        root: std::path::PathBuf,
        #[arg(long)]
        language: String,
        #[arg(long)]
        file: std::path::PathBuf,
    },
}

pub(crate) fn words_command(command: WordsCommand) -> Result<()> {
    match command {
        WordsCommand::Export { root, out } => {
            let count = xlarge_platform::po::export_tree(&root, &out)?;
            println!("{count} files");
            Ok(())
        }
        WordsCommand::Import {
            root,
            language,
            file,
        } => {
            let count = xlarge_platform::po::import_tree(&root, &language, &file)?;
            println!("{count} words");
            Ok(())
        }
    }
}

/// The addresses demo visitors gave: counted, and removed when their owner
/// asks. Never listed: an operator answers a request about one address, and
/// does not browse them.
#[derive(Subcommand)]
pub(crate) enum DemoCommand {
    /// How many addresses are kept, and how many asked for news
    Leads,
    /// Remove every address kept for this e-mail, as its owner asked
    Forget {
        #[arg(long)]
        email: String,
    },
}

/// Scheduled work, for an operator who wants to see or push it.
#[derive(Subcommand)]
pub(crate) enum JobsCommand {
    /// Every job, with its schedule and how it went
    List {
        #[arg(long)]
        tenant: String,
    },
    /// Ask for a job to run at the next pass
    Run {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        key: String,
    },
}

/// Which modules a tenant may use. No row means denied, so this is the only
/// place a module becomes available to anybody.
#[derive(Subcommand)]
pub(crate) enum EntitlementCommand {
    /// Everything granted to a tenant, live or not
    List {
        #[arg(long)]
        tenant: String,
    },
    /// Let a tenant use a module
    Grant {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        module: String,
        /// Why, for whoever reads this in a year
        #[arg(long)]
        note: Option<String>,
    },
    /// Stop a tenant using a module. The row stays, switched off.
    Revoke {
        #[arg(long)]
        tenant: String,
        #[arg(long)]
        module: String,
    },
}
