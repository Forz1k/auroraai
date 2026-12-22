[CmdletBinding()]param()
$ErrorActionPreference='Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:AURORA_HOSTED_INSTALL_QA -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {throw 'Build bootstrap is restricted to the disposable GitHub-hosted Windows job.'}
$root=Split-Path $PSScriptRoot -Parent
$dist=Join-Path $root 'dist'
$out=Join-Path $dist 'private-setup'
if(Test-Path -LiteralPath $out){throw 'Installer output already exists'}
$null=New-Item -ItemType Directory -Path $out
$tmp=Join-Path $env:RUNNER_TEMP ("aurora-private-builder-"+[Guid]::NewGuid().ToString('N'))
$null=New-Item -ItemType Directory -Path $tmp
$source=(git -C $root rev-parse HEAD).Trim()
$tree=(git -C $root rev-parse 'HEAD^{tree}').Trim()
$portable="$dist/Aurora-portable-V9.0-private-setup.zip"
$payload="$tmp/payload"
python "$PSScriptRoot/payload.py" $portable "$dist/portable-receipt.json" $source $tree $payload "$out/PAYLOAD_DERIVATION.json"
if($LASTEXITCODE){throw 'Unsafe or inconsistent portable source'}
$derived=Get-Content -Raw -LiteralPath "$out/PAYLOAD_DERIVATION.json"|ConvertFrom-Json
$url='https://github.com/jrsoftware/issrc/releases/download/is-6_7_1/innosetup-6.7.1.exe'
$expected='4d11e8050b6185e0d49bd9e8cc661a7a59f44959a621d31d11033124c4e8a7b0'
$vendor="$tmp/inno-official.exe"
Invoke-WebRequest -Uri $url -OutFile $vendor -TimeoutSec 120
if((Get-FileHash -LiteralPath $vendor).Hash -ne $expected){throw 'Official compiler distribution digest mismatch'}
$sig=Get-AuthenticodeSignature -FilePath $vendor
if($sig.Status -ne 'Valid' -or !$sig.SignerCertificate){throw 'Official vendor distribution signature could not be verified; refusing to run it'}
foreach ($view in ('Registry32','Registry64')) {
    $b=[Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser',$view)
    try{
        $k=$b.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1')
        if($k){$k.Dispose();throw 'Existing user-scoped compiler: refusing to replace or migrate it'}
    }finally{$b.Dispose()}
}
# This is NOT a prerequisite on the end user's machine. No global installation, launch or PATH change.
$tool="$tmp\compiler"
$compilerSetup=Start-Process -FilePath $vendor -ArgumentList "/CURRENTUSER /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS /SP- /NOICONS /TASKS= /DIR=""$tool""" -Wait -PassThru
if($compilerSetup.ExitCode -ne 0){throw "Compiler setup failed: $($compilerSetup.ExitCode)"}
$iscc=Join-Path $tool 'ISCC.exe'
if(!(Test-Path -LiteralPath $iscc -PathType Leaf)){throw 'Missing pinned compiler'}
# 6.7.1 ISCC.exe may legitimately have a 0.0.0.0 PE resource. ISCC.dpr obtains
# its actual engine version from ISCmplr.dll and writes a line in non-quiet builds.
# Check the *same* successful invocation that produced the candidate, not an installed
# program's registry version, an argument supplied by us, or a separately probed exe.
$engine=Join-Path $tool 'ISCmplr.dll'
if(!(Test-Path -LiteralPath $engine -PathType Leaf)){throw 'Missing pinned compiler engine'}
$compileLog=Join-Path $tmp 'compiler-output.log'
& $iscc "/DPayloadDir=$payload" "/DOutputRoot=$out" "$PSScriptRoot/aurora-private.iss" > $compileLog
if($LASTEXITCODE){throw 'ISCC rejected offline candidate'}
$engineVersion=python "$PSScriptRoot/compiler_receipt.py" $compileLog
if($LASTEXITCODE -ne 0 -or $engineVersion -cne '6.7.1'){throw 'Missing, unexpected or ambiguous compiler engine version'}
$exe=Join-Path $out 'Aurora-Private-Setup-V9.0-x64.exe'
if(!(Test-Path -LiteralPath $exe -PathType Leaf)){throw 'No compiled setup EXE'}
[ordered]@{
    candidate='V9.0-private-setup';source_commit=$source;source_tree=$tree;portable_sha256=$derived.portable_sha256;
    installed_manifest_sha256=$derived.installed_manifest_sha256;
    setup_sha256=(Get-FileHash -LiteralPath $exe).Hash.ToLowerInvariant();setup_bytes=(Get-Item -LiteralPath $exe).Length;
    compiler_version=$engineVersion;compiler_version_source='actual_compile_ISDllGetVersion_banner';
    compiler_engine_sha256=(Get-FileHash -LiteralPath $engine).Hash.ToLowerInvariant();
    compiler_exe_sha256=(Get-FileHash -LiteralPath $iscc).Hash.ToLowerInvariant();
    compiler_vendor_distribution=$url;compiler_vendor_distribution_sha256=$expected;compiler_vendor_signature_status='Valid';
    compiler_vendor_certificate_thumbprint=$sig.SignerCertificate.Thumbprint;compiler_vendor_certificate_subject=$sig.SignerCertificate.Subject;
    setup_publisher_signature=(Get-AuthenticodeSignature -FilePath $exe).Status.ToString();private_candidate=$true;
    github_run_id=$env:GITHUB_RUN_ID; image=$env:ImageOS;image_version=$env:ImageVersion
} | ConvertTo-Json | Set-Content -LiteralPath "$out/INSTALLER_PROVENANCE.json" -Encoding utf8
# Only this temporary runner-user compiler was installed; clean it without touching the image's machine-level ISCC.
$un=Join-Path $tool 'unins000.exe'
if(!(Test-Path -LiteralPath $un -PathType Leaf)){throw 'Isolated compiler uninstaller not found'}
$cu=Start-Process -FilePath $un -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART' -Wait -PassThru
if($cu.ExitCode -ne 0){throw "Disposable compiler teardown failed: $($cu.ExitCode)"}
Write-Output "Private setup produced; verified portable $($derived.portable_sha256). No signing, release or owner PC."
