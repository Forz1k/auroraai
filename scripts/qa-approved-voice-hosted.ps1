# Synthetic hosted-only actual strict voice service entrypoint: it must fail closed
# before any voice playback/model execution. Do not run against an installed profile.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:AURORA_HOSTED_VOICE_QA -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows') {
    throw 'Approved voice QA requires a disposable GitHub-hosted runner.'
}
$repo = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $repo 'target/debug/aurora-approved-voice.exe'
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Build actual voice binary first.' }
$tmp = Join-Path $env:RUNNER_TEMP ('aurora-approved-voice-' + [Guid]::NewGuid().ToString('N'))
$oldLocal = $env:LOCALAPPDATA
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $env:LOCALAPPDATA = $tmp  # deliberately no enrollment or voice profile
    foreach ($case in @('invalid-receipt', ('0' * 64))) {
        $info = [Diagnostics.ProcessStartInfo]::new($exe)
        $info.UseShellExecute = $false
        $info.RedirectStandardInput = $true
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        [void]$info.ArgumentList.Add('--render-only')
        [void]$info.ArgumentList.Add($case)
        $p = [Diagnostics.Process]::Start($info)
        try {
            # Only synthetic ASCII, never provider/private text; silent mode cannot play audio.
            $p.StandardInput.WriteLine('"synthetic fixture only"')
            $p.StandardInput.Close()
            if (-not $p.WaitForExit(8000)) { $p.Kill($true); [void]$p.WaitForExit(3000); throw 'Strict unavailable did not terminate.' }
            $out = $p.StandardOutput.ReadToEnd().Trim()
            $err = $p.StandardError.ReadToEnd().Trim()
            if ($p.ExitCode -ne 0 -or $out -cne 'ERROR_VOICE_A_UNAVAILABLE' -or $err.Length -ne 0) {
                throw 'Expected exactly strict unavailable, no system fallback or completed speech.'
            }
        } finally {
            if (-not $p.HasExited) { $p.Kill($true); [void]$p.WaitForExit(3000) }
            $p.Dispose()
        }
        Write-Output 'APPROVED_VOICE_STRICT_UNAVAILABLE_NO_FALLBACK'
    }
    # No validated input: the strict helper must exit without any Sidecar request.
    $empty = [Diagnostics.ProcessStartInfo]::new($exe)
    $empty.UseShellExecute = $false
    $empty.RedirectStandardInput = $true
    $empty.RedirectStandardOutput = $true
    $empty.RedirectStandardError = $true
    [void]$empty.ArgumentList.Add('--render-only')
    [void]$empty.ArgumentList.Add(('0' * 64))
    $p=[Diagnostics.Process]::Start($empty)
    try {
        $p.StandardInput.Close()
        if (-not $p.WaitForExit(8000)) { $p.Kill($true);throw 'No-input helper did not terminate.' }
        if ($p.ExitCode -ne 0 -or $p.StandardOutput.ReadToEnd().Trim().Length -ne 0 -or $p.StandardError.ReadToEnd().Trim().Length -ne 0) {throw 'No-input helper unexpected output.'}
    } finally { if (-not $p.HasExited) { $p.Kill($true) };$p.Dispose() }
    # A legacy/unknown-style argument is never interpreted as an export directory.
    $bad = [Diagnostics.ProcessStartInfo]::new($exe)
    $bad.UseShellExecute = $false
    $bad.WorkingDirectory = $tmp
    $bad.RedirectStandardOutput = $true
    $bad.RedirectStandardError = $true
    [void]$bad.ArgumentList.Add('--legacy-unknown-fixture')
    [void]$bad.ArgumentList.Add('invalid-receipt')
    $p=[Diagnostics.Process]::Start($bad)
    try {
        if (-not $p.WaitForExit(8000)) { $p.Kill($true);throw 'Unknown mode did not terminate.' }
        if ($p.ExitCode -eq 0 -or $p.StandardOutput.ReadToEnd().Trim().Length -ne 0) {throw 'Unknown mode accepted.'}
        [void]$p.StandardError.ReadToEnd()
    } finally { if (-not $p.HasExited) { $p.Kill($true) };$p.Dispose() }
    if (Get-ChildItem -LiteralPath $tmp -Force) { throw 'Unexpected writes to disposable voice profile.' }
    Write-Output 'APPROVED_VOICE_HOSTED_ENTRYPOINT 4/4; no actual playback, no model enrollment, zero profile writes'
} finally {
    $env:LOCALAPPDATA = $oldLocal
    Remove-Item -LiteralPath $tmp -Recurse -Force
}
