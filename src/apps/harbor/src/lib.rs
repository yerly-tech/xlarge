//! `xlarge`'s faces: the command line, the terminal UI and the wizard.
//!
//! Every action comes from `xlarge-installer`; nothing here writes a compose file
//! itself (ADR 0044).

pub mod app;
pub mod cli;
pub mod fleet_ui;
pub mod mcp;
pub mod tui;
pub mod wizard;

use xlarge_harbor::docker::detect;
use xlarge_harbor::system::RealSystem;

/// What the `xlharbor` alias prints before it runs the same command (ADR 0049).
pub const RENAMED_NOTICE: &str = "xlharbor is now xlarge";

/// Run what was asked. The number is the process's exit code.
pub fn run(cli: cli::Cli) -> Result<u8, Box<dyn std::error::Error>> {
    match cli.command {
        Some(command) => cli::dispatch(
            command,
            cli.install_dir,
            cli::ActedAs {
                operator: cli.operator,
                server: cli.server,
            },
        ),
        None => {
            let mut app = app::App::new(Box::new(RealSystem), Box::new(detect()), cli.install_dir);
            app.use_system_fixer();
            app.read_door(&xlarge_harbor::home::LoopbackDoor::default());
            app.load_tonight();
            app.examine();
            tui::run(&mut app)?;
            Ok(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RENAMED_NOTICE;

    #[test]
    fn the_old_name_prints_the_new_one() {
        assert_eq!(RENAMED_NOTICE, "xlharbor is now xlarge");
        assert!(RENAMED_NOTICE.contains("xlarge"));
    }
}
