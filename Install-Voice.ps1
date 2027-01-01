[CmdletBinding()]
param([switch]$PrivateEvaluation,[switch]$RuntimeOnly)
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
if (-not [Environment]::Is64BitProcess) { throw 'Use Windows x64 PowerShell.' }
if (-not $PrivateEvaluation -and -not $RuntimeOnly) { throw 'Read voice_v1/RESEARCH.md first. Pass -PrivateEvaluation for personal non-commercial use.' }
$env:PYTHONUTF8='1'
$env:PYTHONNOUSERSITE='1'
$env:PIP_DISABLE_PIP_VERSION_CHECK='1'
$env:PYTHONHOME=$null
$env:PYTHONPATH=$null
$python=Join-Path $PSScriptRoot '.voice11/tools/python.exe'
function Invoke-VoicePython {
    & $python @args
    if ($LASTEXITCODE -ne 0) { throw "Local Python failed (exit $LASTEXITCODE)." }
}
if (-not (Test-Path -LiteralPath $python)) {
    if (Test-Path .voice11) { throw 'Incomplete local runtime. Choose a new empty extraction directory.' }
    $stage=Join-Path $PSScriptRoot ('.setup-'+[guid]::NewGuid())
    New-Item -ItemType Directory -Path $stage | Out-Null
    try {
        $package=Join-Path $stage 'runtime.zip'
        Invoke-WebRequest -UseBasicParsing -Uri 'https://api.nuget.org/v3-flatcontainer/python/3.12.10/python.3.12.10.nupkg' -OutFile $package
        if ((Get-FileHash $package -Algorithm SHA256).Hash -ne '0eb85c2dfccccf1b17352de4c397f69194035b7d37149eacc16f1147d93de3b8') { throw 'Python SHA256 mismatch' }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory($package,(Join-Path $stage 'runtime'))
        Move-Item -LiteralPath (Join-Path $stage 'runtime') -Destination .voice11
    } finally { Remove-Item -LiteralPath $stage -Recurse -Force }
}
Invoke-VoicePython -m pip install --no-cache-dir 'torch==2.8.0+cpu' --index-url https://download.pytorch.org/whl/cpu
Invoke-VoicePython -m pip install --no-cache-dir -r voice_v1/requirements.txt
Invoke-VoicePython -m pip check
Invoke-VoicePython -c 'import torch, numpy, scipy, parselmouth, sherpa_onnx, vosk, onnxruntime, aiohttp; print(torch.__version__, torch.backends.cpu.get_cpu_capability())'
if ($PrivateEvaluation -and -not (Test-Path 'voice-models')) {
    Invoke-VoicePython -m voice_v1.setup_models --models voice-models --private-evaluation
}
