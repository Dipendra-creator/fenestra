#!/usr/bin/env python3
"""A stand-in for Claude Code's stream-JSON mode, for Fenestra's tests.

It speaks the same protocol as `claude -p --input-format stream-json
--output-format stream-json --permission-prompt-tool stdio`, without a model:
for each message it asks permission to run `df -h /`, runs it if allowed,
and reports. It never contacts any service.
"""
import json
import subprocess
import sys
import uuid

if "--version" in sys.argv:
    print("0.0.0 (fake Claude Code for tests)")
    sys.exit(0)

session = str(uuid.uuid4())
started = False


def out(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def read():
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    return json.loads(line)


while True:
    msg = read()
    t = msg.get("type")
    if t == "control_request":
        sub = msg.get("request", {}).get("subtype")
        out({"type": "control_response", "response": {"subtype": "success", "request_id": msg.get("request_id"), "response": {}}})
        continue
    if t != "user":
        continue
    if not started:
        out({"type": "system", "subtype": "init", "session_id": session, "model": "fake-model", "cwd": __import__("os").getcwd(), "tools": ["Bash"]})
        started = True
    text = "".join(b.get("text", "") for b in msg["message"]["content"] if isinstance(b, dict))
    out({"type": "assistant", "message": {"content": [{"type": "text", "text": f"You said: {text}. I'll check the disk."}]}, "session_id": session})
    out({"type": "control_request", "request_id": "perm-1", "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "df -h /"}}})
    while True:
        ans = read()
        if ans.get("type") == "control_response":
            break
    behavior = ans["response"]["response"].get("behavior")
    if behavior == "allow":
        out({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "tool-1", "name": "Bash", "input": {"command": "df -h /"}}]}, "session_id": session})
        res = subprocess.run(["df", "-h", "/"], capture_output=True, text=True)
        out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tool-1", "content": res.stdout, "is_error": False}]}, "session_id": session})
        out({"type": "assistant", "message": {"content": [{"type": "text", "text": "The disk is fine."}]}, "session_id": session})
        out({"type": "result", "subtype": "success", "is_error": False, "result": "The disk is fine.", "total_cost_usd": 0.0, "session_id": session})
    else:
        out({"type": "assistant", "message": {"content": [{"type": "text", "text": "Okay, I won't run it."}]}, "session_id": session})
        out({"type": "result", "subtype": "success", "is_error": False, "result": "Okay, I won't run it.", "total_cost_usd": 0.0, "session_id": session})
