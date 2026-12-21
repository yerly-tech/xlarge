//! Docker, behind a trait: the real one runs the programs an operator would.

use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

/// The two versions a preflight reads.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DockerVersion {
    /// The daemon's version, such as `28.0.1`.
    pub docker: String,
    /// Compose v2's version, such as `2.39.1`.
    pub compose: String,
    /// `podman` when that is the engine. Empty means Docker, which is what a
    /// check printed before Podman existed, so old JSON still reads.
    #[serde(default)]
    pub engine: String,
}

/// One container of the stack, as Compose reports it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContainerHealth {
    /// The service's name in `compose.yml`.
    pub service: String,
    /// `running`, `exited`, `created` …
    pub state: String,
    /// `healthy`, `starting`, `unhealthy`, or nothing when no healthcheck.
    pub health: Option<String>,
    /// The image it was started from, digest and all.
    pub image: String,
}

/// What Harbor asks Docker. A fake answers these, so install, status, backup
/// and update are tested with no daemon (ADR 0044).
pub trait Docker {
    /// Run the database and a server container for admin execs only.
    /// Replacing the serving process is a barrier even for older releases
    /// whose requests checked maintenance only at admission.
    fn admin_only(&self, _dir: &Path) -> Result<(), String> {
        Err("admin-only startup is unavailable".into())
    }
    /// Query the platform ledger through the database's own installed CLI.
    fn platform_sql(&self, _dir: &Path, _query: &str) -> Result<String, String> {
        Err("the platform ledger cannot be read".into())
    }
    /// The daemon's and Compose's versions.
    fn version(&self) -> Result<DockerVersion, String>;
    /// Every container of the project in `dir`.
    fn containers(&self, dir: &Path) -> Result<Vec<ContainerHealth>, String>;
    /// Bring the project in `dir` up.
    fn compose_up(&self, dir: &Path) -> Result<(), String>;
    /// Stop the project in `dir`. The containers stay, so a file can be copied
    /// back in before the old version is started (ADR 0049).
    fn compose_stop(&self, dir: &Path) -> Result<(), String>;
    /// The last `lines` of a service's log.
    fn logs(&self, dir: &Path, service: &str, lines: usize) -> Result<String, String>;
    /// Run one command inside a running service, without a terminal.
    fn compose_exec(&self, dir: &Path, service: &str, command: &[String])
    -> Result<String, String>;
    /// Copy a file or folder out of a service into the host's filesystem.
    fn compose_copy_from(&self, dir: &Path, from: &str, to: &Path) -> Result<(), String>;
    /// Copy a file or folder from the host into a service.
    fn compose_copy_to(&self, dir: &Path, from: &Path, to: &str) -> Result<(), String>;
    /// Pull the images `compose.yml` in `dir` names, by their digests.
    fn compose_pull(&self, dir: &Path) -> Result<(), String>;
}

/// Docker's own programs, run as an operator would run them.
#[derive(Debug, Clone, Copy, Default)]
pub struct CliDocker;

/// Podman, with the same Compose arguments and `podman` in Docker's place.
#[derive(Debug, Clone, Copy, Default)]
pub struct CliPodman;

/// Which Compose engine this machine uses. Docker wins when both are installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeEngine {
    /// `docker compose`.
    Docker,
    /// `podman compose`.
    Podman,
}

impl ComposeEngine {
    fn program(self) -> &'static str {
        match self {
            ComposeEngine::Docker => "docker",
            ComposeEngine::Podman => "podman",
        }
    }

    /// Follow a service's log until the caller drops the child.
    pub fn follow_logs(
        &self,
        dir: &Path,
        service: &str,
        lines: usize,
    ) -> Result<std::process::Child, String> {
        follow_logs(self.program(), dir, service, lines)
    }
}

impl Docker for CliDocker {
    fn admin_only(&self, dir: &Path) -> Result<(), String> {
        admin_only("docker", dir)
    }
    fn platform_sql(&self, dir: &Path, query: &str) -> Result<String, String> {
        platform_sql("docker", dir, query)
    }

    fn version(&self) -> Result<DockerVersion, String> {
        engine_version("docker")
    }

    fn containers(&self, dir: &Path) -> Result<Vec<ContainerHealth>, String> {
        containers_of("docker", dir)
    }

    fn compose_up(&self, dir: &Path) -> Result<(), String> {
        compose_up("docker", dir)
    }

