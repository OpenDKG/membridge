# Local verification for Windows contributors.
# Run from the repository root:  powershell -ExecutionPolicy Bypass -File scripts/verify.ps1

$ErrorActionPreference = 'Stop'

Write-Host '== cargo fmt =='
cargo fmt --all -- --check

Write-Host '== cargo clippy =='
cargo clippy --workspace --all-targets -- -D warnings

Write-Host '== cargo test =='
cargo test --workspace

Write-Host '== cargo release build =='
cargo build --release --workspace

Write-Host '== Gate 0.2 spike =='
cargo run --release --bin gate02 -- --work-dir artifacts/gate02

Write-Host '== conformance runner syntax =='
node --check tests/conformance/run.mjs
node --check scripts/cold-start.mjs

Write-Host '== TypeScript SDK =='
Push-Location sdks/ts
try {
    node --check test/integration.mjs
    node --check test/mcp.mjs
    node --check test/worker.mjs
    node --check test/snapshot.mjs
    npm ci
    npm run build
    npm run test:integration
    npm run test:mcp
    npm run test:worker
    npm run test:snapshot
}
finally {
    Pop-Location
}

Write-Host '== Python SDK =='
Push-Location sdks/py
$previousPythonPath = $env:PYTHONPATH
try {
    $env:PYTHONPATH = 'src'
    python -m unittest discover -s tests -v
}
finally {
    $env:PYTHONPATH = $previousPythonPath
    Pop-Location
}

Write-Host 'All local checks passed.'
