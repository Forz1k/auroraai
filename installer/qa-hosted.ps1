[CmdletBinding()]param()
$ErrorActionPreference='Stop'
if($env:GITHUB_ACTIONS -ne 'true' -or $env:AURORA_HOSTED_INSTALL_QA -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows'){throw 'Only a disposable GitHub-hosted Windows image may create the test account'}
$root=Split-Path $PSScriptRoot -Parent;$out="$root/dist/private-setup"
$name='aq9'+[Guid]::NewGuid().ToString('N').Substring(0,10)
if(Get-LocalUser -Name $name -ErrorAction SilentlyContinue){throw 'Unexpected account; refusing'}
$stage=Join-Path ([Environment]::GetFolderPath('CommonApplicationData')) ("AuroraPrivateHostedQA-"+[Guid]::NewGuid().ToString('N'))
if(Test-Path -LiteralPath $stage){throw 'Unexpected staging path'}
$pw=[Security.SecureString]::new()
foreach($c in 'Qd7!'.ToCharArray()){$pw.AppendChar($c)}
$alphabet='abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789'
for($i=0;$i -lt 44;$i++){$pw.AppendChar($alphabet[[Security.Cryptography.RandomNumberGenerator]::GetInt32($alphabet.Length)])}
$pw.MakeReadOnly();$testUser=$null;$child=$null
try {
    $testUser=New-LocalUser -Name $name -Password $pw -Description 'Disposable private installer QA; removed after this job' -AccountExpires (Get-Date).AddHours(1)
    $sid=$testUser.SID.Value
    $users=Get-LocalGroup -SID 'S-1-5-32-545'
    if(!(Get-LocalGroupMember $users.Name|Where-Object {$_.SID.Value -eq $sid})){Add-LocalGroupMember -Group $users.Name -Member $testUser}
    $admins=Get-LocalGroup -SID 'S-1-5-32-544'
    if(Get-LocalGroupMember $admins.Name | Where-Object {$_.SID.Value -eq $sid}){throw 'QA account is privileged'}
    $null=New-Item -ItemType Directory -Path $stage
    $acl=Join-Path ([Environment]::SystemDirectory) 'icacls.exe'
    & $acl $stage '/inheritance:r' '/grant:r' '*S-1-5-32-544:(OI)(CI)(F)' '*S-1-5-18:(OI)(CI)(F)' ("*"+$sid+':(OI)(CI)(RX)')|Out-Null
    if($LASTEXITCODE){throw 'Cannot restrict staging'}
    $null=New-Item -ItemType Directory -Path "$stage/results"
    & $acl "$stage/results" '/grant:r' ("*"+$sid+':(OI)(CI)(M)')|Out-Null;if($LASTEXITCODE){throw 'Cannot grant receipt access'}
    Copy-Item -LiteralPath "$out/Aurora-Private-Setup-V9.0-x64.exe","$out/INSTALLER_PROVENANCE.json","$PSScriptRoot/qa-standard-user.ps1" -Destination $stage
    $cred=[Management.Automation.PSCredential]::new("$env:COMPUTERNAME\$name",$pw)
    $ps=Join-Path $PSHOME 'pwsh.exe'
    $child=Start-Process -FilePath $ps -Credential $cred -LoadUserProfile -WorkingDirectory $stage -ArgumentList "-NoLogo -NoProfile -File ""$stage/qa-standard-user.ps1"" -ExpectedSid $sid" -PassThru -RedirectStandardOutput "$stage/child.stdout" -RedirectStandardError "$stage/child.stderr"
    if(!$child.WaitForExit(360000)){throw 'Controlled standard-user QA timed out'}
    if($child.ExitCode -ne 0){
        # Child script is trusted synthetic-only QA. Do not retain account name, SID or local paths as a public artifact.
        $err=Get-Content -Raw -LiteralPath "$stage/child.stderr" -ErrorAction SilentlyContinue
        Write-Warning ($err -replace [regex]::Escape($stage),'[isolated-stage]' -replace [regex]::Escape($name),'[test-user]' -replace [regex]::Escape($sid),'[test-SID]')
        throw "Standard-user QA exit $($child.ExitCode)"
    }
    $report=Get-Content -Raw -LiteralPath "$stage/results/INSTALLER_QA.json"|ConvertFrom-Json
    $proof=Get-Content -Raw -LiteralPath "$out/INSTALLER_PROVENANCE.json"|ConvertFrom-Json
    if($report.setup_sha256 -ne $proof.setup_sha256 -or $report.source_commit -ne $proof.source_commit -or $report.source_tree -ne $proof.source_tree -or $report.remaining_owned_processes -ne 0 -or $report.uninstall_preserved_profile_and_unrelated_leaf -ne 'PASS'){throw 'Incomplete or mismatched standard-user QA receipt'}
    Copy-Item -LiteralPath "$stage/results/INSTALLER_QA.json" -Destination $out
    $sums=@(Get-ChildItem -LiteralPath $out -File|Sort-Object Name|ForEach-Object {$h=(Get-FileHash -LiteralPath $_.FullName).Hash.ToLowerInvariant(); "$h  $($_.Name)"})
    $sums|Set-Content -LiteralPath "$out/SHA256SUMS.txt" -Encoding ascii
    Write-Output 'Disposable standard-user first install, shortcut target, owned CLI lock/refusal, reinstall, profile isolation, and uninstall verified. No client Windows or owner PC claim.'
}finally{
    if($child){if(!$child.HasExited){$child.Kill();$child.WaitForExit()};$child.Dispose()}
    if($testUser){$now=Get-LocalUser -SID $testUser.SID -ErrorAction SilentlyContinue;if($now -and $now.Name -ceq $name){Remove-LocalUser -SID $testUser.SID}}
    $pw.Dispose()
    # Do not recursively erase the simulated user profile or untrusted receipt paths.
    # The disposable hosted VM expires after the job; no real user data is used.
}
