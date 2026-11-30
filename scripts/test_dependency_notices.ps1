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
    # Font license names and a hash-checked upstream supplement.
    $c = Join-Path $root "c"; $d = Join-Path $root "d"; $sup = Join-Path $root "sup"; $payload2 = Join-Path $root "payload2"
    foreach ($p in @($c,$d,$sup,$payload2,(Join-Path $c "fonts"),(Join-Path $sup "owner__repo__0123456789ab"))) { [void](New-Item -ItemType Directory -Path $p) }
    [IO.File]::WriteAllBytes((Join-Path $c "fonts/OFL.txt"),[byte[]]@(0x48))
    [IO.File]::WriteAllBytes((Join-Path $c "fonts/emoji-mit-license.txt"),[byte[]]@(0x49))
    $text = [byte[]]@(0x4d,0x49,0x54)
    [IO.File]::WriteAllBytes((Join-Path $sup "owner__repo__0123456789ab/LICENSE-MIT"),$text)
    $hash = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($text)).Replace("-","").ToLowerInvariant()
    $manifest = [ordered]@{ schema_version = 1; sources = @([ordered]@{ repository = "https://github.com/owner/repo"; commit = ("0123456789ab" + ("0" * 28)); files = @([ordered]@{ upstream_path = "LICENSE-MIT"; path = "owner__repo__0123456789ab/LICENSE-MIT"; bytes = 3; sha256 = $hash }); packages = @([ordered]@{ name = "d"; version = "2.0.0" }) }) }
    $manifest | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $sup "sources.json") -Encoding UTF8
    $packages2 = @(
        [pscustomobject]@{name="c";version="1.0.0";manifest_path=(Join-Path $c "Cargo.toml");license="OFL-1.1";license_file=$null},
        [pscustomobject]@{name="d";version="2.0.0";manifest_path=(Join-Path $d "Cargo.toml");license="MIT";license_file=$null}
    )
    $index2 = New-DependencyNotices -Packages $packages2 -Payload $payload2 -Supplement $sup
    if ($index2.notice_file_count -ne 3 -or $index2.packages_without_collected_text -ne 0 -or $index2.packages_with_collection_warnings -ne 0) { throw "Unexpected font/supplement totals" }
    $cNames = @($index2.packages[0].files | ForEach-Object { $_.original_path })
    if ($cNames -notcontains "fonts/OFL.txt" -or $cNames -notcontains "fonts/emoji-mit-license.txt") { throw "Font license discovery mismatch" }
    if ($index2.packages[1].files[0].original_path -ne ("upstream:https://github.com/owner/repo@0123456789ab" + ("0" * 28) + "/LICENSE-MIT") -or @($index2.packages[1].upstream_supplement).Count -ne 1) { throw "Supplement mapping mismatch" }
    Test-DependencyNotices -Payload $payload2
    [IO.File]::WriteAllBytes((Join-Path $sup "owner__repo__0123456789ab/LICENSE-MIT"),[byte[]]@(0x58,0x49,0x54))
    $failed = $false
    try { [void](New-DependencyNotices -Packages $packages2 -Payload (Join-Path $root "payload3") -Supplement $sup) } catch { $failed = $true }
    if (-not $failed) { throw "Tampered supplement was accepted" }
    Write-Host "Dependency notice fixture checks passed"
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
