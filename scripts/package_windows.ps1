param(
    [string]$Executable = "target/release/packsmith-studio.exe",
    [string]$OutputDirectory = "dist"
)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
. (Join-Path $PSScriptRoot "dependency_notices.ps1")
. (Join-Path $PSScriptRoot "release_signature.ps1")
$exe = Get-Item -LiteralPath $Executable
$metadata = cargo metadata --no-deps --format-version 1 --locked
if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed" }
$package = ($metadata | ConvertFrom-Json).packages | Where-Object { $_.name -eq "packsmith-studio" }
if (@($package).Count -ne 1) { throw "Expected exactly one Packsmith package" }
$version = $package.version
if ($version -notmatch '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?$') { throw "Unexpected version" }
$info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($exe.FullName)
$parts = ($version -split '[-+]')[0] -split '\.'
$expected = "$($parts[0]).$($parts[1]).$($parts[2]).0"
if ($info.ProductName -ne "Packsmith Studio" -or $info.ProductVersion -ne $version -or $info.FileVersion -ne $expected) {
    throw "Windows executable version metadata does not match Cargo: $($info.ProductVersion) / $($info.FileVersion)"
}
# Detect the actual PE target instead of guessing from the host.
$stream = [IO.File]::OpenRead($exe.FullName)
try {
    $reader = [IO.BinaryReader]::new($stream)
    if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Not a Windows executable" }
    $stream.Position = 0x3c
    $offset = $reader.ReadInt32()
    if ($offset -lt 64 -or $offset -gt ($stream.Length - 6)) { throw "Invalid PE header" }
    $stream.Position = $offset
    if ($reader.ReadUInt32() -ne 0x4550) { throw "Invalid PE signature" }
    $machine = $reader.ReadUInt16()
    $arch = switch ($machine) {
        0x8664 { "x64" }
        0xaa64 { "arm64" }
        0x014c { "x86" }
        default { throw "Unsupported PE architecture: $machine" }
    }
} finally { $stream.Dispose() }

# The filtered Cargo graph is an inventory, not a definitive runtime SBOM
# or proof of compliance. It may include development and build dependencies.
$target = switch ($arch) {
    "x64" { "x86_64-pc-windows-msvc" }
    "arm64" { "aarch64-pc-windows-msvc" }
    "x86" { "i686-pc-windows-msvc" }
}
$rawGraph = cargo metadata --locked --format-version 1 --filter-platform $target
if ($LASTEXITCODE -ne 0) { throw "Locked dependency inventory failed" }
$graph = ($rawGraph -join "`n") | ConvertFrom-Json
if ($null -eq $graph.resolve -or $null -eq $graph.resolve.nodes) { throw "Missing Cargo resolution graph" }
$ids = @{}
foreach ($node in $graph.resolve.nodes) { $ids[$node.id] = $true }
$resolvedPackages = @($graph.packages | Where-Object { $ids.ContainsKey($_.id) -and $_.id -ne $graph.resolve.root } | Sort-Object name, version, source)
$dependencies = @(
    $resolvedPackages | ForEach-Object {
            [ordered]@{
                name = $_.name
                version = $_.version
                source_kind = if ($_.source -like "registry+*") { "registry" } elseif ($_.source -like "git+*") { "git" } elseif ($null -eq $_.source) { "local" } else { "other" }
                declared_license = $_.license
                has_declared_license_file = -not [string]::IsNullOrWhiteSpace($_.license_file)
                repository = $_.repository
            }
        }
)
if ($dependencies.Count -eq 0) { throw "Empty dependency inventory" }
$missing = @($dependencies | Where-Object { [string]::IsNullOrWhiteSpace($_.declared_license) }).Count
$lockHash = (Get-FileHash -LiteralPath "Cargo.lock" -Algorithm SHA256).Hash.ToLowerInvariant()

