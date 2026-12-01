#!/usr/bin/env node
// End-to-end MCP stdio test: real daemon + real membridge-mcp process.
//
// The test speaks newline-delimited JSON-RPC exactly like an MCP client. It
// asserts the adapter exposes only the five memory tools and never turns a
// blocked daemon job into a success.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import readline from "node:readline";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../../..");
const targetRoot = process.env.CARGO_TARGET_DIR
  ? path.resolve(process.env.CARGO_TARGET_DIR)
  : path.join(repoRoot, "target");

function findBinary(name) {
  const suffix = process.platform === "win32" ? ".exe" : "";
  const candidates = [
    process.env[`${name.toUpperCase().replaceAll("-", "_")}_BIN`],
    path.join(targetRoot, "release", `${name}${suffix}`),
    path.join(targetRoot, "debug", `${name}${suffix}`),
  ].filter(Boolean);
  const found = candidates.find((candidate) => fs.existsSync(candidate));
  if (!found) {
    throw new Error(`missing ${name}; run cargo build --release --workspace first`);
  }
  return found;
}

const daemonBinary = findBinary("membridged");
const mcpBinary = findBinary("membridge-mcp");

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function startDaemon() {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "membridge-mcp-it-"));
  const child = spawn(
    daemonBinary,
    ["serve", "--data-dir", dataDir, "--port", "0", "--no-worker"],
    { stdio: ["ignore", "pipe", "pipe"], windowsHide: true },
  );
  let stdout = "";
  let stderr = "";
  child.stdout.setEncoding("utf8");
  child.stderr.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    stdout += chunk;
  });
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });

  const ready = new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(new Error(`daemon did not start\n${stdout}\n${stderr}`));
    }, 20_000);
    child.stdout.on("data", () => {
      const match = stdout.match(/listening: (http:\/\/127\.0\.0\.1:\d+)/);
      if (match) {
        clearTimeout(timer);
        resolve(match[1]);
      }
    });
    child.once("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`daemon exited ${code}\n${stdout}\n${stderr}`));
    });
  });

  return ready.then((baseUrl) => ({
    child,
    dataDir,
    baseUrl,
    tokenFile: path.join(dataDir, "session.token"),
  }));
}

async function stopDaemon(daemon) {
  if (daemon.child.exitCode === null) {
    daemon.child.kill();
    await Promise.race([
      new Promise((resolve) => daemon.child.once("exit", resolve)),
      sleep(3_000),
    ]);
  }
  for (let attempt = 0; attempt < 30; attempt += 1) {
    try {
      fs.rmSync(daemon.dataDir, { recursive: true, force: true });
      return;
    } catch {
      await sleep(100);
    }
  }
}

function startMcp(baseUrl, tokenFile) {
  const child = spawn(
    mcpBinary,
    ["--base-url", baseUrl, "--token-file", tokenFile],
    { stdio: ["pipe", "pipe", "pipe"], windowsHide: true },
  );
  const pending = new Map();
  let nextId = 1;
  let stderr = "";

  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });

  const lines = readline.createInterface({ input: child.stdout });
  lines.on("line", (line) => {
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    if (message.id === undefined) return;
    const entry = pending.get(message.id);
    if (!entry) return;
    pending.delete(message.id);
    clearTimeout(entry.timer);
    entry.resolve(message);
  });

  child.once("exit", (code) => {
    for (const entry of pending.values()) {
      clearTimeout(entry.timer);
      entry.reject(new Error(`membridge-mcp exited ${code}\n${stderr}`));
    }
    pending.clear();
  });

  function request(method, params) {
    const id = nextId++;
    const message = { jsonrpc: "2.0", id, method };
    if (params !== undefined) message.params = params;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`MCP request ${method} timed out\n${stderr}`));
      }, 20_000);
      pending.set(id, { resolve, reject, timer });
      child.stdin.write(`${JSON.stringify(message)}\n`);
    });
  }

  function notify(method, params) {
    const message = { jsonrpc: "2.0", method };
    if (params !== undefined) message.params = params;
    child.stdin.write(`${JSON.stringify(message)}\n`);
  }

  return { child, request, notify };
}

async function stopMcp(mcp) {
  if (mcp.child.exitCode === null) {
    mcp.child.kill();
    await Promise.race([
      new Promise((resolve) => mcp.child.once("exit", resolve)),
      sleep(2_000),
    ]);
  }
}

function toolValue(result) {
  assert.equal(result.isError, false, JSON.stringify(result));
  const text = result.content?.[0]?.text;
  assert.equal(typeof text, "string");
  return JSON.parse(text);
}

