#!/usr/bin/env node
// End-to-end outbox worker test against a labelled mock DKG node.
//
// The mock implements only the verified Gate 0.1 routes. It is a test fixture,
// not conformance evidence. The test proves the real daemon persists each step,
// resumes after a write failure without creating a second asset, and never
// reports a UAL the node did not return.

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

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function sendJson(response, status, value) {
  const body = JSON.stringify(value);
  response.writeHead(status, {
    "Content-Type": "application/json",
    "Content-Length": Buffer.byteLength(body),
  });
  response.end(body);
}

function readBody(request) {
  return new Promise((resolve, reject) => {
    let body = "";
    request.setEncoding("utf8");
    request.on("data", (chunk) => {
      body += chunk;
    });
    request.on("end", () => {
      try {
        resolve(body ? JSON.parse(body) : {});
      } catch (error) {
        reject(error);
      }
    });
    request.on("error", reject);
  });
}

async function startMockNode() {
  const state = {
    assets: new Map(),
    calls: [],
    creates: 0,
    writes: 0,
    publishes: 0,
    failFirstWrite: true,
  };

  const server = http.createServer(async (request, response) => {
    const url = new URL(request.url, "http://127.0.0.1");
    state.calls.push(`${request.method} ${url.pathname}`);

    if (request.method === "GET" && url.pathname === "/api/status") {
      sendJson(response, 200, { version: "10.1.3", nodeRole: "edge" });
      return;
    }
    if (!request.headers.authorization?.startsWith("Bearer ")) {
      sendJson(response, 401, { error: "unauthorized" });
      return;
    }
    if (request.method === "GET" && url.pathname === "/api/wallets/balances") {
      sendJson(response, 200, {
        chainId: "base:84532",
        symbol: "v9TRAC",
        balances: [{ eth: "1.0", trac: "100.0" }],
      });
      return;
    }
    if (request.method === "GET" && url.pathname === "/api/context-graph/list") {
      sendJson(response, 200, {
        contextGraphs: [
          { id: "axiom-team", accessPolicy: "private" },
          { id: "public-team", accessPolicy: "public" },
        ],
      });
      return;
    }

    if (request.method === "POST" && url.pathname === "/api/knowledge-assets") {
      const body = await readBody(request);
      if (body.contextGraphId !== "axiom-team") {
        sendJson(response, 400, {
          code: "CONTEXT_GRAPH_NOT_FOUND",
          error: "unknown context graph",
        });
        return;
      }
      const existed = state.assets.has(body.name);
      if (!existed) state.creates += 1;
      state.assets.set(body.name, { state: "draft", ual: null });
      sendJson(response, 201, { name: body.name, alreadyExists: existed });
      return;
    }

    const assetMatch = url.pathname.match(
      /^\/api\/knowledge-assets\/([^/]+)(?:\/(wm\/write|wm\/finalize|swm\/share|vm\/publish))?$/,
    );
    if (assetMatch) {
      const name = decodeURIComponent(assetMatch[1]);
      const action = assetMatch[2];
      const asset = state.assets.get(name);

      if (request.method === "GET" && !action) {
        if (!asset) {
          sendJson(response, 404, { error: "not found" });
          return;
        }
        sendJson(response, 200, {
          name,
          state: asset.state,
          ual: asset.ual,
          reservedUal: asset.ual,
        });
        return;
      }
      if (!asset) {
        sendJson(response, 404, { error: "not found" });
        return;
      }

      if (request.method === "POST" && action === "wm/write") {
        state.writes += 1;
        if (state.failFirstWrite) {
          state.failFirstWrite = false;
          sendJson(response, 503, {
            code: "MOCK_WRITE_FAILURE",
            error: "injected retryable write failure",
          });
          return;
        }
        sendJson(response, 200, { written: 1 });
        return;
      }
      if (request.method === "POST" && action === "wm/finalize") {
        asset.state = "finalized";
        sendJson(response, 200, { kaUal: "did:dkg:base:84532/0xmock/1" });
        return;
      }
      if (request.method === "POST" && action === "swm/share") {
        asset.state = "shared";
        sendJson(response, 200, { status: "shared" });
        return;
      }
      if (request.method === "POST" && action === "vm/publish") {
        if (asset.state === "published") {
          sendJson(response, 409, {
            code: "PUBLISH_NOT_FULL_SHARE",
            error: "already published",
          });
          return;
        }
        state.publishes += 1;
        asset.state = "published";
        asset.ual = "did:dkg:base:84532/0xmock/1";
        sendJson(response, 200, {
          ual: asset.ual,
          kaId: "1",
          txHash: "0xmocktransaction",
        });
        return;
      }
    }

    sendJson(response, 404, { error: "not found" });
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address === "object");
  return {
    url: `http://127.0.0.1:${address.port}`,
    state,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

function startDaemon(nodeUrl, nodeTokenFile) {
  const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), "membridge-worker-it-"));
  const child = spawn(
    daemonBinary,
    [
      "serve",
      "--data-dir",
      dataDir,
      "--port",
      "0",
      "--node-url",
      nodeUrl,
      "--node-token-file",
      nodeTokenFile,
      "--worker-interval-ms",
      "100",
    ],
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
    token: fs.readFileSync(path.join(dataDir, "session.token"), "utf8").trim(),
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

async function waitForJob(client, jobId, predicate, timeoutMs = 20_000) {
  const deadline = Date.now() + timeoutMs;
  let last = null;
  while (Date.now() < deadline) {
    last = await client.getJob(jobId);
    if (predicate(last)) return last;
    await sleep(100);
  }
  throw new Error(`job did not reach the expected state: ${JSON.stringify(last)}`);
}

let checks = 0;
function pass(label) {
  checks += 1;
  console.log(`PASS ${label}`);
}

async function main() {
  const mock = await startMockNode();
  const tokenFile = path.join(os.tmpdir(), `membridge-node-token-${process.pid}-${Date.now()}.txt`);
  fs.writeFileSync(tokenFile, "worker-test-node-token\n", { mode: 0o600 });
  const daemon = await startDaemon(mock.url, tokenFile);

  try {
    const client = createMembridgeClient({
      baseUrl: daemon.baseUrl,
      token: daemon.token,
    });

    const publishedMemory = await client.remember({
      namespace: "worker-test",
      type: "finding",
      title: "Publish through the outbox",
      tags: ["worker"],
      data: { ok: true },
    });
    const accepted = await client.publish(publishedMemory.id, {
      contextGraphId: "axiom-team",
      expectedAccessPolicy: "private",
      options: { publishEpochs: 2 },
    });
    assert.equal(accepted.operation, "publish");

    const job = await waitForJob(
      client,
      accepted.jobId,
      (candidate) => candidate.status === "succeeded" || candidate.status === "failed",
    );
    assert.equal(job.status, "succeeded", JSON.stringify(job));
    assert.equal(job.stage, "completed");
    assert.equal(job.ual, "did:dkg:base:84532/0xmock/1");
    pass("publish job completes with the node UAL");

    assert.equal(mock.state.creates, 1);
    assert.equal(mock.state.writes, 2);
    assert.equal(mock.state.publishes, 1);
    assert.ok(
      mock.state.calls.some((call) => call.includes("/wm/finalize")),
      "finalize was not called",
    );
    assert.ok(
      mock.state.calls.some((call) => call.includes("/swm/share")),
      "share was not called",
    );
    pass("write failure resumes from the same asset without a second create");

    const published = await client.find({ namespace: "worker-test" });
    assert.equal(published.items[0].visibility, "published");
    assert.equal(published.items[0].ual, "did:dkg:base:84532/0xmock/1");
    pass("publish moves the local memory to published with the UAL");

    const sharedMemory = await client.remember({
      namespace: "worker-share",
      type: "note",
      title: "Share through the outbox",
      data: { ok: true },
    });
    const shared = await client.share(sharedMemory.id, {
      contextGraphId: "axiom-team",
      expectedAccessPolicy: "private",
    });
    const shareJob = await waitForJob(
      client,
      shared.jobId,
      (candidate) => candidate.status === "succeeded" || candidate.status === "failed",
    );
    assert.equal(shareJob.status, "succeeded");
    assert.equal(shareJob.ual, null);
    const sharedPage = await client.find({ namespace: "worker-share" });
    assert.equal(sharedPage.items[0].visibility, "shared");
    pass("share job completes without a UAL and moves the memory to shared");

    await assert.rejects(
      () =>
        client.publish(sharedMemory.id, {
          contextGraphId: "public-team",
          expectedAccessPolicy: "private",
        }),
      (error) =>
        error instanceof MembridgeApiError &&
        error.status === 409 &&
        error.code === "ACCESS_POLICY_MISMATCH",
    );
    pass("expectedAccessPolicy is rejected before enqueue on a mismatch");

    await assert.rejects(
      () =>
        client.share(sharedMemory.id, {
          contextGraphId: "missing-team",
          expectedAccessPolicy: "private",
        }),
      (error) =>
        error instanceof MembridgeApiError &&
        error.status === 404 &&
        error.code === "CONTEXT_GRAPH_NOT_FOUND",
    );
    pass("unknown context graph is rejected during pre-flight");

    console.log(`Worker integration: ${checks} checks passed`);
  } finally {
    await stopDaemon(daemon);
    await mock.close();
    fs.rmSync(tokenFile, { force: true });
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
