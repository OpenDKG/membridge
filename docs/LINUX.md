# Linux build and passphrase key fallback

The workspace builds and tests on Linux with the SQLite3MC amalgamation. There
is no OpenSSL, Perl or NASM requirement.

## Build

```bash
cargo build --release --workspace
```

## Runtime key

Windows uses DPAPI. Linux supports two backends:

- **Secret Service** (default when no passphrase is configured): stores the
  random 32-byte database key as a binary secret in the desktop keyring, service
  `membridge`, user `database-key-v1`. Requires a D-Bus session and an unlocked
  collection.
- **Argon2id passphrase fallback**: `store.key.enc`, mode `0600`, ChaCha20-
  Poly1305 authenticated encryption.

Select explicitly with:

```bash
export MEMBRIDGE_KEY_BACKEND=secret-service   # or passphrase
```

`auto` (the default) uses the passphrase when `MEMBRIDGE_PASSPHRASE` or
`MEMBRIDGE_PASSPHRASE_FILE` is set, otherwise Secret Service. The passphrase is
never printed. If neither backend is available, the daemon fails closed rather
than writing an unprotected key. `membridged key-status` prints the selected
backend, location and whether the key is present.

Provide the passphrase at startup through one of:

```bash
export MEMBRIDGE_PASSPHRASE='a long local passphrase'
# or
export MEMBRIDGE_PASSPHRASE_FILE="$HOME/.config/membridge/passphrase"
```

```bash
target/release/membridged init --data-dir "$HOME/.local/share/membridge"
target/release/membridged serve --data-dir "$HOME/.local/share/membridge"
```

`key-export-recovery` and `key-restore-recovery` work on Linux; restore stores
the recovery key in the selected backend. An existing `store.key.enc` keeps the
passphrase backend on `auto` until `MEMBRIDGE_KEY_BACKEND` selects another one.

## Security notes

- The Argon2id default parameters are used; the salt and nonce are random per
  key file.
- A passphrase supplied through an environment variable can be visible to
  processes with the same user permissions. Prefer a mode-`0600` passphrase file
  or Secret Service.
- Secret Service stores the key in the desktop keyring, not in a file. The
  keyring must be unlocked; a locked collection is an error, not a silent
  fallback. The passphrase fallback remains available for headless hosts.
- Client-side EIP-712 signing is available through `membridge-sign`, with live
  V10 `AuthorAttestation` digest, RDFC-1.0 blank-node Merkle and public/private
  commitment parity recorded in `docs/evidence`.

## CI

The Linux job runs `cargo fmt`, `clippy`, `test`, a release build, and two key
smoke tests that start the daemon and check authenticated `/v1/health`:

- `scripts/secret-service-smoke.sh` runs inside `dbus-run-session` with
  `gnome-keyring`, covering init/reopen, recovery restore, `doctor` and serve on
  the Secret Service backend.
- A passphrase-key smoke sets `MEMBRIDGE_PASSPHRASE` and covers the fallback.

It does not run the Windows DPAPI or Windows packaging tests.
