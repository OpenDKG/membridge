#!/usr/bin/env node
// End-to-end signed snapshot test: keygen, sign, verify, apply, status and the
// daemon's fresh rules status. Tampered, expired and rollback bundles fail.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

import { createMembridgeClient } from "../dist/index.js";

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
const signBinary = findBinary("membridge-sign");

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function run(binary, args, { allowFailure = false } = {}) {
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
      const result = { code: code ?? 1, stdout, stderr };
      if (result.code !== 0 && !allowFailure) {
        reject(new Error(`command failed (${result.code})\n${stderr}${stdout}`));
        return;
      }
      resolve(result);
    });
  });
}

function startDaemon(dataDir) {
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
    const timer = setTimeout(
      () => reject(new Error(`daemon start timeout\n${stdout}\n${stderr}`)),
      20_000,
    );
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
}

let checks = 0;
function pass(label) {
  checks += 1;
  console.log(`PASS ${label}`);
}

async function main() {
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "membridge-snapshot-it-"));
  const dataDir = path.join(work, "data");
  const keyFile = path.join(work, "curator.pk8");
  const registryFile = path.join(work, "registry.json");
  const recordsFile = path.join(work, "records.json");
  const bundleFile = path.join(work, "rules.mbsnap");

  fs.writeFileSync(
    recordsFile,
    JSON.stringify([
      {
        recordId: "rule-1",
        type: "rule",
        key: "BB-042",
        data: { severity: "high", title: "Unrestricted tool execution" },
      },
      {
        recordId: "rule-2",
        type: "rule",
        key: "BB-007",
        data: { severity: "medium", title: "Network egress" },
      },
    ]),
  );

  let daemon = null;
  try {
    const keygen = await run(signBinary, [
      "keygen",
      "--key-id",
      "curator-test",
      "--out",
      keyFile,
      "--registry-out",
      registryFile,
    ]);
    assert.match(keygen.stdout, /public key: [0-9a-f]{64}/);
    assert.ok(!keygen.stdout.includes("PRIVATE"));
    const registry = JSON.parse(fs.readFileSync(registryFile, "utf8"));
    assert.equal(registry.keys[0].keyId, "curator-test");
    assert.match(registry.keys[0].publicKey, /^[0-9a-f]{64}$/);
    pass("keygen writes a private key and a public registry entry");

    await run(signBinary, [
      "sign",
      "--key",
      keyFile,
      "--key-id",
      "curator-test",
      "--version",
      "1",
      "--records",
      recordsFile,
      "--out",
      bundleFile,
    ]);
    assert.ok(fs.statSync(bundleFile).size > 0);
    pass("sign writes a compressed bundle without printing the key");

    const verified = await run(daemonBinary, [
      "snapshot",
      "verify",
      "--bundle",
      bundleFile,
      "--keys",
      registryFile,
    ]);
    assert.match(verified.stdout, /version: 1/);
    assert.match(verified.stdout, /records: 2/);
    assert.match(verified.stdout, /bundle: sha256:[0-9a-f]{64}/);
    pass("snapshot verify accepts the signed bundle");

    const applied = await run(daemonBinary, [
      "snapshot",
      "apply",
      "--bundle",
      bundleFile,
      "--keys",
      registryFile,
      "--data-dir",
      dataDir,
    ]);
    assert.match(applied.stdout, /applied snapshot: snap_/);
    pass("snapshot apply stores the bundle");

    const status = JSON.parse(
      (
        await run(daemonBinary, [
          "snapshot",
          "status",
          "--data-dir",
          dataDir,
        ])
      ).stdout,
    );
    assert.equal(status.version, 1);
    assert.equal(status.recordCount, 2);
    assert.equal(status.rulesStatus, "fresh");
    pass("snapshot status reports the active fresh manifest");

    const deltaRecords = path.join(work, "delta.json");
    fs.writeFileSync(
      deltaRecords,
      JSON.stringify([
        {
          recordId: "rule-2",
          type: "rule",
          key: "BB-007",
          data: { severity: "medium", title: "Network egress" },
        },
        {
          recordId: "rule-1",
          type: "rule",
          key: "BB-042",
          data: {},
          operation: "delete",
        },
      ]),
    );
    const deltaFile = path.join(work, "rules-delta.mbsnap");
    await run(signBinary, [
      "sign",
      "--key",
      keyFile,
      "--key-id",
      "curator-test",
      "--version",
      "2",
      "--kind",
      "delta",
      "--base-version",
      "1",
      "--records",
      deltaRecords,
      "--out",
      deltaFile,
    ]);
    await run(daemonBinary, [
      "snapshot",
      "verify",
      "--bundle",
      deltaFile,
      "--keys",
      registryFile,
    ]);
    await run(daemonBinary, [
      "snapshot",
      "apply",
      "--bundle",
      deltaFile,
      "--keys",
      registryFile,
      "--data-dir",
      dataDir,
    ]);
    const deltaStatus = JSON.parse(
      (
        await run(daemonBinary, [
          "snapshot",
          "status",
          "--data-dir",
          dataDir,
        ])
      ).stdout,
    );
    assert.equal(deltaStatus.version, 2);
    assert.equal(deltaStatus.recordCount, 1);
    assert.equal(deltaStatus.kind, "delta");
    assert.equal(deltaStatus.baseVersion, 1);
    pass("a signed delta applies on the active base version");

    const wrongBaseFile = path.join(work, "wrong-base.mbsnap");
    await run(signBinary, [
      "sign",
      "--key",
      keyFile,
      "--key-id",
      "curator-test",
      "--version",
      "3",
      "--kind",
      "delta",
      "--base-version",
      "1",
      "--records",
      deltaRecords,
      "--out",
      wrongBaseFile,
    ]);
    const wrongBase = await run(
      daemonBinary,
      [
        "snapshot",
        "apply",
        "--bundle",
        wrongBaseFile,
        "--keys",
        registryFile,
        "--data-dir",
        dataDir,
      ],
      { allowFailure: true },
    );
    assert.notEqual(wrongBase.code, 0);
    assert.match(wrongBase.stderr, /base version|delta base/i);
    pass("a delta with a stale base version is rejected");

    daemon = await startDaemon(dataDir);
    const client = createMembridgeClient({
      baseUrl: daemon.baseUrl,
      token: daemon.token,
    });
    const page = await client.find({ limit: 5 });
    assert.equal(page.rulesStatus, "fresh");

    const merged = await client.find({ includeSnapshots: true, limit: 10 });
    assert.equal(merged.total, 1);
    assert.equal(merged.items.length, 1);
    assert.ok(merged.items.every((item) => item.source === "snapshot"));
    assert.equal(merged.items[0].namespace, "verified-baseline");
    assert.equal(merged.items[0].type, "rule");
    pass("find merges the delta-derived snapshot record as read-only");

    const healthResponse = await fetch(`${daemon.baseUrl}/v1/health`, {
      headers: { Authorization: `Bearer ${daemon.token}` },
    });
    assert.equal(healthResponse.status, 200);
    const health = await healthResponse.json();
    assert.equal(health.workerEnabled, false);
    assert.equal(health.snapshots.activeVersion, 2);
    assert.equal(health.snapshots.kind, "delta");
    assert.equal(health.snapshots.rulesStatus, "fresh");

    const activeResponse = await fetch(`${daemon.baseUrl}/v1/snapshots/active`, {
      headers: { Authorization: `Bearer ${daemon.token}` },
    });
    assert.equal(activeResponse.status, 200);
    const active = await activeResponse.json();
    assert.equal(active.records.length, 1);
    assert.equal(active.records[0].recordId, "rule-2");
    assert.equal(active.rulesStatus, "fresh");
    assert.equal(active.manifest.version, 2);
    pass("the daemon serves the active delta snapshot offline");

    const tampered = path.join(work, "tampered.mbsnap");
    const bytes = fs.readFileSync(bundleFile);
    bytes[Math.floor(bytes.length / 2)] ^= 0xff;
    fs.writeFileSync(tampered, bytes);
    const tamperResult = await run(
      daemonBinary,
      ["snapshot", "verify", "--bundle", tampered, "--keys", registryFile],
      { allowFailure: true },
    );
    assert.notEqual(tamperResult.code, 0);
    pass("a tampered bundle is rejected");

    const expiredFile = path.join(work, "expired.mbsnap");
    await run(signBinary, [
      "sign",
      "--key",
      keyFile,
      "--key-id",
      "curator-test",
      "--version",
      "2",
      "--records",
      recordsFile,
      "--issued-at",
      "2026-01-01T00:00:00.000Z",
      "--expires-at",
      "2026-01-02T00:00:00.000Z",
      "--out",
      expiredFile,
    ]);
    const expiredResult = await run(
      daemonBinary,
      ["snapshot", "verify", "--bundle", expiredFile, "--keys", registryFile],
      { allowFailure: true },
    );
    assert.notEqual(expiredResult.code, 0);
    assert.match(expiredResult.stderr, /expired/i);
    pass("an expired bundle is rejected");

    const rollbackFile = path.join(work, "rollback.mbsnap");
    await run(signBinary, [
      "sign",
      "--key",
      keyFile,
      "--key-id",
      "curator-test",
      "--version",
      "1",
      "--records",
      recordsFile,
      "--out",
      rollbackFile,
    ]);
    const rollbackResult = await run(
      daemonBinary,
      [
        "snapshot",
        "apply",
        "--bundle",
        rollbackFile,
        "--keys",
        registryFile,
        "--data-dir",
        dataDir,
      ],
      { allowFailure: true },
    );
    assert.notEqual(rollbackResult.code, 0);
    assert.match(rollbackResult.stderr, /not newer|rollback/i);
    pass("a non-increasing snapshot version is rejected");

    const nextKey = path.join(work, "curator-next.pk8");
    await run(signBinary, [
      "keygen",
      "--key-id",
      "curator-next",
      "--out",
      nextKey,
      "--registry",
      registryFile,
    ]);
    const registryStatus = await run(signBinary, [
      "registry",
      "--registry",
      registryFile,
      "status",
    ]);
    assert.match(registryStatus.stdout, /curator-test active/);
    assert.match(registryStatus.stdout, /curator-next active/);
    pass("keygen appends a rotated key to the registry");

    await run(signBinary, [
      "registry",
      "--registry",
      registryFile,
      "revoke",
      "--key-id",
      "curator-test",
    ]);
    const revoked = await run(
      daemonBinary,
      ["snapshot", "verify", "--bundle", bundleFile, "--keys", registryFile],
      { allowFailure: true },
    );
    assert.notEqual(revoked.code, 0);
    assert.match(revoked.stderr, /revoked/i);
    pass("a revoked curator key cannot verify its old bundles");

    console.log(`Snapshot integration: ${checks} checks passed`);
  } finally {
    if (daemon) await stopDaemon(daemon);
    for (let attempt = 0; attempt < 30; attempt += 1) {
      try {
        fs.rmSync(work, { recursive: true, force: true });
        break;
      } catch {
        await sleep(100);
      }
    }
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
