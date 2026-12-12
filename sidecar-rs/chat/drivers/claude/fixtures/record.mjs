// Records real Claude Code stream-json sessions into fixture files.
// Usage: node record.mjs <work-dir> <out-dir>
// Requires: claude CLI installed and authenticated. Never sends /model, /effort or /config.

import { spawn } from "node:child_process";
import { mkdirSync, writeFileSync, rmSync } from "node:fs";
import { join } from "node:path";

const HOME = process.env.USERPROFILE || process.env.HOME;
const MODEL = "haiku";
const REDACTED_KEYS = new Set([
  "email", "account_id", "accountId", "organization_id", "organizationId",
  "api_key", "apiKey", "token", "authorization", "installation_id", "installationId",
  "server_name", "serverName", "user_email", "userEmail",
  "messaging_socket_path", "memory_paths", "powershell_path",
]);

// Local skill/agent/plugin inventory is personal setup; never commit it.
const EMPTIED_ARRAY_KEYS = new Set([
  "slash_commands", "terminal_slash_commands", "skills", "agents", "plugins",
  "additional_directories",
]);

const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const MACHINE = process.env.COMPUTERNAME || "";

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
      if (REDACTED_KEYS.has(key)) out[key] = null;
      else if (EMPTIED_ARRAY_KEYS.has(key)) out[key] = Array.isArray(child) ? [] : null;
      else out[key] = scrub(child);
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

function run(scenario, workDir, outDir) {
  return new Promise((resolve) => {
    const child = spawn(
      "claude",
      [
        "-p",
        "--input-format", "stream-json",
        "--output-format", "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--model", MODEL,
        "--permission-mode", "bypassPermissions",
      ],
      { cwd: workDir, stdio: ["pipe", "pipe", "inherit"] },
    );
    const lines = [];
    let buffer = "";
    let done = false;
    child.stdout.on("data", (chunk) => {
      buffer += chunk.toString();
      let index;
      while ((index = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, index);
        buffer = buffer.slice(index + 1);
        const clean = sanitize(line);
        if (clean) lines.push(clean);
      }
    });
    const send = (value) => child.stdin.write(JSON.stringify(value) + "\n");
    const user = (text) =>
      send({ type: "user", message: { role: "user", content: [{ type: "text", text }] } });
    const wait = (ms) => new Promise((r) => setTimeout(r, ms));

    const finish = () => {
      if (done) return;
      done = true;
      child.stdin.end();
      child.kill();
      writeFileSync(join(outDir, `${scenario}.jsonl`), lines.join("\n") + "\n");
      console.log(`${scenario}: ${lines.length} lines`);
      resolve();
    };

    (async () => {
      switch (scenario) {
        case "plain":
          user("Reply with exactly: PONG");
          break;
        case "bash":
          user("Run the Bash command `echo hello` and then reply with exactly: DONE");
          break;
        case "edit":
          user(
            `Open notes.txt with the Read tool, then use the Edit tool to replace the exact string \`line two\` with \`line three\` in it. Do not reply until the Edit tool has run. Then reply with exactly: DONE`,
          );
          break;
        case "failing":
          user("Use the Read tool on the file missing.txt and then reply with exactly: DONE");
          break;
        case "image":
          user("Use the Read tool on the file pixel.png and then reply with exactly: DONE");
          break;
        case "interrupt":
          user("Run the Bash command `sleep 60` and wait for it to finish. Do not reply before it completes.");
          await wait(15000);
          send({ type: "control_request", request_id: "req_1", request: { subtype: "interrupt" } });
          break;
        default:
          throw new Error(`unknown scenario ${scenario}`);
      }
    })();

    child.on("exit", finish);
    const guard = setTimeout(finish, 240000);
    child.on("exit", () => clearTimeout(guard));
  });
}

const workDir = process.argv[2];
const outDir = process.argv[3];
const only = process.argv.slice(4);
mkdirSync(outDir, { recursive: true });

const ALL = ["plain", "bash", "edit", "failing", "image", "interrupt"];
for (const scenario of only.length ? only : ALL) {
  rmSync(join(workDir, "notes.txt"), { force: true });
  writeFileSync(join(workDir, "notes.txt"), "line one\nline two\n");
  writeFileSync(
    join(workDir, "pixel.png"),
    Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
      "base64",
    ),
  );
  await run(scenario, workDir, outDir);
}