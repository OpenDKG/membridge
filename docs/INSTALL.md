# Install membridge (Windows demo)

The current release is `v0.1.0-demo`. It is unsigned, so Windows may show
**Unknown publisher** or **Windows protected your PC**. Verify the download
before running it: [VERIFYING_RELEASES.md](VERIFYING_RELEASES.md).

## Requirements

- Windows 10 or 11, x64.
- The MSI and zip need no Node.js, Python, Docker, or DKG node.
- The TypeScript SDK needs Node.js 22.13 or newer; the Python SDK needs
  Python 3.10 or newer.
- A DKG node is optional. `remember` and `find` work offline; `share` and
  `publish` stay queued until a funded node is configured.

## MSI

1. Download `membridge-0.1.0-demo-win-x64.msi` and `SHA256SUMS.txt` from the
   [release page](https://github.com/OpenDKG/membridge/releases).
2. Check the hash as described in [VERIFYING_RELEASES.md](VERIFYING_RELEASES.md).
3. Run the MSI. It installs per machine under `C:\Program Files\membridge` and
   does not register a Windows service or a shortcut.
4. Start the daemon:

   ```powershell
   & "$env:ProgramFiles\membridge\membridged.exe" serve
   ```

   The data directory defaults to `%LOCALAPPDATA%\membridge`. The daemon prints
   the token **file** path and the loopback URL; it never prints the token.
5. Check authenticated health:

   ```powershell
   $data = Join-Path $env:LOCALAPPDATA 'membridge'
   $token = (Get-Content (Join-Path $data 'session.token') -Raw).Trim()
   Invoke-RestMethod -Uri 'http://127.0.0.1:47192/v1/health' `
     -Headers @{ Host = '127.0.0.1:47192'; Authorization = "Bearer $token" }
   ```

To use another port or data directory, pass `--port` or `--data-dir`.

## Zip (portable)

Extract `membridge-0.1.0-demo-win-x64.zip` and run `membridged.exe serve` from
the extracted folder. Use `--data-dir` if you want the database next to the
binary instead of under `%LOCALAPPDATA%`.

## First API call

The package includes the TypeScript SDK under `sdk/`, the Python SDK under
`python-sdk/`, and the MCP adapter `membridge-mcp.exe`. See
[API_CONTRACT.md](API_CONTRACT.md), [MCP.md](MCP.md) and the SDK READMEs for the
request shapes. The daemon binds only to `127.0.0.1`; every request needs the
per-session bearer token and an exact Host header.

## Data, key and backup

The default data directory contains:

- `membridge.db` — encrypted SQLite store;
- `store.key.dpapi` — DPAPI-wrapped database key;
- `session.token` — per-session loopback bearer token;
- `session.json` — base URL and token file path for local clients.

Never share or commit the token, the key file or a recovery artifact. Export a
recovery key offline with `membridged.exe key-export-recovery --out <file>` and
copy the encrypted database with `membridged.exe backup --out <file>`.

## Upgrade and uninstall

The MSI uses a stable UpgradeCode, so a higher numeric ProductVersion replaces
the installed copy. The demo MSI uses numeric `0.1.0`; the first production
release should use a higher numeric version such as `0.1.1`, or the demo should
be uninstalled first.

Uninstall through **Settings → Apps → membridge (demo)**. The data directory is
not part of the MSI and remains after uninstall; remove it manually only if you
want to delete all local memories and the key.
