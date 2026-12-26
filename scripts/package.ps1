[CmdletBinding()]
param([string]$ReleaseDir = "$PSScriptRoot/../target/release")
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dist = New-Item -ItemType Directory -Force -Path "$root/dist"
$temp = Join-Path $dist.FullName ([guid]::NewGuid().ToString('N'))
$stage = New-Item -ItemType Directory -Path "$temp/portable" -Force
$oldHome = $env:AURORA_HOME
$oldModel = $env:AURORA_MODEL
$oldMode = $env:AURORA_MODE
$oldEncoding = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    $env:AURORA_HOME = "$temp/test-profile"
    $env:AURORA_MODEL = 'qwen2.5:1.5b'
    $env:AURORA_MODE = 'Balanced'
    foreach ($bin in 'aurora-cli','aurora-desktop','aurora-listen','aurora-voice-studio','aurora-approved-voice','aurora-sdk-host','aurora-sdk-client') {
        Copy-Item -LiteralPath "$ReleaseDir/$bin.exe" -Destination $stage.FullName
    }
    foreach ($path in 'scripts/install-speech.ps1','models/manifests/vosk-model-small-ru-0.22.json','docs/VOICE_A_V3.md','docs/VOICE_PROSODY_V1.md','docs/APPROVED_ONE_SHOT_VOICE.md','docs/INTELLIGENCE_V3.md','docs/ROADMAP_V3_V9.md','docs/VISION_V4.md','docs/ACTIONS_V6.md','docs/SIWC_HTTP_RECEIPT.md','docs/GAME_SESSION_V7.md','docs/LOCAL_SDK_V8.md','docs/PRIVATE_INSTALL_V9.md') {
        $dest = Join-Path $stage.FullName $path
        New-Item -ItemType Directory -Force -Path (Split-Path $dest -Parent) | Out-Null
        Copy-Item -LiteralPath "$root/$path" -Destination $dest
    }
    if (Test-Path -LiteralPath "$root/README.md") {
        Copy-Item -LiteralPath "$root/README.md" -Destination $stage.FullName
    }
    # Keep mutable data next to the executable only when launched with this wrapper.
    @"
