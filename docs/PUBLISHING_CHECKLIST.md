# Publishing checklist

Use this before making the repository public and before the first signed
release. It records the checks, not any secret values.

## Secret scan

The repository was scanned on 2026-12-02:

- 107 commits across all refs;
- no tracked or deleted `.db`, `.dpapi`, `.token`, `.pfx`, `.p12`, `.pem`,
  `.pk8` or `store.key.*` files in history;
- no high-confidence private-key, GitHub, OpenAI, AWS or Slack token patterns
  in any commit tree;
- no ignored key, database or token files in the working tree.

Repeat the scan before changing visibility. Never print a match; rotate the
credential and rewrite history if anything is found.

```powershell
# Sensitive file names across all refs
git log --all --pretty=format: --name-only --diff-filter=A |
  Sort-Object -Unique |
  Select-String -Pattern '\.(pfx|p12|pem|key|pk8|dpapi|db|sqlite3?|token)$|(^|/)auth\.token$|\.env'

# Ignored local state
git status --ignored --short |
  Select-String -Pattern '\.(pfx|p12|pem|key|pk8|dpapi|db|sqlite3?|token)$|\.env'

# High-confidence token and private-key patterns
$pattern = 'ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|sk-[A-Za-z0-9]{20,}|AKIA[0-9A-Z]{16}|-----BEGIN (RSA |EC |OPENSSH |PGP )?PRIVATE KEY-----'
foreach ($commit in git rev-list --all) {
  git grep -I -l -E $pattern $commit
}
```

## Before making the repository public

- [ ] Working tree is clean and `main` is pushed.
- [ ] CI is green on the latest commit.
- [ ] `LICENSE`, `README.md`, `SECURITY.md`, `CONTRIBUTING.md` and the code
      signing policy are present.
- [ ] `docs/CODE_SIGNING.md` names the real team roles and the privacy
      statement matches the product.
- [ ] MFA is enabled for every maintainer on GitHub and SignPath.
- [ ] The demo release is marked pre-release and its notes say it is unsigned.
- [ ] `SHA256SUMS.txt` matches the zip and MSI in the release.
- [ ] No local database, key, token, recovery artifact or `.env` file is
      tracked or ignored-but-present in the repository root.

## Make it public

1. Change repository visibility to public.
2. Open the demo release and confirm the assets download.
3. Confirm the next release workflow attaches GitHub build provenance
   attestations; the step is skipped while the repository is private.
4. Verify a release with `gh attestation verify <file> --repo OpenDKG/membridge`.

## Apply for signing

1. Apply to the SignPath Foundation at <https://signpath.org/apply.html> with
   the repository URL, MIT license, project description and the link to
   `docs/CODE_SIGNING.md`.
2. If accepted, create the SignPath project, link the GitHub.com trusted build
   system, add the artifact configuration and signing policy.
3. Add `SIGNPATH_API_TOKEN` and the organization/project/policy slugs to the
   release workflow.
4. Sign a pre-release first; verify with `signtool verify /pa /v` and check that
   the installed binaries and the MSI both carry the signature.
5. If declined, build public adoption and reapply later. A paid OV certificate
   is the fallback; see [RELEASE.md](RELEASE.md).
