// Synthetic stdio app-server for the send/turn termination probe.
const { createInterface } = require("node:readline");
const { setTimeout: delay } = require("node:timers/promises");
const scenario = require("node:fs").readFileSync(require("node:path").join(__dirname, "scenario"), "utf8");
const thread = "thread-probe-1";
const turn = "turn-probe-1";
const send = (frame) => process.stdout.write(JSON.stringify(frame) + "\n");
const notify = (method, params) => send({ method, params });

async function handle(request) {
  if (request.id === undefined) return;
  const reply = (result) => send({ id: request.id, result });
  switch (request.method) {
    case "initialize": return reply({ userAgent: "offline-probe" });
    case "config/read": return reply({ config: {} });
    case "model/list": return reply({ data: [], nextCursor: null });
    case "experimentalFeature/list":
      return reply({ data: [{ name: "guardian_approval", enabled: true }], nextCursor: null });
    case "thread/start":
      if (scenario === "early-error") {
        return send({ id: request.id, error: { code: -32603, message: "failed before thread started" } });
      }
      return reply({ thread: { id: thread }, approvalPolicy: "on-request", approvalsReviewer: "auto_review",
        sandbox: { type: "workspaceWrite", writableRoots: [], networkAccess: false },
        activePermissionProfile: { id: ":workspace", extends: null } });
    case "turn/start": {
      reply({ turn: { id: turn } });
      const text = scenario === "long" ? "LONG-ANSWER-START|" + "x".repeat(400 * 1024) + "|LONG-ANSWER-END" : "hello from fake codex";
      const params = { threadId: thread, turnId: turn };
      const frame = JSON.stringify({ method: "item/agentMessage/delta", params: { ...params, itemId: "answer", delta: text } }) + "\n";
      for (let offset = 0; offset < frame.length; offset += 8192) {
        process.stdout.write(frame.slice(offset, offset + 8192));
        if (scenario === "long") await delay(12);
      }
      notify("turn/completed", { ...params, turn: { id: turn, status: "completed" } });
      return;
    }
    default:
      return send({ id: request.id, error: { code: -32601, message: "Unsupported offline fixture method" } });
  }
}

createInterface({ input: process.stdin }).on("line", (line) => {
  handle(JSON.parse(line)).catch((error) => { process.stderr.write(String(error)); process.exitCode = 1; });
});
