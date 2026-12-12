// Records real Codex app-server JSON-RPC sessions into fixture files.
// Usage: node record.mjs <work-dir> <out-dir>
// Requires: codex CLI installed and authenticated. Never sends /model, /effort or /config.

import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const HOME = process.env.USERPROFILE || process.env.HOME;
const MODEL = "gpt-6-luna";
const REDACTED_KEYS = new Set([
  "email", "account_id", "accountId", "organization_id", "organizationId",
  "api_key", "apiKey", "token", "authorization", "installation_id", "installationId",
  "server_name", "serverName", "user_email", "userEmail", "codexHome",
]);

const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const MACHINE = process.env.COMPUTERNAME || "";

// Notifications that carry local MCP/hook/plugin setup and carry no translator signal.
const DROP_METHOD_PREFIXES = [
  "mcpServer/",
  "hook/",
  "configWarning",
  "warning",
  "remoteControl/status/changed",
  "skills/changed",
];

function scrubString(text) {
  let out = text;
  if (HOME) {
    out = out.split(HOME).join("/home/user");
    out = out.split(HOME.replace(/\\/g, "/")).join("/home/user");
  }
  if (MACHINE) out = out.replace(new RegExp(escapeRe(MACHINE), "gi"), "user-machine");
  out = out.replace(/[A-Za-z]:[\\/]+Users[\\/]+[^\\/"'\s]+/g, "/home/user");
  out = out.replace(/\/Users\/[^/\s"']+/g, "/home/user");
  out = out.replace(/[A-Za-z]--Users-[A-Za-z0-9-]+/g, "home-user-work");
  out = out.replace(/\/home\/user[\\/]+AppData[\\/]+Local[\\/]+Temp[\\/]+[^\\/"'\s]+/g, "/home/user");
  out = out.replace(/\/home\/user(?:[\\/]+[^\\/"'\s]+)*/g, (m) => m.replace(/\\/g, "/"));
  return out;
}

function scrub(value) {
  if (typeof value === "string") return scrubString(value);
  if (Array.isArray(value)) return value.map(scrub);
  if (value && typeof value === "object") {
    const out = {};
    for (const [key, child] of Object.entries(value)) {
      out[key] = REDACTED_KEYS.has(key) ? null : scrub(child);
    }
    return out;
  }
  return value;
}

function sanitize(line) {
  const text = line.trim();
  if (!text) return null;
  try {
    return JSON.stringify(scrub(JSON.parse(text)));
  } catch {
    return null;
  }
}

function run(scenario, workDir, outDir, prompt) {
  return new Promise((resolve) => {
    const child = spawn("codex", ["app-server"], {
      cwd: workDir,
      stdio: ["pipe", "pipe", "inherit"],
      shell: process.platform === "win32",
    });
    const lines = [];
    let buffer = "";
    let nextId = 1;
    let threadId = null;
    let done = false;

    const send = (value) => child.stdin.write(JSON.stringify(value) + "\n");
    const request = (method, params) => {
      const id = nextId++;
      send({ id, method, params });
      return id;
    };

    const finish = () => {
      if (done) return;
      done = true;
      child.kill();
      writeFileSync(join(outDir, `${scenario}.jsonl`), lines.join("\n") + "\n");
      console.log(`${scenario}: ${lines.length} lines`);
      resolve();
    };

    child.stdout.on("data", (chunk) => {
      buffer += chunk.toString();
      let index;
      while ((index = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, index);
        buffer = buffer.slice(index + 1);
        const clean = sanitize(line);
        if (!clean) continue;
        let message;
        try {
          message = JSON.parse(clean);
        } catch {
          continue;
        }
        if (
          typeof message.method === "string" &&
          DROP_METHOD_PREFIXES.some((prefix) => message.method.startsWith(prefix))
        ) {
          continue;
        }
        lines.push(clean);
        if (message.id === 1 && message.result) {
          send({ method: "initialized" });
          request("thread/start", {
            cwd: workDir,
            model: MODEL,
            approvalPolicy: "never",
            sandbox: "danger-full-access",
          });
        } else if (message.result && message.result.thread && message.result.thread.id) {
          threadId = message.result.thread.id;
          request("turn/start", {
            threadId,
            input: [{ type: "text", text: prompt, text_elements: [] }],
            approvalPolicy: "never",
            sandboxPolicy: { type: "dangerFullAccess" },
          });
        } else if (message.method === "turn/completed") {
          finish();
        }
      }
    });

    request("initialize", {
      clientInfo: { name: "panorama-fixture-recorder", version: "0.1.0" },
      capabilities: null,
    });

    child.on("exit", finish);
    const guard = setTimeout(finish, 300000);
    child.on("exit", () => clearTimeout(guard));
  });
}

const workDir = process.argv[2];
const outDir = process.argv[3];
const only = process.argv.slice(4);
mkdirSync(outDir, { recursive: true });
writeFileSync(join(workDir, "notes.txt"), "line one\nline two\n");

// The plan scenario is not recorded here: this codex build exposes no update_plan
// tool, so `turn/plan/updated` cannot be produced. See synthetic-plan-turn.jsonl.
const scenarios = [
  ["text", "Reply with exactly: PONG"],
  ["command", "Run the shell command `echo hello` and then reply with exactly: DONE"],
  [
    "file-change",
    "Use the apply_patch tool to change the text `line two` to `line three` in notes.txt, then reply with exactly: DONE",
  ],
  [
    "web-search",
    "Use the web tool to search for the query \"rust async tokio\" and then reply with exactly: DONE",
  ],
];

for (const [scenario, prompt] of scenarios) {
  if (only.length && !only.includes(scenario)) continue;
  writeFileSync(join(workDir, "notes.txt"), "line one\nline two\n");
  await run(scenario, workDir, outDir, prompt);
}