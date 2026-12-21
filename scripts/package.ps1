[CmdletBinding()]
param([string]$ReleaseDir = "$PSScriptRoot/../target/release")
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dist = New-Item -ItemType Directory -Force -Path "$root/dist"
$temp = Join-Path $dist.FullName ([guid]::NewGuid().ToString('N'))
$stage = New-Item -ItemType Directory -Path "$temp/portable" -Force
$oldHome = $env:AURORA_HOME
$oldModel = $env:AURORA_MODEL
$oldEncoding = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    $env:AURORA_HOME = "$temp/test-profile"
    $env:AURORA_MODEL = 'qwen2.5:1.5b'
    foreach ($bin in 'aurora-cli','aurora-desktop','aurora-listen','aurora-voice-studio') {
        Copy-Item -LiteralPath "$ReleaseDir/$bin.exe" -Destination $stage.FullName
    }
    foreach ($path in 'scripts/install-speech.ps1','models/manifests/vosk-model-small-ru-0.22.json') {
        $dest = Join-Path $stage.FullName $path
        New-Item -ItemType Directory -Force -Path (Split-Path $dest -Parent) | Out-Null
        Copy-Item -LiteralPath "$root/$path" -Destination $dest
    }
    if (Test-Path -LiteralPath "$root/README.md") {
        Copy-Item -LiteralPath "$root/README.md" -Destination $stage.FullName
    }
    # Keep mutable data next to the executable only when launched with this wrapper.
    @"
@echo off
set "AURORA_HOME=%~dp0data"
start "" "%~dp0aurora-desktop.exe"
"@ | Set-Content "$($stage.FullName)/start-portable.cmd" -Encoding ascii
    $manifest = Get-Content -Raw "$($stage.FullName)/models/manifests/vosk-model-small-ru-0.22.json" | ConvertFrom-Json
    if ($manifest.sha256 -notmatch '^[0-9a-f]{64}$' -or $manifest.source -notmatch '^https://' -or
        $manifest.size_bytes -le 0 -or !$manifest.version -or !$manifest.license -or !$manifest.hardware) {
        throw 'Invalid speech manifest'
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($stage.FullName, "$temp/archive.zip")
    [IO.Compression.ZipFile]::ExtractToDirectory("$temp/archive.zip", "$temp/check")
    foreach ($file in Get-ChildItem -LiteralPath $stage.FullName -Recurse -File) {
        $rel = $file.FullName.Substring($stage.FullName.Length + 1)
        if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath "$temp/check/$rel").Hash) {
            throw "ZIP mismatch for $rel"
        }
    }
    $cli = "$temp/check/aurora-cli.exe"
    $check = & $cli --check
    if ($LASTEXITCODE -ne 0 -or $check -notmatch '^OK') { throw 'Packaged diagnostic failed' }
    $system = & $cli 'система'
    if ($LASTEXITCODE -ne 0 -or $system -notmatch 'ОЗУ') { throw 'Packaged system query failed' }
    if (!(Test-Path -LiteralPath "$env:AURORA_HOME/assistant.db")) { throw 'Missing isolated database' }
    $zip = Join-Path $dist.FullName 'Aurora-portable-V2.zip'
    Copy-Item -LiteralPath "$temp/archive.zip" -Destination $zip -Force
    Get-FileHash -LiteralPath $zip -Algorithm SHA256
} finally {
    [Console]::OutputEncoding = $oldEncoding
    $env:AURORA_HOME = $oldHome
    $env:AURORA_MODEL = $oldModel
    $resolved = (Resolve-Path -LiteralPath $temp).Path
    if ((Split-Path $resolved -Parent) -eq $dist.FullName -and (Split-Path $resolved -Leaf) -match '^[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
