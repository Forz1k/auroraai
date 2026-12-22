# Isolated hosted-Windows checkout only. Never run this script on a personal PC.
[CmdletBinding()]param([Parameter(Mandatory)][switch]$AllowFixtureDownloads)
$ErrorActionPreference='Stop'
if (!$AllowFixtureDownloads -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') { throw 'Hosted disposable Windows runner required.' }
$root=Split-Path $PSScriptRoot -Parent
$pf=[Environment]::GetFolderPath('ProgramFiles')
$engine=Join-Path $pf 'AuroraAI-OCR-5.5.6'
if (Test-Path -LiteralPath $engine) { throw 'Reserved fixture location already exists; not touched.' }
$seven=Join-Path $pf '7-Zip/7z.exe'
if (!(Test-Path -LiteralPath $seven -PathType Leaf)) { throw 'Trusted hosted 7-Zip not found' }
$temp=(New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ([guid]::NewGuid().ToString('N')))).FullName
$own=$false
$encoding=[Console]::OutputEncoding
try {
    [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
    function Get-Pinned([string]$url,[string]$dst,[string]$sha) {
        Invoke-WebRequest -Uri $url -OutFile $dst -TimeoutSec 90
        if ((Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash -ne $sha){throw 'Upstream artifact hash mismatch; refusing execution'}
    }
    $archive=Join-Path $temp 'upstream.exe'
    Get-Pinned 'https://github.com/tesseract-ocr/tesseract/releases/download/5.5.6/tesseract-ocr-w64-setup-5.5.6.20261219.exe' $archive '094084a2c183be3b2d834ae5e15a942ebb85695ea164b1364e50d650c931d7e8'
    $lines=Get-Content -LiteralPath "$root/crates/aurora-vision/src/engine.sha256"
    $names=@($lines|ForEach-Object{($_ -split ' ')[2]})
    if ($names.Count -ne 54 -or ($names|Where-Object{$_ -notmatch '^[A-Za-z0-9+._-]+\.(?:dll|exe)$'})) { throw 'Invalid build manifest' }
    $stage=New-Item -ItemType Directory -Path (Join-Path $temp 'stage')
    & $seven e -y "-o$($stage.FullName)" $archive @names | Out-Null
    if ($LASTEXITCODE) {throw 'Cannot extract pinned executables'}
    foreach ($l in $lines){ $h,$n,$leaf=$l -split ' ';$f=Get-Item -LiteralPath (Join-Path $stage.FullName $leaf);if($f.Length -ne [long]$n -or (Get-FileHash $f.FullName).Hash -ne $h){throw "Pinned dependency mismatch: $leaf"} }
    $data=(New-Item -ItemType Directory -Path (Join-Path $stage.FullName 'tessdata')).FullName
    $u='https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/65727574dfcd264acbb0c3e07860e4e9e9b22185'
    Get-Pinned "$u/eng.traineddata" "$data/eng.traineddata" '7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2'
    Get-Pinned "$u/rus.traineddata" "$data/rus.traineddata" 'e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225'
    # Directory.NewItem without Force fails if occupied. Only our own fixture is removed.
    New-Item -ItemType Directory -Path $engine | Out-Null
    $own=$true
    # Only the disposable fixture, not Program Files itself or an existing install.
    # Administrators can provision the fixture; production never exempts a caller
    # just because it is an administrator. The synthetic user SID has no account.
    $aclTool=Join-Path ([Environment]::SystemDirectory) 'icacls.exe'
    function Set-FixtureAcl([string[]]$Arguments){
        & $aclTool @Arguments | Out-Null
        if($LASTEXITCODE){throw 'Cannot prepare trusted or negative fixture ACL'}
    }
    Set-FixtureAcl -Arguments @($engine,'/inheritance:r','/grant:r','*S-1-5-32-544:(OI)(CI)(F)','*S-1-5-18:(OI)(CI)(F)','*S-1-5-32-545:(OI)(CI)(RX)')
    foreach($f in Get-ChildItem -LiteralPath $stage.FullName){Copy-Item -LiteralPath $f.FullName -Destination $engine -Recurse}
    Set-FixtureAcl -Arguments @($engine,'/setowner','*S-1-5-32-544','/T')
    $zip=Join-Path $root 'dist/Aurora-portable-V6.2-reviewed-utilities.zip'
    $app=Join-Path $temp 'app'
    Expand-Archive -LiteralPath $zip -DestinationPath $app
    $cli=Join-Path $app 'aurora-cli.exe'
    $fixtures=Join-Path $root 'crates/aurora-vision/tests/fixtures'
    function Check-Ocr($lang,$file,$code,$match){
        $output=(& $cli '--ocr-file' $lang $file 2>&1 | Out-String).Trim()
        $actualExit=$LASTEXITCODE
        if ($actualExit -ne $code -or $output -notmatch $match){throw "OCR $lang expected exit $code / $match; actual $actualExit / $output"}
        Write-Output "OCR $lang expected exit $code / ${match}: PASS"
        # The checked negative exit is expected, not a workflow failure.
        $global:LASTEXITCODE=0
    }
    Check-Ocr 'eng' "$fixtures/eng.png" 0 '^AURORA LOCAL 42$'
    Check-Ocr 'rus' "$fixtures/rus.png" 0 '^АВРОРА ТЕКСТ 42$'
    # Work with a numeric SID throughout: the disposable runner has no such account.
    # No name lookup, no inherited grants, and no ACL changes outside this new fixture.
    $phantom=[System.Security.Principal.SecurityIdentifier]::new('S-1-5-21-184819125-194107988-2516641044-981731')
    $access=[System.Security.AccessControl.AccessControlSections]::Access
    foreach($row in @(
        @($engine,[System.Security.AccessControl.FileSystemRights]::CreateFiles),
        @("$engine/tessdata",[System.Security.AccessControl.FileSystemRights]::DeleteSubdirectoriesAndFiles),
        @("$engine/tessdata/eng.traineddata",[System.Security.AccessControl.FileSystemRights]::ChangePermissions)
    )){
        $item=Get-Item -LiteralPath $row[0]
        $right=$row[1]
        $acl=[IO.FileSystemAclExtensions]::GetAccessControl($item,$access)
        $before=$acl.GetSecurityDescriptorBinaryForm()
        $rule=[System.Security.AccessControl.FileSystemAccessRule]::new(
            $phantom,$right,[System.Security.AccessControl.InheritanceFlags]::None,
            [System.Security.AccessControl.PropagationFlags]::None,[System.Security.AccessControl.AccessControlType]::Allow)
        try {
            $acl.AddAccessRule($rule)
            [IO.FileSystemAclExtensions]::SetAccessControl($item,$acl)
            $actual=[IO.FileSystemAclExtensions]::GetAccessControl($item,$access)
            $grants=@($actual.GetAccessRules($true,$false,[System.Security.Principal.SecurityIdentifier]) | Where-Object {
                $_.IdentityReference.Value -eq $phantom.Value -and $_.AccessControlType -eq 'Allow' -and
                    $_.InheritanceFlags -eq 'None' -and ($_.FileSystemRights -band $right) -eq $right
            })
            if($grants.Count -ne 1){throw "Negative fixture ACE not installed: $right"}
            Check-Ocr 'eng' "$fixtures/eng.png" 5 'INTEGRITY_ERROR'
        } finally {
            $acl.SetSecurityDescriptorBinaryForm($before,$access)
            [IO.FileSystemAclExtensions]::SetAccessControl($item,$acl)
            $restored=[IO.FileSystemAclExtensions]::GetAccessControl($item,$access)
            if([Convert]::ToBase64String($before) -cne [Convert]::ToBase64String($restored.GetSecurityDescriptorBinaryForm())){
                throw "Fixture DACL not restored byte-for-byte: $right"
            }
        }
        Write-Output "Negative OCR ACL rejected and restored: $right"
    }
    Check-Ocr 'eng' "$fixtures/eng.png" 0 '^AURORA LOCAL 42$'
    # Withdraw one fixture model; do not skip a failed positive test as unavailable.
    Remove-Item -LiteralPath "$engine/tessdata/rus.traineddata"
    Check-Ocr 'rus' "$fixtures/rus.png" 3 'UNAVAILABLE_LANGUAGE'
    [IO.File]::WriteAllBytes("$temp/truncated.png",[byte[]](0x89,0x50,0x4e,0x47))
    Check-Ocr 'eng' "$temp/truncated.png" 2 'INVALID_IMAGE'
    [IO.File]::WriteAllBytes("$engine/libb2-1.dll",[byte[]](0))
    Check-Ocr 'eng' "$fixtures/eng.png" 5 'INTEGRITY_ERROR'
} finally {
    [Console]::OutputEncoding=$encoding
    if($own -and (Split-Path $engine -Parent) -eq $pf -and (Split-Path $engine -Leaf) -eq 'AuroraAI-OCR-5.5.6'){Remove-Item -LiteralPath $engine -Recurse -Force}
    if((Split-Path $temp -Parent) -eq $env:RUNNER_TEMP -and (Split-Path $temp -Leaf) -match '^[a-f0-9]{32}$'){Remove-Item -LiteralPath $temp -Recurse -Force}
}

# Reached only if every positive/negative assertion passed and finally completed.
if ((Test-Path -LiteralPath $engine) -or (Test-Path -LiteralPath $temp)){throw 'Hosted OCR fixture cleanup incomplete'}
Write-Output 'HOSTED_OCR_QA_COMPLETE: all nine assertions and both fixture cleanups passed.'
exit 0
