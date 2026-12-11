//! `system.toml`'s `[antigravity]` and `[codemode]` through a real host: both with an explicit `command`
//! override and with upstream #660 auto-detection, `.agents/agy-agent` validation, registry fallback exclusion, and
//! codemode's 0600 session wrapper config.

use common::host::Host;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

fn names(servers: &Value) -> Vec<String> {
    servers
        .as_array()
        .expect("a list of servers")
        .iter()
        .filter_map(|server| server["name"].as_str().map(str::to_owned))
        .collect()
}

fn argv_args(entry: &Value) -> Vec<&str> {
    entry["argv"].as_array().into_iter().flatten().filter_map(Value::as_str).skip(1).collect()
}

#[cfg(unix)]
fn executable(file: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(file.parent().expect("parent folder")).expect("create folder");
    std::fs::write(file, script).expect("write executable script");
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).expect("chmod executable");
}

#[cfg(unix)]
fn fixture_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/system_toml_agent.py")
}

#[cfg(unix)]
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

#[tokio::test]
async fn antigravity_starts_from_system_toml_and_its_servers_go_behind_codemode() {
    if common::python_missing() {
        return;
    }
    let root = std::env::temp_dir().join(format!("codync-system-toml-home-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("fake home");
    let mut host =
        Host::start_with(&[("HOME", root.as_os_str()), ("ZDOTDIR", root.as_os_str()), ("GEMINI_HOME", OsStr::new(""))])
            .await;
    // A `server.mjs` and a Node of the test's own: the host only needs them to be there, and the fixture agent never
    // starts the wrapper, so the session config stays for the test to read.
    let codemode = host.home.join("codemode");
    std::fs::create_dir_all(&codemode).expect("codemode's folder");
    std::fs::write(codemode.join("server.mjs"), "// stands in for the Node MCP server\n").expect("its server");
    std::fs::write(codemode.join("node"), "#!/bin/sh\n").expect("a node to name");
    let settings = format!(
        "[antigravity]\ncommand = {:?}\n\n[codemode]\nenabled = true\nnode_bin = {:?}\n",
        common::fixture_command("system_toml_agent.py", ""),
        codemode.join("node")
    );
    host.restart(move |home| {
        std::fs::write(home.join("system.toml"), settings).expect("the settings");
    })
    .await;
    let bot = host
        .call("createBot", json!({"name": "Antigravity", "backend": "antigravity", "connectors": [], "notify": false}))
        .await["bot"]["id"]
        .as_str()
        .expect("createBot answers the new bot")
        .to_owned();
    let folder = host.workspace(&bot).join(".agents");
    std::fs::create_dir_all(&folder).expect("the bot's agent folder");
    std::fs::write(folder.join("agy-agent"), "  bare  \n").expect("the folder's agent");

    host.reply(&bot, "hello").await;

    let log = host.log(&bot, "requests.jsonl");
    let started = log.iter().find(|entry| entry["method"] == "start").expect("the agent logged its command line");
    assert_eq!(argv_args(started), ["acp", "--app-data-dir", "antigravity-acp", "--agent", "bare"], "{log:?}");

    let opened = log.iter().find(|entry| entry["method"] == "session/new").expect("the session it opened");
    let servers = &opened["params"]["mcpServers"];
    // `chat`, `team`, `memory` and `routines` are the thin servers `[codemode]` keeps direct by default; the
    // `connectors` and `workflows` servers go behind the wrapper.
    assert_eq!(names(servers), ["chat", "team", "memory", "routines", "codync_codemode"]);
    let wrapper = servers.as_array().expect("servers").last().expect("the wrapper last");
    assert_eq!(wrapper["command"], codemode.join("node").to_string_lossy().as_ref());
    let config = PathBuf::from(wrapper["args"][2].as_str().expect("the config path"));
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&config).expect("the config")).expect("JSON");
    assert_eq!(names(&written["servers"]), ["connectors", "workflows"], "the rest go inside");
    assert!(written["servers"][0]["env"][0]["name"].is_string(), "a wrapped server keeps its environment");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&config).expect("the file").permissions().mode() & 0o777, 0o600);
    }
    drop(host);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn autodetected_antigravity_cli_reads_agent_file_without_command_override() {
    if common::python_missing() {
        return;
    }
    let root = std::env::temp_dir().join(format!("codync-system-toml-auto-{}", uuid::Uuid::new_v4()));
    let [home, bin] = ["home", "bin"].map(|dir| root.join(dir));
    std::fs::create_dir_all(&home).expect("fake home");
    let fixture = shell_quote(&fixture_script());
    executable(
        &bin.join("agy"),
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo '1.5.25'; exit 0; fi\nexec {} -X utf8 -u {fixture} \"$@\"\n",
            common::python()
        ),
    );
    let host = Host::start_with(&[
        (common::PATH_FIRST, bin.as_os_str()),
        ("HOME", home.as_os_str()),
        ("ZDOTDIR", home.as_os_str()),
        ("SHELL", OsStr::new("/bin/sh")),
        ("GEMINI_HOME", OsStr::new("")),
    ])
    .await;

    let create_bot = |name: &str| {
        let host = &host;
        let name = name.to_owned();
        async move {
            host.call("createBot", json!({"name": name, "backend": "antigravity", "connectors": [], "notify": false}))
                .await["bot"]["id"]
                .as_str()
                .expect("createBot answers id")
                .to_owned()
        }
    };

    let bot_valid = create_bot("AutoValid").await;
    let agents_dir = host.workspace(&bot_valid).join(".agents");
    std::fs::create_dir_all(&agents_dir).expect("bot_valid .agents");
    std::fs::write(agents_dir.join("agy-agent"), "bare\n").expect("valid agy-agent");
    host.reply(&bot_valid, "hello").await;
    let log_valid = host.log(&bot_valid, "requests.jsonl");
    let start_valid = log_valid.iter().find(|entry| entry["method"] == "start").expect("valid start entry");
    assert_eq!(
        argv_args(start_valid),
        ["acp", "--app-data-dir", "antigravity-acp", "--agent", "bare"],
        "{log_valid:?}"
    );

    let bot_invalid = create_bot("AutoInvalid").await;
    let agents_dir = host.workspace(&bot_invalid).join(".agents");
    std::fs::create_dir_all(&agents_dir).expect("bot_invalid .agents");
    std::fs::write(agents_dir.join("agy-agent"), "--dangerously-skip-permissions\n").expect("invalid agy-agent");
    host.reply(&bot_invalid, "hello").await;
    let log_invalid = host.log(&bot_invalid, "requests.jsonl");
    let start_invalid = log_invalid.iter().find(|entry| entry["method"] == "start").expect("invalid start entry");
    assert_eq!(argv_args(start_invalid), ["acp", "--app-data-dir", "antigravity-acp"], "{log_invalid:?}");

    drop(host);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn registry_fallback_never_receives_agent_flag() {
    if common::python_missing() {
        return;
    }
    let root = std::env::temp_dir().join(format!("codync-system-toml-fallback-{}", uuid::Uuid::new_v4()));
    let home = root.join("home");
    std::fs::create_dir_all(&home).expect("fake home");
    let fixture = shell_quote(&fixture_script());
    let unready_agy = root.join("unready-agy");
    executable(
        &unready_agy,
        &format!("#!/bin/sh\nSYSTEM_TOML_AGENT_MODE=unready exec {} -X utf8 -u {fixture} \"$@\"\n", common::python()),
    );
    let platform = codync_agent::registry::platform().expect("supported test platform").to_owned();
    let mut host = Host::start_with(&[
        ("HOME", home.as_os_str()),
        ("ZDOTDIR", home.as_os_str()),
        ("SHELL", OsStr::new("/bin/sh")),
        ("GEMINI_HOME", OsStr::new("")),
        ("HTTPS_PROXY", OsStr::new("http://127.0.0.1:1")),
        ("https_proxy", OsStr::new("http://127.0.0.1:1")),
        ("NO_PROXY", OsStr::new("127.0.0.1,localhost")),
        ("no_proxy", OsStr::new("127.0.0.1,localhost")),
    ])
    .await;

    let unready_cmd = unready_agy.to_string_lossy().into_owned();
    let py = common::python().to_owned();
    host.restart(move |data_dir| {
        let mut binary = serde_json::Map::new();
        binary.insert(platform, json!({"cmd": "par-server", "archive": "https://example.invalid/a.tgz"}));
        let registry = json!({"agents": [{
            "id": "antigravity-acp",
            "name": "Antigravity ACP",
            "version": "1.5.2",
            "distribution": {"binary": binary},
        }]});
        std::fs::write(data_dir.join("registry.json"), registry.to_string()).expect("registry.json");

        let install_dir = data_dir.join("agents/antigravity-acp/1.5.2");
        executable(
            &install_dir.join("par-server"),
            &format!("#!/bin/sh\nSYSTEM_TOML_AGENT_MODE=par exec {py} -X utf8 -u {fixture} \"$@\"\n"),
        );
        std::fs::write(install_dir.join(".installed"), "").expect(".installed marker");
        std::fs::write(data_dir.join("system.toml"), format!("[antigravity]\ncommand = {unready_cmd:?}\n"))
            .expect("system.toml");
    })
    .await;

    let bot = host
        .call("createBot", json!({"name": "FallbackBot", "backend": "antigravity", "connectors": [], "notify": false}))
        .await["bot"]["id"]
        .as_str()
        .expect("createBot answers id")
        .to_owned();
    let agents_dir = host.workspace(&bot).join(".agents");
    std::fs::create_dir_all(&agents_dir).expect("workspace .agents");
    std::fs::write(agents_dir.join("agy-agent"), "bare\n").expect("agy-agent");

    host.reply(&bot, "hello").await;

    let log = host.log(&bot, "requests.jsonl");
    let starts: Vec<&Value> = log.iter().filter(|entry| entry["method"] == "start").collect();
    assert_eq!(starts.len(), 2, "expected CLI failure followed by registry fallback: {log:?}");

    assert_eq!(starts[0]["mode"], "unready");
    assert_eq!(argv_args(starts[0]), ["acp", "--app-data-dir", "antigravity-acp", "--agent", "bare"]);

    assert_eq!(starts[1]["mode"], "par");
    let par_args = argv_args(starts[1]);
    assert!(
        !par_args
            .iter()
            .any(|arg| *arg == "--agent" || *arg == "bare" || *arg == "--app-data-dir" || *arg == "--gemini-dir"),
        "registry fallback must never receive CLI flags: {par_args:?}"
    );

    drop(host);
    let _ = std::fs::remove_dir_all(&root);
}
