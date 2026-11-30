U v2.1 ispod su ubačene sve 5 obaveznih izmena i sve bitne preporuke, uz jasan rez na realan 6-nedeljni v1.0 MVP (Windows 11, TypeScript SDK, baseline snapshots, node-signed, BYO node, 5 poziva), dok su Linux, Python SDK, delta snapshots i klijentsko EIP-712 potpisivanje čisto prebačeni u v1.1. Ovo je sada spremno da sačuvaš i odmah pustiš u Phase 0 bez daljeg kruženja.Markdown# Handoff v2.1: `membridge` — Local-First Encrypted Memory Daemon & 5-Call Bridge for OriginTrail DKG V10

**Status:** Ready for Phase 0 (DO NOT merge Phase 1 production code until Phase 0 Exit Gates 0.1 and 0.2 pass)  
**Target Timeline:** 6 weeks for scoped **v1.0 MVP** (1 developer + AI coding agent)  
**v1.0 Target Scope:** Windows 11 (MSVC), TypeScript thin SDK, 5-tool MCP `stdio` adapter, signed baseline snapshots, `node-signed` BYO DKG V10 node  
**Deferred to v1.1:** Linux build, Python SDK, delta snapshots, local EIP-712 client signing, optional stateless publish relay, auto-updater  
**Trademark & Naming Policy:** Neutral project/package/binary names (`membridge` / `membridged`). Do NOT use `dkg` or `origintrail` in binary, crate, or package names. Reference compatibility strictly in descriptions (*"for OriginTrail DKG V10"*).

---

## 1. Problem Statement & Scope Boundaries

Running a full OriginTrail DKG V10 node requires Node.js 22.23.5+, npm, `oxigraph-server`, P2P networking, and an initial verified graph sync (~30 minutes). That breaks 1-click desktop onboarding (e.g., Axiom) and exposes LLM agents to 33 native MCP tools.

**What `membridge` v1.0 IS:**
* A standalone Rust daemon (`membridged`) providing encrypted local Working Memory (SQLite + WAL + FTS5 + encryption at rest), a resumable step-level outbox queue, signed read-only baseline snapshot verification, and a clean HTTP bridge to an OriginTrail DKG V10 full node (`v10.1.3`).
* A minimal **5-call developer & agent contract** (`remember`, `find`, `share`, `publish`, `getJob`) exposed via a 5-tool MCP `stdio` adapter and a thin HTTP-only TypeScript SDK.

**Hard Scope Cuts (Out of Scope for v1.0 & v1.1):**
* **NOT a full DKG V10 node:** Zero `libp2p`, zero GossipSub, zero blockchain RPC, zero TRAC staking/gas management, and zero embedded Oxigraph/RDF store in v1.0.
* **NOT a hosted Fiat Gateway / SaaS proxy:** Zero Stripe billing, zero multi-tenant memory hosting, zero custodial wallets.
* **NOT coupled to DKG internals:** Never hardcode internal V10 graph URIs or `_meta` schemas. Interoperability is strictly pinned to the **DKG V10 public HTTP API** boundary (JSON-LD / N-Quads payloads).

---

## 2. System Topology & Honest Sync Contract

Read and Write paths are explicitly decoupled:

* **0-Second Read (No Node Sync):** Verified baseline rules and read-only snapshots are shipped with the installer and refreshed from static signed bundles. They load locally in `<500ms` with zero DKG node sync.
* **Publish Requires a Synced Node:** `share` and `publish` require an already-synced OriginTrail DKG V10 node (`v10.1.3`) configured by the user (**BYO Node**). If the user runs that full node locally, its ~30-minute initial sync still exists; if the user points to a remote/self-hosted node or relay, there is no local sync, at the cost of a remote dependency.
* **Local-Only Fallback:** If no DKG V10 node is configured, `membridged` operates fully offline for `remember`, `find`, baseline snapshot reads, and manual JSON-LD / N-Quads export.

