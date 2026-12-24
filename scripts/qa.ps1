[CmdletBinding()]
param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    if (-not $SkipBuild) {
        cargo fmt --all -- --check
        if ($LASTEXITCODE) { throw 'Formatting failed' }
        cargo clippy --locked --workspace --all-targets -- -D warnings
        if ($LASTEXITCODE) { throw 'Lint failed' }
        cargo test --locked --workspace
        if ($LASTEXITCODE) { throw 'Workspace tests failed, including configuration and security integration tests' }
        cargo build --locked --workspace --release
        if ($LASTEXITCODE) { throw 'Release build failed' }
    }
    & "$PSScriptRoot/package.ps1"
} finally {
    Pop-Location
}
