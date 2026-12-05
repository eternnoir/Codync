//! Settings the user may tune in `system.toml` in Codync's data folder (`~/.codync/system.toml`). Every field
//! defaults to Codync's own value, so the file only names what it changes, and a missing file changes nothing.
//!
//! ```toml
//! [team]
//! max_request_hops = 4
//! max_work_hops = 4
//!
//! [antigravity]
//! command = "~/.local/bin/agy"
//!
//! [codemode]
//! enabled = true
//! ```

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const FILE: &str = "system.toml";

/// What this process loaded, for code that has no `Hub` to read it from (an agent started for a sign-in check or a
/// usage reading).
static CURRENT: OnceLock<Arc<SystemConfig>> = OnceLock::new();

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SystemConfig {
    /// Bot messages: the chain's hop limit and how many may wait.
    pub team: TeamLimits,
    /// How Google Antigravity's ACP server starts.
    pub antigravity: Antigravity,
    /// One MCP server standing in for a session's stdio servers.
    pub codemode: Codemode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[expect(clippy::struct_field_names, reason = "the names users write in system.toml")]
pub struct TeamLimits {
    /// Handoffs in one chain of bot requests before the user must start another.
    pub max_request_hops: u8,
    /// Tasks (`add_task`) added in a row without the user before the user must continue.
    pub max_work_hops: u8,
    /// Bot messages waiting across all bots.
    pub max_pending_messages: usize,
    /// Bot messages one bot may have waiting.
    pub max_pending_messages_per_sender: usize,
}

impl TeamLimits {
    pub const DEFAULT: Self =
        Self { max_request_hops: 8, max_work_hops: 8, max_pending_messages: 64, max_pending_messages_per_sender: 16 };
}

impl Default for TeamLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// `[antigravity]`: the program that starts Antigravity's ACP server, when it isn't the build Codync downloads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Antigravity {
    /// The program that serves ACP, such as `~/.local/bin/agy` (`~` is the home folder). Unset: the registry build.
    pub command: Option<String>,
    /// Its arguments after `command` names a program; `acp` when unset.
    pub args: Option<String>,
    /// Whether a session in a folder whose `.agents/agy-agent` names an agent runs it with `--agent <name>`.
    /// Only read when `command` names a program.
    pub read_agent_file: bool,
}

impl Antigravity {
    /// `command` unset and the agent file read: an untouched `system.toml` starts Antigravity as before.
    pub const DEFAULT: Self = Self { command: None, args: None, read_agent_file: true };
}

impl Default for Antigravity {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// `[codemode]`: a session's stdio MCP servers wrapped behind one Node MCP server (`codemode/server.mjs` in the data
/// folder), for agents that keep few tools or reach them badly. Off unless enabled, so an untouched host is upstream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Codemode {
    /// Whether a covered agent's sessions get the wrapper.
    pub enabled: bool,
    /// The agents it covers, by id or registry id (`antigravity` covers `antigravity-acp`).
    pub agents: Vec<String>,
    /// Servers left as they are: the host's own thin ones, and anything else that should stay mounted as it is.
    pub direct_servers: Vec<String>,
    /// What the wrapper is called in the session; a server already named this is never wrapped again.
    pub server_name: String,
    /// `server.mjs`; unset is `<data dir>/codemode/server.mjs`.
    pub server_script: Option<PathBuf>,
    /// The Node that runs it; unset is the computer's own (`/opt/homebrew/bin/node`, `/usr/local/bin/node`, `PATH`).
    pub node_bin: Option<PathBuf>,
}

impl Default for Codemode {
    fn default() -> Self {
        Self {
            enabled: false,
            agents: vec!["antigravity".to_owned()],
            direct_servers: ["chat", "memory", "team", "routines", "mcpp"].map(str::to_owned).to_vec(),
            server_name: "codync_codemode".to_owned(),
            server_script: None,
            node_bin: None,
        }
    }
}

impl SystemConfig {
    /// `system.toml` in Codync's data folder. A file that can't be read or parsed is logged and ignored: the host
    /// still starts, with the defaults.
    pub fn load() -> Self {
        let path = crate::service::data_dir().join(FILE);
        match Self::read(&path) {
            Ok(Some(config)) => {
                tracing::info!(path = %path.display(), "loaded system settings");
                config
            }
            Ok(None) => Self::default(),
            Err(error) => {
                tracing::warn!(path = %path.display(), error = format!("{error:#}"), "ignoring system settings");
                Self::default()
            }
        }
    }

    fn read(path: &Path) -> Result<Option<Self>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("couldn't read it"),
        };
        Self::parse(&text).map(Some)
    }

    fn parse(text: &str) -> Result<Self> {
        toml::from_str(text).context("couldn't parse it")
    }
}

/// The settings `main` loaded, for an agent started outside a bot ([`crate::agent::auth`]'s sign-in checks, model
/// lists and the usage readers). A process that never loaded a file sees the defaults.
pub fn current() -> Arc<SystemConfig> {
    CURRENT.get().cloned().unwrap_or_default()
}

/// Sets what [`current`] answers. The first call wins, like `codync_agent::init`: a process has one `system.toml`.
pub fn init(settings: Arc<SystemConfig>) -> Arc<SystemConfig> {
    let _ = CURRENT.set(settings);
    current()
}

