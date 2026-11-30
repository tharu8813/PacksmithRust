# Verify the final distribution artifacts; never publish or execute them.
param([string]$OutputDirectory = "dist", [switch]$RequireSigned, [string]$ExpectedThumbprint = "")
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
. (Join-Path $PSScriptRoot "release_signature.ps1")
. (Join-Path $PSScriptRoot "dependency_notices.ps1")
$dist = (Get-Item -LiteralPath $OutputDirectory).FullName
$reportPath = Join-Path $dist "release-verification.json"
Clear-PacksmithVerificationReport -Path $reportPath
$metadata = cargo metadata --no-deps --format-version 1 --locked
if ($LASTEXITCODE -ne 0) { throw "Cargo metadata failed" }
$package = ($metadata | ConvertFrom-Json).packages | Where-Object { $_.name -eq "packsmith-studio" }
if (@($package).Count -ne 1) { throw "Unexpected root package" }
$version = $package.version
if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') { throw "Expected stable version" }
$base = "PacksmithStudio-$version-windows-x64"
$exe = Join-Path $dist "PacksmithStudio.exe"
$zip = Join-Path $dist "$base.zip"
$setup = Join-Path $dist "$base-setup.exe"
$zipHash = Test-PacksmithSidecar -Path $zip
$setupHash = Test-PacksmithSidecar -Path $setup
$exeSignature = Get-PacksmithSignature -Path $exe
$setupSignature = Get-PacksmithSignature -Path $setup
Assert-PacksmithSignature -Signature $exeSignature -RequireSigned:$RequireSigned -ExpectedThumbprint $ExpectedThumbprint
Assert-PacksmithSignature -Signature $setupSignature -RequireSigned:$RequireSigned -ExpectedThumbprint $ExpectedThumbprint
$info = [Diagnostics.FileVersionInfo]::GetVersionInfo($exe)
if ($info.ProductVersion -ne $version -or $info.ProductName -ne "Packsmith Studio") { throw "Standalone executable version mismatch" }
$exeHash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
$stage = Join-Path ([IO.Path]::GetTempPath()) ("packsmith-release-check-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $stage)
try {
    # Generated local archive only, not an arbitrary downloaded ZIP.
    $archiveEvidence = Expand-PacksmithArchive -Path $zip -Destination $stage
    $manifest = Get-Content -LiteralPath (Join-Path $stage "manifest.json") -Raw | ConvertFrom-Json
    if ($manifest.schema_version -ne 1 -or $manifest.version -ne $version -or $manifest.architecture -ne "x64" -or $manifest.platform -ne "windows" -or $manifest.channel -ne "source-preview") { throw "Unexpected package manifest" }
    $innerExe = Join-Path $stage "PacksmithStudio.exe"
    if ((Get-FileHash -LiteralPath $innerExe -Algorithm SHA256).Hash -ne $exeHash -or $manifest.executable.sha256 -ne $exeHash -or (Get-Item -LiteralPath $innerExe).Length -ne $manifest.executable.bytes) { throw "Packaged executable mismatch" }
    $innerSignature = Get-PacksmithSignature -Path $innerExe
    Assert-PacksmithSignature -Signature $innerSignature -RequireSigned:$RequireSigned -ExpectedThumbprint $ExpectedThumbprint
    if ($manifest.authenticode.status -ne $innerSignature.status -or $manifest.authenticode.signer_thumbprint -ne $innerSignature.signer_thumbprint -or $manifest.authenticode.timestamp_present -ne $innerSignature.timestamp_present) { throw "Package signature metadata mismatch" }
    Test-DependencyNotices -Payload $stage
    Test-PacksmithPayloadHashes -Payload $stage -Manifest $manifest
    $lockHash = (Get-FileHash -LiteralPath "Cargo.lock" -Algorithm SHA256).Hash.ToLowerInvariant()
    $inventoryEvidence = Test-PacksmithPayloadInventory -Payload $stage -Manifest $manifest -ExpectedTarget "x86_64-pc-windows-msvc" -ExpectedLockHash $lockHash
    $report = [ordered]@{
        schema_version = 1
        version = $version
        channel = "source-preview"
        policy = if ($RequireSigned) { "expected_signer_timestamp_required" } else { "unsigned_preview_allowed" }
        executable = @{sha256=$exeHash;authenticode=$exeSignature}
        portable_zip = @{sha256=$zipHash; manifest_sha256=(Get-FileHash -LiteralPath (Join-Path $stage "manifest.json") -Algorithm SHA256).Hash.ToLowerInvariant()}
        payload_inventory = $inventoryEvidence
        archive_layout = $archiveEvidence
        installer = @{sha256=$setupHash;authenticode=$setupSignature}
        public_release_approved = $false
        uninstaller_signature_verified = $false
        installer_payload_signature_verified = $false
        license_review = "pending_manual_review"
    }
    Write-PacksmithVerificationReport -Path $reportPath -Report $report
    Write-Host "Distribution signature/checksum verification passed ($($report.policy)); not public release approval"
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
