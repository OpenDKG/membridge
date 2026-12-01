# membridge-client (Python)

Thin, dependency-free Python client for the membridge five-call memory
contract. Standard library only (`urllib`), no SQLite and no wallet keys.

## Install

```powershell
pip install -e sdks/py
```

For source-tree use without installing:

```powershell
$env:PYTHONPATH = 'sdks/py/src'
```

## Usage

```python
from membridge_client import MembridgeClient

mem = MembridgeClient("http://127.0.0.1:47192", token)

item = mem.remember(
    namespace="axiom-workspace",
    type="finding",
    title="Unrestricted tool execution detected",
    tags=["security", "high"],
    data={"ruleId": "BB-042", "severity": "high"},
)

result = mem.find(
    namespace="axiom-workspace",
    text="unrestricted tool",
    includeSnapshots=True,
)

shared = mem.share(item["id"], "axiom-team", expected_access_policy="private")
published = mem.publish(
    item["id"],
    "axiom-team",
    expected_access_policy="private",
    publish_epochs=2,
)
job = mem.get_job(published["jobId"])
```

`remember` and `find` work offline. `share` and `publish` return durable jobs;
without a funded node they are `blocked` with `node_unavailable` or
`funding_required`, and never carry a UAL.

`find(includeSnapshots=True)` merges verified signed-snapshot records as
read-only items with `source: "snapshot"` and namespace `verified-baseline`.

## Errors

- `MembridgeApiError` exposes `status`, `code` and `message`.
- `MembridgeTransportError` means the loopback daemon was unreachable or
  returned non-JSON.

`base_url` must be `http://127.0.0.1:<port>` or `http://localhost:<port>`.

## Test

```powershell
$env:PYTHONPATH = 'src'
python -m unittest discover -s tests -v
```

The integration tests start the real `membridged` binary with `--no-worker` and
exercise remember/find, durable share/publish states, idempotency and auth
errors.
