# Interactive QA. Targets only the newly started Aurora test window.
$ErrorActionPreference='Stop'
$root = Split-Path $PSScriptRoot -Parent
$previous = $env:AURORA_HOME
$env:AURORA_HOME = "$root/target/qa-window"
try {
    $p = Start-Process -FilePath "$root/target/release/aurora-desktop.exe" -PassThru
    for ($i=0; $i -lt 100; $i++) {
        Start-Sleep -Milliseconds 100
        $p.Refresh()
        if ($p.HasExited) { throw "Early exit $($p.ExitCode)" }
        if ($p.MainWindowTitle -eq "Aurora AI" -and $p.Responding) { break }
    }
    if ($p.MainWindowTitle -ne 'Aurora AI' -or !$p.Responding) { throw "No responsive Aurora window $($p.MainWindowTitle)" }
    Start-Sleep -Seconds 2
    $p.Refresh()
    $start = $p.TotalProcessorTime.TotalMilliseconds
    $timer = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Seconds 5
    $p.Refresh()
    [pscustomobject]@{
        Responsive = $p.Responding
        WorkingSetBytes = $p.WorkingSet64
        CpuMilliseconds = ($p.TotalProcessorTime.TotalMilliseconds - $start)
        ElapsedMilliseconds = $timer.ElapsedMilliseconds
    } | ConvertTo-Json
} finally {
    if ($p -and !$p.HasExited) { $null = $p.CloseMainWindow(); $null = $p.WaitForExit(5000) }
    $env:AURORA_HOME = $previous
}
