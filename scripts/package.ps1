# Build a Windows release folder, SHA256SUMS and an update manifest.
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/package.ps1 -Version 0.1.0
#
# Pass -ManifestKey to sign the manifest and -AuthenticodePfx to sign the
# executables. See docs/RELEASE.md.

param(
    [string]$Version = '0.0.0-dev',
    [string]$OutputDir = 'artifacts/release',
    [string]$ManifestKey = '',
    [string]$ManifestKeyId = '',
    [string]$AuthenticodePfx = '',
    [string]$AuthenticodePassword = '',
    [string]$AuthenticodeThumbprint = '',
    [string]$TimestampUrl = 'http://timestamp.digicert.com'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$safeVersion = $Version -replace '[^0-9A-Za-z._-]', '-'
$stageName = "membridge-$safeVersion-win-x64"
$stage = Join-Path $OutputDir $stageName
$zip = Join-Path $OutputDir "$stageName.zip"
$targetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$releaseDir = Join-Path $targetRoot 'release'

Write-Host '== cargo release build =='
cargo build --release --workspace

Write-Host '== TypeScript SDK build =='
if (-not (Test-Path (Join-Path $root 'sdks/ts/node_modules'))) {
    npm --prefix sdks/ts ci
}
npm --prefix sdks/ts run build

if (Test-Path $stage) {
    Remove-Item -Recurse -Force $stage
}
New-Item -ItemType Directory -Force -Path $stage | Out-Null

$binaries = @('membridged.exe', 'membridge-mcp.exe', 'membridge-sign.exe')
foreach ($binary in $binaries) {
    $source = Join-Path $releaseDir $binary
    if (-not (Test-Path $source)) {
        throw "missing release binary: $source"
    }
    Copy-Item $source (Join-Path $stage $binary)
}

if ($AuthenticodePfx -and $AuthenticodeThumbprint) {
    throw 'Pass either -AuthenticodePfx or -AuthenticodeThumbprint, not both.'
}
if ($AuthenticodePfx -or $AuthenticodeThumbprint) {
    $signtool = (Get-Command signtool.exe -ErrorAction SilentlyContinue).Source
    if (-not $signtool) {
        $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
        $signtool = Get-ChildItem $kits -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match '\\x64\\' } |
            Sort-Object FullName -Descending |
            Select-Object -First 1 -ExpandProperty FullName
    }
    if (-not $signtool) {
        throw 'signtool.exe not found; install the Windows SDK'
    }
    foreach ($binary in $binaries) {
        if ($AuthenticodeThumbprint) {
            & $signtool sign /fd SHA256 /sha1 $AuthenticodeThumbprint `
                /tr $TimestampUrl /td SHA256 (Join-Path $stage $binary)
        } else {
            & $signtool sign /fd SHA256 /f $AuthenticodePfx /p $AuthenticodePassword `
                /tr $TimestampUrl /td SHA256 (Join-Path $stage $binary)
        }
        if ($LASTEXITCODE -ne 0) {
            throw "Authenticode signing failed for $binary"
        }
    }
    Write-Host 'authenticode: signed'
} else {
    Write-Host 'authenticode: unsigned (pass -AuthenticodePfx or -AuthenticodeThumbprint for a release build)'
}

foreach ($file in @('README.md', 'LICENSE')) {
    Copy-Item (Join-Path $root $file) (Join-Path $stage $file)
}
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'docs') | Out-Null
foreach ($file in @('MCP.md', 'API_CONTRACT.md', 'RELEASE.md')) {
    $source = Join-Path (Join-Path $root 'docs') $file
    if (Test-Path $source) {
        Copy-Item $source (Join-Path $stage 'docs')
    }
}

$sdkStage = Join-Path $stage 'sdk'
New-Item -ItemType Directory -Force -Path $sdkStage | Out-Null
Copy-Item (Join-Path $root 'sdks/ts/dist') (Join-Path $sdkStage 'dist') -Recurse
Copy-Item (Join-Path $root 'sdks/ts/package.json') $sdkStage
Copy-Item (Join-Path $root 'sdks/ts/README.md') $sdkStage

$pyStage = Join-Path $stage 'python-sdk'
New-Item -ItemType Directory -Force -Path $pyStage | Out-Null
Copy-Item (Join-Path $root 'sdks/py/src') (Join-Path $pyStage 'src') -Recurse
Copy-Item (Join-Path $root 'sdks/py/pyproject.toml') $pyStage
Copy-Item (Join-Path $root 'sdks/py/README.md') $pyStage

$stageFull = (Resolve-Path $stage).Path
$files = Get-ChildItem -Path $stage -Recurse -File | Sort-Object FullName
$sumLines = foreach ($file in $files) {
    $relative = $file.FullName.Substring($stageFull.Length + 1).Replace('\', '/')
    $hash = (Get-FileHash -Algorithm SHA256 -Path $file.FullName).Hash.ToLowerInvariant()
    "{0}  {1}" -f $hash, $relative
}
$sumPath = Join-Path $stage 'SHA256SUMS.txt'
$sumLines | Set-Content -Encoding ASCII $sumPath

$commit = 'unknown'
try {
    $commit = (git rev-parse --short HEAD 2>$null).Trim()
} catch {
    # packaging outside a git checkout is allowed
}

$manifestFiles = foreach ($file in ($files + (Get-Item $sumPath))) {
    $relative = $file.FullName.Substring($stageFull.Length + 1).Replace('\', '/')
    [ordered]@{
        path = $relative
        sha256 = (Get-FileHash -Algorithm SHA256 -Path $file.FullName).Hash.ToLowerInvariant()
        size = $file.Length
    }
}
$signed = $ManifestKey -ne ''
$manifest = [ordered]@{
    schemaVersion = 1
    product = 'membridge'
    version = $Version
    channel = 'win-x64'
    commit = $commit
    createdAt = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
    manifestKeyId = if ($signed) { $ManifestKeyId } else { $null }
    signatureFile = if ($signed) { 'update-manifest.sig' } else { $null }
    signed = $signed
    files = $manifestFiles
}
$manifestPath = Join-Path $stage 'update-manifest.json'
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText(
    $manifestPath,
    ($manifest | ConvertTo-Json -Depth 6),
    $utf8NoBom
)

if ($signed) {
    $signaturePath = Join-Path $stage 'update-manifest.sig'
    & (Join-Path $releaseDir 'membridge-sign.exe') sign-json --key $ManifestKey --input $manifestPath --out $signaturePath
    if ($LASTEXITCODE -ne 0) {
        throw "manifest signing failed"
    }
}

if (Test-Path $zip) {
    Remove-Item -Force $zip
}
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -Force

Write-Host "staged:  $stage"
Write-Host "zip:     $zip"
Write-Host "sha256:  $((Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant())"
if ($signed) {
    Write-Host "manifest signed with key id: $ManifestKeyId"
} else {
    Write-Host 'manifest is unsigned; pass -ManifestKey to sign it with the offline release key.'
}
