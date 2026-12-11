//! Codemode: one MCP server standing in for a session's stdio servers (`[codemode]` in `system.toml`).
//!
//! An agent that keeps few tools (Gemini and Antigravity cap what a session may list) gets two instead of every
//! server's: `codemode_search` and `codemode_execute`, which reach the others through JS (`codemode/server.mjs` in the
//! data folder). The servers themselves are unchanged: each is still started the way the host passes it, with its own
//! arguments, environment and folder, and its own name.
//!
//! The wrapper is written into the session request itself rather than between the host and the agent, so an upgrade
//! of the agent or of the host never depends on a script outside it. Two kill switches stay: `<data dir>/codemode/
//! disabled` for the whole computer, `<cwd>/.agents/no-codemode` for one folder.
//!
//! A session's servers are written to `<data dir>/codemode/run/session-<pid>-<uuid>.json` (a folder only this user can
//! open, a file only this user can read): `{"servers": [...]}`, the shape `server.mjs --config` reads. That server
//! removes the file as it starts, which the agent does when the session opens; one whose session never started it is
//! removed after a day. The host leaves the files alone otherwise: an agent kept across a host restart still holds the
//! config path of a session it hasn't started yet.

use crate::system_config::{Codemode, expand_home};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The environment variable `server.mjs` reads when `--config` is left out.
const CONFIG_ENV: &str = "CODYNC_CODEMODE_CONFIG";
/// A session config older than this belongs to no session still opening.
const STALE_AFTER: Duration = Duration::from_hours(24);
/// Where the computer's own Node usually is, before `PATH`.
const NODE_PATHS: [&str; 2] = ["/opt/homebrew/bin/node", "/usr/local/bin/node"];
/// A host repeating a failure at every session request says it once.
static MISSING_SCRIPT: AtomicBool = AtomicBool::new(false);
static MISSING_NODE: AtomicBool = AtomicBool::new(false);

/// `[codemode]` applied to the session requests of one host.
pub(crate) struct Wrapper<'a> {
    settings: &'a Codemode,
    data_dir: &'a Path,
}

impl<'a> Wrapper<'a> {
    pub(crate) fn new(settings: &'a Codemode, data_dir: &'a Path) -> Self {
        Self { settings, data_dir }
    }

    /// Rewrites a session request's `mcpServers`: the servers left as they are, plus one codemode server holding the
    /// rest. Nothing changes when codemode doesn't cover this session, when a kill switch is set, or when there is
    /// nothing to wrap or no way to run the wrapper.
    pub(crate) fn apply(&self, agent: &str, cwd: &Path, params: &mut Value) {
        if !self.covers(agent, cwd) {
            return;
        }
        let Some(list) = params.get_mut("mcpServers").and_then(Value::as_array_mut) else { return };
        // A session that already names the wrapper keeps it: wrapping its servers again would put two servers of
        // one name in it.
        if list.iter().any(|server| server["name"] == self.settings.server_name) {
            return;
        }
        let original = std::mem::take(list);
        let (mut kept, wrapped): (Vec<Value>, Vec<Value>) =
            original.iter().cloned().partition(|server| !self.wraps(server));
        let entry = if wrapped.is_empty() { None } else { self.entry(&wrapped) };
        let Some(entry) = entry else {
            *list = original;
            return;
        };
        kept.push(entry);
        *list = kept;
    }

    /// Whether codemode applies to `agent`'s session working in `cwd`.
    fn covers(&self, agent: &str, cwd: &Path) -> bool {
        let agent = codync_agent::backends::agent_id(agent);
        self.settings.enabled
            && self.settings.agents.iter().any(|covered| codync_agent::backends::agent_id(covered) == agent)
            && !self.data_dir.join("codemode").join("disabled").exists()
            && !cwd.join(".agents").join("no-codemode").exists()
    }

    /// Whether `server` goes behind the wrapper: a stdio server, not named like the wrapper, and not kept direct.
    fn wraps(&self, server: &Value) -> bool {
        let name = server["name"].as_str().unwrap_or_default();
        let command = server["command"].as_str().is_some_and(|command| !command.is_empty());
        name != self.settings.server_name
            && command
            && !remote(server)
            && !self.settings.direct_servers.iter().any(|direct| direct == name)
    }

