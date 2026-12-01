# Windows release and packaging

## Local package

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package.ps1 -Version 0.1.0
```

The script builds the release workspace and TypeScript SDK, then writes:

```text
artifacts/release/membridge-<version>-win-x64/
  membridged.exe
  membridge-mcp.exe
  membridge-sign.exe
  sdk/ (compiled TS client)
  docs/
  LICENSE
  README.md
  SHA256SUMS.txt
  update-manifest.json
```

The manifest is **unsigned by default**. To sign it with an offline Ed25519
release key:

```powershell
membridge-sign keygen --key-id release-2026-01 `
  --out D:\offline\release.pk8 --registry-out D:\offline\release-registry.json

powershell -ExecutionPolicy Bypass -File scripts/package.ps1 `
  -Version 0.1.0 -ManifestKey D:\offline\release.pk8 -ManifestKeyId release-2026-01

membridge-sign verify-json `
  --public-key <public-key-hex> `
  --input artifacts/release/membridge-0.1.0-win-x64/update-manifest.json `
  --signature artifacts/release/membridge-0.1.0-win-x64/update-manifest.sig
```

The signature covers the RFC 8785 canonical JSON of `update-manifest.json`.
Keep the private key offline; the public key and key ID are published in the
release notes or a pinned update channel.

## Update manifest

```json
{
  "schemaVersion": 1,
  "product": "membridge",
  "version": "0.1.0",
  "channel": "win-x64",
  "commit": "abc1234",
  "createdAt": "2026-12-01T...",
  "manifestKeyId": "release-2026-01",
  "signatureFile": "update-manifest.sig",
  "signed": true,
  "files": [
    {"path": "membridged.exe", "sha256": "...", "size": 6413824}
  ]
}
```

Consumers must verify the signature, every file hash, and the manifest version
before applying an update. `membridge` does not ship an auto-updater in v1.0;
the metadata is for a host application or installer.

## Code-signing checklist (Authenticode)

The release build is unsigned by default and will trigger SmartScreen until a
certificate is applied.

1. Obtain an Authenticode code-signing certificate (OV or EV) for the publisher.
2. Store the PFX and password only in the release secret store, never in git.
3. Sign every shipped executable with SHA-256 and an RFC 3161 timestamp:

   ```powershell
   signtool sign /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 `
     /f release.pfx /p <password> `
     membridged.exe membridge-mcp.exe membridge-sign.exe
   ```

4. Verify:

   ```powershell
   signtool verify /pa /v membridged.exe
   ```

5. Add the certificate subject/fingerprint to the release notes. EV
   certificates and sustained download reputation are required for a clean
   SmartScreen experience; signing alone does not guarantee it.
6. Re-run `scripts/package.ps1` after signing only if the signed binaries are
   the ones placed in the stage folder; otherwise sign the staged binaries and
   regenerate hashes/manifest before zipping.

## GitHub release workflow

`.github/workflows/release.yml` runs on `v*` tags or manual dispatch. It runs
the local checks, packages the Windows artifact, and creates a GitHub release.
If the repository secret `RELEASE_MANIFEST_KEY_BASE64` is set, the manifest is
signed with that Ed25519 key; `RELEASE_MANIFEST_KEY_ID` names it. Without the
secret, the release is explicitly unsigned.

Optional Authenticode signing is intentionally not automated until a
certificate and secret-store decision exist. Treat an unsigned release as a
development artifact, not a production download.

## Smoke test after extraction

```powershell
target\release\membridged.exe serve --data-dir "$env:LOCALAPPDATA\membridge"
```

Then check `/v1/health`, remember/find through the SDK or MCP, and apply a
signed snapshot if the release includes baseline rules. `scripts/verify.ps1`
remains the full source-tree check.