    fn compose_stop(&self, dir: &Path) -> Result<(), String> {
        compose_stop("docker", dir)
    }

    fn logs(&self, dir: &Path, service: &str, lines: usize) -> Result<String, String> {
        compose_logs("docker", dir, service, lines)
    }

    fn compose_exec(
        &self,
        dir: &Path,
        service: &str,
        command: &[String],
    ) -> Result<String, String> {
        compose_exec("docker", dir, service, command)
    }

    fn compose_copy_from(&self, dir: &Path, from: &str, to: &Path) -> Result<(), String> {
        compose_copy("docker", dir, from, &to.to_string_lossy())
    }

    fn compose_copy_to(&self, dir: &Path, from: &Path, to: &str) -> Result<(), String> {
        compose_copy("docker", dir, &from.to_string_lossy(), to)
    }

    fn compose_pull(&self, dir: &Path) -> Result<(), String> {
        compose_pull("docker", dir)
    }
}

impl Docker for CliPodman {
    fn admin_only(&self, dir: &Path) -> Result<(), String> {
        admin_only("podman", dir)
    }
    fn platform_sql(&self, dir: &Path, query: &str) -> Result<String, String> {
        platform_sql("podman", dir, query)
    }

    fn version(&self) -> Result<DockerVersion, String> {
        engine_version("podman")
    }

    fn containers(&self, dir: &Path) -> Result<Vec<ContainerHealth>, String> {
        containers_of("podman", dir)
    }

    fn compose_up(&self, dir: &Path) -> Result<(), String> {
        compose_up("podman", dir)
    }

    fn compose_stop(&self, dir: &Path) -> Result<(), String> {
        compose_stop("podman", dir)
    }

    fn logs(&self, dir: &Path, service: &str, lines: usize) -> Result<String, String> {
        compose_logs("podman", dir, service, lines)
    }

    fn compose_exec(
        &self,
        dir: &Path,
        service: &str,
        command: &[String],
    ) -> Result<String, String> {
        compose_exec("podman", dir, service, command)
    }

    fn compose_copy_from(&self, dir: &Path, from: &str, to: &Path) -> Result<(), String> {
        compose_copy("podman", dir, from, &to.to_string_lossy())
    }

    fn compose_copy_to(&self, dir: &Path, from: &Path, to: &str) -> Result<(), String> {
        compose_copy("podman", dir, &from.to_string_lossy(), to)
    }

    fn compose_pull(&self, dir: &Path) -> Result<(), String> {
        compose_pull("podman", dir)
    }
}

impl Docker for ComposeEngine {
    fn admin_only(&self, dir: &Path) -> Result<(), String> {
        admin_only(self.program(), dir)
    }
    fn platform_sql(&self, dir: &Path, query: &str) -> Result<String, String> {
        platform_sql(self.program(), dir, query)
    }

    fn version(&self) -> Result<DockerVersion, String> {
        engine_version(self.program())
    }

    fn containers(&self, dir: &Path) -> Result<Vec<ContainerHealth>, String> {
        containers_of(self.program(), dir)
    }

    fn compose_up(&self, dir: &Path) -> Result<(), String> {
        compose_up(self.program(), dir)
    }

    fn compose_stop(&self, dir: &Path) -> Result<(), String> {
        compose_stop(self.program(), dir)
    }

    fn logs(&self, dir: &Path, service: &str, lines: usize) -> Result<String, String> {
        compose_logs(self.program(), dir, service, lines)
    }

    fn compose_exec(
        &self,
        dir: &Path,
        service: &str,
        command: &[String],
    ) -> Result<String, String> {
        compose_exec(self.program(), dir, service, command)
    }

    fn compose_copy_from(&self, dir: &Path, from: &str, to: &Path) -> Result<(), String> {
        compose_copy(self.program(), dir, from, &to.to_string_lossy())
    }

    fn compose_copy_to(&self, dir: &Path, from: &Path, to: &str) -> Result<(), String> {
        compose_copy(self.program(), dir, &from.to_string_lossy(), to)
    }

    fn compose_pull(&self, dir: &Path) -> Result<(), String> {
        compose_pull(self.program(), dir)
    }
}

/// Docker when it is installed, otherwise Podman. Nothing, when neither is.
pub fn choose(docker_present: bool, podman_present: bool) -> Option<ComposeEngine> {
    if docker_present {
        Some(ComposeEngine::Docker)
    } else if podman_present {
        Some(ComposeEngine::Podman)
    } else {
        None
    }
}

