//! Google Antigravity's ACP launch integration layered over upstream #660 (`codync_agent::backends::antigravity`).
//!
//! When `system.toml`'s `[antigravity]` leaves `command` unset, Codync uses upstream's `agy` auto-detection
//! (`~/.local/bin/agy` / `PATH`, `>= 1.5.5`), per-profile login isolation (`--gemini-dir`), and `antigravity-acp`
//! registry fallback. When `command` is set, it serves as the CLI candidate (with optional custom `args`) while still
//! keeping upstream login isolation and registry fallback. Either way, on `Server::Cli`, a workspace's
//! `.agents/agy-agent` (or `agent_file`) supplies `--agent <name>` — never passed to `Server::Registry` or
//! `Server::Custom`, and never passed to `antigravity-acp` (used by `/usage`).

use crate::system_config::{Antigravity, expand_home};
use codync_agent::backends::{self, Launch, Server};
use codync_agent::registry::{self, Candidate, Cmd};
use codync_agent::shell;
use std::path::Path;

const DEFAULT_AGENT_FILE: &str = ".agents/agy-agent";
const MAX_AGENT_NAME_LEN: usize = 128;

/// Launch candidates for `backend`: upstream detection when `[antigravity].command` is unset (or for any other
/// backend, including `"antigravity-acp"` for `/usage`), or the configured CLI followed by the registry fallback.
pub(crate) async fn launch_candidates(settings: &Antigravity, backend: &str) -> anyhow::Result<Launch> {
    if backend != "antigravity" {
        return backends::launch_candidates_async(backend).await;
    }
    let Some(cmd) = configured_command(settings) else {
        return backends::launch_candidates_async("antigravity").await;
    };
    tokio::task::spawn_blocking(move || {
        let mut candidates = vec![Candidate::Ready(cmd)];
        if let Some(build) =
            registry::agent("antigravity-acp").filter(|_| backends::antigravity::registry_build_available())
        {
            candidates.push(Candidate::Build(build));
        }
        Ok(Launch { candidates, cli_skipped: None })
    })
    .await?
}

/// Resolves `cmd` on `server` for `backend`: preserves upstream `backends::prepare_launch` (stale auth cleanup,
/// per-profile login checks, `--gemini-dir`), honors `[antigravity].args` when configured, and injects `--agent <name>`
/// from `cwd`'s agent file only for `backend == "antigravity"` on `Server::Cli`.
pub(crate) async fn prepare_launch(
    settings: &Antigravity,
    backend: &str,
    server: Server,
    cmd: Cmd,
    env: &[(String, String)],
    cwd: Option<&Path>,
) -> anyhow::Result<Cmd> {
    if backend != "antigravity" || server != Server::Cli {
        return backends::prepare_launch(backend, server, cmd, env).await;
    }
    let bare = Cmd { program: cmd.program.clone(), args: String::new() };
    let prepared = backends::prepare_launch(backend, Server::Cli, bare, env).await?;
    let mut ready = if cmd.args.is_empty() { prepared } else { Cmd { program: cmd.acp(), args: String::new() } };
    if settings.read_agent_file
        && let Some(cwd) = cwd
        && !has_agent_flag(&ready.program)
        && !has_agent_flag(&ready.args)
        && let Some(agent) = agent_name(cwd, settings).await
    {
        ready.args = format!("--agent {}", shell::quote(&agent));
    }
    Ok(ready)
}

fn configured_command(settings: &Antigravity) -> Option<Cmd> {
    let command = settings.command.as_deref().map(str::trim).filter(|c| !c.is_empty())?;
    let program = expand_command(command);
    let args = settings.args.as_deref().map(str::trim).filter(|a| !a.is_empty()).unwrap_or_default().to_owned();
    Some(Cmd { program, args })
}

/// Expands a leading `~` in a configured command line, quoting file paths that need shell escaping while leaving
/// multi-word commands intact.
fn expand_command(command: &str) -> String {
    if command == "~" || command.starts_with("~/") {
        let whole = expand_home(command);
        if whole.is_file() {
            return shell::quote(&whole.to_string_lossy());
        }
        let split = command.find(char::is_whitespace).unwrap_or(command.len());
        let (first, rest) = command.split_at(split);
        return format!("{}{rest}", shell::quote(&expand_home(first).to_string_lossy()));
    }
    if Path::new(command).is_file() {
        return shell::quote(command);
    }
    command.to_owned()
}

