$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "release_signature.ps1")
function Assert-Rejected([scriptblock]$Action) {
    $rejected = $false
    try { & $Action } catch { $rejected = $true }
    if (-not $rejected) { throw "Expected signature/checksum policy rejection" }
}
$pin = "A" * 40
$unsigned = @{status="NotSigned";signer_thumbprint=$null;timestamp_present=$false}
$valid = @{status="Valid";signer_thumbprint=$pin;timestamp_present=$true}
Assert-PacksmithSignature -Signature $unsigned
Assert-PacksmithSignature -Signature $valid -RequireSigned -ExpectedThumbprint $pin
Assert-Rejected { Assert-PacksmithSignature -Signature $unsigned -RequireSigned -ExpectedThumbprint $pin }
Assert-Rejected { Assert-PacksmithSignature -Signature $valid -RequireSigned }
Assert-Rejected { Assert-PacksmithSignature -Signature $valid -RequireSigned -ExpectedThumbprint ("B"*40) }
Assert-Rejected { Assert-PacksmithSignature -Signature @{status="Valid";signer_thumbprint=$pin;timestamp_present=$false} -RequireSigned -ExpectedThumbprint $pin }
Assert-Rejected { Assert-PacksmithSignature -Signature @{status="HashMismatch"} }
Assert-Rejected { Assert-PacksmithSignature -Signature @{status="NotTrusted"} }
$root = Join-Path ([IO.Path]::GetTempPath()) ("packsmith-signature-test-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $root)
try {
    $path = Join-Path $root "asset.zip"
    [IO.File]::WriteAllText($path,"abc")
    $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  asset.zip" | Set-Content -LiteralPath "$path.sha256" -Encoding ASCII
    if ((Test-PacksmithSidecar -Path $path) -ne $hash) { throw "Valid sidecar rejected" }
    "$hash  wrong.zip" | Set-Content -LiteralPath "$path.sha256" -Encoding ASCII
    Assert-Rejected { Test-PacksmithSidecar -Path $path }
    "$hash  asset.zip" | Set-Content -LiteralPath "$path.sha256" -Encoding ASCII
    [IO.File]::WriteAllText($path,"abd")
    Assert-Rejected { Test-PacksmithSidecar -Path $path }
    # Exercise exactly the same payload gate used before installer compilation.
    $payload = Join-Path $root "payload"
    [void](New-Item -ItemType Directory -Path $payload)
    $hashes = @{}
    foreach ($name in @("PacksmithStudio.exe","Cargo.lock","dependency-inventory.json","third-party-index.json","THIRD-PARTY-NOTICES.txt")) {
        $file = Join-Path $payload $name
        [IO.File]::WriteAllText($file,"fixture-$name")
        $hashes[$name] = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $manifest = @{
        executable = @{name="PacksmithStudio.exe";sha256=$hashes["PacksmithStudio.exe"];bytes=(Get-Item -LiteralPath (Join-Path $payload "PacksmithStudio.exe")).Length}
        dependency_inventory = @{name="dependency-inventory.json";sha256=$hashes["dependency-inventory.json"];cargo_lock_sha256=$hashes["Cargo.lock"]}
        third_party_notices = @{index="third-party-index.json";index_sha256=$hashes["third-party-index.json"];summary="THIRD-PARTY-NOTICES.txt";summary_sha256=$hashes["THIRD-PARTY-NOTICES.txt"]}
    }
    Test-PacksmithPayloadHashes -Payload $payload -Manifest $manifest
    foreach ($name in $hashes.Keys) {
        $file = Join-Path $payload $name
        $original = [IO.File]::ReadAllBytes($file)
        [IO.File]::WriteAllText($file,"tampered")
        Assert-Rejected { Test-PacksmithPayloadHashes -Payload $payload -Manifest $manifest }
        [IO.File]::WriteAllBytes($file,$original)
    }
    $manifest.executable.bytes++
    Assert-Rejected { Test-PacksmithPayloadHashes -Payload $payload -Manifest $manifest }
    $manifest.executable.bytes--
    $manifest.dependency_inventory.name = "../outside.json"
    Assert-Rejected { Test-PacksmithPayloadHashes -Payload $payload -Manifest $manifest }
    $manifest.dependency_inventory.name = "dependency-inventory.json"
    Test-PacksmithPayloadHashes -Payload $payload -Manifest $manifest

    # Generated metadata can be internally inconsistent even if its hashes
    # have been recomputed. Use a pair of inventory rows including missing text.
    $lockHash = $hashes["Cargo.lock"]
    $target = "x86_64-pc-windows-msvc"
    $inventory = @{
        schema_version=1; target=$target; cargo_lock_sha256=$lockHash; dependency_count=2; missing_declared_license_count=1
        dependencies=@(@{name="a";version="1.0.0";declared_license="MIT"},@{name="b";version="2.0.0";declared_license=$null})
    }
    $noticeIndex = @{
        schema_version=1; package_count=2; notice_file_count=1; packages_without_collected_text=1; packages_with_collection_warnings=1
        packages=@(
            @{package="a";version="1.0.0";declared_license="MIT";files=@(@{path="third-party/0001-001.txt"});review_notes=@()},
            @{package="b";version="2.0.0";declared_license=$null;files=@();review_notes=@("manual review")}
        )
    }
    $manifest.dependency_inventory.count=2
    $manifest.dependency_inventory.missing_declared_license_count=1
    $manifest.third_party_notices.file_count=1
    $manifest.third_party_notices.packages_without_collected_text=1
    $manifest.third_party_notices.packages_with_collection_warnings=1
    function Write-InventoryFixture {
        $inventory | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $payload "dependency-inventory.json") -Encoding UTF8
        $noticeIndex | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $payload "third-party-index.json") -Encoding UTF8
        $manifest.dependency_inventory.sha256=(Get-FileHash -LiteralPath (Join-Path $payload "dependency-inventory.json") -Algorithm SHA256).Hash.ToLowerInvariant()
        $manifest.third_party_notices.index_sha256=(Get-FileHash -LiteralPath (Join-Path $payload "third-party-index.json") -Algorithm SHA256).Hash.ToLowerInvariant()
        Test-PacksmithPayloadHashes -Payload $payload -Manifest $manifest
    }
    Write-InventoryFixture
    $evidence=Test-PacksmithPayloadInventory -Payload $payload -Manifest $manifest -ExpectedTarget $target -ExpectedLockHash $lockHash
    if ($evidence.dependency_count -ne 2 -or $evidence.packages_without_collected_text -ne 1) { throw "Inventory evidence mismatch" }
    Assert-Rejected { Test-PacksmithPayloadInventory -Payload $payload -Manifest $manifest -ExpectedTarget "i686-pc-windows-msvc" -ExpectedLockHash $lockHash }
    Assert-Rejected { Test-PacksmithPayloadInventory -Payload $payload -Manifest $manifest -ExpectedTarget $target -ExpectedLockHash ("0"*64) }
    $noticeIndex.packages[0].version="9.0.0"
    Write-InventoryFixture
    Assert-Rejected { Test-PacksmithPayloadInventory -Payload $payload -Manifest $manifest -ExpectedTarget $target -ExpectedLockHash $lockHash }
    $noticeIndex.packages[0].version="1.0.0"
    $noticeIndex.packages[0].declared_license="Apache-2.0"
    Write-InventoryFixture
    Assert-Rejected { Test-PacksmithPayloadInventory -Payload $payload -Manifest $manifest -ExpectedTarget $target -ExpectedLockHash $lockHash }
    $noticeIndex.packages[0].declared_license="MIT"
    $noticeIndex.packages_without_collected_text=0
    Write-InventoryFixture
    Assert-Rejected { Test-PacksmithPayloadInventory -Payload $payload -Manifest $manifest -ExpectedTarget $target -ExpectedLockHash $lockHash }
    $noticeIndex.packages_without_collected_text=1
    Write-InventoryFixture
    $manifest.dependency_inventory.count=3
    Assert-Rejected { Test-PacksmithPayloadInventory -Payload $payload -Manifest $manifest -ExpectedTarget $target -ExpectedLockHash $lockHash }
    $manifest.dependency_inventory.count=2
    [void](Test-PacksmithPayloadInventory -Payload $payload -Manifest $manifest -ExpectedTarget $target -ExpectedLockHash $lockHash)

    # Real ZIP fixtures exercise the production layout and bounded extraction.
    function New-ArchiveFixture([string]$Zip,[string[]]$ExtraNames=@(),[string]$Omit="",[switch]$OversizedNotice,[switch]$LinkedNotice) {
        $z=[IO.Compression.ZipFile]::Open($Zip,[IO.Compression.ZipArchiveMode]::Create)
        try {
            $names=@("PacksmithStudio.exe","manifest.json","README.txt","Cargo.lock","dependency-inventory.json","third-party-index.json","THIRD-PARTY-NOTICES.txt","third-party/0001-001.txt")+@($ExtraNames)
            foreach ($name in $names) {
                if ($name -ceq $Omit) { continue }
                $entry=$z.CreateEntry($name)
                if ($LinkedNotice -and $name -ceq "third-party/0001-001.txt") { $entry.ExternalAttributes=([int]0xA000 -shl 16) }
                $bytes=if ($OversizedNotice -and $name -ceq "third-party/0001-001.txt") { [byte[]]::new(1048577) } else { [Text.Encoding]::UTF8.GetBytes("fixture-$name") }
                $s=$entry.Open()
                try { $s.Write($bytes,0,$bytes.Length) } finally { $s.Dispose() }
            }
        } finally { $z.Dispose() }
    }
    $validZip=Join-Path $root "valid-layout.zip"
    $validDest=Join-Path $root "valid-layout"
    New-ArchiveFixture -Zip $validZip
    $layout=Expand-PacksmithArchive -Path $validZip -Destination $validDest
    if ($layout.file_count -ne 8 -or $layout.notice_file_count -ne 1 -or [IO.File]::ReadAllText((Join-Path $validDest "third-party/0001-001.txt")) -ne "fixture-third-party/0001-001.txt") { throw "Archive readback mismatch" }
    Assert-Rejected { Expand-PacksmithArchive -Path $validZip -Destination $validDest }
    $cases=@(
        @{extra=@("../escape.txt")},@{extra=@("third-party/../escape.txt")},@{extra=@("C:/escape.txt")},
        @{extra=@("third-party\..\escape.txt")},@{extra=@("README.txt")},@{extra=@("readme.txt")},
        @{extra=@("third-party\0001-001.txt")},@{extra=@("unexpected.dll")},@{extra=@("third-party/0001-002.txt:stream")},
        @{omit="manifest.json"},@{oversized=$true},@{linked=$true}
    )
    for ($i=0;$i -lt $cases.Count;$i++) {
        $case=$cases[$i]
        $badZip=Join-Path $root "bad-layout-$i.zip"
        $badDest=Join-Path $root "bad-layout-$i"
        New-ArchiveFixture -Zip $badZip -ExtraNames @($case.extra | Where-Object { $null -ne $_ }) -Omit ([string]$case.omit) -OversizedNotice:([bool]$case.oversized) -LinkedNotice:([bool]$case.linked)
        Assert-Rejected { Expand-PacksmithArchive -Path $badZip -Destination $badDest }
        if (Test-Path -LiteralPath $badDest) { throw "Invalid archive created extraction destination: $i" }
    }
    if (Test-Path -LiteralPath (Join-Path $root "escape.txt")) { throw "Archive escaped staging directory" }

    $reportPath = Join-Path $root "release-verification.json"
    Write-PacksmithVerificationReport -Path $reportPath -Report @{version="old";public_release_approved=$false}
    Assert-Rejected { Write-PacksmithVerificationReport -Path $reportPath -Report @{version="unexpected"} }
    if ((Get-Content -LiteralPath $reportPath -Raw | ConvertFrom-Json).version -ne "old") { throw "Existing report overwritten" }
    Clear-PacksmithVerificationReport -Path $reportPath
    if (Test-Path -LiteralPath $reportPath) { throw "Previous report was not cleared" }
    Clear-PacksmithVerificationReport -Path $reportPath
    Write-PacksmithVerificationReport -Path $reportPath -Report @{version="new";public_release_approved=$false}
    if ((Get-Content -LiteralPath $reportPath -Raw | ConvertFrom-Json).version -ne "new") { throw "Report readback mismatch" }
    Clear-PacksmithVerificationReport -Path $reportPath
    [void](New-Item -ItemType Directory -Path $reportPath)
    Assert-Rejected { Clear-PacksmithVerificationReport -Path $reportPath }
    if (-not (Test-Path -LiteralPath $reportPath -PathType Container)) { throw "Unexpected directory removal" }
    if (@(Get-ChildItem -LiteralPath $root -Filter ".verification-*.tmp" -Force).Count -ne 0) { throw "Leaked report temporary file" }
    Write-Host "Signature, checksum, payload integrity and verification report lifecycle fixtures passed (no real signing certificate)"
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
