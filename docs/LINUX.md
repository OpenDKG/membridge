# Linux build and passphrase key fallback

The workspace builds and tests on Linux with the SQLite3MC amalgamation. There
is no OpenSSL, Perl or NASM requirement.

## Build

```bash
cargo build --release --workspace
```

## Runtime key

Windows uses DPAPI. Linux uses an Argon2id-derived ChaCha20-Poly1305 key file,
`store.key.enc`, written with mode `0600`.

Provide the passphrase at startup through one of:

```bash
export MEMBRIDGE_PASSPHRASE='a long local passphrase'
# or
export MEMBRIDGE_PASSPHRASE_FILE="$HOME/.config/membridge/passphrase"
```

The passphrase is never printed. If it is missing, the daemon fails with a
clear error instead of writing an unprotected key.

```bash
target/release/membridged init --data-dir "$HOME/.local/share/membridge"
target/release/membridged serve --data-dir "$HOME/.local/share/membridge"
```

`key-export-recovery` and `key-restore-recovery` work on Linux; restore wraps the
recovery key with the current passphrase.

## Security notes

- The Argon2id default parameters are used; the salt and nonce are random per
  key file.
- A passphrase supplied through an environment variable can be visible to
  processes with the same user permissions. Prefer a mode-`0600` passphrase file
  or an OS keyring when one is added.
- Secret Service integration is not implemented yet. This is the documented
  fallback, not a claim of desktop keyring support.
- Client-side EIP-712 signing is available through `membridge-sign`, but V10 RDF
  canonicalization/Merkle parity is still a separate spike.

## CI

The Linux job runs `cargo fmt`, `clippy`, `test`, a release build, and a
passphrase-key smoke test that starts the daemon and checks authenticated
`/v1/health`. It does not run the Windows DPAPI or Windows packaging tests.
