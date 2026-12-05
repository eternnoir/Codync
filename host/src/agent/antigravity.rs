//! Google Antigravity's ACP server: the build Codync downloads, or the one `system.toml`'s `[antigravity]` names.
//!
//! `[antigravity] command` is the command line that starts it, and `args` what is appended to it. A computer with the
//! Antigravity CLI starts it as `agy acp`, and a folder whose `.agents/agy-agent` names one of its agents (its first
//! line) has the session run that agent, as `agy acp --agent <name>` does from a terminal. The bundled build takes the
//! same flags, so a session works either way. The line is also what a sign-in terminal command is built from (`<line>
//! --login`), as for any agent without a sign-in command of its own.

use crate::system_config::{Antigravity, expand_home};
use codync_agent::backends;
use codync_agent::registry::Cmd;
use codync_agent::shell;
use std::path::Path;

/// The file that names the agent a folder's sessions run (`agents` under `.agents`).
const AGENT_FILE: &str = ".agents/agy-agent";
/// What an ACP server is started with when `[antigravity] args` names nothing.
const DEFAULT_ARGS: &str = "acp";

/// The command that starts `backend`'s agent when `[antigravity] command` names one: `None` for any other agent and
/// for an untouched `[antigravity]`, which keeps the build Codync downloads.
pub(crate) fn launch(settings: &Antigravity, backend: &str, cwd: &Path) -> Option<Cmd> {
    if backends::agent_id(backend) != "antigravity" {
        return None;
    }
    let command = settings.command.as_deref().map(str::trim).filter(|command| !command.is_empty())?;
    let program = expand_command(command);
    let mut args =
        settings.args.as_deref().map(str::trim).filter(|args| !args.is_empty()).unwrap_or(DEFAULT_ARGS).to_owned();
    if settings.read_agent_file
        && let Some(agent) = agent_name(cwd)
    {
        args.push_str(" --agent ");
        args.push_str(&shell::quote(&agent));
    }
    Some(Cmd { program, args })
}

/// A command line from `system.toml`, with a leading `~` in its first word standing for the home folder.
fn expand_command(command: &str) -> String {
    let split = command.find(char::is_whitespace).unwrap_or(command.len());
    let (first, rest) = command.split_at(split);
    format!("{}{rest}", expand_home(first).to_string_lossy())
}

/// The agent `.agents/agy-agent` names: its first line, trimmed, when that leaves something.
fn agent_name(cwd: &Path) -> Option<String> {
    let text = std::fs::read_to_string(cwd.join(AGENT_FILE)).ok()?;
    let name = text.lines().next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A folder of its own under the system's temporary one: removed when dropped.
    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("codync-antigravity-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(dir.join(".agents")).expect("a folder to work in");
            Self(dir)
        }

        fn write_agent(&self, text: &str) {
            std::fs::write(self.0.join(AGENT_FILE), text).expect("the agent file");
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn settings(command: &str) -> Antigravity {
        Antigravity { command: Some(command.into()), ..Antigravity::DEFAULT }
    }

    #[test]
    fn an_untouched_section_keeps_the_build_codync_downloads() {
        let dir = Temp::new();
        dir.write_agent("bare\n");
        assert!(launch(&Antigravity::DEFAULT, "antigravity", &dir.0).is_none());
    }

    #[test]
    fn another_agent_is_never_started_through_the_antigravity_command() {
        let dir = Temp::new();
        assert!(launch(&settings("/opt/agy"), "claude", &dir.0).is_none());
    }

    #[test]
    fn the_command_starts_acp_and_the_folders_agent() {
        let dir = Temp::new();
        dir.write_agent("  bare  \nsecond line\n");
        let cmd = launch(&settings("/Users/me/.local/bin/agy"), "antigravity", &dir.0).expect("an override");
        assert_eq!(cmd.program, "/Users/me/.local/bin/agy");
        assert_eq!(cmd.args, "acp --agent bare");
    }

    #[test]
    fn its_registry_id_is_the_same_agent() {
        let dir = Temp::new();
        let cmd = launch(&settings("agy"), "antigravity-acp", &dir.0).expect("an override");
        assert_eq!(cmd.args, "acp", "a bot on the registry id starts the same way");
    }

    #[test]
    fn args_replace_the_default() {
        let dir = Temp::new();
        let settings = Antigravity { args: Some("acp --log-file /tmp/agy.log".into()), ..settings("/opt/agy") };
        let cmd = launch(&settings, "antigravity", &dir.0).expect("an override");
        assert_eq!(cmd.args, "acp --log-file /tmp/agy.log");
        assert_eq!(cmd.program, "/opt/agy");
    }

    #[test]
    fn a_command_line_keeps_its_flags_and_expands_the_home_folder_of_its_first_word() {
        let dir = Temp::new();
        let cmd = launch(&settings("python3 -I server.py"), "antigravity", &dir.0).expect("an override");
        assert_eq!(cmd.program, "python3 -I server.py");
        let home = dirs::home_dir().unwrap_or_default();
        let cmd = launch(&settings("~/bin/agy --log-file /tmp/a"), "antigravity", &dir.0).expect("an override");
        assert_eq!(cmd.program, format!("{}/bin/agy --log-file /tmp/a", home.display()));
    }

    #[test]
    fn a_missing_blank_or_unreadable_agent_file_adds_nothing() {
        let dir = Temp::new();
        let plain = launch(&settings("agy"), "antigravity", &dir.0).expect("an override");
        assert_eq!(plain.args, "acp", "no file");
        dir.write_agent("   \nan agent\n");
        assert_eq!(
            launch(&settings("agy"), "antigravity", &dir.0).expect("an override").args,
            "acp",
            "blank first line"
        );
        dir.write_agent("");
        assert_eq!(launch(&settings("agy"), "antigravity", &dir.0).expect("an override").args, "acp", "an empty file");
    }

    #[test]
    fn the_agent_file_is_not_read_when_the_setting_turns_it_off() {
        let dir = Temp::new();
        dir.write_agent("bare\n");
        let settings = Antigravity { read_agent_file: false, ..settings("agy") };
        assert_eq!(launch(&settings, "antigravity", &dir.0).expect("an override").args, "acp");
    }

    #[test]
    fn a_home_folder_command_expands() {
        let dir = Temp::new();
        let cmd = launch(&settings("~/.local/bin/agy"), "antigravity", &dir.0).expect("an override");
        let home = dirs::home_dir().unwrap_or_default();
        assert_eq!(cmd.program, home.join(".local/bin/agy").to_string_lossy());
    }
}
