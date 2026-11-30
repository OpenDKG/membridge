# Gate 0.1 conformance suite

This runner talks to a real OriginTrail DKG V10 node. It contains no mocks and
does not start or stop the node.

## Requirements

- A reachable DKG V10.1.3 node (default `http://127.0.0.1:9200`)
- A bearer token with access to the test context graph
- Node.js 22.13+ (native `fetch` and `AbortSignal.timeout`)

## Token discovery

The runner never prints the token. It reads, in order:

1. `DKG_TOKEN`
2. `DKG_TOKEN_FILE`
3. `--token-file`
4. `~/.dkg/auth.token`

Token files may contain a leading `#` comment line; the first non-empty,
non-comment line is used.

## Run

```powershell
$env:DKG_TOKEN_FILE = "$env:LOCALAPPDATA\org.origintrail.dkgmini\dkg-node-home\auth.token"
node tests/conformance/run.mjs --json-out tests/conformance/results/latest.json
```

A publish needs a funded node. By default the runner:

- creates or reuses the private `membridge-conformance` context graph;
- runs create → write → finalize → share and verifies history, SWM query and
  read-back;
- checks duplicate/missing-context-graph/unauthorized/offline behavior;
- reads wallet balances and, when ETH or TRAC is zero, attempts one publish to
  prove the insufficient-funds error path without spending anything;
- records the live publish as **blocked** in that case, so Gate 0.1 is
  **PARTIAL**, not a false PASS.

With a funded node, pass `--attempt-publish` to mint the test asset. The report
then includes the UAL and transaction hash.

## Output

- `results/latest.json` — machine-readable evidence
- `results/latest.md` — compact table for review

These files contain public wallet/context-graph identifiers but no token or
private key material.
