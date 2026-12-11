"""ACP fixture for testing system.toml [antigravity] and [codemode] through a real host.

Reads SYSTEM_TOML_AGENT_MODE (default "cli"):
- "cli": answers initialize as the official Antigravity ACP Server (v1.5.25) with load/resume/list capabilities.
- "unready": answers initialize as Antigravity ACP Server with empty capabilities so readiness check fails.
- "par": answers initialize as the registry antigravity-acp build (v1.5.2).
"""
import json
import os
import sys


def send(value):
    print(json.dumps({"jsonrpc": "2.0", **value}), flush=True)


mode = os.environ.get("SYSTEM_TOML_AGENT_MODE", "cli")

with open(os.path.join(os.getcwd(), "requests.jsonl"), "a", encoding="utf-8") as log:
    log.write(json.dumps({"method": "start", "mode": mode, "argv": sys.argv}) + "\n")

for line in sys.stdin:
    message = json.loads(line)
    if "method" not in message:
        continue
    with open(os.path.join(os.getcwd(), "requests.jsonl"), "a", encoding="utf-8") as log:
        log.write(json.dumps({"method": message["method"], "params": message.get("params")}) + "\n")
    method = message["method"]
    if method == "initialize":
        if mode == "unready":
            result = {
                "protocolVersion": 1,
                "agentInfo": {"name": "Antigravity ACP Server", "version": "1.5.25"},
                "agentCapabilities": {},
            }
        elif mode == "par":
            result = {
                "protocolVersion": 1,
                "agentInfo": {"name": "antigravity-acp", "version": "1.5.2"},
                "agentCapabilities": {},
            }
        else:
            result = {
                "protocolVersion": 1,
                "agentInfo": {"name": "Antigravity ACP Server", "version": "1.5.25"},
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {"load": {}, "resume": {}, "list": {}},
                },
            }
        send({"id": message["id"], "result": result})
    elif method == "session/list":
        send({"id": message["id"], "result": {"sessions": []}})
    elif method == "session/new":
        send({"id": message["id"], "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        send(
            {
                "method": "session/update",
                "params": {
                    "sessionId": "s1",
                    "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hello."}},
                },
            }
        )
        send({"id": message["id"], "result": {"stopReason": "end_turn"}})
    elif "id" in message:
        send({"id": message["id"], "error": {"code": -32601, "message": "not supported"}})
