# Interactive QA. Targets only the newly started Aurora test window.
$ErrorActionPreference='Stop'
$root = Split-Path $PSScriptRoot -Parent
$previous = $env:AURORA_HOME
$p=$null; $owned=$null; $problem=$null; $closeError=$null
. "$PSScriptRoot/owned-window-qa.ps1"
$exe=[IO.Path]::GetFullPath("$root/target/release/aurora-desktop.exe")
try {
    $env:AURORA_HOME=Join-Path "$root/target/qa-window" ([guid]::NewGuid().ToString())
    $p=Start-Process -FilePath $exe -PassThru
    $owned=New-AuroraQaIdentity $p $exe
    $h=Wait-AuroraQaWindow $owned
    Start-Sleep -Seconds 2
    $p.Refresh()
    $start = $p.TotalProcessorTime.TotalMilliseconds
    $timer = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Seconds 5
    $p.Refresh()
    if($p.HasExited -or [AuroraQaWindowsV1]::Read($owned.Id).Root -ne $h){throw 'Aurora root changed during measurement'}
    $measurement=[pscustomobject]@{
        RootPresent = $true
        WorkingSetBytes = $p.WorkingSet64
        CpuMilliseconds = ($p.TotalProcessorTime.TotalMilliseconds - $start)
        ElapsedMilliseconds = $timer.ElapsedMilliseconds
    }
} catch { $problem=$_.Exception.Message }
finally {
    try { if($owned){Stop-AuroraQaWindow $owned} }
    catch{ $closeError=$_.Exception.Message }
    finally { $env:AURORA_HOME=$previous; if($p){$p.Dispose()} }
}
if($problem -or $closeError){throw "Desktop smoke: measurement=[$problem]; close=[$closeError]"}
$measurement | ConvertTo-Json
