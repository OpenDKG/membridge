#!/usr/bin/env node
// Live EIP-712 AuthorAttestation parity check against a V10 node.
//
// Creates a draft, writes one quad, finalizes it, rebuilds the typed data from
// the finalize response and compares our digest. The draft is discarded before
// exit; it is never shared or published and spends no chain funds.
//
// Usage:
//   $env:DKG_TOKEN_FILE = "...auth.token"
//   node scripts/eip712-parity.mjs

import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";

const tokenFile = process.env.DKG_TOKEN_FILE;
if (!tokenFile) {
  console.error("set DKG_TOKEN_FILE");
  process.exit(2);
}
const token = fs
  .readFileSync(tokenFile, "utf8")
  .split(/\r?\n/)
  .map((line) => line.trim())
  .find((line) => line.length > 0 && !line.startsWith("#"));
if (!token) {
  console.error("token file is empty");
  process.exit(2);
}

const targetRoot = process.env.CARGO_TARGET_DIR
  ? path.resolve(process.env.CARGO_TARGET_DIR)
  : path.resolve("target");
const suffix = process.platform === "win32" ? ".exe" : "";
const signBinary =
  process.env.MEMBRIDGE_SIGN_BIN ||
  path.join(targetRoot, "release", `membridge-sign${suffix}`);
if (!fs.existsSync(signBinary)) {
  console.error("build membridge-sign first");
  process.exit(2);
}

const base = process.env.DKG_BASE_URL || "http://127.0.0.1:9200";
const cg = process.env.DKG_CG || "membridge-conformance";
const name = `parity-${Date.now()}`;

async function call(method, route, body) {
  const response = await fetch(`${base}${route}`, {
    method,
    headers: {
      Accept: "application/json",
      "Content-Type": "application/json",
      Authorization: `Bearer ${token}`,
    },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(60_000),
  });
  const text = await response.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    // diagnostics below
  }
  return { status: response.status, json, text };
}

const created = await call("POST", "/api/knowledge-assets", {
  contextGraphId: cg,
  name,
});
if (created.status >= 300) {
  throw new Error(`create failed: ${created.status} ${created.text}`);
}

const written = await call(
  "POST",
  `/api/knowledge-assets/${encodeURIComponent(name)}/wm/write`,
  {
    contextGraphId: cg,
    quads: [
      {
        subject: `urn:membridge:parity:${name}`,
        predicate: "https://schema.org/name",
        object: `"eip712 parity ${name}"`,
      },
    ],
  },
);
if (written.status >= 300) {
  throw new Error(`write failed: ${written.status} ${written.text}`);
}

const finalized = await call(
  "POST",
  `/api/knowledge-assets/${encodeURIComponent(name)}/wm/finalize`,
  { contextGraphId: cg },
);
if (finalized.status >= 300) {
  throw new Error(`finalize failed: ${finalized.status} ${finalized.text}`);
}

const seal = finalized.json;
const quads = [
  {
    subject: `urn:membridge:parity:${name}`,
    predicate: "https://schema.org/name",
    object: `"eip712 parity ${name}"`,
  },
];
const quadsFile = path.join(os.tmpdir(), `membridge-quads-${Date.now()}.json`);
fs.writeFileSync(quadsFile, JSON.stringify({ quads }, null, 2));
const merkleResult = await new Promise((resolve, reject) => {
  const child = spawn(
    signBinary,
    ["v10-merkle", "--quads", quadsFile, "--expect", seal.merkleRoot],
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
  child.once("exit", (code) => resolve({ code, stdout, stderr }));
  child.once("error", reject);
});
const localMerkle =
  (merkleResult.stdout.match(/merkleRoot: (0x[0-9a-fA-F]+)/) || [])[1] ?? null;
const merkleMatch = merkleResult.code === 0 && localMerkle === seal.merkleRoot;

const ualNumber = Number(seal.kaUal.split("/").pop());
if (!Number.isSafeInteger(ualNumber)) {
  throw new Error(`bad kaUal ${seal.kaUal}`);
}
const reservedKaId = (BigInt(seal.authorAddress) << 96n) | BigInt(ualNumber);

const typedData = {
  types: {
    AuthorAttestation: [
      { name: "merkleRoot", type: "bytes32" },
      { name: "authorAddress", type: "address" },
      { name: "schemeVersion", type: "uint8" },
      { name: "reservedKaId", type: "uint256" },
    ],
  },
  primaryType: "AuthorAttestation",
  domain: {
    name: "KnowledgeAssetsLifecycle",
    version: "3.0.0",
    chainId: Number(seal.chainId),
    verifyingContract: seal.kav10Address,
  },
  message: {
    merkleRoot: seal.merkleRoot,
    authorAddress: seal.authorAddress,
    schemeVersion: seal.schemeVersion,
    reservedKaId: reservedKaId.toString(),
  },
};

const temp = path.join(os.tmpdir(), `membridge-parity-${Date.now()}.json`);
fs.writeFileSync(temp, JSON.stringify(typedData, null, 2));

const result = await new Promise((resolve, reject) => {
  const child = spawn(
    signBinary,
    ["eip712-digest", "--typed-data", temp, "--expect", seal.eip712Digest],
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
  child.once("exit", (code) => resolve({ code, stdout, stderr }));
  child.once("error", reject);
});

const localDigest = (result.stdout.match(/digest: (0x[0-9a-fA-F]+)/) || [])[1] ?? null;
const match = result.code === 0 && localDigest === seal.eip712Digest;
console.log(
  JSON.stringify(
    {
      run_at: new Date().toISOString(),
      node: { version: "10.1.3", network: "base:84532" },
      context_graph: cg,
      draft_name: name,
      merkle_root: seal.merkleRoot,
      local_merkle_root: localMerkle,
      merkle_match: merkleMatch,
      kav10_address: seal.kav10Address,
      reserved_ka_id: reservedKaId.toString(),
      node_digest: seal.eip712Digest,
      local_digest: localDigest,
      match,
    },
    null,
    2,
  ),
);

const discarded = await call(
  "POST",
  `/api/knowledge-assets/${encodeURIComponent(name)}/wm/discard`,
  { contextGraphId: cg },
);
console.log(`discard: HTTP ${discarded.status}`);
fs.rmSync(temp, { force: true });
fs.rmSync(quadsFile, { force: true });
if (!match || !merkleMatch) {
  process.exitCode = 1;
}