/// A path from `system.toml`, with a leading `~` standing for the home folder (`~/x` and `~`).
pub fn expand_home(value: &str) -> PathBuf {
    let value = value.trim();
    let rest = value.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with('/'));
    let Some(rest) = rest else { return PathBuf::from(value) };
    match dirs::home_dir() {
        Some(home) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_file_keeps_every_default() {
        assert_eq!(SystemConfig::parse("").unwrap(), SystemConfig::default());
    }

    #[test]
    fn a_file_overrides_only_what_it_names() {
        let config = SystemConfig::parse("[team]\nmax_request_hops = 3\n").unwrap();
        assert_eq!(config.team, TeamLimits { max_request_hops: 3, ..TeamLimits::default() });
    }

    #[test]
    fn the_team_settings_in_use_parse() {
        let text = "[team]\nmax_request_hops = 20\nmax_pending_messages = 128\nmax_pending_messages_per_sender = 32\n";
        let config = SystemConfig::parse(text).unwrap();
        assert_eq!(
            config.team,
            TeamLimits {
                max_request_hops: 20,
                max_pending_messages: 128,
                max_pending_messages_per_sender: 32,
                ..TeamLimits::DEFAULT
            }
        );
        assert_eq!(config.team.max_work_hops, 8, "background work keeps Codync's limit unless named");
    }

    #[test]
    fn a_compaction_section_is_an_error() {
        assert!(SystemConfig::parse("[compaction]\nper_day = 10\n\n[team]\nmax_request_hops = 20\n").is_err());
    }

    #[test]
    fn a_misspelled_setting_is_an_error_not_a_silent_default() {
        assert!(SystemConfig::parse("[team]\nmax_hops = 3\n").is_err());
    }

    #[test]
    fn a_missing_file_is_no_error() {
        let path = std::env::temp_dir().join(format!("codync-system-{}.toml", uuid::Uuid::new_v4()));
        assert_eq!(SystemConfig::read(&path).unwrap(), None);
    }

    #[test]
    fn antigravity_keeps_the_bundled_build_and_reads_the_agent_file_unless_told_otherwise() {
        let config = SystemConfig::parse("[antigravity]\n").unwrap();
        assert_eq!(config.antigravity, Antigravity { command: None, args: None, read_agent_file: true });
        let off = SystemConfig::parse("[antigravity]\nread_agent_file = false\n").unwrap();
        assert!(!off.antigravity.read_agent_file);
    }

    #[test]
    fn antigravity_overrides_only_what_it_names() {
        let config = SystemConfig::parse("[antigravity]\ncommand = \"~/.local/bin/agy\"\n").unwrap();
        assert_eq!(
            config.antigravity,
            Antigravity { command: Some("~/.local/bin/agy".into()), ..Antigravity::DEFAULT }
        );
        let config =
            SystemConfig::parse("[antigravity]\ncommand = \"/opt/agy\"\nargs = \"acp --log-file /tmp/a\"\n").unwrap();
        assert_eq!(config.antigravity.args.as_deref(), Some("acp --log-file /tmp/a"));
        assert!(config.antigravity.read_agent_file, "left out stays on");
    }

    #[test]
    fn an_unknown_antigravity_setting_is_an_error() {
        assert!(SystemConfig::parse("[antigravity]\nbinary = \"/opt/agy\"\n").is_err());
    }

    #[test]
    fn codemode_is_off_with_antigravity_covered_and_the_thin_servers_direct() {
        let codemode = SystemConfig::parse("[codemode]\n").unwrap().codemode;
        assert!(!codemode.enabled);
        assert_eq!(codemode.agents, ["antigravity"]);
        assert_eq!(codemode.direct_servers, ["chat", "memory", "team", "routines", "mcpp"]);
        assert_eq!(codemode.server_name, "codync_codemode");
        assert_eq!(codemode.server_script, None);
        assert_eq!(codemode.node_bin, None);
    }

    #[test]
    fn codemode_overrides_only_what_it_names() {
        let text = "[codemode]\nenabled = true\nagents = [\"antigravity\", \"gemini\"]\ndirect_servers = [\"chat\"]\n";
        let codemode = SystemConfig::parse(text).unwrap().codemode;
        assert!(codemode.enabled);
        assert_eq!(codemode.agents, ["antigravity", "gemini"]);
        assert_eq!(codemode.direct_servers, ["chat"]);
        assert_eq!(codemode.server_name, "codync_codemode", "the wrapper keeps its name unless named");
    }

    #[test]
    fn codemode_paths_take_the_home_folder_and_an_unknown_setting_is_an_error() {
        let text = "[codemode]\nserver_script = \"~/codemode/server.mjs\"\nnode_bin = \"/opt/node\"\n";
        let codemode = SystemConfig::parse(text).unwrap().codemode;
        assert_eq!(codemode.server_script, Some(PathBuf::from("~/codemode/server.mjs")));
        let script = codemode.server_script.expect("the script from the file");
        assert_eq!(
            expand_home(&script.to_string_lossy()),
            dirs::home_dir().unwrap_or_default().join("codemode/server.mjs")
        );
        assert!(SystemConfig::parse("[codemode]\nsocket = \"x\"\n").is_err());
    }

    #[test]
    fn a_home_folder_path_expands_only_at_the_front() {
        let home = dirs::home_dir().expect("a home folder");
        assert_eq!(expand_home("~/x/y"), home.join("x/y"));
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home(" /opt/agy "), PathBuf::from("/opt/agy"), "a path without `~` is left as written");
        assert_eq!(expand_home("~other/x"), PathBuf::from("~other/x"), "another user's home is not guessed");
    }
}
