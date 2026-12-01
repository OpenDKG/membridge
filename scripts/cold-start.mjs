#!/usr/bin/env node
// Measure release cold start: spawn membridged, then wait for an authenticated
// /v1/health response. Never prints the session token.

import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";

const targetRoot = process.env.CARGO_TARGET_DIR
  ? path.resolve(process.env.CARGO_TARGET_DIR)
  : path.resolve("target");
const suffix = process.platform === "win32" ? ".exe" : "";
const binary = path.join(targetRoot, "release", `membridged${suffix}`);
if (!fs.existsSync(binary)) {
  console.error(`missing ${binary}; run cargo build --release --bin membridged first`);
  process.exit(2);
}

const maxMs = Number(process.argv[2] ?? 500);
const keepData = process.env.MEMBRIDGE_COLD_KEEP === "1";
const providedDir = process.env.MEMBRIDGE_COLD_DIR;
const dataDir =
  providedDir ?? fs.mkdtempSync(path.join(os.tmpdir(), "membridge-cold-"));
const started = process.hrtime.bigint();
const child = spawn(
  binary,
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

function elapsedMs() {
  return Number(process.hrtime.bigint() - started) / 1_000_000;
}

const baseUrl = await new Promise((resolve, reject) => {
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

const token = fs
  .readFileSync(path.join(dataDir, "session.token"), "utf8")
  .trim();

const deadline = Date.now() + 10_000;
let status = 0;
while (Date.now() < deadline) {
  try {
    const response = await fetch(`${baseUrl}/v1/health`, {
      headers: { Authorization: `Bearer ${token}` },
      signal: AbortSignal.timeout(1_000),
    });
    status = response.status;
    if (status === 200) break;
  } catch {
    // daemon is still accepting connections
  }
  await new Promise((resolve) => setTimeout(resolve, 10));
}

const elapsed = Math.round(elapsedMs());
console.log(`cold_start_ms=${elapsed} status=${status} max_ms=${maxMs}`);

child.kill();
await new Promise((resolve) => child.once("exit", resolve));
if (!keepData && !providedDir) {
  for (let attempt = 0; attempt < 20; attempt += 1) {
    try {
      fs.rmSync(dataDir, { recursive: true, force: true });
      break;
    } catch {
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
  }
}

if (status !== 200 || (maxMs > 0 && elapsed > maxMs)) {
  process.exitCode = 1;
}
