"""ACP fixture for a bot whose agent `system.toml` names the command of: the host's `[antigravity]`.

Its first line of `requests.jsonl` is its own command line, so a test sees what the host started it with (`acp
--agent <name>`); every request follows, as the other fixtures log them. A prompt is answered and ends its turn.
"""
import json
import os
import sys

def send(value):
    print(json.dumps({"jsonrpc": "2.0", **value}), flush=True)

with open(os.path.join(os.getcwd(), "requests.jsonl"), "a") as log:
    log.write(json.dumps({"method": "start", "argv": sys.argv}) + "\n")

for line in sys.stdin:
    message = json.loads(line)
    if "method" not in message:
        continue
    with open(os.path.join(os.getcwd(), "requests.jsonl"), "a") as log:
        log.write(json.dumps({"method": message["method"], "params": message.get("params")}) + "\n")
    method = message["method"]
    if method == "initialize":
        send({"id": message["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})
    elif method == "session/new":
        send({"id": message["id"], "result": {"sessionId": "s1"}})
    elif method == "session/prompt":
        send({"method": "session/update", "params": {"sessionId": "s1", "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hello."}}}})
        send({"id": message["id"], "result": {"stopReason": "end_turn"}})
    elif "id" in message:
        send({"id": message["id"], "error": {"code": -32601, "message": "not supported"}})
