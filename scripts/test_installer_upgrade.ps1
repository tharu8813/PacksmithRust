# Disposable Windows CI only. Build a second real binary with a newer patch
# version from the same source. Never publish the test-only version.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
if ($env:GITHUB_ACTIONS -ne "true" -or $env:RUNNER_ENVIRONMENT -ne "github-hosted") { throw "Use a disposable GitHub-hosted runner" }
$repo = (Get-Location).Path
$dist = Join-Path $repo "dist"
$setups = @(Get-ChildItem -LiteralPath $dist -Filter "PacksmithStudio-*-windows-x64-setup.exe" -File)
if ($setups.Count -ne 1) { throw "Expected one original installer" }
$oldSetup = $setups[0].FullName
$oldHash = (Get-FileHash -LiteralPath $oldSetup -Algorithm SHA256).Hash
$reg = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{B047B07F-1F34-4B89-AFF0-1F0C3D9E2D60}_is1"
$shortcut = Join-Path ([Environment]::GetFolderPath("Programs")) "Packsmith Studio.lnk"
if ((Test-Path -LiteralPath $reg) -or (Test-Path -LiteralPath $shortcut)) { throw "Existing installation detected" }
$root = Join-Path ([IO.Path]::GetTempPath()) ("packsmith-upgrade-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $root)
$dir = Join-Path $root "installed"
$fixtureDist = Join-Path $root "fixture-dist"
$manifestPath = Join-Path $repo "Cargo.toml"
$lockPath = Join-Path $repo "Cargo.lock"
$manifestBytes = [IO.File]::ReadAllBytes($manifestPath)
$lockBytes = [IO.File]::ReadAllBytes($lockPath)
$utf8 = [Text.UTF8Encoding]::new($false)
$manifest = $utf8.GetString($manifestBytes)
$lock = $utf8.GetString($lockBytes)
$pattern = '(?m)^version = "([0-9]+\.[0-9]+\.[0-9]+)"\r?$'
$m = [regex]::Matches($manifest,$pattern)
if ($m.Count -ne 1) { throw "Expected a single stable application version" }
$oldVersion = $m[0].Groups[1].Value
$parts = $oldVersion.Split('.')
if ([int]$parts[2] -ge 65535) { throw "Fixture patch increment exceeds PE version limit" }
$newVersion = "$($parts[0]).$($parts[1]).$([int]$parts[2]+1)"
function Set-FixtureVersion {
    $oldLine = 'version = "' + $oldVersion + '"'
    $newLine = 'version = "' + $newVersion + '"'
    $oldBlock = 'name = "packsmith-studio"' + [Environment]::NewLine + $oldLine
    # Accept LF or CRLF without rewriting other dependency entries.
    $rootPattern = '(?m)^name = "packsmith-studio"(\r?\n)' + [regex]::Escape($oldLine) + '(?=\r?$)'
    $hits = [regex]::Matches($lock,$rootPattern)
    if ($hits.Count -ne 1) { throw "Expected a single matching Cargo.lock root package" }
    $replacement = 'name = "packsmith-studio"' + $hits[0].Groups[1].Value + $newLine
    [IO.File]::WriteAllText($manifestPath,$manifest.Replace($oldLine,$newLine),$utf8)
    [IO.File]::WriteAllText($lockPath,$lock.Remove($hits[0].Index,$hits[0].Length).Insert($hits[0].Index,$replacement),$utf8)
}
function Invoke-Installer([string]$Path,[bool]$ExpectSuccess,[string]$Label) {
    $log = Join-Path $root "$Label.log"
    $arguments = @("/VERYSILENT","/SUPPRESSMSGBOXES","/NORESTART","/TASKS=",('/DIR="' + $dir + '"'),('/LOG="' + $log + '"'))
    $p = Start-Process -FilePath $Path -ArgumentList $arguments -Wait -PassThru
    if (($p.ExitCode -eq 0) -ne $ExpectSuccess) {
        if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Tail 35 | Write-Host }
        throw "$Label unexpected exit code $($p.ExitCode)"
    }
    Write-Host "$Label exit code $($p.ExitCode)"
}
function Assert-Version([string]$Version,[string]$Hash) {
    $exe = Join-Path $dir "PacksmithStudio.exe"
    if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $Hash) { throw "Installed executable hash mismatch" }
    if ([Diagnostics.FileVersionInfo]::GetVersionInfo($exe).ProductVersion -ne $Version) { throw "Installed PE version mismatch" }
    if ((Get-ItemProperty -LiteralPath $reg -Name DisplayVersion).DisplayVersion -ne $Version) { throw "Installed registration version mismatch" }
}
# Compare the complete disposable installation tree, not just the executable.
function Get-InstalledSnapshot {
    $rows = @(Get-ChildItem -LiteralPath $dir -Force -Recurse | Sort-Object FullName | ForEach-Object {
        $relative = $_.FullName.Substring($dir.Length+1)
        if ($_.PSIsContainer) { "directory|$relative" }
        else { "file|$relative|$((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash)" }
    })
    return (ConvertTo-Json -InputObject $rows -Compress)
}
function Assert-RejectedUpgradePreservesTree([string]$Label,[string]$LockPath) {
    $before = Get-InstalledSnapshot
    $lockHandle = [IO.File]::Open($LockPath,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
    try { Invoke-Installer $newSetup $false $Label }
    finally { $lockHandle.Dispose() }
    if ((Get-InstalledSnapshot) -cne $before) { throw "$Label changed installed files" }
    Assert-Version $oldVersion $oldExeHash
    if ([IO.File]::ReadAllText($sentinel) -ne "preserve settings") { throw "$Label damaged user settings" }
}
function Invoke-Uninstall {
    $u = Join-Path $dir "unins000.exe"
    if (Test-Path -LiteralPath $u -PathType Leaf) {
        $p = Start-Process -FilePath $u -ArgumentList @("/VERYSILENT","/SUPPRESSMSGBOXES","/NORESTART") -Wait -PassThru
        if ($p.ExitCode -ne 0) { throw "Uninstall failed: $($p.ExitCode)" }
    }
}
$data = Join-Path $env:LOCALAPPDATA "PacksmithStudioRust"
[void](New-Item -ItemType Directory -Path $data -Force)
$sentinel = Join-Path $data ("upgrade-fixture-" + [Guid]::NewGuid().ToString("N") + ".txt")
[IO.File]::WriteAllText($sentinel,"preserve settings")
try {
    try {
        Set-FixtureVersion
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { throw "Fixture Rust build failed" }
        & (Join-Path $PSScriptRoot "package_windows.ps1") -OutputDirectory $fixtureDist
        & (Join-Path $PSScriptRoot "build_installer.ps1") -OutputDirectory $fixtureDist
    } finally {
        [IO.File]::WriteAllBytes($manifestPath,$manifestBytes)
        [IO.File]::WriteAllBytes($lockPath,$lockBytes)
    }
    $newSetup = Join-Path $fixtureDist "PacksmithStudio-$newVersion-windows-x64-setup.exe"
    $oldExeHash = (Get-FileHash -LiteralPath (Join-Path $dist "PacksmithStudio.exe") -Algorithm SHA256).Hash
    $newExeHash = (Get-FileHash -LiteralPath (Join-Path $fixtureDist "PacksmithStudio.exe") -Algorithm SHA256).Hash
    if ($oldExeHash -eq $newExeHash) { throw "Fixture executable must differ" }
    Invoke-Installer $oldSetup $true "install-old"
    Assert-Version $oldVersion $oldExeHash
    $keep = Join-Path $dir "user-owned.txt"
    [IO.File]::WriteAllText($keep,"preserve project")
    $exe = Join-Path $dir "PacksmithStudio.exe"
    Assert-RejectedUpgradePreservesTree "locked-upgrade-rejected" $exe
    Assert-RejectedUpgradePreservesTree "locked-manifest-rejected" (Join-Path $dir "manifest.json")
    $notice = Get-ChildItem -LiteralPath (Join-Path $dir "third-party") -File | Sort-Object Name | Select-Object -First 1
    if ($null -eq $notice) { throw "Expected a packaged notice fixture" }
    Assert-RejectedUpgradePreservesTree "locked-notice-rejected" $notice.FullName
    $readme = Join-Path $dir "README.txt"
    $readmeBackup = Join-Path $root "saved-readme.txt"
    Move-Item -LiteralPath $readme -Destination $readmeBackup
    try {
        [void](New-Item -ItemType Directory -Path $readme)
        $conflictSentinel = Join-Path $readme "keep.txt"
        [IO.File]::WriteAllText($conflictSentinel,"preserve directory conflict")
        $before = Get-InstalledSnapshot
        Invoke-Installer $newSetup $false "directory-conflict-rejected"
        if ((Get-InstalledSnapshot) -cne $before) { throw "Rejected directory conflict changed installed files" }
        Assert-Version $oldVersion $oldExeHash
    } finally {
        if (Test-Path -LiteralPath $readme -PathType Container) { Remove-Item -LiteralPath $readme -Recurse -Force }
        Move-Item -LiteralPath $readmeBackup -Destination $readme
    }
    Invoke-Installer $newSetup $true "upgrade-new"
    Assert-Version $newVersion $newExeHash
    Invoke-Installer $oldSetup $false "real-downgrade-rejected"
    Assert-Version $newVersion $newExeHash
    # Simulate missing managed files after interrupted/damaged installation.
    $repairNotice = Get-ChildItem -LiteralPath (Join-Path $dir "third-party") -File | Sort-Object Name | Select-Object -First 1
    if ($null -eq $repairNotice) { throw "Expected an upgraded notice fixture" }
    $repairPaths = @($exe,(Join-Path $dir "manifest.json"),$repairNotice.FullName)
    $repairHashes = @{}
    foreach ($path in $repairPaths) {
        $repairHashes[$path] = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
        Remove-Item -LiteralPath $path
    }
    Invoke-Installer $newSetup $true "repair-missing-payload"
    Assert-Version $newVersion $newExeHash
    foreach ($path in $repairPaths) {
        if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $repairHashes[$path]) { throw "Repaired payload mismatch: $path" }
    }
    if ([IO.File]::ReadAllText($keep) -ne "preserve project" -or [IO.File]::ReadAllText($sentinel) -ne "preserve settings") { throw "Upgrade damaged user data" }
    Invoke-Uninstall
    if ((Test-Path -LiteralPath $exe) -or (Test-Path -LiteralPath $reg) -or (Test-Path -LiteralPath $shortcut)) { throw "Upgrade uninstall left binary or registration" }
    if ([IO.File]::ReadAllText($keep) -ne "preserve project" -or [IO.File]::ReadAllText($sentinel) -ne "preserve settings") { throw "Uninstall damaged user data" }
    if ((Get-FileHash -LiteralPath $oldSetup -Algorithm SHA256).Hash -ne $oldHash -or (Get-FileHash -LiteralPath (Join-Path $dist "PacksmithStudio.exe") -Algorithm SHA256).Hash -ne $oldExeHash) { throw "Fixture changed original artifacts" }
    Write-Host "Real version upgrade, locked executable/manifest/notice refusal, directory conflict preservation, downgrade and payload repair passed"
} finally {
    try { Invoke-Uninstall } catch { Write-Warning "Cleanup failed: $_" }
    Remove-Item -LiteralPath $sentinel -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
