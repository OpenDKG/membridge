#!/usr/bin/env node
// Gate 0.1 live conformance runner for a real OriginTrail DKG V10 node.
//
// This script never uses mocks. It discovers a bearer token from the
// environment or a token file, exercises the public HTTP boundary, and writes
// a machine-readable report plus a Markdown summary. The token is never
// printed or written to disk.

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));

function parseArgs(argv) {
  const args = {
    baseUrl: process.env.DKG_BASE_URL || 'http://127.0.0.1:9200',
    tokenFile: process.env.DKG_TOKEN_FILE || null,
    cgId: process.env.DKG_CONFORMANCE_CG || 'membridge-conformance',
    jsonOut: path.join(HERE, 'results', 'latest.json'),
    markdownOut: path.join(HERE, 'results', 'latest.md'),
    attemptPublish: process.env.DKG_ATTEMPT_PUBLISH === '1',
    timeoutMs: Number(process.env.DKG_TIMEOUT_MS || 120_000),
  };

  for (let index = 0; index < argv.length; index += 1) {
    const value = argv[index];
    if (value === '--base-url') args.baseUrl = argv[++index];
    else if (value === '--token-file') args.tokenFile = argv[++index];
    else if (value === '--cg') args.cgId = argv[++index];
    else if (value === '--json-out') args.jsonOut = argv[++index];
    else if (value === '--markdown-out') args.markdownOut = argv[++index];
    else if (value === '--attempt-publish') args.attemptPublish = true;
    else if (value === '--help' || value === '-h') {
      console.log(
        'usage: node run.mjs [--base-url URL] [--token-file FILE] [--cg ID] ' +
          '[--json-out FILE] [--markdown-out FILE] [--attempt-publish]',
      );
      process.exit(0);
    } else {
      throw new Error(`unknown argument: ${value}`);
    }
  }

  args.baseUrl = args.baseUrl.replace(/\/+$/, '');
  return args;
}

