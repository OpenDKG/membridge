# Install an extracted membridge Windows package for the current user.
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/install.ps1 `
#     -SourceDir .\membridge-0.1.0-win-x64 -InstallDir "$env:LOCALAPPDATA\Programs\membridge" -AddToPath

param(
    [string]$SourceDir = '.',
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs/membridge'),
    [switch]$AddToPath
)

$ErrorActionPreference = 'Stop'
$source = (Resolve-Path $SourceDir).Path
$required = @('membridged.exe', 'membridge-mcp.exe', 'membridge-sign.exe')
foreach ($file in $required) {
    if (-not (Test-Path (Join-Path $source $file))) {
        throw "missing $file in $source"
    }
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
foreach ($file in $required) {
    Copy-Item (Join-Path $source $file) (Join-Path $InstallDir $file) -Force
}
foreach ($file in @('README.md', 'LICENSE', 'update-manifest.json', 'SHA256SUMS.txt')) {
    $candidate = Join-Path $source $file
    if (Test-Path $candidate) {
        Copy-Item $candidate (Join-Path $InstallDir $file) -Force
    }
}
foreach ($directory in @('docs', 'sdk')) {
    $candidate = Join-Path $source $directory
    if (Test-Path $candidate) {
        Copy-Item $candidate (Join-Path $InstallDir $directory) -Recurse -Force
    }
}

if ($AddToPath) {
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $parts = @($userPath -split ';' | Where-Object { $_ })
    if ($parts -notcontains $InstallDir) {
        $newPath = (@($parts) + $InstallDir) -join ';'
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        Write-Host "added to user PATH: $InstallDir"
    } else {
        Write-Host 'already on user PATH'
    }
}

Write-Host "installed: $InstallDir"
Write-Host 'data directory defaults to %LOCALAPPDATA%\membridge; no key or token was copied.'
