#!/usr/bin/env node
// End-to-end integration for the real TS SDK against the real daemon binary.
//
// The two small HTTP servers below are test fixtures for the daemon's node
// readiness probe. They are not DKG nodes and are not Gate 0.1 evidence.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import {
  createMembridgeClient,
  MembridgeApiError,
} from "../dist/index.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../../..");

function binaryPath() {
  const names = process.platform === "win32" ? ["membridged.exe"] : ["membridged"];
  const targetRoot = process.env.CARGO_TARGET_DIR
    ? path.resolve(process.env.CARGO_TARGET_DIR)
    : path.join(repoRoot, "target");
  const candidates = [];
  if (process.env.MEMBRIDGED_BIN) candidates.push(process.env.MEMBRIDGED_BIN);
  for (const name of names) {
    candidates.push(path.join(targetRoot, "release", name));
    candidates.push(path.join(targetRoot, "debug", name));
  }
  const found = candidates.find((candidate) => fs.existsSync(candidate));
  if (!found) {
    throw new Error(
      "membridged binary not found; run `cargo build --release --bin membridged` first",
    );
  }
  return found;
}

const binary = binaryPath();

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function startDaemon({ nodeUrl, nodeTokenFile } = {}) {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "membridge-it-"));
  const args = ["serve", "--data-dir", dataDir, "--port", "0", "--no-worker"];
  if (nodeUrl) args.push("--node-url", nodeUrl);
  if (nodeTokenFile) args.push("--node-token-file", nodeTokenFile);

  const child = spawn(binary, args, {
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
  });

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
      reject(
        new Error(
          `daemon did not start in time\nstdout:\n${stdout}\nstderr:\n${stderr}`,
        ),
      );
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
      reject(
        new Error(
          `daemon exited with ${code}\nstdout:\n${stdout}\nstderr:\n${stderr}`,
        ),
      );
    });
  });

  return ready.then((baseUrl) => {
    const token = fs
      .readFileSync(path.join(dataDir, "session.token"), "utf8")
      .trim();
    return {
      child,
      dataDir,
      baseUrl,
      token,
      output: () => ({ stdout, stderr }),
    };
  });
}

async function stopDaemon(daemon, { keepData = false } = {}) {
  if (daemon.child.exitCode === null) {
    daemon.child.kill();
    await Promise.race([
      new Promise((resolve) => daemon.child.once("exit", resolve)),
      sleep(3_000),
    ]);
  }
  if (keepData) return;
  for (let attempt = 0; attempt < 30; attempt += 1) {
    try {
      fs.rmSync(daemon.dataDir, { recursive: true, force: true });
      return;
    } catch {
      await sleep(100);
    }
  }
}

function runCli(args) {
  return new Promise((resolve, reject) => {
    const child = spawn(binary, args, {
      stdio: ["ignore", "pipe", "pipe"],
      windowsHide: true,
    });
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
    child.once("error", reject);
    child.once("exit", (code) => {
      if (code === 0) resolve(stdout);
      else reject(new Error(`CLI exited with ${code}\nstderr:\n${stderr}`));
    });
  });
}

function rawRequest(url, { method = "GET", headers = {}, body } = {}) {
  return new Promise((resolve, reject) => {
    const parsed = new URL(url);
    const requestHeaders = { ...headers };
    if (body !== undefined && requestHeaders["Content-Length"] === undefined) {
      requestHeaders["Content-Length"] = Buffer.byteLength(body);
    }
    const request = http.request(
      {
        hostname: parsed.hostname,
        port: parsed.port,
        path: `${parsed.pathname}${parsed.search}`,
        method,
        headers: requestHeaders,
      },
      (response) => {
        let text = "";
        response.setEncoding("utf8");
        response.on("data", (chunk) => {
          text += chunk;
        });
        response.on("end", () => {
          let json = null;
          try {
            json = JSON.parse(text);
          } catch {
            // leave null
          }
          resolve({ status: response.statusCode, json, text });
        });
      },
    );
    request.on("error", reject);
    if (body !== undefined) request.write(body);
    request.end();
  });
}

