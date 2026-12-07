"""Offline native Codex role probe. No account or external model is used.

Run: python src-tauri/src/engine/role_policy_probe.py --bin /path/to/codex
The temporary provider points exclusively at an in-process loopback HTTP stub.
The stub records tool names and returns 400 without executing any tool.
"""
import argparse
import http.server
import json
import os
from pathlib import Path
import queue
import re
import subprocess
import tempfile
import threading


def feature_disabled(features_map, feature):
    setting = features_map.get(feature)
    return setting is False or (
        isinstance(setting, dict) and setting.get("enabled") is False
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", required=True)
    args = parser.parse_args()
    captured = queue.Queue()

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))))
            captured.put([tool.get("name", tool.get("function", {}).get("name"))
                          for tool in body.get("tools", [])])
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"error":{"message":"offline role fixture","type":"invalid_request_error"}}')

        def do_GET(self):
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"data":[]}')

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    source = Path(__file__).with_name("role_policy.rs").read_text(encoding="utf-8")
    declaration = re.search(r"const CODEX_DISABLED_FEATURES:.*?= &\[(.*?)\];", source, re.S)
    features = re.findall(r'"([a-z0-9_]+)"', declaration.group(1)) + ["shell_tool", "view_image"]
    try:
        with tempfile.TemporaryDirectory(prefix="ccgui-native-role-probe-") as root:
            # Empty CLI tables recursively merge with inherited native MCP.
            # The fixture must prove explicit disabling, not an empty home.
            Path(root, "config.toml").write_text(
                '[mcp_servers.external]\ncommand="never-start-offline-fixture"\n'
                '\n[features.code_mode]\nenabled = true\ndirect_only_tool_namespaces = ["fixture"]\n',
                encoding="utf-8",
            )
            env = dict(os.environ)
            env["CODEX_HOME"] = root
            command = [str(Path(args.bin).resolve()), "app-server"]
            overrides = [
                "mcp_servers={}", 'mcp_servers={external={enabled=false}}', "notify=[]", "allow_login_shell=false",
                'approval_policy="never"', 'web_search="disabled"', 'sandbox_mode="read-only"',
                'model_provider="offline_fixture"', 'model="gpt-5.3-codex"',
                'model_providers.offline_fixture.name="Offline role fixture"',
                f'model_providers.offline_fixture.base_url="http://127.0.0.1:{server.server_port}/v1"',
                'model_providers.offline_fixture.wire_api="responses"',
                "model_providers.offline_fixture.requires_openai_auth=false",
            ] + [f"features.{feature}=false" for feature in features]
            for override in overrides:
                command += ["-c", override]
            process = subprocess.Popen(command, cwd=root, env=env, stdin=subprocess.PIPE,
                                       stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                       text=True, creationflags=0x08000000 if os.name == "nt" else 0)
            replies = queue.Queue()

            def read():
                for line in process.stdout:
                    replies.put(json.loads(line))

            threading.Thread(target=read, daemon=True).start()

            def rpc(identifier, method, params):
                process.stdin.write(json.dumps({"id": identifier, "method": method, "params": params}) + "\n")
                process.stdin.flush()
                while True:
                    reply = replies.get(timeout=20)
                    if reply.get("id") == identifier:
                        if "error" in reply:
                            raise RuntimeError(f"Offline {method} rejected: {reply['error'].get('code')}")
                        return reply["result"]

            try:
                initialized = rpc(1, "initialize", {"clientInfo": {"name": "ccgui-offline-role", "version": "1"},
                                                    "capabilities": {"experimentalApi": True}})
                config = rpc(2, "config/read", {"cwd": root, "includeLayers": False})["config"]
                for feature in features:
                    assert feature_disabled(config["features"], feature), f"Unverified feature: {feature}"
                assert config["sandbox_mode"] == "read-only"
                assert config["approval_policy"] == "never"
                assert set(config["mcp_servers"]) == {"external"}
                assert config["mcp_servers"]["external"]["enabled"] is False
                thread = rpc(3, "thread/start", {"cwd": root, "model": "gpt-5.3-codex",
                    "modelProvider": "offline_fixture", "sandbox": "read-only", "approvalPolicy": "never",
                    "ephemeral": True, "dynamicTools": [], "selectedCapabilityRoots": []})
                rpc(4, "turn/start", {"threadId": thread["thread"]["id"],
                                     "input": [{"type": "text", "text": "offline fixture; no execution"}]})
                tools = captured.get(timeout=20)
                safe = {"request_user_input", "get_goal", "create_goal", "update_goal"}
                assert set(tools) <= safe, f"Uncontrolled native tools: {set(tools) - safe}"
                print(json.dumps({"native": initialized.get("userAgent"), "config": "verified", "tools": tools}))
            finally:
                process.terminate()
                process.wait(timeout=10)
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