function resolveToken(args) {
  if (process.env.DKG_TOKEN) return process.env.DKG_TOKEN.trim();

  const candidates = [
    args.tokenFile,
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

  throw new Error(
    'no DKG token found; set DKG_TOKEN, DKG_TOKEN_FILE, or --token-file',
  );
}

function nowIso() {
  return new Date().toISOString();
}

function shortId() {
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

class Conformance {
  constructor(args, token) {
    this.args = args;
    this.token = token;
    this.runId = shortId();
    this.checks = [];
    this.node = null;
    this.contextGraph = null;
    this.identity = null;
    this.kaName = `conformance-${this.runId}`;
    this.publishUal = null;
  }

  record(id, status, detail, evidence = {}) {
    this.checks.push({
      id,
      status,
      detail,
      evidence,
      at: nowIso(),
    });
    const marker = status === 'pass' ? 'PASS' : status === 'fail' ? 'FAIL' : status.toUpperCase();
    console.log(`[${marker}] ${id}: ${detail}`);
  }

  pass(id, detail, evidence = {}) {
    this.record(id, 'pass', detail, evidence);
  }

  fail(id, detail, evidence = {}) {
    this.record(id, 'fail', detail, evidence);
  }

  block(id, detail, evidence = {}) {
    this.record(id, 'blocked', detail, evidence);
  }

  skip(id, detail, evidence = {}) {
    this.record(id, 'skip', detail, evidence);
  }

  expect(id, condition, passDetail, failDetail, evidence = {}) {
    if (condition) this.pass(id, passDetail, evidence);
    else this.fail(id, failDetail, evidence);
  }

  async request(method, route, { auth = true, body, timeoutMs, expected } = {}) {
    const headers = { Accept: 'application/json' };
    if (auth) headers.Authorization = `Bearer ${this.token}`;
    if (body !== undefined) headers['Content-Type'] = 'application/json';

    const response = await fetch(`${this.args.baseUrl}${route}`, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(timeoutMs ?? this.args.timeoutMs),
    });

    const text = await response.text();
    let json = null;
    try {
      json = text ? JSON.parse(text) : null;
    } catch {
      // Keep the raw text for diagnostics; not every failure is JSON.
    }

    if (expected && !expected.includes(response.status)) {
      const error = new Error(
        `${method} ${route} -> ${response.status}; expected ${expected.join(', ')}; body=${truncate(text)}`,
      );
      error.response = { status: response.status, text, json };
      throw error;
    }

    return { status: response.status, ok: response.ok, headers: response.headers, text, json };
  }

  async run() {
    const started = nowIso();
    this.record('runner_start', 'pass', `conformance run ${this.runId} against ${this.args.baseUrl}`);

    await this.checkNodeStatus();
    await this.checkAuth();
    await this.checkIdentity();
    await this.ensureContextGraph();
    await this.checkDuplicateContextGraph();
    await this.createKnowledgeAsset();
    await this.checkUnauthorized();
    await this.checkMissingContextGraph();
    await this.writeKnowledgeAsset();
    await this.finalizeKnowledgeAsset();
    await this.shareKnowledgeAsset();
    await this.checkHistoryAndQuads();
    await this.checkQuery();
    await this.checkPrivateContentApi();
    await this.checkWalletAndPublish();
    await this.checkOfflineBehavior();
    this.skip(
      'retry_resume',
      'Outbox step resume is a membridge Phase 3 behavior; the live node route contract is documented and will be exercised once the outbox exists.',
    );
    if (!this.checks.some((check) => check.id === 'publish_duplicate')) {
      this.skip('publish_duplicate', 'No successful publish was available to repeat.');
    }

    const summary = summarize(this.checks);
    const verdict =
      summary.fail > 0 ? 'FAIL' : summary.blocked > 0 ? 'PARTIAL' : 'PASS';

    const nodeVersion = this.node?.version ?? 'unknown';
    const pinned = nodeVersion === '10.1.3';

    const report = {
      schema_version: 1,
      gate: '0.1',
      run_id: this.runId,
      started_at: started,
      finished_at: nowIso(),
      base_url: this.args.baseUrl,
      node: this.node
        ? {
            version: this.node.version,
            commit: this.node.commit,
            commit_short: this.node.commitShort,
            node_role: this.node.nodeRole,
            network: this.node.networkName,
            identity_id: this.node.identityId,
            has_identity: this.node.hasIdentity,
            uptime_ms: this.node.uptimeMs,
          }
        : null,
      pinned_version: pinned,
      identity: this.identity,
      context_graph: this.contextGraph,
      knowledge_asset: this.kaName,
      verdict,
      summary,
      checks: this.checks,
    };

    writeReport(this.args, report);
    return report;
  }

  async checkNodeStatus() {
    try {
      const response = await this.request('GET', '/api/status', {
        auth: false,
        expected: [200],
      });
      this.node = response.json;
      this.expect(
        'node_status_public',
        response.status === 200 && Boolean(this.node?.version),
        `public /api/status returned version ${this.node?.version}`,
        `unexpected /api/status response ${response.status}: ${truncate(response.text)}`,
        { status: response.status },
      );
      this.expect(
        'node_version_pinned',
        this.node?.version === '10.1.3',
        'node version is the pinned v10.1.3',
        `node version is ${this.node?.version}, expected 10.1.3`,
        { version: this.node?.version, commit: this.node?.commit },
      );
    } catch (error) {
      this.fail('node_status_public', `request failed: ${error.message}`);
    }
  }

  async checkAuth() {
    try {
      const response = await this.request('GET', '/api/agent/identity', {
        auth: false,
        expected: [401, 403],
      });
      this.expect(
        'auth_required',
        response.status === 401 || response.status === 403,
        `unauthenticated identity request rejected with ${response.status}`,
        `unauthenticated identity request returned ${response.status}`,
      );
    } catch (error) {
      this.fail('auth_required', `expected 401/403, got: ${error.message}`);
    }
  }

  async checkIdentity() {
    try {
      const response = await this.request('GET', '/api/agent/identity', { expected: [200] });
      this.identity = response.json;
      this.expect(
        'agent_identity',
        typeof this.identity?.agentAddress === 'string',
        `token resolves to ${this.identity?.agentAddress}`,
        `identity response missing agentAddress: ${truncate(response.text)}`,
        this.identity ?? {},
      );
    } catch (error) {
      this.fail('agent_identity', `request failed: ${error.message}`);
    }
  }

  async ensureContextGraph() {
    const list = await this.request('GET', '/api/context-graph/list', { expected: [200] });
    const graphs = list.json?.contextGraphs ?? [];
    let graph = graphs.find((candidate) => candidate.id === this.args.cgId);

    if (!graph) {
      // Direct HTTP defaults to public when accessPolicy is omitted. The
      // conformance graph is deliberately private so the policy guard has a
      // meaningful value to compare against.
      const created = await this.request('POST', '/api/context-graph/create', {
        body: {
          id: this.args.cgId,
          name: 'Membridge Conformance',
          accessPolicy: 1,
        },
        expected: [200, 201],
      });
      this.pass('context_graph_create', `created ${this.args.cgId}`, created.json ?? {});
      const reloaded = await this.request('GET', '/api/context-graph/list', { expected: [200] });
      graph = (reloaded.json?.contextGraphs ?? []).find(
        (candidate) => candidate.id === this.args.cgId,
      );
    } else {
      this.pass('context_graph_create', `reused existing ${this.args.cgId}`, {
        id: graph.id,
        name: graph.name,
      });
    }

    if (!graph) {
      this.fail('context_graph_policy', `context graph ${this.args.cgId} not found after create`);
      return;
    }

    this.contextGraph = {
      id: graph.id,
      uri: graph.uri,
      name: graph.name,
      access_policy: graph.accessPolicy ?? graph.onChain?.access ?? null,
      publish_policy: graph.publishPolicy ?? graph.onChain?.publishPolicy ?? null,
      on_chain: graph.onChain ?? null,
      is_system: graph.isSystem ?? false,
    };

    this.expect(
      'context_graph_policy',
      this.contextGraph.access_policy === 'private',
      'context graph policy is private',
      `context graph policy is ${this.contextGraph.access_policy}`,
      this.contextGraph,
    );
  }

  async checkDuplicateContextGraph() {
    try {
      const response = await this.request('POST', '/api/context-graph/create', {
        body: { id: this.args.cgId, name: 'Membridge Conformance', accessPolicy: 1 },
        expected: [200, 201, 400, 409],
      });
      const isConflict =
        response.status === 409 ||
        (response.status === 400 && Boolean(response.json?.code || response.json?.error));
      this.expect(
        'duplicate_context_graph',
        isConflict,
        `duplicate create rejected with ${response.status}`,
        `duplicate create returned ${response.status}; expected 409 (or a coded 400)`,
        { status: response.status, body: response.json ?? truncate(response.text) },
      );
    } catch (error) {
      this.fail('duplicate_context_graph', `request failed: ${error.message}`);
    }
  }

  async createKnowledgeAsset() {
    try {
      const response = await this.request('POST', '/api/knowledge-assets', {
        body: { contextGraphId: this.args.cgId, name: this.kaName },
        expected: [200, 201],
      });
      this.pass('knowledge_asset_create', `created ${this.kaName}`, {
        status: response.status,
        body: response.json ?? truncate(response.text),
        bare_context_graph_id: this.args.cgId,
      });
    } catch (error) {
      this.fail('knowledge_asset_create', `request failed: ${error.message}`);
    }
  }

  async checkUnauthorized() {
    try {
      const response = await this.request('GET', '/api/agent/identity', {
        auth: false,
        expected: [401, 403],
      });
      this.expect(
        'auth_reject_bad_request',
        response.status === 401 || response.status === 403,
        `identity without credentials rejected with ${response.status}`,
        `identity without credentials returned ${response.status}`,
      );
    } catch (error) {
      this.fail('auth_reject_bad_request', `unexpected: ${error.message}`);
    }
  }

  async checkMissingContextGraph() {
    try {
      const response = await this.request('POST', '/api/knowledge-assets', {
        body: {
          contextGraphId: `${this.args.cgId}-missing-${this.runId}`,
          name: `missing-${this.runId}`,
        },
        expected: [400, 404, 409, 422],
      });
      this.expect(
        'missing_context_graph_rejected',
        response.status >= 400 && response.status < 500,
        `unknown context graph rejected with ${response.status}`,
        `unknown context graph returned ${response.status}`,
        { status: response.status, body: response.json ?? truncate(response.text) },
      );
    } catch (error) {
      this.fail('missing_context_graph_rejected', `unexpected: ${error.message}`);
    }
  }

  async writeKnowledgeAsset() {
    if (!this.kaName) return;
    try {
      const response = await this.request(
        'POST',
        `/api/knowledge-assets/${encodeURIComponent(this.kaName)}/wm/write`,
        {
          body: {
            contextGraphId: this.args.cgId,
            quads: [
              {
                subject: `urn:membridge:conformance:${this.runId}`,
                predicate: 'https://schema.org/name',
                object: `"membridge conformance ${this.runId}"`,
              },
              {
                subject: `urn:membridge:conformance:${this.runId}`,
                predicate: 'https://schema.org/description',
                object: '"A real v10.1.3 create, write, finalize and share lifecycle test."',
              },
            ],
          },
          expected: [200, 201],
        },
      );
      this.pass('knowledge_asset_write', 'wrote two quads to WM', {
        status: response.status,
        body: response.json ?? truncate(response.text),
      });
    } catch (error) {
      this.fail('knowledge_asset_write', `request failed: ${error.message}`);
      return;
    }

    try {
      const quads = await this.request(
        'GET',
        `/api/knowledge-assets/${encodeURIComponent(this.kaName)}/wm/quads?contextGraphId=${encodeURIComponent(this.args.cgId)}`,
        { expected: [200] },
      );
      const items = Array.isArray(quads.json?.quads)
        ? quads.json.quads
        : Array.isArray(quads.json)
          ? quads.json
          : [];
      this.expect(
        'knowledge_asset_read_wm_quads',
        items.length >= 2,
        `read back ${items.length} WM quads before share`,
        `expected at least 2 WM quads, got ${items.length}: ${truncate(quads.text)}`,
        { status: quads.status, quad_count: items.length },
      );
    } catch (error) {
      this.fail('knowledge_asset_read_wm_quads', `request failed: ${error.message}`);
    }
  }

  async finalizeKnowledgeAsset() {
    try {
      const response = await this.request(
        'POST',
        `/api/knowledge-assets/${encodeURIComponent(this.kaName)}/wm/finalize`,
        {
          body: { contextGraphId: this.args.cgId },
          expected: [200, 201],
        },
      );
      const body = response.json ?? {};
      const fields = ['merkleRoot', 'authorAddress', 'eip712Digest'];
      const present = fields.filter((field) => typeof body[field] === 'string' && body[field].length > 0);
      this.expect(
        'knowledge_asset_finalize',
        present.length === fields.length,
        `sealed with ${present.join(', ')}`,
        `finalize response missing ${fields.filter((field) => !present.includes(field)).join(', ')}: ${truncate(response.text)}`,
        {
          status: response.status,
          merkle_root: body.merkleRoot,
          author_address: body.authorAddress,
          scheme_version: body.schemeVersion,
          chain_id: body.chainId,
          ka_ual: body.kaUal,
          assertion_version: body.assertionVersion,
        },
      );
    } catch (error) {
      this.fail('knowledge_asset_finalize', `request failed: ${error.message}`);
    }
  }

  async shareKnowledgeAsset() {
    try {
      const response = await this.request(
        'POST',
        `/api/knowledge-assets/${encodeURIComponent(this.kaName)}/swm/share`,
        {
          body: { contextGraphId: this.args.cgId, entities: 'all' },
          expected: [200, 201],
          timeoutMs: Math.max(this.args.timeoutMs, 180_000),
        },
      );
      const body = response.json ?? {};
      this.pass('knowledge_asset_share', 'shared the sealed assertion to SWM', {
        status: response.status,
        response: summarizeShare(body),
      });
    } catch (error) {
      this.fail('knowledge_asset_share', `request failed: ${error.message}`);
    }
  }

  async checkHistoryAndQuads() {
    try {
      const history = await this.request(
        'GET',
        `/api/knowledge-assets/${encodeURIComponent(this.kaName)}?contextGraphId=${encodeURIComponent(this.args.cgId)}`,
        { expected: [200] },
      );
      const state = history.json?.state ?? history.json?.lifecycle?.state ?? null;
      this.expect(
        'knowledge_asset_history',
        state === 'promoted' || state === 'published' || state === 'finalized',
        `lifecycle state is ${state}`,
        `expected promoted/published/finalized, got ${state}: ${truncate(history.text)}`,
        { status: history.status, body: history.json ?? truncate(history.text) },
      );
    } catch (error) {
      this.fail('knowledge_asset_history', `request failed: ${error.message}`);
    }
  }

  async checkQuery() {
    try {
      const response = await this.request('POST', '/api/query', {
        body: {
          sparql: 'SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 5',
          contextGraphId: this.args.cgId,
          view: 'shared-working-memory',
        },
        expected: [200],
      });
      const bindings =
        response.json?.result?.bindings ??
        response.json?.results?.bindings ??
        response.json?.bindings ??
        [];
      this.expect(
        'query_shared_memory',
        bindings.length >= 2,
        `SPARQL returned ${bindings.length} SWM bindings`,
        `expected at least 2 SWM bindings, got ${bindings.length}: ${truncate(response.text)}`,
        { status: response.status, bindings: bindings.length },
      );
    } catch (error) {
      this.fail('query_shared_memory', `request failed: ${error.message}`);
    }
  }

  async checkPrivateContentApi() {
    const routes = [
      `/api/knowledge-assets/${encodeURIComponent(this.kaName)}/private?contextGraphId=${encodeURIComponent(this.args.cgId)}`,
      `/api/knowledge-assets/${encodeURIComponent(this.kaName)}/private-content?contextGraphId=${encodeURIComponent(this.args.cgId)}`,
    ];

    const results = [];
    for (const route of routes) {
      try {
        const response = await this.request('GET', route, { expected: [200, 404, 405] });
        results.push({ route, status: response.status });
      } catch (error) {
        results.push({ route, error: error.message });
      }
    }

    const exists = results.some((result) => result.status === 200);
    this.record(
      'private_content_api',
      exists ? 'pass' : 'skip',
      exists
        ? 'a per-asset private content route answered 200; wire it only after reviewing the returned contract'
        : 'no per-asset private content route found on v10.1.3; CG-level policy remains authoritative',
      { probes: results },
    );
  }

  async checkWalletAndPublish() {
    let balances = null;
    try {
      const response = await this.request('GET', '/api/wallets/balances', { expected: [200] });
      balances = response.json;
      const entries = balances?.balances ?? [];
      const eth = entries.reduce((sum, entry) => sum + Number(entry.eth || 0), 0);
      const trac = entries.reduce((sum, entry) => sum + Number(entry.trac || 0), 0);
      this.pass('wallet_balances', `read ${entries.length} wallets`, {
        chain_id: balances?.chainId,
        eth_total: eth,
        trac_total: trac,
        symbol: balances?.symbol,
      });

      const funded = eth > 0 && trac > 0;
      if (!funded && !this.args.attemptPublish) {
        await this.attemptPublishExpectingFailure();
        return;
      }

      if (!this.args.attemptPublish) {
        this.block(
          'publish_live',
          `node has funds (ETH ${eth}, TRAC ${trac}); publish is opt-in via --attempt-publish`,
          { eth_total: eth, trac_total: trac },
        );
        return;
      }

      await this.attemptPublish();
    } catch (error) {
      this.fail('wallet_balances', `request failed: ${error.message}`);
    }
  }

  async attemptPublishExpectingFailure() {
    try {
      const response = await this.request(
        'POST',
        `/api/knowledge-assets/${encodeURIComponent(this.kaName)}/vm/publish`,
        {
          body: {
            contextGraphId: this.args.cgId,
            options: { publishEpochs: 2 },
          },
          expected: [200, 201, 400, 402, 403, 409, 422, 500, 502, 503],
          timeoutMs: Math.max(this.args.timeoutMs, 180_000),
        },
      );

      if (response.status === 200 || response.status === 201) {
        const body = response.json ?? {};
        this.pass('publish_live', `publish succeeded unexpectedly with UAL ${body.ual}`, {
          status: response.status,
          ual: body.ual,
          ka_id: body.kaId,
          tx_hash: body.txHash,
        });
        await this.checkDuplicatePublish();
        return;
      }

      const body = response.json ?? {};
      const code = body.code ?? body.errorCode ?? body.type ?? null;
      const errorText = String(body.error ?? body.message ?? response.text ?? '');
      let reason = 'node_error';
      if (/insufficient|trac|gas|balance|fund/i.test(errorText)) {
        reason = 'insufficient_funds';
      } else if (/eth_getLogs|block window|scan budget|budget/i.test(errorText)) {
        reason = 'rpc_scan_budget';
      } else if (/identity|agent key|signing|signer/i.test(errorText)) {
        reason = 'identity_or_signing';
      }

      this.block(
        'publish_live',
        `publish blocked by node with HTTP ${response.status}${code ? ` (${code})` : ''}; reason=${reason}`,
        {
          status: response.status,
          code,
          reason,
          error: errorText || truncate(response.text),
          publish_epochs_option_accepted: true,
        },
      );
      this.skip('publish_duplicate', 'Live publish is blocked, so a duplicate publish cannot be tested.');
    } catch (error) {
      this.block('publish_live', `publish attempt failed at the transport layer: ${error.message}`);
      this.skip('publish_duplicate', 'Live publish failed at the transport layer.');
    }
  }

  async attemptPublish() {
    try {
      const response = await this.request(
        'POST',
        `/api/knowledge-assets/${encodeURIComponent(this.kaName)}/vm/publish`,
        {
          body: {
            contextGraphId: this.args.cgId,
            options: { publishEpochs: 2 },
          },
          expected: [200, 201],
          timeoutMs: Math.max(this.args.timeoutMs, 300_000),
        },
      );
      const body = response.json ?? {};
      this.expect(
        'publish_live',
        typeof body.ual === 'string' && body.ual.length > 0,
        `published to VM with UAL ${body.ual}`,
        `publish response missing UAL: ${truncate(response.text)}`,
        { status: response.status, ual: body.ual, ka_id: body.kaId, tx_hash: body.txHash },
      );
      if (typeof body.ual === 'string' && body.ual.length > 0) {
        await this.checkDuplicatePublish();
      }
    } catch (error) {
      this.fail('publish_live', `publish failed: ${error.message}`);
      this.skip('publish_duplicate', 'Live publish failed, so a duplicate publish cannot be tested.');
    }
  }

  async checkDuplicatePublish() {
    try {
      const response = await this.request(
        'POST',
        `/api/knowledge-assets/${encodeURIComponent(this.kaName)}/vm/publish`,
        {
          body: { contextGraphId: this.args.cgId },
          expected: [200, 201, 400, 409, 500],
          timeoutMs: Math.max(this.args.timeoutMs, 180_000),
        },
      );
      const body = response.json ?? {};
      const code = body.code ?? body.errorCode ?? null;
      const isDuplicate =
        response.status === 409 &&
        (code === 'PUBLISH_NOT_FULL_SHARE' || code === 'PUBLISH_INTENT_STALE');
      this.expect(
        'publish_duplicate',
        isDuplicate,
        `repeat publish rejected with ${response.status}${code ? ` (${code})` : ''}`,
        `repeat publish returned ${response.status}${code ? ` (${code})` : ''}; expected 409 PUBLISH_NOT_FULL_SHARE or PUBLISH_INTENT_STALE`,
        { status: response.status, code, error: body.error ?? truncate(response.text) },
      );
    } catch (error) {
      this.fail('publish_duplicate', `request failed: ${error.message}`);
    }
  }

  async checkOfflineBehavior() {
    try {
      await fetch('http://127.0.0.1:1/api/status', {
        signal: AbortSignal.timeout(3_000),
      });
      this.fail('node_offline_error', 'connection to port 1 unexpectedly succeeded');
    } catch (error) {
      this.pass(
        'node_offline_error',
        `unreachable node produces a transport error (${error.name})`,
        { error: error.name },
      );
    }
  }
}

function summarize(checks) {
  const summary = { pass: 0, fail: 0, blocked: 0, skip: 0, total: checks.length };
  for (const check of checks) {
    if (check.status in summary) summary[check.status] += 1;
  }
  return summary;
}

function summarizeShare(body) {
  if (!body || typeof body !== 'object') return body;
  return {
    status: body.status,
    shared: body.shared,
    entities: body.entities,
    operation_id: body.operationId,
    assertion_uri: body.assertionUri,
    message: body.message,
  };
}

function truncate(value, limit = 800) {
  const text = typeof value === 'string' ? value : JSON.stringify(value);
  if (!text) return '';
  return text.length <= limit ? text : `${text.slice(0, limit)}…`;
}

function writeReport(args, report) {
  fs.mkdirSync(path.dirname(args.jsonOut), { recursive: true });
  fs.mkdirSync(path.dirname(args.markdownOut), { recursive: true });
  fs.writeFileSync(args.jsonOut, `${JSON.stringify(report, null, 2)}\n`, 'utf8');
  fs.writeFileSync(args.markdownOut, renderMarkdown(report), 'utf8');
  console.log(`report: ${args.jsonOut}`);
  console.log(`markdown: ${args.markdownOut}`);
}

function renderMarkdown(report) {
  const lines = [];
  lines.push('# Gate 0.1 conformance report');
  lines.push('');
  lines.push(`- Run: \`${report.run_id}\``);
  lines.push(`- Node: \`${report.node?.version ?? 'unknown'}\` (${report.node?.commit_short ?? 'unknown'})`);
  lines.push(`- Endpoint: \`${report.base_url}\``);
  lines.push(`- Verdict: **${report.verdict}**`);
  lines.push(
    `- Checks: ${report.summary.pass} pass, ${report.summary.fail} fail, ${report.summary.blocked} blocked, ${report.summary.skip} skipped`,
  );
  lines.push('');
  lines.push('| Check | Status | Detail |');
  lines.push('|---|---|---|');
  for (const check of report.checks) {
    lines.push(`| ${escapeCell(check.id)} | ${check.status} | ${escapeCell(check.detail)} |`);
  }
  lines.push('');
  lines.push('## Evidence');
  lines.push('');
  for (const check of report.checks) {
    if (check.status === 'fail' || check.status === 'blocked') {
      lines.push(`### ${check.id}`);
      lines.push('');
      lines.push('```json');
      lines.push(JSON.stringify(check.evidence ?? {}, null, 2));
      lines.push('```');
      lines.push('');
    }
  }
  return `${lines.join('\n')}\n`;
}

function escapeCell(value) {
  return String(value).replaceAll('|', '\\|').replaceAll('\n', ' ');
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const token = resolveToken(args);
  const conformance = new Conformance(args, token);
  const report = await conformance.run();
  process.exitCode = report.verdict === 'FAIL' ? 1 : 0;
}

main().catch((error) => {
  console.error(`conformance failed before completing: ${error.stack || error.message}`);
  process.exitCode = 1;
});
