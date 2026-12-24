[CmdletBinding()]param([Parameter(Mandatory)][string]$ExpectedSid)
$ErrorActionPreference='Stop'
function Check($ok,[string]$msg){if(!$ok){throw $msg}}
$id=[Security.Principal.WindowsIdentity]::GetCurrent()
$principal=[Security.Principal.WindowsPrincipal]::new($id)
Check ($id.User.Value -ceq $ExpectedSid -and $id.Name -match '\\aq9[a-f0-9]{10}$' -and !$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) 'Expected disposable standard user, not operator account'
# A credentialed child can inherit the runner's environment even after LoadUserProfile.
# Resolve the disposable SID independently and verify the shell folders before any writes.
$key="HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$ExpectedSid"
$profilePath=[IO.Path]::GetFullPath([Environment]::ExpandEnvironmentVariables((Get-ItemPropertyValue -LiteralPath $key -Name ProfileImagePath)))
Check ([IO.Path]::GetFileName($profilePath) -ieq ($id.Name -split '\\')[-1]) 'Unexpected SID profile directory'
Check ((Test-Path -LiteralPath $profilePath -PathType Container) -and !((Get-Item -LiteralPath $profilePath -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) 'Missing or redirected test profile'
$env:USERPROFILE=$profilePath
$homePath=Join-Path $profilePath 'AppData\Local'
$env:LOCALAPPDATA=$homePath
$env:APPDATA=Join-Path $profilePath 'AppData\Roaming'
Check ([Environment]::GetFolderPath('LocalApplicationData') -ieq $homePath) 'Wrong local application folder'
Check ([Environment]::GetFolderPath('ApplicationData') -ieq $env:APPDATA) 'Wrong roaming application folder'
Check ([Environment]::GetFolderPath('Programs').StartsWith($env:APPDATA+'\',[StringComparison]::OrdinalIgnoreCase)) 'Wrong Start menu folder'
$env:TEMP=Join-Path $homePath 'Temp\AuroraPrivateHostedQA';$env:TMP=$env:TEMP
$null=New-Item -ItemType Directory -Force -Path $env:TEMP
$root=Join-Path $homePath 'Programs\AuroraAI.Private'
$profile=Join-Path $homePath 'AuroraAI.Private\Profile'
$legacy=Join-Path $homePath 'AuroraAI'
$portable=Join-Path $homePath 'synthetic-portable'
$reg='HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{AA87B3BB-0758-494B-B1D5-CC87E9837109}_is1'
$link=Join-Path ([Environment]::GetFolderPath('Programs')) 'Aurora AI Private\Aurora AI.lnk'
foreach($p in @($root,(Split-Path $profile -Parent),$legacy,$portable,$reg,$link)){Check (!(Test-Path -LiteralPath $p)) 'Refuse preexisting footprint'}
$out=Join-Path $PSScriptRoot 'results'
$setup=Join-Path $PSScriptRoot 'Aurora-Private-Setup-V9.1-x64.exe'
$provenance=Get-Content -Raw -LiteralPath "$PSScriptRoot/INSTALLER_PROVENANCE.json"|ConvertFrom-Json
Check ((Get-FileHash -LiteralPath $setup).Hash -eq $provenance.setup_sha256) 'Mismatched installer'
function Install([string]$extra=''){
    (Start-Process -FilePath $setup -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS /SP- $extra" -Wait -PassThru).ExitCode
}
function Hash([string]$p){(Get-FileHash -LiteralPath $p).Hash.ToLowerInvariant()}
# SQLite keeps a writable handle while the CLI waits for input. This probe
# reads only and permits that existing handle. All other hashes stay exclusive of writers.
function Get-LiveDatabaseHash {
    $stream=[IO.File]::Open("$profile\assistant.db",[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::ReadWrite)
    try { (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash.ToLowerInvariant() }
    finally { $stream.Dispose() }
}
function Installed {
    $manifest="$root\INSTALLED_FILES.sha256"
    Check ((Hash $manifest) -eq $provenance.installed_manifest_sha256) 'Installed manifest does not match provenance'
    $expected=@{}
    foreach($row in Get-Content -LiteralPath $manifest){
        Check ($row -cmatch '^([0-9a-f]{64})  (.+)$') 'Invalid installed manifest'
        $h=$Matches[1];$n=$Matches[2];Check (!$expected.ContainsKey($n)) 'Duplicate installed leaf'
        $expected[$n]=$h;Check ((Hash (Join-Path $root $n)) -eq $h) 'Installed leaf mismatch'
    }
    foreach($file in Get-ChildItem -LiteralPath $root -File -Recurse){
        $n=[IO.Path]::GetRelativePath($root,$file.FullName).Replace('\','/')
        Check ($expected.ContainsKey($n) -or $n -in @('INSTALLED_FILES.sha256','unins000.dat','unins000.exe','unins000.msg')) 'Unexpected installed file'
    }
    Check ((Test-Path -LiteralPath $reg) -and (Test-Path -LiteralPath $link -PathType Leaf)) 'Missing per-user registration or shortcut'
    $shell=New-Object -ComObject WScript.Shell
    try{$lnk=$shell.CreateShortcut($link); Check ($lnk.TargetPath -eq "$root\aurora-desktop.exe" -and !$lnk.Arguments) 'Wrong or nonempty shortcut target'}finally{[void][Runtime.InteropServices.Marshal]::ReleaseComObject($shell)}
    return $expected.Count
}
# These are new, deliberately invalid dummy databases, never copies from a real profile.
$null=New-Item -ItemType Directory -Path $legacy,$portable
[IO.File]::WriteAllText("$portable\assistant.db","not a database; portable untouched")
[IO.File]::WriteAllText("$legacy\chatgpt-registration.db","not a credential; legacy untouched")
$env:AURORA_HOME=$portable
$lh=Hash "$legacy\chatgpt-registration.db";$ph=Hash "$portable\assistant.db"
$wrong=Install ('/DIR="'+$portable+'"')
Check ($wrong -ne 0 -and !(Test-Path -LiteralPath $root) -and (Hash "$portable\assistant.db") -eq $ph) 'Setup accepted alternate unrelated install target'
Check ((Install) -eq 0) 'Fresh standard-user install failed'
$n=Installed
Check (!(Test-Path -LiteralPath $profile)) 'Setup initialized a user profile or started Aurora'
$cli="$root\aurora-cli.exe"
$msg=& $cli --check
Check ($LASTEXITCODE -eq 0 -and $msg -match '^OK') 'Installed CLI failed'
$null=& $cli '/work set installqa color=amber'
Check ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath "$profile\assistant.db") -and (Test-Path -LiteralPath "$profile\chatgpt-registration.db")) 'Installed profile not isolated'
# Isolated clean voice cache of this synthetic account only. No synthesis, speakers or microphone.
& "$root\aurora-voice-studio.exe" --purge
Check ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath "$profile\voice\cues-v2.sqlite") -and !(Test-Path -LiteralPath "$legacy\voice")) 'Voice profile not isolated'
$before=Hash "$profile\assistant.db"
$start=[Diagnostics.ProcessStartInfo]::new($cli);$start.UseShellExecute=$false;$start.RedirectStandardInput=$true;$start.RedirectStandardError=$true;$start.RedirectStandardOutput=$true
$p=[Diagnostics.Process]::Start($start)
try{
    $ready=$p.StandardError.ReadLineAsync()
    Check ($ready.Wait(12000) -and $ready.Result -and !$p.HasExited) 'Owned CLI never became ready'
    $liveBefore=Get-LiveDatabaseHash
    $deny=Install
    Check ($deny -ne 0 -and !$p.HasExited -and (Get-LiveDatabaseHash) -eq $liveBefore) 'Live update did not refuse or changed profile'
}finally{
    $p.StandardInput.Close()
    if(!$p.WaitForExit(5000)){if(!$p.HasExited){$p.Kill();$p.WaitForExit()};throw 'Owned fixture needed force cleanup, NOT PASS'}
    $p.Dispose()
}
$before=Hash "$profile\assistant.db"
Check ((Install) -eq 0) 'Same-candidate reinstall failed'
Check ((Installed) -eq $n -and (Hash "$profile\assistant.db") -eq $before) 'Reinstall changed covered files or nonempty profile'
$result=(& $cli '/work export installqa CONFIRM'|Out-String)|ConvertFrom-Json
Check ($LASTEXITCODE -eq 0 -and $result.facts.Count -eq 1 -and $result.facts[0].value -eq 'amber') 'Stored synthetic fact not preserved'
$before=Hash "$profile\assistant.db"
[IO.File]::WriteAllText("$root\user-owned-fixture.txt","keep this file")
$remove=(Start-Process -FilePath "$root\unins000.exe" -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait -PassThru).ExitCode
Check ($remove -eq 0 -and !(Test-Path -LiteralPath $reg) -and !(Test-Path -LiteralPath $link)) 'Uninstall failed'
$left=@(Get-ChildItem -LiteralPath $root -Recurse -File)
Check ($left.Count -eq 1 -and $left[0].Name -eq 'user-owned-fixture.txt' -and [IO.File]::ReadAllText($left[0].FullName) -ceq 'keep this file') 'Uninstall retained program files or deleted an unrelated file'
Check ((Hash "$profile\assistant.db") -eq $before -and (Hash "$legacy\chatgpt-registration.db") -eq $lh -and (Hash "$portable\assistant.db") -eq $ph) 'Profile or legacy data altered during QA'
$own=@(Get-Process | Where-Object {$_.ProcessName -like 'aurora-*' -and $_.Path -and $_.Path.StartsWith($root+'\',[StringComparison]::OrdinalIgnoreCase)})
Check ($own.Count -eq 0) 'Installed child process remained'
[ordered]@{candidate='V9.1-nvml-receipt';source_commit=$provenance.source_commit;source_tree=$provenance.source_tree;setup_sha256=$provenance.setup_sha256;
environment='disposable hosted Windows standard account';windows=[Environment]::OSVersion.Version.ToString();installed_leaves=$n;
fresh_install='PASS';standard_cli='PASS';start_menu_target='PASS';interactive_shortcut_click='NOT_RUN';isolated_registration_and_voice='PASS';
live_process_refusal='PASS';live_process_refusal_exit=$deny;reinstall_same_candidate_existing_profile='PASS';upgrade_across_versions='NOT_RUN';installed_rollback='NOT_RUN';
uninstall_preserved_profile_and_unrelated_leaf='PASS';portable_unchanged='PASS';remaining_owned_processes=0;owner_pc='NOT_RUN';client_windows_10_11='NOT_RUN'}|
    ConvertTo-Json | Set-Content -LiteralPath "$out/INSTALLER_QA.json" -Encoding utf8
