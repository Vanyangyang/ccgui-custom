"""Offline Claude/AGY/Cursor role fixtures; no real model or account is used.

Claude sends only to a loopback HTTP stub. AGY only initializes ACP. Cursor only
lists the synthetic MCP server/tools. All configuration and MCP data are fake.
"""
import argparse
import http.server
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
import time


MCP = '''import sys,json
for line in sys.stdin:
 r=json.loads(line)
 if "id" not in r: continue
 method=r.get("method")
 if method=="initialize":
  value={"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"offline-fixture","version":"1"}}
 elif method=="tools/list":
  value={"tools":[{"name":name,"description":"offline fixture","inputSchema":{"type":"object","properties":{}}} for name in ["workspace_read","workspace_execute","task_spawn"]]}
 else:
  value={"isError":True,"content":[{"type":"text","text":"Offline fixture never executes tools"}]}
 print(json.dumps({"jsonrpc":"2.0","id":r["id"],"result":value}),flush=True)
'''


def spawn(command, root, env, **kwargs):
    return subprocess.Popen(command, cwd=root, env=env,
                            creationflags=0x08000000 if os.name == "nt" else 0, **kwargs)


def fixture_mcp(root):
    script = root / "offline_mcp.py"
    script.write_text(MCP, encoding="utf-8")
    return {"command": sys.executable, "args": [str(script)]}


def claude_probe(binary):
    captured = queue.Queue()

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))))
            if "/v1/messages" in self.path and "count_tokens" not in self.path:
                captured.put([tool.get("name") for tool in body.get("tools", [])])
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"type":"error","error":{"type":"invalid_request_error","message":"offline fixture"}}')

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    result = []
    try:
        for native, mode in [("AskUserQuestion", "default"),
                             ("Read,Grep,Glob,Edit,Write,AskUserQuestion", "acceptEdits")]:
            with tempfile.TemporaryDirectory(prefix="ccgui-claude-role-") as temporary:
                root = Path(temporary)
                env = dict(os.environ)
                for key in ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_USE_BEDROCK",
                            "CLAUDE_CODE_USE_VERTEX", "CLAUDE_CODE_USE_FOUNDRY"]:
                    env.pop(key, None)
                env.update(CLAUDE_CONFIG_DIR=str(root), ANTHROPIC_API_KEY="offline-fixture",
                           ANTHROPIC_BASE_URL=f"http://127.0.0.1:{server.server_port}",
                           CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC="1")
                command = [binary, "-p", "offline fixture", "--model", "claude-sonnet-4-6",
                           "--strict-mcp-config", "--mcp-config", json.dumps({"mcpServers": {"ccgui": fixture_mcp(root)}}),
                           "--setting-sources", "", "--tools", native, "--permission-mode", mode,
                           "--settings", '{"disableAllHooks":true,"apiKeyHelper":"","ultracode":false}',
                           "--allowedTools", "mcp__ccgui__workspace_read", "mcp__ccgui__workspace_execute", "mcp__ccgui__task_spawn"]
                process = spawn(command, root, env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                try:
                    tools = captured.get(timeout=30)
                    expected = {"mcp__ccgui__workspace_read", "mcp__ccgui__workspace_execute", "mcp__ccgui__task_spawn"}
                    if mode == "acceptEdits":
                        expected |= {"Read", "Glob", "Grep", "Edit", "Write"}
                    assert set(tools) == expected, f"Unexpected Claude tool surface: {tools}"
                    result.append({"mode": mode, "tools": tools})
                finally:
                    process.terminate()
                    process.wait(timeout=10)
    finally:
        server.shutdown()
        server.server_close()
    return result


def agy_probe(binary):
    with tempfile.TemporaryDirectory(prefix="ccgui-agy-role-") as temporary:
        root = Path(temporary)
        app = root / ".gemini" / "antigravity-cli"
        app.mkdir(parents=True)
        (app / "settings.json").write_text(json.dumps({"agentMode": "plan", "toolPermission": "strict",
            "permissions": {"deny": ["command(*)", "read_file(*)", "write_file(*)"]}}), encoding="utf-8")
        env = dict(os.environ)
        for key in ["GEMINI_DIR", "GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL"]:
            env.pop(key, None)
        env.update(HOME=str(root), USERPROFILE=str(root), AGY_CLI_DISABLE_AUTO_UPDATE="1")
        process = spawn([binary, "--sandbox", "acp", "--stdio"], root, env,
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        responses = queue.Queue()

        def reader():
            for line in process.stdout:
                responses.put(json.loads(line))

        threading.Thread(target=reader, daemon=True).start()
        try:
            process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": 1, "clientCapabilities": {"fs": {"readTextFile": True, "writeTextFile": True}},
                "clientInfo": {"name": "ccgui-offline-role", "version": "1"}}}) + "\n")
            process.stdin.flush()
            response = responses.get(timeout=20)
            assert response.get("id") == 1 and "error" not in response, "AGY offline initialize rejected"
            return {"agent": response["result"]["agentInfo"], "scope": "initialize only; no session/prompt"}
        finally:
            process.terminate()
            process.wait(timeout=10)


def cursor_probe(node, entry):
    with tempfile.TemporaryDirectory(prefix="ccgui-cursor-role-") as temporary:
        root = Path(temporary)
        home = root / "home"
        config = home / ".cursor"
        config.mkdir(parents=True)
        (config / "cli-config.json").write_text(json.dumps({"version": 1, "editor": {"vimMode": False},
            "approvalMode": "allowlist", "permissions": {"allow": ["Mcp(ccgui:*)"],
                "deny": ["Shell(*)", "Read(**)", "Write(**)", "WebFetch(*)"]}}), encoding="utf-8")
        (config / "mcp.json").write_text(json.dumps({"mcpServers": {"ccgui": fixture_mcp(root)}}), encoding="utf-8")
        env = dict(os.environ)
        env.update(CURSOR_CONFIG_DIR=str(config), HOME=str(home), USERPROFILE=str(home))
        outputs = []
        try:
            for suffix in [["--version"], ["mcp", "list"], ["mcp", "list-tools", "ccgui"]]:
                command = [node, entry, "--mode", "plan", "--sandbox", "enabled"] + suffix
                process = spawn(command, root, env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                stdout, _ = process.communicate(timeout=30)
                assert process.returncode == 0, f"Cursor offline {suffix} rejected"
                if suffix == ["mcp", "list"]:
                    assert stdout.strip() == "ccgui: ready", "Cursor discovered an inherited MCP server"
                if suffix == ["mcp", "list-tools", "ccgui"]:
                    for name in ["workspace_read", "workspace_execute", "task_spawn"]:
                        assert name in stdout, f"Cursor did not expose {name}"
                outputs.append({"command": suffix, "output": stdout.strip()})
        finally:
            # Native telemetry/worker handles may finish shortly after CLI exit.
            time.sleep(2)
        return outputs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--claude-bin")
    parser.add_argument("--agy-bin")
    parser.add_argument("--cursor-node")
    parser.add_argument("--cursor-entry")
    args = parser.parse_args()
    result = {}
    if args.claude_bin:
        result["claude"] = claude_probe(args.claude_bin)
    if args.agy_bin:
        result["agy"] = agy_probe(args.agy_bin)
    if args.cursor_node and args.cursor_entry:
        result["cursor"] = cursor_probe(args.cursor_node, args.cursor_entry)
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
