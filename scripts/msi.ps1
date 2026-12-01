# Build a Windows MSI from a staged release folder.
# Requires WiX Toolset v3 (heat.exe, candle.exe, light.exe) on PATH or -WixBin.
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/package.ps1 -Version 0.1.0
#   powershell -ExecutionPolicy Bypass -File scripts/msi.ps1 -Version 0.1.0
#
# The MSI installs per machine into Program Files\membridge and contains the
# same files as the zip. Pass -AuthenticodePfx to sign the MSI itself after the
# staged executables have already been signed by package.ps1.

param(
    [string]$Version = '0.0.0-dev',
    [string]$PackageDir = '',
    [string]$OutputDir = 'artifacts/release',
    [string]$WixBin = '',
    [string]$UpgradeCode = '7D3B0C1E-5A42-4E8B-9C7D-2F6A1B8E4D90',
    [string]$AuthenticodePfx = '',
    [string]$AuthenticodePassword = '',
    [string]$AuthenticodeThumbprint = '',
    [string]$TimestampUrl = 'http://timestamp.digicert.com',
    [switch]$SkipVerify,
    [switch]$KeepWork
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$safeVersion = $Version -replace '[^0-9A-Za-z._-]', '-'
$stage = if ($PackageDir) {
    $PackageDir
} else {
    Join-Path $OutputDir "membridge-$safeVersion-win-x64"
}
if (-not (Test-Path $stage)) {
    throw "package folder not found: $stage (run scripts/package.ps1 first)"
}
$stage = (Resolve-Path $stage).Path

$binaries = @('membridged.exe', 'membridge-mcp.exe', 'membridge-sign.exe')
foreach ($binary in $binaries) {
    if (-not (Test-Path (Join-Path $stage $binary))) {
        throw "package folder is missing $binary"
    }
}

$numericVersion = ($Version -split '[-+]')[0]
if ($numericVersion -notmatch '^\d+(\.\d+){0,2}$') {
    throw "MSI ProductVersion must be numeric x.y.z; got '$Version'"
}
$parts = @($numericVersion.Split('.'))
while ($parts.Count -lt 3) {
    $parts += '0'
}
foreach ($part in $parts) {
    if ([int]$part -gt 65535) {
        throw "MSI ProductVersion component out of range: $part"
    }
}
$msiVersion = $parts -join '.'
$productName = if ($Version -match '-demo') { 'membridge (demo)' } else { 'membridge' }

function Get-MsiProperty([string]$Path, [string]$Name) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $database = $installer.GetType().InvokeMember(
        'OpenDatabase', 'InvokeMethod', $null, $installer, @($Path, 0))
    $view = $database.GetType().InvokeMember(
        'OpenView', 'InvokeMethod', $null, $database,
        @("SELECT Value FROM Property WHERE Property='$Name'"))
    $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null)
    $record = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
    if (-not $record) {
        return $null
    }
    return $record.GetType().InvokeMember('StringData', 'GetProperty', $null, $record, 1)
}

function Resolve-WixTool([string]$name) {
    if ($WixBin) {
        $candidate = Join-Path $WixBin $name
        if (Test-Path $candidate) {
            return $candidate
        }
        throw "WiX tool not found: $candidate"
    }
    $command = Get-Command $name -ErrorAction SilentlyContinue
    if ($command) {
        return $command.Source
    }
    throw "WiX Toolset v3 is required ($name). Install it or pass -WixBin."
}