function bearer(token) {
  return { Authorization: `Bearer ${token}` };
}

function sendJson(response, status, value) {
  const body = JSON.stringify(value);
  response.writeHead(status, {
    "Content-Type": "application/json",
    "Content-Length": Buffer.byteLength(body),
  });
  response.end(body);
}

async function startMockNode({ funded }) {
  const balances = [
    {
      address: "0x0000000000000000000000000000000000000000",
      eth: funded ? "1.0" : "0.0",
      trac: funded ? "100.0" : "0.0",
    },
  ];

  const server = http.createServer((request, response) => {
    if (request.url === "/api/status") {
      sendJson(response, 200, { version: "10.1.3", nodeRole: "edge" });
      return;
    }
    if (request.url === "/api/wallets/balances") {
      if (!request.headers.authorization?.startsWith("Bearer ")) {
        sendJson(response, 401, { error: "unauthorized" });
        return;
      }
      sendJson(response, 200, {
        chainId: "base:84532",
        symbol: "v9TRAC",
        balances,
      });
      return;
    }
    if (request.url === "/api/context-graph/list") {
      sendJson(response, 200, {
        contextGraphs: [{ id: "axiom-team", accessPolicy: "private" }],
      });
      return;
    }
    sendJson(response, 404, { error: "not found" });
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address === "object");
  return {
    url: `http://127.0.0.1:${address.port}`,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

function nodeTokenFile() {
  const file = path.join(os.tmpdir(), `membridge-node-token-${process.pid}-${Date.now()}.txt`);
  fs.writeFileSync(file, "integration-test-node-token\n", { mode: 0o600 });
  return file;
}

let checks = 0;
function pass(label) {
  checks += 1;
  console.log(`PASS ${label}`);
}

async function localFlow() {
  const daemon = await startDaemon();
  try {
    const client = createMembridgeClient({
      baseUrl: daemon.baseUrl,
      token: daemon.token,
    });

    const remembered = await client.remember({
      namespace: "axiom-workspace",
      type: "finding",
      title: "Unrestricted tool execution detected",
      tags: ["security", "high"],
      data: { agent: "claude-code", ruleId: "BB-042", severity: "high" },
    });
    assert.match(remembered.id, /^mb_[0-9A-Z]{26}$/);
    assert.equal(remembered.visibility, "local");
    assert.match(remembered.contentHash, /^sha256:[0-9a-f]{64}$/);
    pass("remember writes a local encrypted record");

    const found = await client.find({
      namespace: "axiom-workspace",
      type: "finding",
      tags: ["security"],
      text: "unrestricted tool",
    });
    assert.equal(found.total, 1);
    assert.equal(found.rulesStatus, "stale");
    assert.equal(found.items[0].id, remembered.id);
    assert.deepEqual(found.items[0].data, {
      agent: "claude-code",
      ruleId: "BB-042",
      severity: "high",
    });
    pass("find matches escaped FTS text and exact tags");

    const all = await client.find({ limit: 10 });
    assert.equal(all.total, 1);
    pass("find without filters returns the record");

    const large = await client.remember({
      namespace: "bulk",
      type: "blob",
      title: "large payload",
      data: { blob: "x".repeat(200 * 1024) },
    });
    assert.match(large.contentHash, /^sha256:[0-9a-f]{64}$/);
    pass("remember accepts a multi-write request body");

    const shared = await client.share(remembered.id, {
      contextGraphId: "axiom-team",
      expectedAccessPolicy: "private",
    });
    assert.equal(shared.operation, "share");
    assert.equal(shared.status, "blocked");
    assert.equal(shared.state.code, "node_unavailable");
    assert.equal(shared.state.retryable, true);
    assert.equal(shared.deduplicated, false);
    pass("share enqueues and reports node_unavailable");

    const repeated = await client.share(remembered.id, {
      contextGraphId: "axiom-team",
      expectedAccessPolicy: "private",
    });
    assert.equal(repeated.jobId, shared.jobId);
    assert.equal(repeated.deduplicated, true);
    pass("share is idempotent by memory and context graph");

    const shareJob = await client.getJob(shared.jobId);
    assert.equal(shareJob.status, "blocked");
    assert.equal(shareJob.stage, "queued");
    assert.equal(shareJob.errorCode, "node_unavailable");
    assert.equal(shareJob.ual, null);
    assert.equal(shareJob.retryable, true);
    pass("getJob returns the durable blocked state without a UAL");

    const published = await client.publish(remembered.id, {
      contextGraphId: "axiom-team",
      expectedAccessPolicy: "private",
      options: { publishEpochs: 2 },
    });
    assert.equal(published.operation, "publish");
    assert.equal(published.status, "blocked");
    const publishJob = await client.getJob(published.jobId);
    assert.equal(publishJob.ual, null);
    assert.equal(publishJob.errorCode, "node_unavailable");
    pass("publish never claims success without a real UAL");

    const health = await rawRequest(`${daemon.baseUrl}/v1/health`, {
      headers: bearer(daemon.token),
    });
    assert.equal(health.status, 200);
    assert.equal(health.json.status, "ok");
    pass("health route responds with a valid token");

    const missing = await rawRequest(`${daemon.baseUrl}/v1/health`);
    assert.equal(missing.status, 401);
    assert.equal(missing.json.error.code, "AUTH_REQUIRED");
    pass("missing bearer token is rejected");

    const badToken = await rawRequest(`${daemon.baseUrl}/v1/health`, {
      headers: bearer("0".repeat(64)),
    });
    assert.equal(badToken.status, 401);
    assert.equal(badToken.json.error.code, "AUTH_INVALID");
    pass("bad bearer token is rejected");

    const badHost = await rawRequest(`${daemon.baseUrl}/v1/health`, {
      headers: { ...bearer(daemon.token), Host: "evil.example" },
    });
    assert.equal(badHost.status, 403);
    assert.equal(badHost.json.error.code, "HOST_FORBIDDEN");
    pass("bad Host header is rejected");

    const badOrigin = await rawRequest(`${daemon.baseUrl}/v1/health`, {
      headers: { ...bearer(daemon.token), Origin: "https://evil.example" },
    });
    assert.equal(badOrigin.status, 403);
    assert.equal(badOrigin.json.error.code, "ORIGIN_FORBIDDEN");
    pass("arbitrary browser Origin is rejected");

    const electronOrigin = await rawRequest(`${daemon.baseUrl}/v1/health`, {
      headers: { ...bearer(daemon.token), Origin: "null" },
    });
    assert.equal(electronOrigin.status, 403);
    assert.equal(electronOrigin.json.error.code, "ORIGIN_FORBIDDEN");
    pass("Origin: null is rejected even with a valid token");

    const invalidVisibility = await rawRequest(`${daemon.baseUrl}/v1/remember`, {
      method: "POST",
      headers: {
        ...bearer(daemon.token),
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        namespace: "axiom-workspace",
        type: "finding",
        title: "should fail",
        visibility: "published",
        data: {},
      }),
    });
    assert.equal(invalidVisibility.status, 400);
    assert.equal(invalidVisibility.json.error.code, "INVALID_VISIBILITY");
    pass("remember rejects client-supplied published visibility");

    await assert.rejects(
      () => client.getJob("job_missing"),
      (error) =>
        error instanceof MembridgeApiError &&
        error.status === 404 &&
        error.code === "JOB_NOT_FOUND",
    );
    pass("unknown job returns a structured 404");
  } finally {
    await stopDaemon(daemon);
  }
}

async function exportFlow() {
  const daemon = await startDaemon();
  let memoryId = null;
  try {
    const client = createMembridgeClient({
      baseUrl: daemon.baseUrl,
      token: daemon.token,
    });
    const memory = await client.remember({
      namespace: "export-test",
      type: "finding",
      title: 'Export "quoted" note',
      tags: ["security"],
      data: { line: "one\ntwo" },
    });
    memoryId = memory.id;
  } finally {
    await stopDaemon(daemon, { keepData: true });
  }

  try {
    const doctor = JSON.parse(
      await runCli(["doctor", "--data-dir", daemon.dataDir]),
    );
    assert.equal(doctor.ok, true);
    assert.equal(doctor.schemaVersion, 3);
    assert.ok(
      doctor.checks.some(
        (check) => check.name === "key" && check.status === "pass",
      ),
    );
    pass("doctor reports a healthy local store");

    const keyStatus = await runCli(["key-status", "--data-dir", daemon.dataDir]);
    assert.match(keyStatus, /key backend: (dpapi|secret-service|passphrase)/);
    assert.match(keyStatus, /key present: true/);
    pass("key-status reports the local key backend");

    const backupFile = path.join(daemon.dataDir, "backup.db");
    await runCli(["backup", "--data-dir", daemon.dataDir, "--out", backupFile]);
    const header = fs.readFileSync(backupFile).subarray(0, 16).toString("ascii");
    assert.notEqual(header, "SQLite format 3\u0000");
    pass("backup copies an encrypted database");

    const nquads = await runCli([
      "export",
      "--data-dir",
      daemon.dataDir,
      "--id",
      memoryId,
      "--format",
      "nquads",
    ]);
    assert.match(nquads, /^<urn:membridge:memory:mb_/m);
    assert.match(nquads, /^<urn:membridge:memory:[^>]+> <https:\/\/schema\.org\/name> "Export \\"quoted\\" note"/m);
    assert.match(nquads, /rdf-syntax-ns#JSON/);
    pass("CLI exports deterministic N-Quads offline");

    const jsonld = JSON.parse(
      await runCli([
        "export",
        "--data-dir",
        daemon.dataDir,
        "--id",
        memoryId,
        "--format",
        "jsonld",
      ]),
    );
    assert.equal(jsonld["@type"], "mb:Memory");
    assert.equal(jsonld["mb:namespace"], "export-test");
    assert.equal(jsonld["mb:ual"], undefined);
    pass("CLI exports JSON-LD without a node");
  } finally {
    fs.rmSync(daemon.dataDir, { recursive: true, force: true });
  }
}

async function nodeReadinessFlow({ funded, expectedCode, expectedStatus }) {
  const mock = await startMockNode({ funded });
  const tokenFile = nodeTokenFile();
  const daemon = await startDaemon({
    nodeUrl: mock.url,
    nodeTokenFile: tokenFile,
  });

  try {
    const client = createMembridgeClient({
      baseUrl: daemon.baseUrl,
      token: daemon.token,
    });
    const memory = await client.remember({
      namespace: "node-check",
      type: "note",
      title: funded ? "funded probe" : "unfunded probe",
      data: {},
    });
    const job = await client.publish(memory.id, {
      contextGraphId: "axiom-team",
      options: { publishEpochs: 2 },
    });
    assert.equal(job.status, expectedStatus);
    assert.equal(job.state.code, expectedCode);

    const fetched = await client.getJob(job.jobId);
    assert.equal(fetched.status, expectedStatus);
    assert.equal(fetched.errorCode, funded ? null : expectedCode);
    assert.equal(fetched.ual, null);
    pass(
      funded
        ? "funded mock probe queues the job without claiming success"
        : "unfunded mock probe returns funding_required",
    );
  } finally {
    await stopDaemon(daemon);
    await mock.close();
    fs.rmSync(tokenFile, { force: true });
  }
}

async function main() {
  console.log(`binary: ${binary}`);
  await localFlow();
  await exportFlow();
  await nodeReadinessFlow({
    funded: false,
    expectedCode: "funding_required",
    expectedStatus: "blocked",
  });
  await nodeReadinessFlow({
    funded: true,
    expectedCode: "queued",
    expectedStatus: "queued",
  });
  console.log(`SDK integration: ${checks} checks passed`);
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
