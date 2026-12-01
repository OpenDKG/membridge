#!/usr/bin/env node
// Fund the local DKG node wallets from the official OriginTrail testnet faucet.
//
// The faucet is documented at:
// https://github.com/OriginTrail/dkg/blob/main/docs/setup/TESTNET_FAUCET.md
//
// It serves Base Sepolia ETH + test TRAC in one call for up to four wallets.
// This script never prints the node bearer token and never handles private keys.

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';

const DKG_BASE_URL = (process.env.DKG_BASE_URL || 'http://127.0.0.1:9200').replace(/\/+$/, '');
const FAUCET_URL = (process.env.DKG_FAUCET_URL || 'https://euphoria.origin-trail.network/faucet').replace(
  /\/+$/,
  '',
);
const DRY_RUN = process.argv.includes('--dry-run');
const TIMEOUT_MS = Number(process.env.DKG_FAUCET_TIMEOUT_MS || 180_000);

function resolveToken() {
  if (process.env.DKG_TOKEN) return process.env.DKG_TOKEN.trim();

  const candidates = [
    process.env.DKG_TOKEN_FILE,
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

async function requestJson(url, options = {}) {
  const response = await fetch(url, {
    ...options,
    signal: AbortSignal.timeout(TIMEOUT_MS),
  });
  const text = await response.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    // Keep raw text for diagnostics.
  }
  return { status: response.status, ok: response.ok, headers: response.headers, text, json };
}

async function main() {
  const token = resolveToken();
  if (!token) {
    console.error('No DKG token found; set DKG_TOKEN or DKG_TOKEN_FILE.');
    process.exit(3);
  }

  const health = await requestJson(`${FAUCET_URL}/health`, { method: 'GET' });
  if (!health.ok) {
    console.error(`Faucet health check failed: HTTP ${health.status} ${health.text}`);
    process.exit(2);
  }

  const balances = await requestJson(`${DKG_BASE_URL}/api/wallets/balances`, {
    headers: {
      Accept: 'application/json',
      Authorization: `Bearer ${token}`,
    },
  });

  if (!balances.ok || !Array.isArray(balances.json?.balances)) {
    console.error(`Could not read node wallets: HTTP ${balances.status} ${balances.text}`);
    process.exit(2);
  }

  const wallets = [...new Set(balances.json.balances.map((entry) => entry.address).filter(Boolean))];
  if (wallets.length === 0) {
    console.error('Node returned no wallet addresses.');
    process.exit(2);
  }
  if (wallets.length > 4) {
    console.error(`Faucet accepts at most 4 wallets; node returned ${wallets.length}.`);
    process.exit(2);
  }

  const idempotencyKey = `membridge-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  const body = {
    mode: 'v10_base_sepolia',
    wallets,
  };

  const endpoint = `${FAUCET_URL}/${DRY_RUN ? 'dry-run' : 'fund'}`;
  console.log(`faucet: ${endpoint}`);
  console.log(`wallets: ${wallets.join(', ')}`);
  console.log(`mode: ${body.mode}${DRY_RUN ? ' (dry run)' : ''}`);

  const funding = await requestJson(endpoint, {
    method: 'POST',
    headers: {
      Accept: 'application/json',
      'Content-Type': 'application/json',
      'Idempotency-Key': idempotencyKey,
    },
    body: JSON.stringify(body),
  });

  console.log(JSON.stringify(funding.json ?? { status: funding.status, text: funding.text }, null, 2));

  if (!funding.ok) {
    if (funding.status === 429) {
      console.error(`Rate limited; retry-after=${funding.headers.get('retry-after') ?? 'unknown'}`);
    }
    process.exit(2);
  }

  const summary = funding.json?.summary;
  if (summary && summary.failed > 0) {
    process.exit(2);
  }

  console.log(`request_id: ${funding.json?.requestId ?? 'unknown'}`);
  if (!DRY_RUN) {
    console.log('Funding transactions submitted. Check balances after the faucet transactions confirm.');
  }
}

main().catch((error) => {
  console.error(`funding failed: ${error.stack || error.message}`);
  process.exit(2);
});
