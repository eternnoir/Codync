//! `system.toml`'s `[antigravity]` and `[codemode]` through a real host: the command the settings name starts the
//! bot's agent, the bot folder's `.agents/agy-agent` reaches it, and the session's stdio servers go behind codemode.

use common::host::Host;
use serde_json::{Value, json};
use std::path::PathBuf;

/// A value as a list of names, for a session's `mcpServers` or a codemode config's `servers`.
fn names(servers: &Value) -> Vec<String> {
    servers
        .as_array()
        .expect("a list of servers")
        .iter()
        .filter_map(|server| server["name"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn antigravity_starts_from_system_toml_and_its_servers_go_behind_codemode() {
    if common::python_missing() {
        return;
    }
    let mut host = Host::start().await;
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
    let argv: Vec<&str> = started["argv"].as_array().into_iter().flatten().filter_map(Value::as_str).skip(1).collect();
    assert_eq!(argv, ["acp", "--agent", "bare"], "{log:?}");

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
}
