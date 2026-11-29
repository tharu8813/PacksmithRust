$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "dependency_notices.ps1")
$root = Join-Path ([IO.Path]::GetTempPath()) ("packsmith-notice-test-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $root)
try {
    $a = Join-Path $root "a"
    $b = Join-Path $root "b"
    $payload = Join-Path $root "payload"
    foreach ($p in @($a,$b,$payload,(Join-Path $a "native"))) { [void](New-Item -ItemType Directory -Path $p) }
    [IO.File]::WriteAllBytes((Join-Path $a "LICENSE-MIT"),[byte[]]@(0x41,0x0d,0x0a,0x42))
    [IO.File]::WriteAllBytes((Join-Path $a "custom.txt"),[byte[]]@(0x43,0x44))
    [IO.File]::WriteAllBytes((Join-Path $a "native/COPYING"),[byte[]]@(0x45))
    [IO.File]::WriteAllBytes((Join-Path $a "private.txt"),[byte[]]@(0x46))
    [IO.File]::WriteAllBytes((Join-Path $root "outside.txt"),[byte[]]@(0x47))
    $packages = @(
        [pscustomobject]@{name="a";version="1.0.0";manifest_path=(Join-Path $a "Cargo.toml");license="MIT";license_file="custom.txt"},
        [pscustomobject]@{name="b";version="1.0.0";manifest_path=(Join-Path $b "Cargo.toml");license=$null;license_file="../outside.txt"}
    )
    $index = New-DependencyNotices -Packages $packages -Payload $payload
    if ($index.package_count -ne 2 -or $index.notice_file_count -ne 3 -or $index.notice_bytes -ne 7 -or $index.packages_without_collected_text -ne 1 -or $index.packages_with_collection_warnings -ne 1) { throw "Unexpected collection totals" }
    $names = @($index.packages[0].files | ForEach-Object { $_.original_path })
    if ($names -notcontains "LICENSE-MIT" -or $names -notcontains "native/COPYING" -or $names -notcontains "custom.txt") { throw "Notice discovery mismatch" }
    Test-DependencyNotices -Payload $payload
    $entry = $index.packages[0].files[0]
    $path = Join-Path $payload $entry.path
    $raw = [IO.File]::ReadAllBytes($path)
    $raw[0] = $raw[0] -bxor 1
    [IO.File]::WriteAllBytes($path,$raw)
    $failed = $false
    try { Test-DependencyNotices -Payload $payload } catch { $failed = $true }
    if (-not $failed) { throw "Tampered notice was accepted" }
    Write-Host "Dependency notice fixture checks passed"
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
