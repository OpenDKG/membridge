# Verifying a membridge release

Releases are published on
[GitHub Releases](https://github.com/OpenDKG/membridge/releases). Download only
from that page; mirrors and re-uploads are not authoritative.

Demo builds are published as `-demo` pre-releases. Until the SignPath
Foundation application is accepted, Windows binaries are unsigned. Windows may show **Unknown publisher** or **Windows protected your
PC**. That warning is expected for an unsigned release. Do not disable
SmartScreen globally; use the per-file **More info → Run anyway** option only
after verifying the file.

## 1. Check the SHA-256 hash

Every release includes `SHA256SUMS.txt`. On Windows:

```powershell
Get-FileHash .\membridge-0.1.0-demo-win-x64.zip -Algorithm SHA256
Get-Content .\SHA256SUMS.txt | Select-String 'membridge-0.1.0-demo-win-x64.zip'
```

The hash printed by `Get-FileHash` must match the first field of the matching
`SHA256SUMS.txt` line. The same file covers the MSI and every staged file.

On Linux or macOS:

```bash
sha256sum -c SHA256SUMS.txt
```

## 2. Check the update manifest

`update-manifest.json` lists every file and its SHA-256. When the release was
built with an Ed25519 manifest key, the signature is in
`update-manifest.sig` and the public key is published in the release notes:

```powershell
membridge-sign verify-json `
  --public-key <public-key-hex> `
  --input update-manifest.json `
  --signature update-manifest.sig
```

If the release notes say the manifest is unsigned, the SHA-256 values are still
useful but are not cryptographically authenticated.

## 3. Check GitHub build provenance

For public releases, GitHub attests that the zip, MSI, manifest and checksum
file were produced by this repository's release workflow:

```powershell
gh attestation verify .\membridge-0.1.0-demo-win-x64.zip --repo OpenDKG/membridge
gh attestation verify .\membridge-0.1.0-demo-win-x64.msi --repo OpenDKG/membridge
```

This proves the build's origin and integrity; it does not replace an
Authenticode publisher signature and does not remove the SmartScreen warning.

## 4. Install

- **Zip:** extract it and run `membridged.exe` from the extracted folder.
- **MSI:** run the installer. It installs per machine under
  `Program Files\membridge` and does not register a service.

If Windows shows the SmartScreen warning, select **More info**, confirm the file
name and publisher line, then choose **Run anyway** only for a file whose hash
and provenance you verified.

## Reporting a false positive

If Microsoft Defender flags a release, submit the file with the false-positive
form at <https://www.microsoft.com/en-us/wdsi/filesubmission> and include the
release URL and SHA-256. A code signature reduces false positives but does not
guarantee that no scanner will flag a new binary.
