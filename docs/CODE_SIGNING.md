# Code signing policy

Free code signing provided by SignPath.io, certificate by SignPath Foundation.

This policy covers the Windows release artifacts of membridge:

- `membridged.exe`
- `membridge-mcp.exe`
- `membridge-sign.exe`
- the optional per-machine MSI

The certificate is issued to SignPath Foundation, so Windows shows
**SignPath Foundation** as the publisher. The private key stays in SignPath's
hardware security module; no signing key is stored in this repository or in
GitHub secrets.

## Team roles

- Committers and reviewers: [OpenDKG members](https://github.com/orgs/OpenDKG/people)
- Approvers: [OpenDKG owners](https://github.com/orgs/OpenDKG/people?query=role%3Aowner)

Every signing request is approved manually by an approver. All team members use
multi-factor authentication for GitHub and SignPath.

## Build and signing flow

1. GitHub Actions builds the release from a public commit on a GitHub-hosted
   runner. The workflow and build scripts are part of the reviewed source.
2. The unsigned executables are uploaded as a workflow artifact and submitted
   to SignPath. SignPath verifies the repository, commit, ref and runner before
   signing.
3. The three executables are signed first. The MSI is then built from the signed
   executables and signed as a separate artifact, so the installed files and the
   installer both carry a signature.
4. `SHA256SUMS.txt` and `update-manifest.json` are regenerated from the signed
   files before the release is published.
5. Every release waits for a manual approval in SignPath.

The current release workflow is in
[`.github/workflows/release.yml`](../.github/workflows/release.yml). SignPath
integration is added after the application is accepted; the project slugs and
artifact configuration are created in the SignPath dashboard at that point.

The workflow template is:

```yaml
permissions:
  actions: read
  contents: read

- name: Upload unsigned executables
  id: upload-unsigned
  uses: actions/upload-artifact@v4
  with:
    path: artifacts/release/membridge-*-win-x64/*.exe
    archive: false

- name: Sign executables
  uses: signpath/github-action-submit-signing-request@v3
  with:
    api-token: ${{ secrets.SIGNPATH_API_TOKEN }}
    organization-id: ${{ vars.SIGNPATH_ORGANIZATION_ID }}
    project-slug: ${{ vars.SIGNPATH_PROJECT_SLUG }}
    signing-policy-slug: release-signing
    artifact-configuration-slug: executables
    github-artifact-id: ${{ steps.upload-unsigned.outputs.artifact-id }}
    wait-for-completion: true
    skip-decompress: true
    output-artifact-directory: signed-executables
```

A second request signs the MSI after it is rebuilt from the signed executables.
The artifact configuration slugs and the exact file set are fixed in the
SignPath dashboard during onboarding.

## Privacy

membridge is local-first and sends no telemetry. It contacts only:

- the loopback daemon on `127.0.0.1`;
- the DKG node URL that the user configures, when the user invokes `share` or
  `publish`;
- a snapshot or update source that the user explicitly configures.

This program will not transfer any information to other networked systems
unless specifically requested by the user or the person installing or operating
it. The SDK and MCP adapter do not contact third-party services on their own.

## Current status

- SignPath Foundation application: **not submitted**.
- The repository must be public and contain a release before applying.
- Until signing is active, releases are unsigned and `SHA256SUMS.txt` plus the
  Ed25519 update manifest are the integrity baseline. GitHub build provenance
  attestations are enabled for public releases. Users should follow
  [VERIFYING_RELEASES.md](VERIFYING_RELEASES.md) and expect the SmartScreen
  "Unknown publisher" prompt.

## Applying

1. Make the repository public.
2. Enable multi-factor authentication on GitHub.
3. Create a release in the form that should be signed.
4. Apply at <https://signpath.org/apply.html> with the repository URL, MIT
   license, a short project description and a link to this policy. The
   copy-paste draft is in [SIGNPATH_APPLICATION.md](SIGNPATH_APPLICATION.md).
5. After acceptance, create the SignPath project, link the GitHub.com trusted
   build system, add the artifact configuration and signing policy, then add the
   `SIGNPATH_API_TOKEN` secret and the SignPath slugs to the release workflow.

See [RELEASE.md](RELEASE.md) for the current Authenticode options and the
Windows packaging commands.
