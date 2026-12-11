# System settings (`system.toml`)

The host reads `system.toml` from its data folder (`~/.codync/system.toml`; `CODYNC_HOME` or the Dev app's folder
when those apply) once at start-up. Every setting is optional and defaults to the value below, so a missing file
changes nothing. A file that can't be read or parsed, or that names an unknown setting or section, is logged and
ignored as a whole: the host starts with the defaults. Restart the host after editing it. When long chats are
summarized is each bot's own setting (**Summarize long chats**, [design](../design/bot-memory.md#compaction)), not
part of this file.

Code: `host/src/system_config.rs` (`SystemConfig`), passed around as `Hub::system`; the two agent sections are read
by `host/src/agent/antigravity.rs` and `host/src/agent/codemode.rs`. A path in this file (`command`'s first word,
`server_script`, `node_bin`) may start with `~/` for the home folder.

Only `[antigravity]` and `[codemode]` belong in this file: bot-message and background-task limits are Codync's own
(upstream sets them), so a file that still names a `[team]` section is ignored as a whole. **Remove `[team]`** (and
any other section this page doesn't list) when moving to this build.

## `[antigravity]`

Optional overrides for Google Antigravity's `agy` CLI launch on top of Codync's built-in support
(`codync_agent::backends::antigravity`, [Antigravity](../upstream-agents/antigravity.md#which-server)).

Unset, Codync auto-detects `agy` on `PATH` or `~/.local/bin/agy` (`>= 1.5.5`), passes `--gemini-dir` and
`--app-data-dir antigravity-acp` for per-profile login isolation, and falls back to the registry build
(`antigravity-acp`) when `agy` is missing, too old, can't read a registry login, or fails readiness checks. When
`command` is set, Codync uses that command as the `agy` CLI candidate while preserving per-profile login isolation,
stale `gemini-api-key` auth state cleanup, and fallback to the registry build.

`/usage` readings run directly against `antigravity-acp` (because `agy acp` has no `/usage` command) and are
unaffected by `[antigravity]`.

| Setting | Default | Meaning |
| --- | --- | --- |
| `command` | none (built-in `agy` detection) | Optional override for the `agy` CLI binary or command line, such as `~/.local/bin/agy` (a leading `~` is the home folder) |
| `args` | none (built-in `acp [--gemini-dir <dir>] --app-data-dir antigravity-acp`) | Optional arguments used instead of Codync's built-in `agy acp` flags when `command` is set |
| `read_agent_file` | `true` | On any `agy acp` CLI launch (`Server::Cli`), reads `agent_file` in the session's working folder and passes `--agent <name>` (unless `--agent` is already present) |
| `agent_file` | `".agents/agy-agent"` | Relative path under the working folder whose first trimmed line names the agent |

`--agent <name>` is injected only for `agy` CLI launches in bot sessions and background `oneshot` workspaces, never
in auth/model probes (`probe` has no `cwd`) and never when falling back to the registry `antigravity-acp` `.par`
build. Agent names are validated to start with an ASCII alphanumeric character and contain only `[A-Za-z0-9_.-]`
(at most 128 characters, no `..`); invalid names are logged and ignored.

## `[codemode]`

Codemode puts a session's MCP servers behind one small server of its own (`codemode_search` and `codemode_execute`,
which reach the others from JS), for agents that keep few tools or list them badly: Gemini and Antigravity refuse a
session with too many servers. Each wrapped server still runs as the host passes it, with its own arguments,
environment and folder. Off unless enabled, so nothing changes for a host that doesn't set it.

| Setting | Default | Meaning |
| --- | --- | --- |
| `enabled` | `false` | Whether a covered agent's sessions get the wrapper |
| `agents` | `["antigravity"]` | Agents it covers, by id or registry id (`antigravity` covers `antigravity-acp`); so far only agents the host passes session servers to gain anything |
| `direct_servers` | `["chat", "memory", "team", "routines", "mcpp"]` | Servers mounted as they are instead of being wrapped, by name |
| `server_name` | `"codync_codemode"` | What the wrapper is called in the session; a session that already has a server of this name is left as it is, never wrapped twice |
| `server_script` | `<data dir>/codemode/server.mjs` | The Node MCP server that holds the wrapped servers |
| `node_bin` | the computer's own Node | `node` for `server.mjs`: `/opt/homebrew/bin/node`, then `/usr/local/bin/node`, then `PATH` |

Only stdio servers are wrapped: one with a command and no `url`. An HTTP or SSE server, a server named in
`direct_servers`, and the wrapper itself stay mounted directly. A session with nothing to wrap gets no wrapper at
all. If `server_script` or `node_bin` is missing, the host logs it once and leaves the session's servers as they are,
rather than giving it a server that can't start.

Two kill switches turn it off for a session, and are checked at every session request: the computer's
`<data dir>/codemode/disabled`, and a bot's own `<bot folder>/.agents/no-codemode`.

A session's wrapped servers are written to `<data dir>/codemode/run/session-<pid>-<uuid>.json` (folder `0700`, file
`0600`), in the shape `server.mjs --config` reads: `{"servers": [...]}`. That server removes the file as it starts;
one a session never started is removed after a day.

Codemode previously ran from an external shell and Python wrapper around the agent (`acp_mcp_wrap.py` between
Codync and `agy`, and `agy_acp_server.par` replaced by a shim that started the installed CLI). The host now writes
the same request itself, so a new `antigravity-acp` build or a reinstall no longer loses it. `server.mjs` is still
what the host runs; the wrapper's other files (`acp_mcp_wrap.py`, `mcp_schema_fix.py`, `install-shim.sh` and the
replaced `.par`) are unused, and the original build is still the shim's `.par.orig`.

## Example

```toml
[antigravity]
# Optional: omit `command` to use Codync's built-in `agy` detection while keeping `.agents/agy-agent` injection.
command = "~/.local/bin/agy"

[codemode]
enabled = true
```
