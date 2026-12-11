//! Settings the user may tune in `system.toml` in Codync's data folder (`~/.codync/system.toml`). Every field
//! defaults to Codync's own value, so the file only names what it changes, and a missing file changes nothing.
//!
//! ```toml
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
    /// How Google Antigravity's ACP server starts.
    pub antigravity: Antigravity,
    /// One MCP server standing in for a session's stdio servers.
    pub codemode: Codemode,
}

/// `[antigravity]`: optional overrides for Google Antigravity's ACP CLI and `.agents/agy-agent` lookup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Antigravity {
    /// Optional override for the `agy` CLI program (e.g. `~/.local/bin/agy`). Unset uses Codync's built-in `agy` detection.
    pub command: Option<String>,
    /// Optional arguments when `command` is set. Unset lets Codync build `acp [--gemini-dir <dir>] --app-data-dir antigravity-acp`.
    pub args: Option<String>,
    /// Whether an `agy acp` CLI start reads the working folder's agent file and passes `--agent <name>`.
    /// Applies to both auto-detected and `command`-configured `agy`, never to registry fallback.
    pub read_agent_file: bool,
    /// Relative path under the working folder whose first line names the agent; defaults to `.agents/agy-agent`.
    pub agent_file: Option<String>,
}

impl Antigravity {
    /// Auto-detected `agy` with `.agents/agy-agent` enabled: an untouched `system.toml` keeps upstream #660 defaults.
    pub const DEFAULT: Self = Self { command: None, args: None, read_agent_file: true, agent_file: None };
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
    fn a_section_that_isnt_ours_is_an_error_not_a_silent_default() {
        // `[team]` was this fork's before 2.58: upstream sets those limits itself now, so the section is gone.
        let error = SystemConfig::parse("[team]\nmax_request_hops = 20\n").expect_err("no [team] any more");
        let message = format!("{error:#}");
        assert!(message.contains("team"), "{message}");
        assert!(SystemConfig::parse("[compaction]\nper_day = 10\n").is_err(), "no section of another fork");
    }

    #[test]
    fn a_misspelled_setting_is_an_error_not_a_silent_default() {
        assert!(SystemConfig::parse("[antigravity]\nbinary = \"/opt/agy\"\n").is_err());
    }

    #[test]
    fn a_missing_file_is_no_error() {
        let path = std::env::temp_dir().join(format!("codync-system-{}.toml", uuid::Uuid::new_v4()));
        assert_eq!(SystemConfig::read(&path).unwrap(), None);
    }

    #[test]
    fn antigravity_keeps_defaults_and_reads_the_agent_file_unless_told_otherwise() {
        let config = SystemConfig::parse("[antigravity]\n").unwrap();
        assert_eq!(
            config.antigravity,
            Antigravity { command: None, args: None, read_agent_file: true, agent_file: None }
        );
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
        let config = SystemConfig::parse(
            "[antigravity]\ncommand = \"/opt/agy\"\nargs = \"acp --log-file /tmp/a\"\nagent_file = \".agents/custom\"\n",
        )
        .unwrap();
        assert_eq!(config.antigravity.args.as_deref(), Some("acp --log-file /tmp/a"));
        assert_eq!(config.antigravity.agent_file.as_deref(), Some(".agents/custom"));
        assert!(config.antigravity.read_agent_file, "left out stays on");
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
