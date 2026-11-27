# System settings (`system.toml`)

The host reads `system.toml` from its data folder (`~/.codync/system.toml`; `CODYNC_HOME` or the Dev app's folder
when those apply) once at start-up. Every setting is optional and defaults to the value below, so a missing file
changes nothing. A file that can't be read or parsed, or that names an unknown setting or section, is logged and
ignored as a whole: the host starts with the defaults. Restart the host after editing it. When long chats are
summarized is each bot's own setting (**Summarize long chats**, [design](../design/bot-memory.md#compaction)), not
part of this file.

Code: `host/src/system_config.rs` (`SystemConfig`), passed around as `Hub::system`.

## `[team]`

Bot messages and background tasks ([conversation runtime](../architecture/conversation-runtime.md)). The Continue
notice names the limit; at a limit other than 8 its text is in English, since the apps translate only Codync's own.

| Setting | Default | Meaning |
| --- | --- | --- |
| `max_request_hops` | `8` | Handoffs in one chain of bot requests (`message_bot`) before the user must press Continue |
| `max_work_hops` | `8` | Background tasks (`add_task`) added in a row without the user before the user must press Continue |
| `max_pending_messages` | `64` | Bot messages waiting across all bots |
| `max_pending_messages_per_sender` | `16` | Bot messages one bot may have waiting |

## Example

```toml
[team]
max_request_hops = 4
```