$dist = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
$base = "PacksmithStudio-$version-windows-$arch"
$stage = Join-Path $dist (".package-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $payload = Join-Path $stage "payload"
    New-Item -ItemType Directory -Path $payload | Out-Null
    $copy = Join-Path $payload "PacksmithStudio.exe"
    Copy-Item -LiteralPath $exe.FullName -Destination $copy
    $authenticode = Get-PacksmithSignature -Path $copy
    Assert-PacksmithSignature -Signature $authenticode
    Copy-Item -LiteralPath "Cargo.lock" -Destination (Join-Path $payload "Cargo.lock")
    $notices = New-DependencyNotices -Packages $resolvedPackages -Payload $payload
    Test-DependencyNotices -Payload $payload
    $inventory = [ordered]@{
        schema_version = 1
        scope = "cargo_resolved_target_graph_including_build_and_dev_dependencies_not_runtime_sbom"
        target = $target
        cargo_lock_sha256 = $lockHash
        dependency_count = $dependencies.Count
        missing_declared_license_count = $missing
        dependencies = $dependencies
        license_review = "collected_notice_candidates_pending_manual_review"
    }
    $inventoryPath = Join-Path $payload "dependency-inventory.json"
    $inventory | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $inventoryPath -Encoding UTF8
    $manifest = [ordered]@{
        schema_version = 1
        product = "Packsmith Studio"
        version = $version
        platform = "windows"
        architecture = $arch
        channel = "source-preview"
        signature = "windows_authenticode_observed_not_release_approval"
        authenticode = $authenticode
        dependency_inventory = [ordered]@{
            name = "dependency-inventory.json"
            sha256 = (Get-FileHash -LiteralPath $inventoryPath -Algorithm SHA256).Hash.ToLowerInvariant()
            cargo_lock_sha256 = $lockHash
            count = $dependencies.Count
            missing_declared_license_count = $missing
        }
        third_party_notices = [ordered]@{
            index = "third-party-index.json"
            index_sha256 = (Get-FileHash -LiteralPath (Join-Path $payload "third-party-index.json") -Algorithm SHA256).Hash.ToLowerInvariant()
            summary = "THIRD-PARTY-NOTICES.txt"
            summary_sha256 = (Get-FileHash -LiteralPath (Join-Path $payload "THIRD-PARTY-NOTICES.txt") -Algorithm SHA256).Hash.ToLowerInvariant()
            file_count = $notices.notice_file_count
            packages_without_collected_text = $notices.packages_without_collected_text
            packages_with_collection_warnings = $notices.packages_with_collection_warnings
            review = "pending_manual_review"
        }
        executable = [ordered]@{
            name = "PacksmithStudio.exe"
            bytes = (Get-Item -LiteralPath $copy).Length
            sha256 = (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
    $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $payload "manifest.json") -Encoding UTF8
    @"
Packsmith Studio $version - Windows $arch (source preview)
Extract this ZIP before launching PacksmithStudio.exe.
Requires a compatible Windows system and OpenGL graphics driver.
Minecraft Java Edition assets are prepared separately inside the editor.
This is a source preview, not a verified public release. See manifest.json for observed Authenticode status.
Cargo.lock and dependency-inventory.json record the resolved dependency graph and declared licenses.
THIRD-PARTY-NOTICES.txt and third-party-index.json describe collected upstream license and notice files under third-party/.
Collection is heuristic; missing text and warnings require manual review. No legal clearance or Packsmith license grant is implied.
See the repository README and docs/ROADMAP.md for verification status.
"@ | Set-Content -LiteralPath (Join-Path $payload "README.txt") -Encoding UTF8
    $zip = Join-Path $stage "$base.zip"
    Compress-Archive -Path (Join-Path $payload "*") -DestinationPath $zip
    # Verify archive entries and actual extracted executable bytes before copying.
    $check = Join-Path $stage "check"
    Expand-Archive -LiteralPath $zip -DestinationPath $check
    $extracted = Join-Path $check "PacksmithStudio.exe"
    if ((Get-FileHash -LiteralPath $extracted -Algorithm SHA256).Hash.ToLowerInvariant() -ne $manifest.executable.sha256) {
        throw "ZIP executable readback mismatch"
    }
    foreach ($name in @("manifest.json", "README.txt", "Cargo.lock", "dependency-inventory.json", "third-party-index.json", "THIRD-PARTY-NOTICES.txt")) {
        if ((Get-FileHash -LiteralPath (Join-Path $payload $name)).Hash -ne (Get-FileHash -LiteralPath (Join-Path $check $name)).Hash) {
            throw "ZIP metadata readback mismatch: $name"
        }
    }
    Test-DependencyNotices -Payload $check
    if ($notices.package_count -ne $dependencies.Count) { throw "Notice inventory dependency count mismatch" }
    Write-Host "Collected $($notices.notice_file_count) notice files; $($notices.packages_without_collected_text) packages without text; $($notices.packages_with_collection_warnings) packages with collection warnings"
    $verifiedInventory = Get-Content -LiteralPath (Join-Path $check "dependency-inventory.json") -Raw | ConvertFrom-Json
    if ($verifiedInventory.dependency_count -ne $dependencies.Count -or @($verifiedInventory.dependencies).Count -ne $dependencies.Count) {
        throw "Inventory count mismatch"
    }
    if ((Get-FileHash -LiteralPath (Join-Path $check "Cargo.lock") -Algorithm SHA256).Hash.ToLowerInvariant() -ne $lockHash) {
        throw "Lockfile readback mismatch"
    }
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    $checksum = Join-Path $stage "$base.zip.sha256"
    "$hash  $base.zip" | Set-Content -LiteralPath $checksum -Encoding ASCII
    # Same-version local builds intentionally replace previous preview artifacts.
    Copy-Item -LiteralPath $copy -Destination (Join-Path $dist "PacksmithStudio.exe") -Force
    Copy-Item -LiteralPath $zip -Destination (Join-Path $dist "$base.zip") -Force
    Copy-Item -LiteralPath $checksum -Destination (Join-Path $dist "$base.zip.sha256") -Force
    Write-Host "Packaged $base.zip and SHA-256 checksum"
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
