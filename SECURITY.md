# Security policy

`membridge` handles encrypted local memory and optional DKG node credentials.
Please report vulnerabilities privately through the repository's security
advisory flow rather than a public issue.

Include:

- affected version and commit
- the invariant that is broken
- a minimal reproduction with non-production data
- whether a node token, wallet key, or database key was exposed

Never send real keys, tokens, seed phrases, or production memory contents.

The full threat model and invariants are in [docs/SECURITY.md](docs/SECURITY.md).
