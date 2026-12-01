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
  python-sdk/ (source, pyproject.toml, README)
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

To Authenticode-sign the executables during packaging:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package.ps1 `
  -Version 0.1.0 `
  -AuthenticodePfx D:\offline\publisher.pfx `
  -AuthenticodePassword '<password>' `
  -TimestampUrl http://timestamp.digicert.com
```

`package.ps1` locates `signtool.exe` from PATH or the Windows SDK x64 tools and
signs every shipped executable **before** hashes and the zip are generated.

## MSI (optional)

`scripts/msi.ps1` builds a per-machine MSI from the staged package folder. It
requires the WiX Toolset v3.14 binaries (`heat.exe`, `candle.exe`, `light.exe`)
on PATH, or `-WixBin` pointing at the extracted `wix314-binaries` folder:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/package.ps1 -Version 0.1.0
powershell -ExecutionPolicy Bypass -File scripts/msi.ps1 -Version 0.1.0
```

The MSI installs to `Program Files\membridge` and contains the same files as the
zip. It does not register a service or create shortcuts; start `membridged.exe`
the same way as the zip install. Build the zip first so the MSI picks up the
staged files, and pass the same `-AuthenticodePfx` to both scripts to ship
signed executables inside a signed MSI:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/msi.ps1 `
  -Version 0.1.0 `
  -AuthenticodePfx D:\offline\publisher.pfx `
  -AuthenticodePassword '<password>' `
  -TimestampUrl http://timestamp.digicert.com
```

By default the script verifies the result with an administrative install
(`msiexec /a`) and compares the extracted binary hashes with the staged files.
`-SkipVerify` skips that check. A numeric `x.y.z` product version is required;
pre-release suffixes are kept in the file name but dropped from the MSI
`ProductVersion`.

The Windows CI job builds and verifies the MSI on every push and uploads it as
the `membridge-msi` artifact.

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
3. `scripts/package.ps1` signs every shipped executable with SHA-256 and an
   RFC 3161 timestamp when `-AuthenticodePfx` is supplied.
4. Verify the staged binaries:

   ```powershell
   signtool verify /pa /v artifacts\release\membridge-0.1.0-win-x64\membridged.exe
   ```

5. Add the certificate subject/fingerprint to the release notes. EV
   certificates and sustained download reputation are required for a clean
   SmartScreen experience; signing alone does not guarantee it.
6. The package script hashes and zips after signing, so the manifest hashes
   cover the signed binaries.

## GitHub release workflow

`.github/workflows/release.yml` runs on `v*` tags or manual dispatch. It runs
the local checks, packages the Windows artifact, and creates a GitHub release.
If the repository secret `RELEASE_MANIFEST_KEY_BASE64` is set, the manifest is
signed with that Ed25519 key; `RELEASE_MANIFEST_KEY_ID` names it. Without the
secret, the release is explicitly unsigned.

If `WINDOWS_CERT_PFX_BASE64` and `WINDOWS_CERT_PASSWORD` are set, the workflow
decodes the PFX in the runner temp directory, signs the staged executables and
then hashes/zips them. `WINDOWS_TIMESTAMP_URL` (a repository variable) overrides
the default DigiCert timestamp URL. Without the secrets, the release is
explicitly unsigned and should be treated as a development artifact.

## Install from a package

The package includes the Python SDK under `python-sdk/`; install it with
`pip install .\python-sdk`.

The zip is portable. For a current-user install:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1 `
  -SourceDir .\membridge-0.1.0-win-x64 `
  -InstallDir "$env:LOCALAPPDATA\Programs\membridge" -AddToPath
```

No database, token or key is copied. The default data directory remains
`%LOCALAPPDATA%\membridge`.

## Smoke test after extraction

```powershell
target\release\membridged.exe serve --data-dir "$env:LOCALAPPDATA\membridge"
```

Then check `/v1/health`, remember/find through the SDK or MCP, and apply a
signed snapshot if the release includes baseline rules. `scripts/verify.ps1`
remains the full source-tree check.
