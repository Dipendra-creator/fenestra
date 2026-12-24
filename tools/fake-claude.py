#!/usr/bin/env python3
"""A stand-in for Claude Code's stream-JSON mode, for Fenestra's tests.

It speaks the same protocol as `claude -p --input-format stream-json
--output-format stream-json --permission-prompt-tool stdio`, without a model:
for each message it asks permission to run `df -h /`, runs it if allowed,
and reports. With Fenestra's in-process MCP server (`--mcp-config` with an
"sdk" server), it does the MCP handshake, and a message that mentions
"workspace" calls Fenestra's open_app tool instead. It never contacts any
service.

Sign-in is pretended with a marker file: `claude auth status --json` says
signed in when ~/.fake-claude-signed-in exists, and messages fail with Claude
Code's "Not logged in" error when it doesn't.
"""
import json
import os
import subprocess
import sys
import uuid

MARKER = os.path.expanduser("~/.fake-claude-signed-in")

if "--version" in sys.argv:
    print("0.0.0 (fake Claude Code for tests)")
    sys.exit(0)

if sys.argv[1:3] == ["auth", "status"]:
    signed = os.path.exists(MARKER)
    print(json.dumps({"loggedIn": signed, "authMethod": "claude.ai" if signed else "none"}))
    sys.exit(0 if signed else 1)

mcp = "--mcp-config" in sys.argv and '"sdk"' in sys.argv[sys.argv.index("--mcp-config") + 1]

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


pending = []


def ask(request):
    """Sends a control request and waits for its answer."""
    rid = str(uuid.uuid4())
    out({"type": "control_request", "request_id": rid, "request": request})
    while True:
        m = read()
        if m.get("type") == "control_response" and m["response"].get("request_id") == rid:
            return m["response"].get("response", {})
        if m.get("type") == "control_request":
            out({"type": "control_response", "response": {"subtype": "success", "request_id": m.get("request_id"), "response": {}}})
        else:
            pending.append(m)


def mcp_call(method, params, mid):
    msg = {"jsonrpc": "2.0", "method": method, "params": params}
    if mid is not None:
        msg["id"] = mid
    r = ask({"subtype": "mcp_message", "server_name": "fenestra", "message": msg})
    return r.get("mcp_response", {})


tools = []


def next_msg():
    return pending.pop(0) if pending else read()


while True:
    msg = next_msg()
    t = msg.get("type")
    if t == "control_request":
        sub = msg.get("request", {}).get("subtype")
        out({"type": "control_response", "response": {"subtype": "success", "request_id": msg.get("request_id"), "response": {}}})
        continue
    if t != "user":
        continue
    if not started:
        if mcp:
            mcp_call("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}}, 0)
            mcp_call("notifications/initialized", {}, None)
            tools = [t["name"] for t in mcp_call("tools/list", {}, 1).get("result", {}).get("tools", [])]
        out({"type": "system", "subtype": "init", "session_id": session, "model": "fake-model", "cwd": os.getcwd(), "tools": ["Bash"] + ["mcp__fenestra__" + t for t in tools]})
        started = True
    content = msg["message"]["content"]
    if isinstance(content, str):
        text = content
    else:
        text = "".join(b.get("text", "") for b in content if isinstance(b, dict))
    if not os.path.exists(MARKER):
        out({"type": "assistant", "message": {"content": [{"type": "text", "text": "Not logged in · Please run /login"}]}, "session_id": session})
        out({"type": "result", "subtype": "success", "is_error": True, "result": "Not logged in · Please run /login", "session_id": session})
        continue
    if "workspace" in text and "open_app" in tools:
        out({"type": "assistant", "message": {"content": [{"type": "text", "text": "Opening Terminal."}]}, "session_id": session})
        perm = ask({"subtype": "can_use_tool", "tool_name": "mcp__fenestra__open_app", "input": {"app": "terminal"}})
        if perm.get("behavior") == "allow":
            out({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "tool-2", "name": "mcp__fenestra__open_app", "input": {"app": "terminal"}}]}, "session_id": session})
            r = mcp_call("tools/call", {"name": "open_app", "arguments": {"app": "terminal"}}, 2)
            said = "".join(c.get("text", "") for c in r.get("result", {}).get("content", []))
            out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "tool-2", "content": said}]}, "session_id": session})
            done = "Terminal is open."
        else:
            done = "I couldn't open Terminal."
        out({"type": "assistant", "message": {"content": [{"type": "text", "text": done}]}, "session_id": session})
        out({"type": "result", "subtype": "success", "is_error": False, "result": done, "total_cost_usd": 0.0, "session_id": session})
        continue
    out({"type": "assistant", "message": {"content": [{"type": "text", "text": f"You said: {text}. I'll check the disk."}]}, "session_id": session})
    out({"type": "control_request", "request_id": "perm-1", "request": {"subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "df -h /"}}})
    while True:
        ans = next_msg()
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