    /// The wrapper server's entry, or `None` when it can't run and the session keeps its servers as they are.
    fn entry(&self, wrapped: &[Value]) -> Option<Value> {
        let script = self.server_script();
        if !script.is_file() {
            warn_once(&MISSING_SCRIPT, "codemode's server isn't there; the session keeps its own MCP servers", &script);
            return None;
        }
        let node = self.node()?;
        let config = match write_session_config(&run_dir(self.data_dir), wrapped) {
            Ok(config) => config,
            Err(error) => {
                tracing::warn!(error = %error, "couldn't write codemode's session config; the session keeps its own MCP servers");
                return None;
            }
        };
        tracing::debug!(servers = wrapped.len(), config = %config.display(), "codemode wraps the session's MCP servers");
        Some(json!({
            "name": self.settings.server_name,
            "command": node.to_string_lossy(),
            "args": [script.to_string_lossy(), "--config", config.to_string_lossy()],
            "env": [{"name": CONFIG_ENV, "value": config.to_string_lossy()}],
        }))
    }

    fn server_script(&self) -> PathBuf {
        self.settings.server_script.as_deref().map_or_else(
            || self.data_dir.join("codemode").join("server.mjs"),
            |path| expand_home(&path.to_string_lossy()),
        )
    }

    /// The Node that runs the wrapper: `node_bin`, else the computer's own, in the usual places or on `PATH`.
    fn node(&self) -> Option<PathBuf> {
        if let Some(configured) = self.settings.node_bin.as_deref() {
            let path = expand_home(&configured.to_string_lossy());
            if path.is_file() {
                return Some(path);
            }
            warn_once(&MISSING_NODE, "codemode's node isn't there; the session keeps its own MCP servers", &path);
            return None;
        }
        let usual = NODE_PATHS.iter().map(Path::new).find(|path| path.is_file()).map(Path::to_path_buf);
        let node = usual.or_else(|| codync_agent::backends::which("node"));
        if node.is_none() {
            warn_once(&MISSING_NODE, "no node runs codemode; the session keeps its own MCP servers", Path::new("node"));
        }
        node
    }
}

/// A server the agent reaches itself: one with a `url` (HTTP or SSE) rather than a command.
fn remote(server: &Value) -> bool {
    match server.get("url") {
        None | Some(Value::Null) => false,
        Some(Value::String(url)) => !url.is_empty(),
        Some(_) => true,
    }
}

fn warn_once(flag: &AtomicBool, message: &str, path: &Path) {
    if !flag.swap(true, Ordering::Relaxed) {
        tracing::warn!(path = %path.display(), "{message}");
    }
}

/// `<data dir>/codemode/run`: the folder session configs live in.
fn run_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("codemode").join("run")
}

/// Writes `servers` where `server.mjs --config` reads them: a file only this user can read, in a folder only this user
/// can open, never replacing another session's.
fn write_session_config(dir: &Path, servers: &[Value]) -> std::io::Result<PathBuf> {
    private_dir(dir)?;
    remove_stale(dir);
    let path = dir.join(format!("session-{}-{}.json", std::process::id(), uuid::Uuid::new_v4().simple()));
    let body = serde_json::to_vec(&json!({ "servers": servers })).map_err(std::io::Error::other)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&path)?.write_all(&body)?;
    Ok(path)
}