/// The engine `xlarge` should call. Docker stays the engine when both answer,
/// and when neither does, so a missing Podman still fails the way Docker did.
pub fn detect() -> ComposeEngine {
    choose(program_present("docker"), program_present("podman")).unwrap_or(ComposeEngine::Docker)
}

fn program_present(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Read `docker compose ps --format json`, which some versions print as one
/// JSON array and older ones as one object per line.
pub fn parse_containers(text: &str) -> Result<Vec<ContainerHealth>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<PsRow> = if text.starts_with('[') {
        serde_json::from_str(text).map_err(|error| error.to_string())?
    } else {
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).map_err(|error| error.to_string()))
            .collect::<Result<Vec<_>, _>>()?
    };
    Ok(rows
        .into_iter()
        .map(|row| ContainerHealth {
            service: row.service,
            state: row.state,
            health: if row.health.is_empty() {
                None
            } else {
                Some(row.health)
            },
            image: row.image,
        })
        .collect())
}

#[derive(Deserialize)]
struct PsRow {
    #[serde(rename = "Service", default)]
    service: String,
    #[serde(rename = "State", default)]
    state: String,
    #[serde(rename = "Health", default)]
    health: String,
    #[serde(rename = "Image", default)]
    image: String,
}

/// The words `docker compose logs -f` is started with. A vector, never one
/// shell string: the service name is an argument. `program` is `docker` or
/// `podman`; the rest of the vector is the same.
pub fn logs_follow_args(program: &str, dir: &Path, service: &str, lines: usize) -> Vec<String> {
    let file = dir.join("compose.yml");
    vec![
        program.to_string(),
        "compose".to_string(),
        "-f".to_string(),
        file.display().to_string(),
        "logs".to_string(),
        "-f".to_string(),
        "--no-color".to_string(),
        "--tail".to_string(),
        lines.to_string(),
        service.to_string(),
    ]
}

impl CliDocker {
    /// Follow a service's log until the caller drops the child. stdout is the
    /// stream. stderr is inherited so a docker error is seen and cannot fill
    /// a pipe nobody reads.
    pub fn follow_logs(
        &self,
        dir: &Path,
        service: &str,
        lines: usize,
    ) -> Result<std::process::Child, String> {
        follow_logs("docker", dir, service, lines)
    }
}

impl CliPodman {
    /// The same stream as [`CliDocker::follow_logs`], through `podman compose`.
    pub fn follow_logs(
        &self,
        dir: &Path,
        service: &str,
        lines: usize,
    ) -> Result<std::process::Child, String> {
        follow_logs("podman", dir, service, lines)
    }
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    run_program(program, args)
}

/// Run one program and return its standard output: the one place Harbor starts
/// another process, whether it is Docker or `systemctl`.
pub fn run_program(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("could not run {program}: {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if stderr.is_empty() {
        format!("{program} answered with {}", output.status)
    } else {
        stderr
    })
}

fn engine_version(program: &str) -> Result<DockerVersion, String> {
    let docker = run(program, &["version", "--format", "{{.Server.Version}}"])?;
    let compose = run(program, &["compose", "version", "--short"])?;
    Ok(DockerVersion {
        docker: docker.trim().to_string(),
        compose: compose.trim().to_string(),
        // An empty engine keeps the check text "docker …", which is what it
        // said before Podman was an engine.
        engine: if program == "podman" {
            "podman".into()
        } else {
            String::new()
        },
    })
}

fn containers_of(program: &str, dir: &Path) -> Result<Vec<ContainerHealth>, String> {
    let text = compose_run(program, dir, &["ps", "--format", "json"])?;
    parse_containers(&text)
}

fn platform_sql(program: &str, dir: &Path, query: &str) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args([
        "compose",
        "-f",
        &compose_file(dir),
        "exec",
        "-T",
        "database",
        "/surreal",
    ]);
    crate::erasure_move::sql(cmd, query)
}

// The normal compose file stays intact. Compose recreates the container
// with the normal entrypoint on the next up, after the admin exec returns.
fn admin_only(program: &str, dir: &Path) -> Result<(), String> {
    let file = dir.join("compose.admin.yml");
    crate::install::write(&file, "services:\n  server:\n    entrypoint: [sleep, infinity]\n    command: []\n    healthcheck:\n      disable: true\n", false)
        .map_err(|e|e.to_string())?;
    let result = compose_run(
        program,
        dir,
        &["-f", &file.to_string_lossy(), "up", "-d", "server"],
    );
    let _ = std::fs::remove_file(file);
    result.map(|_| ())
}