fn has_agent_flag(text: &str) -> bool {
    text.split_whitespace().any(|token| token == "--agent" || token.starts_with("--agent="))
}

fn agent_file_path(settings: &Antigravity) -> &str {
    settings.agent_file.as_deref().map(str::trim).filter(|path| !path.is_empty()).unwrap_or(DEFAULT_AGENT_FILE)
}

fn valid_agent_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_AGENT_NAME_LEN
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && !name.contains("..")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Reads the workspace's agent file (first line, trimmed) when it exists and names a valid agent.
async fn agent_name(cwd: &Path, settings: &Antigravity) -> Option<String> {
    let path = cwd.join(agent_file_path(settings));
    let text = tokio::fs::read_to_string(&path).await.ok()?;
    let name = text.lines().next()?.trim();
    if name.is_empty() {
        return None;
    }
    if !valid_agent_name(name) {
        tracing::warn!(path = %path.display(), "ignoring invalid Antigravity agent name");
        return None;
    }
    Some(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codync_agent::backends::antigravity::Fallback;
    use std::path::PathBuf;

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("codync-antigravity-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(dir.join(".agents")).expect("temp workspace");
            Self(dir)
        }

        fn write_agent(&self, rel: &str, text: &str) {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("agent parent dir");
            }
            std::fs::write(path, text).expect("write agent file");
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn configured_command_expands_home_and_keeps_multi_word_commands() {
        let home = dirs::home_dir().expect("home dir");
        assert_eq!(expand_command("~/.local/bin/agy"), shell::quote(&home.join(".local/bin/agy").to_string_lossy()));

        let dir = Temp::new();
        let spaced = dir.0.join("with space/agy");
        std::fs::create_dir_all(spaced.parent().expect("parent")).expect("mkdir");
        std::fs::write(&spaced, "#!/bin/sh\n").expect("write file");
        assert_eq!(expand_command(&spaced.to_string_lossy()), shell::quote(&spaced.to_string_lossy()));

        let fixture = "python3 -X utf8 -u '/tmp/system_toml_agent.py'";
        assert_eq!(expand_command(fixture), fixture);
    }

    #[test]
    fn valid_agent_name_rejects_flags_paths_and_shell_metacharacters() {
        for ok in ["bare", "my-agent_2", "v1.0", "A"] {
            assert!(valid_agent_name(ok), "{ok} should be valid");
        }
        let too_long = "a".repeat(MAX_AGENT_NAME_LEN + 1);
        for bad in [
            "",
            "--dangerously-skip-permissions",
            "-h",
            "../escape",
            "a..b",
            ".hidden",
            "foo bar",
            "foo;id",
            "a/b",
            &too_long,
        ] {
            assert!(!valid_agent_name(bad), "{bad:?} must be rejected");
        }
    }

    #[tokio::test]
    async fn autodetected_cli_gets_profile_flags_and_agent_file() {
        let dir = Temp::new();
        dir.write_agent(DEFAULT_AGENT_FILE, "  bare  \nignored second line\n");
        let env = [
            ("GEMINI_HOME".to_owned(), "/tmp/agy-slot".to_owned()),
            ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(), "1".to_owned()),
        ];
        let cmd = Cmd { program: "/bin/agy".into(), args: String::new() };
        let resolved = prepare_launch(&Antigravity::DEFAULT, "antigravity", Server::Cli, cmd, &env, Some(&dir.0))
            .await
            .expect("prepare cli");
        assert_eq!(resolved.program, "/bin/agy acp --gemini-dir /tmp/agy-slot --app-data-dir antigravity-acp");
        assert_eq!(resolved.args, "--agent bare");
        assert_eq!(
            resolved.acp(),
            "/bin/agy acp --gemini-dir /tmp/agy-slot --app-data-dir antigravity-acp --agent bare"
        );
    }

    #[tokio::test]
    async fn configured_args_are_preserved_and_agent_flag_is_not_duplicated() {
        let dir = Temp::new();
        dir.write_agent(DEFAULT_AGENT_FILE, "bare\n");

        let with_args = Antigravity {
            command: Some("/opt/agy".into()),
            args: Some("acp --log-file /tmp/a".into()),
            ..Antigravity::DEFAULT
        };
        let cmd = configured_command(&with_args).expect("configured command");
        let resolved = prepare_launch(&with_args, "antigravity", Server::Cli, cmd, &[], Some(&dir.0))
            .await
            .expect("prepare custom args");
        assert_eq!(resolved.acp(), "/opt/agy acp --log-file /tmp/a --agent bare");

        let explicit_agent = Antigravity {
            command: Some("/opt/agy".into()),
            args: Some("acp --agent pinned".into()),
            ..Antigravity::DEFAULT
        };
        let cmd = configured_command(&explicit_agent).expect("configured command");
        let resolved = prepare_launch(&explicit_agent, "antigravity", Server::Cli, cmd, &[], Some(&dir.0))
            .await
            .expect("keep explicit --agent");
        assert_eq!(resolved.acp(), "/opt/agy acp --agent pinned");
    }

    #[tokio::test]
    async fn custom_agent_file_disable_flag_and_invalid_names_work_as_expected() {
        let dir = Temp::new();
        dir.write_agent(".agents/custom-agent", "planner\n");
        dir.write_agent(DEFAULT_AGENT_FILE, "--dangerously-skip-permissions\n");

        let custom = Antigravity { agent_file: Some(".agents/custom-agent".into()), ..Antigravity::DEFAULT };
        let cmd = Cmd { program: "/bin/agy".into(), args: String::new() };
        let resolved = prepare_launch(&custom, "antigravity", Server::Cli, cmd.clone(), &[], Some(&dir.0))
            .await
            .expect("custom agent file");
        assert_eq!(resolved.args, "--agent planner");

        let disabled = Antigravity { read_agent_file: false, ..custom };
        let resolved = prepare_launch(&disabled, "antigravity", Server::Cli, cmd.clone(), &[], Some(&dir.0))
            .await
            .expect("read_agent_file=false");
        assert_eq!(resolved.args, "");

        let resolved = prepare_launch(&Antigravity::DEFAULT, "antigravity", Server::Cli, cmd, &[], Some(&dir.0))
            .await
            .expect("invalid agent name ignored");
        assert_eq!(resolved.args, "");
    }

    #[tokio::test]
    async fn registry_and_custom_servers_never_receive_agent_flag() {
        let dir = Temp::new();
        dir.write_agent(DEFAULT_AGENT_FILE, "bare\n");
        let par = Cmd { program: "/agents/antigravity-acp/agy_acp_server.par".into(), args: String::new() };
        for server in [Server::Registry, Server::Custom] {
            let resolved = prepare_launch(&Antigravity::DEFAULT, "antigravity", server, par.clone(), &[], Some(&dir.0))
                .await
                .expect("non-cli server kept intact");
            assert_eq!(resolved, par);
        }
    }

    #[tokio::test]
    async fn registry_only_login_profile_skips_cli_for_fallback() {
        let dir = Temp::new();
        dir.write_agent(DEFAULT_AGENT_FILE, "bare\n");
        std::fs::create_dir_all(dir.0.join("slot/antigravity-acp")).expect("slot dir");
        std::fs::write(dir.0.join("slot/antigravity-acp/acp_token.json"), "{}").expect("registry token");
        let env = [
            ("GEMINI_HOME".to_owned(), dir.0.join("slot").to_string_lossy().into_owned()),
            ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(), "1".to_owned()),
        ];
        let cmd = Cmd { program: "/bin/agy".into(), args: String::new() };
        let err = prepare_launch(&Antigravity::DEFAULT, "antigravity", Server::Cli, cmd, &env, Some(&dir.0))
            .await
            .expect_err("registry-only slot must fall back");
        assert_eq!(Fallback::of_launch(&err), Fallback::SignedInWithRegistry);
    }

    #[tokio::test]
    async fn launch_candidates_uses_override_only_for_antigravity_backend() {
        crate::agent::init_runtime();
        let settings = Antigravity { command: Some("/opt/custom-agy".into()), ..Antigravity::DEFAULT };
        let launch = launch_candidates(&settings, "antigravity").await.expect("antigravity candidates");
        let Some(Candidate::Ready(first)) = launch.candidates.into_iter().next() else {
            panic!("first candidate should be Ready");
        };
        assert_eq!(first.program, "/opt/custom-agy");

        // `antigravity-acp` (used by `/usage`) must never pick up `[antigravity].command`.
        if let Ok(usage_launch) = launch_candidates(&settings, "antigravity-acp").await {
            assert!(!matches!(
                usage_launch.candidates.first(),
                Some(Candidate::Ready(cmd)) if cmd.program == "/opt/custom-agy"
            ));
        }
    }
}