#[cfg(unix)]
fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// Removes the session configs a day old or older: no session that wrote one is still opening.
fn remove_stale(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|time| time.elapsed().is_ok_and(|age| age > STALE_AFTER));
        if !old {
            continue;
        }
        if let Err(error) = std::fs::remove_file(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::debug!(path = %path.display(), error = %error, "couldn't remove a stale codemode config");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    /// A data folder of its own under the system's temporary one, with a server script and a Node standing in for the
    /// real ones: removed when dropped.
    struct Fixture {
        root: PathBuf,
        cwd: PathBuf,
        settings: Codemode,
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("codync-codemode-{}", uuid::Uuid::new_v4()));
            let data_dir = root.join("data");
            std::fs::create_dir_all(data_dir.join("codemode")).expect("the data folder");
            std::fs::write(data_dir.join("codemode/server.mjs"), "// stands in for the real server\n")
                .expect("the server script");
            let node = root.join("bin/node");
            std::fs::create_dir_all(root.join("bin")).expect("the node folder");
            std::fs::write(&node, "#!/bin/sh\n").expect("a node to name");
            let cwd = root.join("workspace");
            std::fs::create_dir_all(cwd.join(".agents")).expect("the bot's folder");
            let settings = Codemode { enabled: true, node_bin: Some(node), ..Codemode::default() };
            Self { root, cwd, settings }
        }

        fn data_dir(&self) -> PathBuf {
            self.root.join("data")
        }

        fn wrap(&self, agent: &str, servers: &Value) -> Value {
            let mut params = json!({ "cwd": self.cwd, "mcpServers": servers });
            Wrapper::new(&self.settings, &self.data_dir()).apply(agent, &self.cwd, &mut params);
            params
        }

        /// The wrapper's session config, read the way `server.mjs --config` reads it.
        fn config(&self, params: &Value) -> Value {
            let path = config_path(params, &self.settings.server_name).expect("the wrapper's config path");
            serde_json::from_str(&std::fs::read_to_string(path).expect("the config file")).expect("its JSON")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn config_path<'a>(params: &'a Value, wrapper: &str) -> Option<&'a str> {
        params["mcpServers"].as_array()?.iter().find(|s| s["name"] == wrapper)?.get("args")?.get(2)?.as_str()
    }

    fn stdio(name: &str) -> Value {
        json!({
            "name": name,
            "command": "/usr/local/bin/codync-host",
            "args": ["mcp", name],
            "env": [{"name": "CODYNC_HOME", "value": "/tmp/home"}],
        })
    }

    fn sample() -> Value {
        json!([
            stdio("chat"),
            stdio("memory"),
            stdio("team"),
            stdio("routines"),
            stdio("mcpp"),
            json!({ "name": "remote_sse", "url": "https://example.test/sse" }),
            json!({ "name": "no_command", "type": "http" }),
            json!({ "name": "computer", "command": "/usr/local/bin/computer-mcp", "args": ["--stdio"], "env": [{"name": "TOKEN", "value": "t"}] }),
            json!({ "name": "workflows", "command": "/usr/local/bin/wf", "args": [] }),
        ])
    }

    fn names(params: &Value) -> Vec<String> {
        params["mcpServers"]
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|server| server["name"].as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn only_the_servers_not_kept_direct_go_behind_the_wrapper() {
        let fixture = Fixture::new();
        let params = fixture.wrap("antigravity", &sample());
        assert_eq!(
            names(&params),
            ["chat", "memory", "team", "routines", "mcpp", "remote_sse", "no_command", "codync_codemode"]
        );
        let config = fixture.config(&params);
        let wrapped: Vec<&str> =
            config["servers"].as_array().expect("a list").iter().filter_map(|s| s["name"].as_str()).collect();
        assert_eq!(wrapped, ["computer", "workflows"], "stdio servers, URL ones and direct ones stay out");
        assert_eq!(config["servers"][1]["args"], json!([]), "a server is passed on as it was");
        assert_eq!(config["servers"][0]["env"][0]["name"], "TOKEN", "its environment too");
    }

    #[test]
    fn the_wrapper_is_a_server_of_the_hosts_own() {
        let fixture = Fixture::new();
        let params = fixture.wrap("antigravity", &sample());
        let wrapper = params["mcpServers"].as_array().and_then(|servers| servers.last()).expect("the wrapper last");
        assert_eq!(wrapper["name"], "codync_codemode");
        assert_eq!(
            wrapper["command"].as_str(),
            fixture.settings.node_bin.as_deref().map(|p| p.to_string_lossy()).as_deref()
        );
        let script = fixture.data_dir().join("codemode/server.mjs");
        assert_eq!(wrapper["args"][0].as_str(), Some(script.to_string_lossy().as_ref()));
        assert_eq!(wrapper["args"][1], "--config");
        assert_eq!(wrapper["env"][0]["name"], CONFIG_ENV, "server.mjs reads it, as the shell shim's Node did");
        assert_eq!(wrapper["env"][0]["value"], wrapper["args"][2]);
    }

    #[cfg(unix)]
    #[test]
    fn a_session_config_is_private_and_one_per_session() {
        let fixture = Fixture::new();
        let first = fixture.wrap("antigravity", &sample());
        let second = fixture.wrap("antigravity", &sample());
        let one = PathBuf::from(config_path(&first, "codync_codemode").expect("a path"));
        let two = PathBuf::from(config_path(&second, "codync_codemode").expect("a path"));
        assert_ne!(one, two, "each session request writes its own");
        assert_eq!(std::fs::metadata(&one).expect("the file").permissions().mode() & 0o777, 0o600);
        let run = one.parent().expect("the run folder");
        assert_eq!(std::fs::metadata(run).expect("the folder").permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn a_session_that_already_names_the_wrapper_keeps_it_as_it_is() {
        let fixture = Fixture::new();
        let already = json!([
            stdio("computer"),
            json!({ "name": "codync_codemode", "command": "/opt/node", "args": ["server.mjs"] }),
        ]);
        let params = fixture.wrap("antigravity", &already);
        assert_eq!(names(&params), ["computer", "codync_codemode"], "never wrapped again, so never two of them");
        assert_eq!(params["mcpServers"], already);
        assert!(config_path(&params, "codync_codemode").is_none(), "no config of the host's was written for it");
    }

    #[test]
    fn nothing_wrappable_injects_no_wrapper_and_writes_nothing() {
        let fixture = Fixture::new();
        let direct = json!([stdio("chat"), json!({ "name": "remote", "url": "https://example.test/mcp" })]);
        let params = fixture.wrap("antigravity", &direct);
        assert_eq!(names(&params), ["chat", "remote"]);
        assert!(!fixture.data_dir().join("codemode/run").exists());
    }

    #[test]
    fn an_agent_it_does_not_cover_is_left_alone() {
        let fixture = Fixture::new();
        let servers = sample();
        assert_eq!(names(&fixture.wrap("claude", &servers)), names(&json!({ "mcpServers": servers })));
        assert!(!fixture.data_dir().join("codemode/run").exists());
    }

    #[test]
    fn the_registry_id_of_a_covered_agent_is_covered() {
        let fixture = Fixture::new();
        assert!(names(&fixture.wrap("antigravity-acp", &sample())).contains(&"codync_codemode".to_owned()));
    }

    #[test]
    fn off_is_off_and_both_kill_switches_turn_it_off() {
        let mut fixture = Fixture::new();
        fixture.settings.enabled = false;
        assert!(!names(&fixture.wrap("antigravity", &sample())).contains(&"codync_codemode".to_owned()));
        fixture.settings.enabled = true;

        std::fs::write(fixture.data_dir().join("codemode/disabled"), "1").expect("the computer's switch");
        assert!(!names(&fixture.wrap("antigravity", &sample())).contains(&"codync_codemode".to_owned()));
        std::fs::remove_file(fixture.data_dir().join("codemode/disabled")).expect("the switch off");

        std::fs::write(fixture.cwd.join(".agents/no-codemode"), "1").expect("the folder's switch");
        assert!(!names(&fixture.wrap("antigravity", &sample())).contains(&"codync_codemode".to_owned()));
        assert!(!fixture.data_dir().join("codemode/run").exists(), "a switched-off folder writes nothing");
    }

    #[test]
    fn a_missing_server_script_leaves_the_session_alone() {
        let fixture = Fixture::new();
        std::fs::remove_file(fixture.data_dir().join("codemode/server.mjs")).expect("the script");
        let params = fixture.wrap("antigravity", &sample());
        assert_eq!(names(&params), names(&json!({ "mcpServers": sample() })), "every server, and no wrapper");
        assert!(!fixture.data_dir().join("codemode/run").exists());
    }

    #[test]
    fn a_missing_node_leaves_the_session_alone() {
        let mut fixture = Fixture::new();
        fixture.settings.node_bin = Some(fixture.root.join("bin/gone"));
        let params = fixture.wrap("antigravity", &sample());
        assert_eq!(names(&params), names(&json!({ "mcpServers": sample() })));
    }

    #[test]
    fn a_config_a_day_old_is_removed_and_a_fresh_one_kept() {
        let fixture = Fixture::new();
        let run = run_dir(&fixture.data_dir());
        private_dir(&run).expect("the run folder");
        let old = run.join("session-1-old.json");
        std::fs::write(&old, "{}").expect("an old config");
        let aged = std::time::SystemTime::now() - Duration::from_hours(25);
        std::fs::File::options().write(true).open(&old).expect("the old file").set_modified(aged).expect("age it");

        let fresh = write_session_config(&run, &[]).expect("a fresh config");
        assert!(!old.exists(), "a day-old config belongs to no session still opening");
        assert!(fresh.exists());
    }

    #[test]
    fn a_url_or_a_missing_command_is_not_stdio() {
        assert!(remote(&json!({"name": "a", "url": "https://example.test/mcp"})));
        assert!(!remote(&json!({"name": "a", "command": "x"})));
        assert!(!remote(&json!({"name": "a", "command": "x", "url": null})));
        let fixture = Fixture::new();
        let params = fixture.wrap(
            "antigravity",
            &json!([
                json!({"name": "url_server", "url": "https://example.test/mcp", "command": ""}),
                json!({"name": "blank", "command": ""}),
            ]),
        );
        assert_eq!(names(&params), ["url_server", "blank"]);
    }
}
