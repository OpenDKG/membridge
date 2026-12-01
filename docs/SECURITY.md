# Security and privacy model

## Assets

- Local memory contents and their metadata
- The SQLite master key
- The per-session loopback bearer token
- Snapshot curator keys and the active rule set
- DKG node API tokens and any node signing authority

## Explicit non-goals

`membridge` does not defend against malware already running as the same Windows
user while the daemon is unlocked. It does not custody TRAC, manage wallets, or
operate a public relay in v1.0.

## Invariants

1. **Single database owner.** Only `membridged` opens the SQLite file. Clients
   use loopback HTTP.
2. **Loopback only.** Bind to `127.0.0.1`. Require an exact
   `Host: 127.0.0.1:<port>` or `Host: localhost:<port>` and a valid
   `Authorization: Bearer <token>`. No cookie auth, no wildcard CORS.
3. **Electron origin policy.** Reject arbitrary browser origins. Allow
   `Origin: null` or `file://` only when the bearer token is valid and the Host
   check passes. Never allow unauthenticated `Origin: null`.
4. **Encryption at rest.** SQLite3MC with WAL, FTS5 and the database key applied
   before the first header read. The key is random and wrapped with Windows
   DPAPI for the current user.
5. **Honest key threat model.** DPAPI protects against offline disk theft,
   other OS accounts, and accidental cloud-sync copies. While the daemon runs,
   the key is in process memory. It does not protect against active same-user
   malware.
6. **FTS5 is a parser boundary.** Never interpolate raw user text into `MATCH`.
   The Phase 0 implementation reduces input to Unicode alphanumeric/underscore
   runs, quotes every term, and joins with `AND`; 277 hostile inputs passed.
7. **Local by default.** Every record starts `visibility: "local"`. Only an
   explicit `share()` or `publish()` can move data off the machine.
8. **No invented per-record policy.** Context Graph policy is set when the CG
   is created. `visibility` tracks the memory tier, not an access-control ACL.
   `published` in a private CG is not public.
9. **Node-signed custody is explicit.** v1.0 uses the configured node's signing
   key. A local/self-hosted node preserves self-custody; a third-party node
   delegates signing custody. Documentation must say this plainly.
10. **Snapshots are signed data.** Require a pinned `key_id` registry with
    rotation/revocation, anti-rollback on a monotonic version, strict
    compressed/decompressed size caps, atomic staging, and `issued_at` /
    `expires_at` checks.

## Privacy mapping

| Local state | Meaning | Leaves machine? |
|---|---|---|
| `visibility:"local"` | Working Memory | No |
| `visibility:"shared"` | Shared Working Memory | Yes, after explicit `share()` to a CG |
| `visibility:"published"` | Verifiable Memory | Yes, after explicit `publish()` and chain transaction |

The target Context Graph's own access policy decides who can read shared or
published assets. `expectedAccessPolicy?: "private" | "public"` is a
client-side pre-flight guard, not a mutation of node policy.

## Key recovery

`membridged key export-recovery` is a planned Phase 1 milestone; it requires an
explicit operator action and writes a recovery artifact outside the database.
It is not implemented in the first local-first slice. Losing the DPAPI-wrapped
key before that CLI lands makes the database unrecoverable by design. There is
no hidden escrow.

## Snapshot freshness

Expired snapshots keep serving cached rules for continuity but report
`rulesStatus: "stale"` so the UI can show "verified rules stale". Local clock
tampering can suppress staleness warnings on an offline machine. Online
deployments should compare against a server Date or a persisted monotonic
check.

## Reporting

Do not open a public issue for a vulnerability. Use the repository security
advisory flow or contact the OpenDKG maintainers privately. Include the version,
the affected invariant, and a minimal reproduction. Never include a real
database key, node admin token, or wallet private key.
