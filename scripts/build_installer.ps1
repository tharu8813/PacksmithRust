param([string]$OutputDirectory = "dist", [string]$IsccPath = "")
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
. (Join-Path $PSScriptRoot "dependency_notices.ps1")
. (Join-Path $PSScriptRoot "release_signature.ps1")
$dist = (Get-Item -LiteralPath $OutputDirectory).FullName
$metadata = cargo metadata --no-deps --format-version 1 --locked
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed" }
$package = ($metadata | ConvertFrom-Json).packages | Where-Object { $_.name -eq "packsmith-studio" }
$version = $package.version
if ($version -notmatch '^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})$') {
    throw "Installer requires a stable numeric version"
}
foreach ($component in $version.Split('.')) {
    if ([int]$component -gt 65535) { throw "Installer version components must be at most 65535" }
}
$base = "PacksmithStudio-$version-windows-x64"
$zip = Join-Path $dist "$base.zip"
[void](Test-PacksmithSidecar -Path $zip)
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
    [void](Expand-PacksmithArchive -Path $zip -Destination $payload)
    $manifest = Get-Content -LiteralPath (Join-Path $payload "manifest.json") -Raw | ConvertFrom-Json
    if ($manifest.schema_version -ne 1 -or $manifest.version -ne $version -or $manifest.platform -ne "windows" -or $manifest.architecture -ne "x64" -or $manifest.channel -ne "source-preview") { throw "Installer payload version or architecture mismatch" }
    Test-PacksmithPayloadHashes -Payload $payload -Manifest $manifest
    Assert-PacksmithSignature -Signature (Get-PacksmithSignature -Path (Join-Path $payload "PacksmithStudio.exe"))
    Test-DependencyNotices -Payload $payload
    $lockHash = (Get-FileHash -LiteralPath "Cargo.lock" -Algorithm SHA256).Hash.ToLowerInvariant()
    [void](Test-PacksmithPayloadInventory -Payload $payload -Manifest $manifest -ExpectedTarget "x86_64-pc-windows-msvc" -ExpectedLockHash $lockHash)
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
