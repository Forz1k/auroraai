param([string]$Destination = (Join-Path $env:LOCALAPPDATA 'Aurora\speech-0.22'))
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Destination) { throw 'Choose a new, empty destination using -Destination' }
$dir = New-Item -ItemType Directory -Path $Destination
$model = Get-Content -Raw (Join-Path $PSScriptRoot '../models/manifests/vosk-model-small-ru-0.22.json') | ConvertFrom-Json
function Expand-VerifiedSpeechArchive($url, $hash, $filename) {
    $zip = Join-Path $dir.FullName $filename
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zip
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $hash) { throw "Checksum mismatch ($filename)" }
    Expand-Archive -LiteralPath $zip -DestinationPath $dir.FullName
    Remove-Item -LiteralPath $zip
}
Expand-VerifiedSpeechArchive $model.source $model.sha256 'model.zip'
Expand-VerifiedSpeechArchive 'https://files.pythonhosted.org/packages/c0/4c/deb0861f7da9696f8a255f1731bb73e9412cca29c4b3888a3fcb2a930a59/vosk-0.3.45-py3-none-win_amd64.whl' '6994DDC68556C7E5730C3B6F6BAD13320E3519B13CE3ED2AA25A86724E7C10AC' 'engine.zip'
$dir.FullName
