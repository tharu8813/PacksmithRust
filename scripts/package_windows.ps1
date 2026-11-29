param(
    [string]$Executable = "target/release/packsmith-studio.exe",
    [string]$OutputDirectory = "dist"
)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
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

$dist = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
$base = "PacksmithStudio-$version-windows-$arch"
$stage = Join-Path $dist (".package-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $payload = Join-Path $stage "payload"
    New-Item -ItemType Directory -Path $payload | Out-Null
    $copy = Join-Path $payload "PacksmithStudio.exe"
    Copy-Item -LiteralPath $exe.FullName -Destination $copy
    $manifest = [ordered]@{
        schema_version = 1
        product = "Packsmith Studio"
        version = $version
        platform = "windows"
        architecture = $arch
        channel = "source-preview"
        signature = "not_verified_by_packager"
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
This preview is not a signed installer or a verified public release.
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
    foreach ($name in @("manifest.json", "README.txt")) {
        if ((Get-FileHash -LiteralPath (Join-Path $payload $name)).Hash -ne (Get-FileHash -LiteralPath (Join-Path $check $name)).Hash) {
            throw "ZIP metadata readback mismatch: $name"
        }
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
