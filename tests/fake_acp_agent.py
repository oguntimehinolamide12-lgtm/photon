#!/usr/bin/env python3
"""FakeACP agent — minimal Agent Client Protocol fixture over stdio.

Speaks just enough JSON-RPC 2.0 to exercise Photon's ACP driver:
initialize -> session/new -> session/prompt (two update chunks) -> result,
then exits 0 on stdin EOF (one-shot semantics for the v1 driver).
"""
import json
import sys


def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def main() -> int:
    session_id = None
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        method = msg.get("method")
        msg_id = msg.get("id")
        if method == "initialize":
            send({"jsonrpc": "2.0", "id": msg_id,
                  "result": {"protocolVersion": 1, "agentCapabilities": {}}})
        elif method == "session/new":
            session_id = "fake-session-1"
            send({"jsonrpc": "2.0", "id": msg_id, "result": {"sessionId": session_id}})
        elif method == "session/prompt":
            prompt = ""
            for block in msg.get("params", {}).get("prompt", []):
                if block.get("type") == "text":
                    prompt = block.get("text", "")
            for chunk in ["hello ", "from fake acp"]:
                send({"jsonrpc": "2.0", "method": "session/update",
                      "params": {"sessionId": session_id,
                                 "update": {"sessionUpdate": "agent_message_chunk",
                                            "content": {"type": "text", "text": chunk}}}})
            send({"jsonrpc": "2.0", "method": "session/update",
                  "params": {"sessionId": session_id,
                             "update": {"sessionUpdate": "agent_message",
                                        "content": {"type": "text", "text": f"echo: {prompt}"}}}})
            send({"jsonrpc": "2.0", "id": msg_id, "result": {"stopReason": "end_turn"}})
        elif msg_id is not None:
            send({"jsonrpc": "2.0", "id": msg_id,
                  "error": {"code": -32601, "message": f"method not found: {method}"}})
    return 0


if __name__ == "__main__":
    sys.exit(main())
