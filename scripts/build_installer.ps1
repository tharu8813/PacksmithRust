param([string]$OutputDirectory = "dist", [string]$IsccPath = "")
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
. (Join-Path $PSScriptRoot "dependency_notices.ps1")
$dist = (Get-Item -LiteralPath $OutputDirectory).FullName
$metadata = cargo metadata --no-deps --format-version 1 --locked
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed" }
$package = ($metadata | ConvertFrom-Json).packages | Where-Object { $_.name -eq "packsmith-studio" }
$version = $package.version
if ($version -notmatch '^(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})
$base = "PacksmithStudio-$version-windows-x64"
$zip = Join-Path $dist "$base.zip"
$expected = (Get-Content -LiteralPath "$zip.sha256" -Raw).Trim().Split(' ')[0]
if ($expected -notmatch '^[a-fA-F0-9]{64}$' -or (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) { throw "Portable package checksum mismatch" }
if (-not $IsccPath) {
    $candidate = Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6/ISCC.exe"
    if (Test-Path -LiteralPath $candidate -PathType Leaf) { $IsccPath = $candidate }
    else {
        $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
        if ($cmd) { $IsccPath = $cmd.Source }
    }
}
if (-not $IsccPath -or -not (Test-Path -LiteralPath $IsccPath -PathType Leaf)) { throw "Install Inno Setup 6.3 or later from jrsoftware.org, or provide -IsccPath" }
$stage = Join-Path $dist (".installer-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $stage)
try {
    $payload = Join-Path $stage "payload"
    Expand-Archive -LiteralPath $zip -DestinationPath $payload
    $manifest = Get-Content -LiteralPath (Join-Path $payload "manifest.json") -Raw | ConvertFrom-Json
    if ($manifest.schema_version -ne 1 -or $manifest.version -ne $version -or $manifest.platform -ne "windows" -or $manifest.architecture -ne "x64") { throw "Installer payload version or architecture mismatch" }
    if ((Get-FileHash -LiteralPath (Join-Path $payload "PacksmithStudio.exe") -Algorithm SHA256).Hash -ne $manifest.executable.sha256) { throw "Installer executable checksum mismatch" }
    Test-DependencyNotices -Payload $payload
    $script = Join-Path (Get-Location).Path "installer/PacksmithStudio.iss"
    & $IsccPath "/DAppVersion=$version" "/DPayloadDir=$payload" "/DOutputDir=$stage" $script
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed: $LASTEXITCODE" }
    $setup = Join-Path $stage "$base-setup.exe"
    $digest = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
    "$digest  $base-setup.exe" | Set-Content -LiteralPath "$setup.sha256" -Encoding ASCII
    Copy-Item -LiteralPath $setup -Destination (Join-Path $dist "$base-setup.exe") -Force
    Copy-Item -LiteralPath "$setup.sha256" -Destination (Join-Path $dist "$base-setup.exe.sha256") -Force
    Write-Host "Built unsigned x64 preview installer: $base-setup.exe"
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
 -or @($version.Split('.') | Where-Object { [int]$_ -gt 65535 }).Count -ne 0) { throw "Installer requires a stable numeric version with components at most 65535" }
$base = "PacksmithStudio-$version-windows-x64"
$zip = Join-Path $dist "$base.zip"
$expected = (Get-Content -LiteralPath "$zip.sha256" -Raw).Trim().Split(' ')[0]
if ($expected -notmatch '^[a-fA-F0-9]{64}$' -or (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $expected) { throw "Portable package checksum mismatch" }
if (-not $IsccPath) {
    $candidate = Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6/ISCC.exe"
    if (Test-Path -LiteralPath $candidate -PathType Leaf) { $IsccPath = $candidate }
    else {
        $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
        if ($cmd) { $IsccPath = $cmd.Source }
    }
}
if (-not $IsccPath -or -not (Test-Path -LiteralPath $IsccPath -PathType Leaf)) { throw "Install Inno Setup 6.3 or later from jrsoftware.org, or provide -IsccPath" }
$stage = Join-Path $dist (".installer-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $stage)
try {
    $payload = Join-Path $stage "payload"
    Expand-Archive -LiteralPath $zip -DestinationPath $payload
    $manifest = Get-Content -LiteralPath (Join-Path $payload "manifest.json") -Raw | ConvertFrom-Json
    if ($manifest.schema_version -ne 1 -or $manifest.version -ne $version -or $manifest.platform -ne "windows" -or $manifest.architecture -ne "x64") { throw "Installer payload version or architecture mismatch" }
    if ((Get-FileHash -LiteralPath (Join-Path $payload "PacksmithStudio.exe") -Algorithm SHA256).Hash -ne $manifest.executable.sha256) { throw "Installer executable checksum mismatch" }
    Test-DependencyNotices -Payload $payload
    $script = Join-Path (Get-Location).Path "installer/PacksmithStudio.iss"
    & $IsccPath "/DAppVersion=$version" "/DPayloadDir=$payload" "/DOutputDir=$stage" $script
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed: $LASTEXITCODE" }
    $setup = Join-Path $stage "$base-setup.exe"
    $digest = (Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash.ToLowerInvariant()
    "$digest  $base-setup.exe" | Set-Content -LiteralPath "$setup.sha256" -Encoding ASCII
    Copy-Item -LiteralPath $setup -Destination (Join-Path $dist "$base-setup.exe") -Force
    Copy-Item -LiteralPath "$setup.sha256" -Destination (Join-Path $dist "$base-setup.exe.sha256") -Force
    Write-Host "Built unsigned x64 preview installer: $base-setup.exe"
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
