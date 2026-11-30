#!/usr/bin/env node
// Lightweight Gate 0.1 readiness check. Never prints the token.
//
// Exit codes:
//   0  node reachable; JSON report on stdout
//   2  node unreachable
//   3  node reachable but no token was found

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';

const baseUrl = (process.env.DKG_BASE_URL || 'http://127.0.0.1:9200').replace(/\/+$/, '');

function resolveToken() {
  if (process.env.DKG_TOKEN) return process.env.DKG_TOKEN.trim();

  const candidates = [
    process.env.DKG_TOKEN_FILE,
    process.argv[2],
    path.join(os.homedir(), '.dkg', 'auth.token'),
  ].filter(Boolean);

  for (const candidate of candidates) {
    if (!fs.existsSync(candidate)) continue;
    const lines = fs
      .readFileSync(candidate, 'utf8')
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line.length > 0 && !line.startsWith('#'));
    if (lines.length > 0) return lines[0];
  }

  return null;
}

async function getJson(route, token) {
  const headers = { Accept: 'application/json' };
  if (token) headers.Authorization = `Bearer ${token}`;
  const response = await fetch(`${baseUrl}${route}`, {
    headers,
    signal: AbortSignal.timeout(10_000),
  });
  const text = await response.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    // status text is enough for diagnostics
  }
  return { status: response.status, json, text };
}

const token = resolveToken();
let status;
try {
  status = await getJson('/api/status');
} catch (error) {
  console.log(
    JSON.stringify(
      { reachable: false, base_url: baseUrl, error: error.name },
      null,
      2,
    ),
  );
  process.exit(2);
}

if (!status.json) {
  console.log(
    JSON.stringify(
      { reachable: true, base_url: baseUrl, status_code: status.status, error: 'non-json status' },
      null,
      2,
    ),
  );
  process.exit(2);
}

if (!token) {
  console.log(
    JSON.stringify(
      {
        reachable: true,
        token: false,
        base_url: baseUrl,
        node: {
          version: status.json.version,
          commit: status.json.commitShort,
          role: status.json.nodeRole,
          network: status.json.networkName,
        },
      },
      null,
      2,
    ),
  );
  process.exit(3);
}

const balances = await getJson('/api/wallets/balances', token);
const entries = balances.json?.balances ?? [];
const ethTotal = entries.reduce((sum, entry) => sum + Number(entry.eth || 0), 0);
const tracTotal = entries.reduce((sum, entry) => sum + Number(entry.trac || 0), 0);

console.log(
  JSON.stringify(
    {
      reachable: true,
      token: true,
      base_url: baseUrl,
      node: {
        version: status.json.version,
        commit: status.json.commitShort,
        role: status.json.nodeRole,
        network: status.json.networkName,
      },
      balances: {
        status: balances.status,
        chain_id: balances.json?.chainId ?? null,
        symbol: balances.json?.symbol ?? null,
        wallets: entries.length,
        eth_total: ethTotal,
        trac_total: tracTotal,
        funded: ethTotal > 0 && tracTotal > 0,
      },
    },
    null,
    2,
  ),
);