$heat = Resolve-WixTool 'heat.exe'
$candle = Resolve-WixTool 'candle.exe'
$light = Resolve-WixTool 'light.exe'

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$OutputDir = (Resolve-Path $OutputDir).Path
$msiPath = Join-Path $OutputDir "membridge-$safeVersion-win-x64.msi"
$work = Join-Path $env:TEMP ("membridge-msi-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null
$completed = $false

try {
    $productWxs = @"
<?xml version="1.0" encoding="UTF-8"?>
<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">
  <Product Id="*" Name="$productName" Language="1033" Version="$msiVersion" Manufacturer="OpenDKG" UpgradeCode="$UpgradeCode">
    <Package InstallerVersion="500" Compressed="yes" InstallScope="perMachine" />
    <MajorUpgrade DowngradeErrorMessage="A newer version of membridge is already installed." />
    <MediaTemplate EmbedCab="yes" />
    <Feature Id="ProductFeature" Title="$productName" Level="1">
      <ComponentGroupRef Id="ProductComponents" />
    </Feature>
  </Product>
  <Fragment>
    <Directory Id="TARGETDIR" Name="SourceDir">
      <Directory Id="ProgramFiles64Folder">
        <Directory Id="INSTALLFOLDER" Name="membridge" />
      </Directory>
    </Directory>
  </Fragment>
</Wix>
"@
    Set-Content -Path (Join-Path $work 'Product.wxs') -Value $productWxs -Encoding UTF8

    Write-Host '== harvest files =='
    & $heat dir $stage -cg ProductComponents -gg -g1 -sfrag -srd -sreg `
        -arch x64 -dr INSTALLFOLDER -var var.SourceDir `
        -out (Join-Path $work 'Components.wxs')
    if ($LASTEXITCODE -ne 0) {
        throw "heat failed with exit code $LASTEXITCODE"
    }

    Write-Host '== compile MSI =='
    Push-Location $work
    try {
        & $candle -arch x64 Product.wxs Components.wxs -dSourceDir="$stage"
        if ($LASTEXITCODE -ne 0) {
            throw "candle failed with exit code $LASTEXITCODE"
        }
        & $light Product.wixobj Components.wixobj -out $msiPath
        if ($LASTEXITCODE -ne 0) {
            throw "light failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }

    $header = ([IO.File]::ReadAllBytes($msiPath) | Select-Object -First 8 |
        ForEach-Object { $_.ToString('X2') }) -join ''
    if ($header -ne 'D0CF11E0A1B11AE1') {
        throw "output is not an MSI compound file: $header"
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
        if ($AuthenticodeThumbprint) {
            & $signtool sign /fd SHA256 /sha1 $AuthenticodeThumbprint `
                /tr $TimestampUrl /td SHA256 $msiPath
        } else {
            & $signtool sign /fd SHA256 /f $AuthenticodePfx /p $AuthenticodePassword `
                /tr $TimestampUrl /td SHA256 $msiPath
        }
        if ($LASTEXITCODE -ne 0) {
            throw 'Authenticode signing failed for the MSI'
        }
        Write-Host 'authenticode: MSI signed'
    } else {
        Write-Host 'authenticode: MSI unsigned (pass -AuthenticodePfx or -AuthenticodeThumbprint for a release build)'
    }

    if (-not $SkipVerify) {
        $actualName = Get-MsiProperty $msiPath 'ProductName'
        if ($actualName -ne $productName) {
            throw "MSI ProductName '$actualName' does not match '$productName'"
        }
        $actualVersion = Get-MsiProperty $msiPath 'ProductVersion'
        if ($actualVersion -ne $msiVersion) {
            throw "MSI ProductVersion '$actualVersion' does not match '$msiVersion'"
        }
        Write-Host "verified: MSI ProductName=$actualName ProductVersion=$actualVersion"

        Write-Host '== verify administrative install =='
        $extract = Join-Path $env:TEMP ("membridge-msi-extract-" + [guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Force -Path $extract | Out-Null
        try {
            $arguments = @('/a', ('"' + $msiPath + '"'), '/qn', ('TARGETDIR="' + $extract + '"'))
            $process = Start-Process msiexec.exe -ArgumentList $arguments -Wait -PassThru
            if ($process.ExitCode -ne 0) {
                throw "msiexec /a failed with exit code $($process.ExitCode)"
            }
            foreach ($binary in $binaries) {
                $found = Get-ChildItem $extract -Recurse -Filter $binary | Select-Object -First 1
                if (-not $found) {
                    throw "MSI did not extract $binary"
                }
                $expected = (Get-FileHash (Join-Path $stage $binary) -Algorithm SHA256).Hash
                $actual = (Get-FileHash $found.FullName -Algorithm SHA256).Hash
                if ($expected -ne $actual) {
                    throw "hash mismatch after extraction for $binary"
                }
            }
            Write-Host 'verified: administrative install extracts matching binaries'
        } finally {
            Remove-Item -Recurse -Force $extract -ErrorAction SilentlyContinue
        }
    }

    $completed = $true
    Write-Host "msi:     $msiPath"
    Write-Host "sha256:  $((Get-FileHash -Algorithm SHA256 -Path $msiPath).Hash.ToLowerInvariant())"
} finally {
    if ($completed -and -not $KeepWork) {
        Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
    } else {
        Write-Host "work dir kept: $work"
    }
}
