# membridge-client

Thin, HTTP-only TypeScript client for the membridge five-call memory contract.
No native addons, no SQLite access, no wallet keys.

## Status

Phase 1 local-first implementation. The five methods are real `fetch` calls
against the loopback daemon. `share` and `publish` return a durable job even
when no funded node is configured; a blocked job never carries a UAL.

## Install, build and test

```powershell
npm install
npm run build
npm run test:integration
```

The integration suite needs a built daemon. It uses
`$env:CARGO_TARGET_DIR\release\membridged.exe` when that variable is set,
otherwise `target/release/membridged.exe`, and falls back to the debug binary.

## Contract

```ts
remember(input): Promise<RememberResult>
find(input): Promise<FindResult>
share(memoryId, options): Promise<JobAccepted>
publish(memoryId, options): Promise<JobAccepted>
getJob(jobId): Promise<JobResult>
```

See [../../docs/API_CONTRACT.md](../../docs/API_CONTRACT.md) for field-level
semantics.

## Security notes

- `baseUrl` must be loopback HTTP.
- The bearer token is supplied by the host process; the client never reads
  keychain or DPAPI material.
- `expectedAccessPolicy` is a pre-flight guard against Context Graph metadata.
- `published` does not mean public; the Context Graph policy decides access.