@echo off
set "AURORA_HOME=%~dp0data"
start "" "%~dp0aurora-desktop.exe"
"@ | Set-Content "$($stage.FullName)/start-portable.cmd" -Encoding ascii
    $manifest = Get-Content -Raw "$($stage.FullName)/models/manifests/vosk-model-small-ru-0.22.json" | ConvertFrom-Json
    if ($manifest.sha256 -notmatch '^[0-9a-f]{64}$' -or $manifest.source -notmatch '^https://' -or
        $manifest.size_bytes -le 0 -or !$manifest.version -or !$manifest.license -or !$manifest.hardware) {
        throw 'Invalid speech manifest'
    }
    # Include the dependency attribution inventory and available upstream license/notice files.
    $depMetadata = (cargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc | Out-String) | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or !$depMetadata.packages) { throw 'Dependency attribution inventory failed' }
    $notices = New-Item -ItemType Directory -Path "$($stage.FullName)/notices"
    $depMetadata.packages | Select-Object name,version,license,source | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath "$($notices.FullName)/CARGO_LICENSE_INVENTORY.json" -Encoding utf8
    foreach ($dep in $depMetadata.packages) {
        if (!$dep.source) { continue }
        if ($dep.name -notmatch '^[A-Za-z0-9_-]+$' -or $dep.version -notmatch '^[A-Za-z0-9.+-]+$') { throw 'Invalid dependency attribution path' }
        $depDir = Split-Path $dep.manifest_path -Parent
        $depNotices = @(Get-ChildItem -LiteralPath $depDir -File | Where-Object { !$_.LinkType -and $_.Name -match '^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT)([._-].*)?$' })
        if ($depNotices.Count) {
            $dst = New-Item -ItemType Directory -Path "$($notices.FullName)/$($dep.name)-$($dep.version)"
            foreach ($notice in $depNotices) { Copy-Item -LiteralPath $notice.FullName -Destination $dst.FullName }
        }
    }
    $commit = (git -C $root rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0 -or $commit -notmatch '^[0-9a-f]{40}$') { throw 'Cannot identify source commit' }
    $tree = (git -C $root rev-parse 'HEAD^{tree}').Trim()
    if ($LASTEXITCODE -ne 0 -or $tree -notmatch '^[0-9a-f]{40}$') { throw 'Cannot identify source tree' }
    [ordered]@{candidate='V9.1-nvml-receipt'; source_commit=$commit; source_tree=$tree; rustc=(rustc -Vv | Out-String).Trim(); cargo=(cargo -V | Out-String).Trim(); github_run_id=$env:GITHUB_RUN_ID; publisher_signature='not_signed'; physical_inference='NOT_RUN'} | ConvertTo-Json | Set-Content -LiteralPath "$($stage.FullName)/BUILD_PROVENANCE.json" -Encoding utf8
    $leaves = @(Get-ChildItem -LiteralPath $stage.FullName -Recurse -File | Sort-Object FullName)
    $leaves | ForEach-Object { $rel=$_.FullName.Substring($stage.FullName.Length + 1).Replace('\','/'); "$((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant())  $rel" } | Set-Content -LiteralPath "$($stage.FullName)/SHA256SUMS.txt" -Encoding ascii
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory($stage.FullName, "$temp/archive.zip")
    [IO.Compression.ZipFile]::ExtractToDirectory("$temp/archive.zip", "$temp/check")
    foreach ($file in Get-ChildItem -LiteralPath $stage.FullName -Recurse -File) {
        $rel = $file.FullName.Substring($stage.FullName.Length + 1)
        if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath "$temp/check/$rel").Hash) {
            throw "ZIP mismatch for $rel"
        }
    }
    # Redirected/programmatic input must not open either shipped foreground console.
    foreach ($module in 'aurora-sdk-host','aurora-sdk-client') {
        $message=('stop' | & "$temp/check/$module.exe" 2>&1 | Out-String)
        if ($LASTEXITCODE -eq 0 -or $message -notmatch 'интерактивный терминал' -or $message -match 'Порт: [0-9]') {throw 'Packaged SDK redirected console did not fail closed'}
    }
    $cli = "$temp/check/aurora-cli.exe"
    $check = & $cli --check
    if ($LASTEXITCODE -ne 0 -or $check -notmatch '^OK') { throw 'Packaged diagnostic failed' }
    $system = & $cli 'система'
    if ($LASTEXITCODE -ne 0 -or $system -notmatch 'ОЗУ') { throw 'Packaged system query failed' }
    if (!(Test-Path -LiteralPath "$env:AURORA_HOME/assistant.db")) { throw 'Missing isolated database' }
    # Exercise the actual extracted executable, not an SDK wrapper. Never
    # sign in, request a model, read a real user profile, or invoke inference.
    $providers = & $cli '/providers'
    if ($LASTEXITCODE -ne 0 -or ($providers -join ' ') -notmatch 'ChatGPT Plan' -or ($providers -join ' ') -notmatch 'Ollama') { throw 'Packaged provider catalog failed' }
    $disconnected = & $cli '/chatgpt status'
    if ($LASTEXITCODE -ne 0 -or $disconnected -notmatch 'ChatGPT не подключён') { throw 'Unexpected connected account on clean test profile' }
    # Explicit, disconnected fixed-sentinel diagnostic: no TLS request or fake positive.
    $probeDenied = & $cli --plan-sse-check 'gpt-fixture' 2>&1 | Out-String
    if ($LASTEXITCODE -eq 0 -or $probeDenied -notmatch 'не подключён') {throw 'Fixed probe accepted a disconnected account or returned unexplained failure'}
    # Verify a pipe cannot start gaming diagnostics; no provider, GUI or game is invoked.
    $gameDenied = 'start' | & $cli --game 2>&1 | Out-String
    if ($LASTEXITCODE -eq 0 -or $gameDenied -notmatch 'интерактивного терминала') {throw 'Game console accepted redirected input or returned unexplained failure'}
    $legacy = & $cli '/plan дата; система'
    if ($LASTEXITCODE -ne 0 -or ($legacy -join ' ') -notmatch 'ОЗУ') { throw 'Legacy local /plan failed' }
    $deniedSpeech = '/chatgpt login' | & $cli --speech 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0 -or $deniedSpeech -notmatch 'только с клавиатуры') { throw 'Speech control gate failed' }
    # Interactive stdin returns errors per request rather than exiting the loop.
    $deniedCloud = '/cloud qa-no-send' | & $cli 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0 -or $deniedCloud -notmatch 'Выбран локальный режим') { throw 'Default Local did not block explicit cloud command' }
    Write-Output 'Extracted CLI: providers, disconnected account, legacy local plan, speech permission and no-cloud default verified.'
    # Use a synthetic, scope-qualified project; no signed-in service or personal records.
    $added = & $cli '/work set qa color=burgundy'
    if ($LASTEXITCODE -ne 0 -or $added -notmatch '#1') { throw 'Packaged project memory create failed' }
    $updated = & $cli '/work update qa #1 color=blue'
    if ($LASTEXITCODE -ne 0 -or $updated -notmatch '#2') { throw 'Packaged project memory CAS failed' }
    $project = (& $cli '/work export qa CONFIRM') | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $project.facts.Count -ne 1 -or $project.facts[0].value -ne 'blue') { throw 'Scoped packaged export inconsistent' }
    $other = (& $cli '/work export other CONFIRM') | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0 -or $other.facts.Count -ne 0) { throw 'Project data crossed scope' }
    $deleted = & $cli '/work delete qa #2 color CONFIRM'
    if ($LASTEXITCODE -ne 0 -or $deleted -notmatch 'Удалено') { throw 'Packaged project memory delete failed' }
    Write-Output 'Extracted CLI: project create, guarded update, scoped export and confirmed delete verified.'
    # Real extracted CLI, disposable profile, local commands only. No account or model calls.
    $style = (& $cli '/personality set tutor vy tip' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $style -notmatch 'С объяснением' -or $style -notmatch 'вы') { throw 'Packaged personality set failed' }
    $speechStyle = '/personality set business ty off' | & $cli --speech 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0 -or $speechStyle -notmatch 'только с клавиатуры') { throw 'Packaged speech personality gate failed' }
    $reopened = (& $cli '/personality status' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $style.Trim() -ne $reopened.Trim()) { throw 'Packaged personality round trip failed' }
    $reset = (& $cli '/personality reset CONFIRM' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $reset -notmatch 'Спокойный') { throw 'Packaged personality reset failed' }
    Write-Output 'Extracted CLI: isolated style selection, reopen and reset verified; no inference.'
    # Verify a real packaged preview is non-executing; cross-process tickets
    # are not transferable. The CI never auto-approves an interactive CLI.
    $preview = (& $cli '/actions preview дата; таймер на 5 минут' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $preview -notmatch '/actions run ([0-9a-f]{32}) CONFIRM') { throw 'Packaged action preview failed' }
    $ticket = $Matches[1]
    $replay = (& $cli "/actions run $ticket CONFIRM" 2>&1 | Out-String)
    if ($LASTEXITCODE -eq 0 -or $replay -notmatch 'Нет такого действующего плана') { throw 'Cross-session ticket accepted or rejection reason missing' }
    $timers = (& $cli 'таймеры' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $timers -notmatch 'Нет записей') { throw 'Preview changed timer state' }
    $actionSpeech = '/actions preview дата' | & $cli --speech 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0 -or $actionSpeech -notmatch 'только с клавиатуры') { throw 'Speech approved action plan' }
    $pipeRun = '/actions preview дата' | & $cli 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0 -or $pipeRun -notmatch 'ввод из конвейера запрещён' -or $pipeRun -match '/actions run [0-9a-f]{32}') { throw 'Packaged interactive input accepted redirected actions' }
    $localWhenCloudSelected = (& $cli --plan disconnected-fixture '/actions preview дата' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $localWhenCloudSelected -notmatch 'Предпросмотр') { throw 'Local action command unexpectedly required a provider account' }
    Write-Output 'Extracted CLI: no-op preview, single-process ticket and explicit-keyboard gate verified.'
    # New V6.1 summary requires a reviewed local plan, even when the CLI
    # caller happened to select a disconnected provider. Do not collect here.
    $summaryPreview = (& $cli --plan disconnected-fixture '/actions preview сводка процессов' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $summaryPreview -notmatch 'только чтение' -or $summaryPreview -notmatch 'только текущего процесса Aurora' -or $summaryPreview -match 'private commit') { throw 'Packaged process summary preview failed or collected early' }
    $summaryHint = (& $cli 'сводка процессов' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $summaryHint -notmatch 'Сводка не собрана' -or $summaryHint -match 'private commit') { throw 'Unreviewed process summary executed' }
    # Do not open a Windows utility in hosted package QA. Real path checks
    # and controlled handoff outcomes are covered separately in Rust tests.
    $utilityPreview = (& $cli --plan disconnected-fixture '/actions preview дата; запусти калькулятор' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $utilityPreview -notmatch 'без аргументов' -or $utilityPreview -notmatch 'окно не проверяется' -or $utilityPreview -match 'Windows создала процесс') { throw 'Packaged utility preview or isolation failed' }
    $legacyLaunch = (& $cli --plan disconnected-fixture 'запусти блокнот CONFIRM' | Out-String)
    if ($LASTEXITCODE -ne 0 -or $legacyLaunch -notmatch 'Ничего не запущено' -or $legacyLaunch -notmatch '/actions preview запусти блокнот') { throw 'Legacy shortcut bypassed review' }
    $utilitySpeech = 'запусти калькулятор CONFIRM' | & $cli --speech 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0 -or $utilitySpeech -notmatch 'Недоступно голосом') { throw 'Legacy utility speech gate failed' }
    $zip = Join-Path $dist.FullName 'Aurora-portable-V9.1-nvml-receipt.zip'
    Copy-Item -LiteralPath "$temp/archive.zip" -Destination $zip -Force
    $f=Get-FileHash -LiteralPath $zip -Algorithm SHA256
    [ordered]@{source_commit=$commit;source_tree=$tree;sha256=$f.Hash.ToLowerInvariant()} | ConvertTo-Json | Set-Content -LiteralPath "$dist/portable-receipt.json" -Encoding utf8
    $f
} finally {
    [Console]::OutputEncoding = $oldEncoding
    $env:AURORA_HOME = $oldHome
    $env:AURORA_MODEL = $oldModel
    $env:AURORA_MODE = $oldMode
    $resolved = (Resolve-Path -LiteralPath $temp).Path
    if ((Split-Path $resolved -Parent) -eq $dist.FullName -and (Split-Path $resolved -Leaf) -match '^[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