fn compose_up(program: &str, dir: &Path) -> Result<(), String> {
    compose_run(program, dir, &["up", "-d"])?;
    Ok(())
}

fn compose_stop(program: &str, dir: &Path) -> Result<(), String> {
    compose_run(program, dir, &["stop"])?;
    Ok(())
}

fn compose_logs(program: &str, dir: &Path, service: &str, lines: usize) -> Result<String, String> {
    let tail = lines.to_string();
    compose_run(
        program,
        dir,
        &["logs", "--no-color", "--tail", &tail, service],
    )
}

fn compose_exec(
    program: &str,
    dir: &Path,
    service: &str,
    command: &[String],
) -> Result<String, String> {
    let file = compose_file(dir);
    // `-T` because Harbor has no terminal, and a command that allocates one
    // fails when there is none.
    let mut args: Vec<&str> = vec!["compose", "-f", file.as_str(), "exec", "-T", service];
    args.extend(command.iter().map(String::as_str));
    run(program, &args)
}

fn compose_copy(program: &str, dir: &Path, from: &str, to: &str) -> Result<(), String> {
    compose_run(program, dir, &["cp", from, to])?;
    Ok(())
}

fn compose_pull(program: &str, dir: &Path) -> Result<(), String> {
    compose_run(program, dir, &["pull"])?;
    Ok(())
}

fn compose_run(program: &str, dir: &Path, extra: &[&str]) -> Result<String, String> {
    let file = compose_file(dir);
    let mut args = vec!["compose", "-f", file.as_str()];
    args.extend(extra);
    run(program, &args)
}

fn compose_file(dir: &Path) -> String {
    dir.join("compose.yml").to_string_lossy().into_owned()
}

fn follow_logs(
    program: &str,
    dir: &Path,
    service: &str,
    lines: usize,
) -> Result<std::process::Child, String> {
    let mut args = logs_follow_args(program, dir, service, lines);
    let program = args.remove(0);
    Command::new(&program)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("could not run {program}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_ps_is_read_as_an_array_or_as_lines() {
        let one = r#"{"Service":"database","State":"running","Health":"healthy","Image":"surrealdb@sha256:aa"}"#;
        let array = format!("[{one}]");
        for text in [one.to_string(), array] {
            let containers = parse_containers(&text).expect("read");
            assert_eq!(containers.len(), 1);
            assert_eq!(containers[0].service, "database");
            assert_eq!(containers[0].health.as_deref(), Some("healthy"));
        }
    }

    #[test]
    fn a_container_without_a_healthcheck_has_no_health() {
        let text = r#"{"Service":"caddy","State":"running","Health":"","Image":"caddy@sha256:bb"}"#;
        let containers = parse_containers(text).expect("read");
        assert_eq!(containers[0].health, None);
    }

    #[test]
    fn nothing_is_a_reading_of_nothing_wrong() {
        assert!(parse_containers("").expect("read").is_empty());
        assert!(parse_containers("  \n").expect("read").is_empty());
    }

    #[test]
    fn a_followed_log_is_an_argument_vector() {
        let args = logs_follow_args("docker", Path::new("/opt/yerly-xl"), "server", 200);
        assert_eq!(args[0], "docker");
        assert_eq!(args[1], "compose");
        let podman = logs_follow_args("podman", Path::new("/opt/yerly-xl"), "server", 200);
        assert_eq!(podman[0], "podman");
        assert_eq!(podman[1..], args[1..]);
        assert!(args.iter().any(|word| word == "-f"));
        assert!(args.iter().any(|word| word == "server"));
        assert!(args.iter().any(|word| word == "--tail"));
        assert_eq!(args.last().map(String::as_str), Some("server"));
        assert!(
            args.iter()
                .all(|word| !word.contains(' ') && !word.contains(';')),
            "{args:?}"
        );
    }

    #[test]
    fn docker_wins_when_both_engines_are_installed() {
        assert_eq!(
            choose(true, true),
            Some(ComposeEngine::Docker),
            "both installed"
        );
        assert_eq!(choose(false, true), Some(ComposeEngine::Podman));
        assert_eq!(choose(true, false), Some(ComposeEngine::Docker));
        assert_eq!(choose(false, false), None);
    }
}