### Verified Rules vs. Community Reports (Trust & Latency Separation)
* **Curated Verified Rules:** Delivered via signed baseline snapshots (`0s` read, high trust, low update frequency).
* **Community Reports / Flags (if consumed by Axiom):** Have higher churn and lower trust than curated rules. Treat them explicitly as **advisory flags only** that tolerate snapshot staleness—do NOT expect real-time P2P threat feeds from static snapshots (real-time community reads require a live node/relay in v1.1+).

```text
  [Axiom Desktop (Electron/WebView)]    [Claude Code / Cursor]    [TS Thin SDK]
                   |                              |                     |
                   |                     (MCP stdio - 5 tools)          |
                   |                              v                     |
                   |                       [membridge-mcp]              |
                   |                              |                     |
                   +------------------------------+---------------------+
                                                  |
                         127.0.0.1 Loopback HTTP (per-session Bearer Token)
                         Strict Host check + Origin allowlist (incl. Electron policy)
                                                  v
        +-----------------------------------------------------------------+
        |                membridged (Single Rust Daemon)                  |
        |  - Sole owner of encrypted SQLite DB (WAL + FTS5 + Migrations)  |
        |  - Signed Baseline Snapshot Verifier (Anti-rollback + Expiry)   |
        |  - Deterministic JSON -> JSON-LD Mapper (Frozen on Enqueue)     |
        |  - Step-Resumable Outbox State Machine + Async Job Poller       |
        +-----------------------+--------------------------------+--------+
                                |                                |
                 (Read - HTTPS) |                                | (Write - Explicit)
                                v                                v
          [Static Signed Baseline Bundle]          [BYO DKG V10 Full Node (v10.1.3)]
          (Bundled + Static Update URL)            (Local 127.0.0.1:9200 or Remote HTTPS)
                                                   create -> write -> finalize -> share -> publish
3. Non-Negotiable Security, Privacy & Custody Invariants3.1 Process Model & Local IPC HardeningSingle DB Owner: Only membridged opens the SQLite database file. Axiom, Cursor, and Claude Code connect concurrently through membridged.Loopback HTTP Hardening: Bind strictly to 127.0.0.1:<port>. Generate a cryptographically random 256-bit per-session bearer token saved to a current-user-only DACL file on Windows.Host & Origin Rules (Including Electron):Require exact Host header (127.0.0.1:<port> or localhost:<port>).Require valid Authorization: Bearer <token> on every route (no cookie auth, zero wildcard CORS).Reject arbitrary browser Origin headers. If Axiom runs inside Electron/WebView where renderer requests emit Origin: null or file://, explicitly allow Origin: null only when the valid per-session bearer token is present and the request passes Host validation (never allow unauthenticated Origin: null).3.2 Encryption at Rest, Key Management & FTS5 SafetyEncrypted Store: SQLite with WAL mode and FTS5 enabled (evaluate sqlite3mc first for clean Windows MSVC compilation without OpenSSL; fallback bundled-sqlcipher).Windows Key Management: Store the DB master key in Windows DPAPI / Credential Manager, with a documented key export/recovery CLI command (membridged key export-recovery).Honest Threat Model: Encryption at rest protects sensitive Axiom findings against offline disk theft, unauthorized OS accounts, and accidental cloud sync leaks. While membridged runs, the key is in process RAM; it does not protect against active malware running inside the same user session.FTS5 Query Escaping: Never pass raw user text directly into MATCH. Explicitly sanitize/quote FTS5 operators (AND, OR, NOT, NEAR, *, ", ^, :, ( , )) with dedicated unit/fuzz tests so arbitrary strings (e.g., stack traces, regexes, paths) never trigger FTS5 syntax errors or query injection.3.3 Privacy & V10 Visibility MappingEvery local record defaults to visibility: "local" and never leaves the machine without an explicit share() or publish() call.Do NOT invent per-record accessPolicy mutation: In DKG V10, Context Graph access policy is defined when the Context Graph is created/registered, not per share/publish call.visibility: "local" | "shared" | "published" tracks the memory tier (WM / SWM / VM).The target Context Graph's own policy determines who can read shared/published assets. Never equate published (VM) with "public"—published assets in a private Context Graph remain access-controlled.Client-Side Privacy Guard (expectedAccessPolicy): share() and publish() may accept an optional expectedAccessPolicy?: "private" | "public" validation flag. If provided, membridged queries the target CG metadata from the V10 node and aborts before upload if the CG's actual policy does not match.If Gate 0.1 confirms a V10 per-asset private content API on v10.1.3, document and wire it strictly according to the verified Gate 0.1 contract.3.4 Signing & Custody Model (node-signed Locked for v1.0)DKG V10 author attestation uses EIP-712 (secp256k1) (KnowledgeAssetsLifecycle v3.0.0), NOT Ed25519.v1.0 Locked Default (node-signed): The configured BYO DKG V10 node executes finalize with its configured key. Documentation MUST clearly state: using your own local/self-hosted node preserves self-custody; pointing to a third-party/shared node delegates signing custody (node-signed).Local client-side EIP-712 attestation + V10 RDF canonicalization/Merkle root parity is deferred to v1.1 (separate 3–5 day spike).3.5 Signed Baseline Snapshot SecurityBaseline rules are strictly data, never executable code. Before activating any bundled or downloaded snapshot, membridged MUST enforce:Signature & Key Rotation: Verify signature against a pinned curator key registry indexed by key_id (supporting key rotation and revocation).Anti-Rollback: Reject any snapshot whose monotonic version is < the currently active snapshot version.Size & Decompression Limits: Enforce strict hard caps on compressed download size and decompressed payload size (zip/gzip bomb protection) before parsing.Atomic Apply: Validate and stage the entire snapshot in a temporary transaction/table and swap atomically—never leave partial rules on crash or verification failure.Freshness & Clock-Tamper Note: Enforce issued_at / expires_at checks. If expired (now > expires_at), keep serving cached rules for continuity but emit rulesStatus: "stale" so Axiom displays "verified rules stale". Document that local wall-clock tampering can suppress staleness warnings on offline machines (mitigated only when online via server Date / monotonic check).4. Public 5-Call Developer & Agent Contract4.1 Thin TypeScript SDK Surface (HTTP-Only fetch Client — Zero Native Addons)TypeScriptimport { createMembridgeClient } from "membridge-client";

const mem = createMembridgeClient({
  baseUrl: "[http://127.0.0.1:47192](http://127.0.0.1:47192)",
  token: process.env.MEMBRIDGE_TOKEN,
});

// 1. REMEMBER: Local-only encrypted SQLite write (free, offline, <10ms)
const item = await mem.remember({
  namespace: "axiom-workspace",
  type: "finding",
  title: "Unrestricted tool execution detected",
  tags: ["security", "high"],
  visibility: "local", // default
  data: { agent: "claude-code", ruleId: "BB-042", severity: "high" },
});
// -> { id: "mb_01J...", visibility: "local", contentHash: "sha256:...", createdAt: "..." }

// 2. FIND: Parameterized SQLite + escaped FTS5 search (never overloaded with job lookups)
const res = await mem.find({
  namespace: "axiom-workspace",
  type: "finding",
  tags: ["security"],
  text: "unrestricted tool",
  includeSnapshots: false,
  limit: 20,
});
// -> { items: [...], rulesStatus: "fresh" | "stale", total: 1 }

// 3. SHARE: Explicit uplift WM -> SWM (free on DKG V10, bare Context Graph ID)
const shared = await mem.share(item.id, {
  contextGraphId: "axiom-team",        // bare CG ID, NOT full DID URI
  expectedAccessPolicy: "private",     // optional guard: abort if CG is not private
});
// -> { jobId: "job_01J...", operation: "share", status: "queued" }

// 4. PUBLISH: Explicit uplift SWM -> VM (paid gas/TRAC, ALWAYS async)
const pub = await mem.publish(item.id, {
  contextGraphId: "axiom-team",        // bare CG ID
  expectedAccessPolicy: "private",     // optional safety check
  options: { publishEpochs: 2 },       // matches V10 publishEpochs option
});
// -> { jobId: "job_01K...", operation: "publish", status: "queued" }

// 5. GET JOB: Dedicated async job status & result lookup
const job = await mem.getJob(pub.jobId);
// -> {
//      jobId: "job_01K...",
//      operation: "publish",
//      stage: "published", // create | write | finalize | share | publish | completed
//      status: "succeeded", // queued | running | polling | succeeded | failed
//      ual: "did:dkg:...",
//      errorCode: null,
//      updatedAt: "..."
//    }
4.2 MCP stdio Adapter (membridge-mcp) — Strictly 5 ToolsDo NOT mirror DKG V10's 33 tools and do NOT overload memory_find with union return types:memory_remember — Writes local encrypted Working Memory (visibility: "local" default).memory_find — Searches local memories and optional verified baseline snapshots (always returns { items, rulesStatus, total }).memory_share — Enqueues explicit WM → SWM share using bare contextGraphId, returns { jobId, status }.memory_publish — Enqueues explicit SWM → VM publish with options: { publishEpochs }, returns { jobId, status }.memory_job — Checks async job progress, current V10 stage, final ual, or structured failure reason for a jobId.5. Mandatory Phase 0 Exit Gates (Days 1–4)Rule: Zero Phase 1 production code may be merged until Gates 0.1 and 0.2 pass and docs/PHASE_0_REPORT.md + docs/DKG_V10_COMPAT.md are committed.GateObjectivePass / Decision CriteriaGate 0.1: Live v10.1.3 Conformance SuiteRun an automated script against a real, pinned OriginTrail DKG v10.1.3 node (NO mocks).Verifies exact routes/payloads for create → write → finalize → share → publish, bare contextGraphId, options.publishEpochs, Context Graph policy inspection (for expectedAccessPolicy guard), private content API (if present), and error handling (node offline, retry/resume, duplicate submission, insufficient TRAC/gas). Outputs docs/DKG_V10_COMPAT.md.Gate 0.2: Windows 11 Encrypted SQLite + FTS5 SpikeBuild a minimal Rust binary on Windows 11 (MSVC) with encrypted SQLite (sqlite3mc primary; bundled-sqlcipher fallback), WAL mode, FTS5, and Windows DPAPI keystore.Reproducible Windows 11 build with zero manual OpenSSL/Perl/NASM hacks; encrypted DB reopen verified; FTS5 operator escaping verified; release binary size logged (no artificial MB cap).6. 6-Week v1.0 MVP Implementation PlanPhaseDurationDeliverablesMandatory Exit GatePhase 0: Conformance & Storage SpikeDays 1–4Live v10.1.3 conformance script (Gate 0.1) + Windows 11 encrypted SQLite/FTS5 spike (Gate 0.2).docs/PHASE_0_REPORT.md & docs/DKG_V10_COMPAT.md signed off.Phase 1: Core Daemon & Encrypted StoreWeeks 1–2membridged on Windows 11: encrypted SQLite with schema_migrations, memories, outbox_jobs, audit_events, FTS5 with safe escaping, RFC 8785 (JCS) content_hash, hardened loopback HTTP (Host, bearer token, Electron Origin: null policy), DPAPI keystore + recovery CLI, manual JSON-LD/N-Quads export.Cold start <500ms; 10 concurrent clients read/write cleanly under WAL; bad token/Origin rejected (401/403); FTS5 operator fuzz tests 100% pass.Phase 2: Signed Baseline Snapshot EngineWeek 3Curator signing CLI (membridge-sign) + daemon verifier (key ID registry, anti-rollback, decompression caps, atomic swap, expiry/stale tracking).Tampered bundle, unknown/revoked key_id, version downgrade, oversized archive, and expired manifest are all rejected or flagged stale; Axiom baseline rules load offline at 0s.Phase 3: DKG V10 Bridge & Resumable OutboxWeek 4Outbound JSON → frozen JSON-LD serializer, durable outbox worker with step-level state machine (create → write → finalize → share → publish) persisting remote asset/operation handles per step, expectedAccessPolicy pre-flight check, exponential backoff, async job poller.Full Gate 0.1 conformance suite passes through membridged against live v10.1.3—including kill/restart mid-publish resuming cleanly without creating duplicate KAs, offline queueing, and insufficient funds reporting.Phase 4: Thin TS SDK & 5-Tool MCP AdapterWeek 5membridge-mcp (stdio bridge with 5 tools), thin TypeScript SDK (fetch), integration templates for Axiom, Claude Code, and Cursor.Axiom + Claude Code + Cursor share one membridged daemon simultaneously without lock errors; TS SDK & MCP contract suites pass 100%.Phase 5: Windows Packaging & Axiom HandoffWeek 6GitHub Actions release pipeline producing Windows binaries + SHA256SUMS + signed update manifest metadata; code-signing readiness checklist (to avoid Windows SmartScreen warnings on 1-click installs); threat model & key-recovery docs.Clean Windows 11 machine (zero Node/Python/Docker) installs and passes full smoke test (<5s startup, local remember/find, 0s verified baseline read, optional BYO node share/publish).Explicitly Deferred to v1.1 (Do Not Start in v1.0)Linux x86_64/arm64 build + Secret Service / Argon2id passphrase fallbackThin Python SDK (httpx/urllib)Atomic delta snapshots (on top of v1.0 baseline bundles)Client-side EIP-712 secp256k1 signing + V10 RDF canonicalization/Merkle parity (3–5 day spike)Optional stateless publish relay reference deploymentAutomated self-updater7. SQLite Core Data Model (Phase 1 Blueprint)schema_migrations: version (PK), applied_at, checksum.memories: id (ULID), namespace, type, title, tags_json, data_json, content_hash (sha256 over RFC 8785 JCS canonicalized payload), visibility (local | shared | published), context_graph_id (bare ID, nullable), ual (nullable), created_at, updated_at, deleted_at.memories_fts: FTS5 virtual table synced via triggers on title, tags_json, and flattened searchable text from data_json.outbox_jobs: job_id (ULID), memory_id (FK), operation (share | publish), context_graph_id (bare ID), expected_access_policy (nullable), publish_epochs (nullable), idempotency_key (unique), payload_jsonld (frozen at enqueue time so later local edits never mutate an in-flight publish), remote_stage (queued | created | written | finalized | shared | publish_submitted | completed), remote_asset_id (persisted after create for crash-safe resume), remote_job_id (persisted after publish), status (queued | running | polling | succeeded | failed), ual, error_code, error_message, attempts, next_retry_at, created_at, updated_at.audit_events: event_id (ULID), timestamp, actor (sdk | mcp | daemon), action (remember | share | publish | export | snapshot_apply | auth_fail), target_id, metadata_json.snapshot_manifests: snapshot_id, key_id, version (monotonic integer), issued_at, expires_at, sha256, signature, verified_at, active (boolean).snapshot_records: record_id, snapshot_id (FK), type, key, data_json.8. Immediate First Action for the Coding AgentInitialize Cargo + TypeScript workspace skeleton (crates/membridged, crates/membridge-mcp, crates/membridge-sign, sdks/ts, tests/conformance).Execute Gate 0.1 (against live v10.1.3) and Gate 0.2 (Windows 11 MSVC encrypted SQLite + FTS5).Commit docs/PHASE_0_REPORT.md and docs/DKG_V10_COMPAT.md, then stop and report exact Gate 0.1–0.2 outcomes before starting Phase 1.