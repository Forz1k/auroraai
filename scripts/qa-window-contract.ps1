# Default: compile the Windows helper, verify receipt classification and both script entry points.
# -InteractiveFixtures: also use two self-expiring synthetic Windows Forms processes. No Aurora/user data.
param([switch]$InteractiveFixtures)
$ErrorActionPreference='Stop'
. "$PSScriptRoot/owned-window-qa.ps1"
foreach($name in 'window-smoke','desktop-proof','owned-window-qa','qa-window-contract','qa-window-fixture'){
    $tokens=$null; $errors=$null
    [void][Management.Automation.Language.Parser]::ParseFile("$PSScriptRoot/$name.ps1",[ref]$tokens,[ref]$errors)
    if($errors.Count){throw "$name syntax: $($errors[0].Message)"}
}
foreach($c in @(
    @{r=$true;x=$true;c=0;want='GRACEFUL_EXIT'},
    @{r=$true;x=$false;c=0;want='GRACEFUL_EXIT_TIMEOUT'},
    @{r=$false;x=$false;c=0;want='CLOSE_NOT_SENT'},
    @{r=$false;x=$true;c=0;want='CLOSE_NOT_SENT'},
    @{r=$true;x=$true;c=7;want='NONZERO_EXIT'}
)){
    $got=Get-AuroraQaCloseState $c.r $c.x $c.c
    if($got -ne $c.want){throw "Incorrect receipt $got"}
}
Write-Output 'Receipt contract: 5/5; five scripts parsed. No GUI result inferred.'
if(!$InteractiveFixtures){return}
$hostExe=Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell/v1.0/powershell.exe'
$fixture=(Resolve-Path "$PSScriptRoot/qa-window-fixture.ps1").Path
foreach($mode in 'Accept','Ignore') {
    $p=Start-Process -FilePath $hostExe -ArgumentList @('-NoLogo','-NoProfile','-NonInteractive','-STA','-File',("`"$fixture`""),$mode) -PassThru
    try {
        $owner=New-AuroraQaIdentity $p $hostExe
        $null=Wait-AuroraQaWindow $owner 10000
        if($mode -eq 'Accept'){Stop-AuroraQaWindow $owner 3000}
        else {
            $failed=$false
            try { Stop-AuroraQaWindow $owner 400 }
            catch {if($_.Exception.Message -notmatch 'GRACEFUL_EXIT_TIMEOUT; cleanup=FORCED_OWNED_EXIT'){throw}; $failed=$true}
            if(!$failed){throw 'Cancelled close was counted as graceful'}
        }
        if(!$p.HasExited){throw 'Fixture remained alive'}
    } finally { $p.Dispose() } # even if discovery fails, this synthetic fixture expires on its own
}
Write-Output 'Interactive fixture: identified exact root with an extra decoy; graceful exit and ignored close distinguished.'