function toolError(result) {
  assert.equal(result.isError, true, JSON.stringify(result));
  const text = result.content?.[0]?.text;
  assert.equal(typeof text, "string");
  return JSON.parse(text).error;
}

let checks = 0;
function pass(label) {
  checks += 1;
  console.log(`PASS ${label}`);
}

async function main() {
  const daemon = await startDaemon();
  const mcp = startMcp(daemon.baseUrl, daemon.tokenFile);

  try {
    const initialized = await mcp.request("initialize", {
      protocolVersion: "2025-06-18",
      capabilities: {},
      clientInfo: { name: "membridge-test", version: "0.0.0" },
    });
    assert.equal(initialized.result.protocolVersion, "2025-06-18");
    assert.equal(initialized.result.serverInfo.name, "membridge-mcp");
    assert.ok(initialized.result.capabilities.tools);
    mcp.notify("notifications/initialized");
    pass("initialize negotiates the MCP protocol");

    const listed = await mcp.request("tools/list");
    const names = listed.result.tools.map((tool) => tool.name);
    assert.deepEqual(names, [
      "memory_remember",
      "memory_find",
      "memory_share",
      "memory_publish",
      "memory_job",
    ]);
    for (const tool of listed.result.tools) {
      assert.equal(tool.inputSchema.type, "object");
      assert.ok(tool.description.length > 20);
    }
    pass("tools/list exposes exactly the five memory tools");

    const remembered = toolValue(
      (
        await mcp.request("tools/call", {
          name: "memory_remember",
          arguments: {
            namespace: "mcp-test",
            type: "finding",
            title: "MCP write",
            tags: ["security"],
            data: { source: "mcp" },
          },
        })
      ).result,
    );
    assert.match(remembered.id, /^mb_/);
    assert.equal(remembered.visibility, "local");
    pass("memory_remember writes through the real daemon");

    const found = toolValue(
      (
        await mcp.request("tools/call", {
          name: "memory_find",
          arguments: { namespace: "mcp-test", text: "MCP write" },
        })
      ).result,
    );
    assert.equal(found.total, 1);
    assert.equal(found.items[0].id, remembered.id);
    assert.equal(found.rulesStatus, "stale");
    pass("memory_find returns the local result shape");

    const shared = toolValue(
      (
        await mcp.request("tools/call", {
          name: "memory_share",
          arguments: {
            memoryId: remembered.id,
            contextGraphId: "axiom-team",
            expectedAccessPolicy: "private",
          },
        })
      ).result,
    );
    assert.equal(shared.status, "blocked");
    assert.equal(shared.state.code, "node_unavailable");
    pass("memory_share reports a blocked durable job");

    const published = toolValue(
      (
        await mcp.request("tools/call", {
          name: "memory_publish",
          arguments: {
            memoryId: remembered.id,
            contextGraphId: "axiom-team",
            options: { publishEpochs: 2 },
          },
        })
      ).result,
    );
    assert.equal(published.operation, "publish");
    assert.equal(published.status, "blocked");
    pass("memory_publish never claims success without a node");

    const job = toolValue(
      (
        await mcp.request("tools/call", {
          name: "memory_job",
          arguments: { jobId: published.jobId },
        })
      ).result,
    );
    assert.equal(job.status, "blocked");
    assert.equal(job.ual, null);
    assert.equal(job.errorCode, "node_unavailable");
    pass("memory_job returns the durable blocked state");

    const missing = toolError(
      (
        await mcp.request("tools/call", {
          name: "memory_job",
          arguments: { jobId: "job_missing" },
        })
      ).result,
    );
    assert.equal(missing.code, "JOB_NOT_FOUND");
    pass("daemon errors become structured tool errors");

    const unknown = toolError(
      (
        await mcp.request("tools/call", {
          name: "memory_delete",
          arguments: {},
        })
      ).result,
    );
    assert.equal(unknown.code, "UNKNOWN_TOOL");
    pass("unknown tools are rejected instead of mirrored");

    const invalid = toolError(
      (
        await mcp.request("tools/call", {
          name: "memory_remember",
          arguments: { namespace: "mcp-test" },
        })
      ).result,
    );
    assert.equal(invalid.code, "INVALID_ARGUMENTS");
    pass("invalid tool arguments return a structured error");

    console.log(`MCP integration: ${checks} checks passed`);
  } finally {
    await stopMcp(mcp);
    await stopDaemon(daemon);
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
