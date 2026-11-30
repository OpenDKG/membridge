# membridge-client

Thin, HTTP-only TypeScript client for the membridge five-call memory contract.
No native addons, no SQLite access, no wallet keys.

## Status

Phase 0 contract skeleton. The exported types are the v1.0 surface; method
bodies land in Phase 5 after the daemon routes are frozen and the Phase 0 gates
pass. Calling a method now rejects with `MembridgeNotImplementedError`.

## Install and build

```powershell
npm install
npm run build
```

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
