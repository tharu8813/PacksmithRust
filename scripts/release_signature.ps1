# Shared Authenticode inspection and policy. A hash is not publisher trust.
function Get-PacksmithSignature {
    param([Parameter(Mandatory)][string]$Path)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Not a regular executable" }
    $sig = Get-AuthenticodeSignature -LiteralPath $item.FullName -ErrorAction Stop
    [ordered]@{
        status = $sig.Status.ToString()
        signer_thumbprint = if ($sig.SignerCertificate) { $sig.SignerCertificate.Thumbprint.ToUpperInvariant() } else { $null }
        timestamp_present = ($null -ne $sig.TimeStamperCertificate)
    }
}
function Assert-PacksmithSignature {
    param([Parameter(Mandatory)]$Signature, [switch]$RequireSigned, [string]$ExpectedThumbprint = "")
    if ($RequireSigned) {
        if ($ExpectedThumbprint -notmatch '^[0-9A-Fa-f]{40}$') { throw "A trusted signer certificate thumbprint must be supplied explicitly" }
        if ($Signature.status -ne "Valid" -or $Signature.signer_thumbprint -ne $ExpectedThumbprint.ToUpperInvariant() -or -not $Signature.timestamp_present) {
            throw "Required valid, timestamped Authenticode signature from the expected signer is missing"
        }
    } elseif ($Signature.status -notin @("Valid","NotSigned")) {
        throw "Invalid or unverifiable Authenticode signature: $($Signature.status)"
    }
}
function Test-PacksmithSidecar {
    param([Parameter(Mandatory)][string]$Path)
    $item = Get-Item -LiteralPath $Path -Force
    $side = Get-Item -LiteralPath "$Path.sha256" -Force
    if ($item.PSIsContainer -or $side.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or ($side.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $side.Length -gt 1024) { throw "Invalid release artifact or sidecar" }
    $line = (Get-Content -LiteralPath $side.FullName -Raw).Trim()
    $fields = $line -split '\s+'
    if ($fields.Count -ne 2 -or $fields[0] -notmatch '^[0-9A-Fa-f]{64}$' -or $fields[1] -cne $item.Name) { throw "Malformed checksum sidecar: $($item.Name)" }
    $actual = (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $fields[0]) { throw "Release artifact checksum mismatch: $($item.Name)" }
    return $actual
}

# Verify fixed payload filenames, declared hashes and the executable length.
# Never follow a path supplied by the manifest. Both installer build and final
# verification use this same gate; this is integrity, not publisher trust.
function Test-PacksmithPayloadHashes {
    param([Parameter(Mandatory)][string]$Payload, [Parameter(Mandatory)]$Manifest)
    if ($Manifest.executable.name -cne "PacksmithStudio.exe" -or
        $Manifest.dependency_inventory.name -cne "dependency-inventory.json" -or
        $Manifest.third_party_notices.index -cne "third-party-index.json" -or
        $Manifest.third_party_notices.summary -cne "THIRD-PARTY-NOTICES.txt") {
        throw "Unexpected payload manifest filenames"
    }
    foreach ($pair in @(
        @{Name="PacksmithStudio.exe";Hash=$Manifest.executable.sha256},
        @{Name="Cargo.lock";Hash=$Manifest.dependency_inventory.cargo_lock_sha256},
        @{Name="dependency-inventory.json";Hash=$Manifest.dependency_inventory.sha256},
        @{Name="third-party-index.json";Hash=$Manifest.third_party_notices.index_sha256},
        @{Name="THIRD-PARTY-NOTICES.txt";Hash=$Manifest.third_party_notices.summary_sha256}
    )) {
        $item = Get-Item -LiteralPath (Join-Path $Payload $pair.Name) -Force -ErrorAction Stop
        if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            $pair.Hash -notmatch '^[0-9A-Fa-f]{64}$' -or
            (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash -ne $pair.Hash) {
            throw "Payload metadata/hash mismatch: $($pair.Name)"
        }
        if ($pair.Name -ceq "PacksmithStudio.exe" -and ($item.Length -le 0 -or $item.Length -ne $Manifest.executable.bytes)) {
            throw "Payload executable size mismatch"
        }
    }
}

# A report describes only a successful current verification attempt.
# Reject links/directories rather than deleting through an unexpected path.
function Clear-PacksmithVerificationReport {
    param([Parameter(Mandatory)][string]$Path)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($null -ne $item) {
        if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Invalid verification report path" }
        Remove-Item -LiteralPath $item.FullName -Force -ErrorAction Stop
    }
}
function Write-PacksmithVerificationReport {
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)]$Report)
    $parent = [IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($Path))
    $tmp = Join-Path $parent (".verification-" + [Guid]::NewGuid().ToString("N") + ".tmp")
    try {
        $Report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $tmp -Encoding UTF8 -ErrorAction Stop
        # Same-directory move, without replacing an independently created report.
        [IO.File]::Move($tmp,[IO.Path]::GetFullPath($Path))
    } finally {
        if (Test-Path -LiteralPath $tmp -PathType Leaf) { Remove-Item -LiteralPath $tmp -Force }
    }
}

# The hashes bind bytes to a manifest, not the consistency of those documents.
# Validate the generated inventories against each other and the current lockfile.
function Test-PacksmithPayloadInventory {
    param(
        [Parameter(Mandatory)][string]$Payload,
        [Parameter(Mandatory)]$Manifest,
        [Parameter(Mandatory)][string]$ExpectedTarget,
        [Parameter(Mandatory)][string]$ExpectedLockHash
    )
    $inventory = Get-Content -LiteralPath (Join-Path $Payload "dependency-inventory.json") -Raw | ConvertFrom-Json
    $notices = Get-Content -LiteralPath (Join-Path $Payload "third-party-index.json") -Raw | ConvertFrom-Json
    if ($inventory.schema_version -ne 1 -or $notices.schema_version -ne 1 -or
        $inventory.target -cne $ExpectedTarget -or
        $ExpectedLockHash -notmatch '^[0-9A-Fa-f]{64}$' -or
        $inventory.cargo_lock_sha256 -ne $ExpectedLockHash -or
        $Manifest.dependency_inventory.cargo_lock_sha256 -ne $ExpectedLockHash) {
        throw "Payload dependency schema, target or current lockfile mismatch"
    }
    $dependencies = @($inventory.dependencies)
    $packages = @($notices.packages)
    if ($dependencies.Count -eq 0 -or $dependencies.Count -ne $packages.Count -or
        $dependencies.Count -ne $inventory.dependency_count -or
        $dependencies.Count -ne $notices.package_count -or
        $dependencies.Count -ne $Manifest.dependency_inventory.count) {
        throw "Payload dependency/notice package count mismatch"
    }
    $missing = 0
    $noText = 0
    $warnings = 0
    $noticeFiles = 0L
    for ($i = 0; $i -lt $dependencies.Count; $i++) {
        $dep = $dependencies[$i]
        $row = $packages[$i]
        # Generated from the same sorted Cargo graph. Compare in order to
        # retain multiplicity even for equal name/version from different sources.
        if ([string]::IsNullOrWhiteSpace($dep.name) -or [string]::IsNullOrWhiteSpace($dep.version) -or
            $dep.name -cne $row.package -or $dep.version -cne $row.version -or
            $dep.declared_license -cne $row.declared_license) {
            throw "Payload dependency/notice row mismatch at index $i"
        }
        if ([string]::IsNullOrWhiteSpace($dep.declared_license)) { $missing++ }
        if ($null -eq $row.files -or $null -eq $row.review_notes) { throw "Missing notice lists at index $i" }
        $fileCount = @($row.files).Count
        $noticeFiles += $fileCount
        if ($fileCount -eq 0) { $noText++ }
        if (@($row.review_notes).Count -gt 0) { $warnings++ }
    }
    if ($missing -ne $inventory.missing_declared_license_count -or
        $missing -ne $Manifest.dependency_inventory.missing_declared_license_count -or
        $noticeFiles -ne $notices.notice_file_count -or
        $noticeFiles -ne $Manifest.third_party_notices.file_count -or
        $noText -ne $notices.packages_without_collected_text -or
        $noText -ne $Manifest.third_party_notices.packages_without_collected_text -or
        $warnings -ne $notices.packages_with_collection_warnings -or
        $warnings -ne $Manifest.third_party_notices.packages_with_collection_warnings) {
        throw "Payload inventory summary counts mismatch"
    }
    [ordered]@{
        target = $ExpectedTarget
        cargo_lock_sha256 = $ExpectedLockHash.ToLowerInvariant()
        dependency_count = $dependencies.Count
        missing_declared_license_count = $missing
        notice_file_count = $noticeFiles
        packages_without_collected_text = $noText
        packages_with_collection_warnings = $warnings
    }
}

# Only the known, locally generated portable package layout is accepted.
# Inspect every entry before creating output files, then extract from the
# same open archive using fixed validated paths and actual byte limits.
function Get-PacksmithArchiveLayout {
    param([Parameter(Mandatory)][IO.Compression.ZipArchive]$Archive)
    $required = @("PacksmithStudio.exe","manifest.json","README.txt","Cargo.lock","dependency-inventory.json","third-party-index.json","THIRD-PARTY-NOTICES.txt")
    $seen = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $files = [System.Collections.Generic.List[object]]::new()
    $total = 0L
    $noticeBytes = 0L
    $noticeCount = 0
    if ($Archive.Entries.Count -gt 8200) { throw "Portable archive entry limit" }
    foreach ($entry in $Archive.Entries) {
        # Windows tools can use either separator; normalize before checking
        # the exact allowlist and case-insensitive uniqueness.
        $name = $entry.FullName.Replace('\','/')
        if (-not $seen.Add($name)) { throw "Duplicate portable archive path: $name" }
        $unixType = ($entry.ExternalAttributes -shr 16) -band 0xF000
        $dos = $entry.ExternalAttributes -band 0xFFFF
        if ($dos -band 0x400) { throw "Linked portable archive entry: $name" }
        if ($name -ceq "third-party/") {
            if ($entry.Length -ne 0 -or $unixType -notin @(0,0x4000)) { throw "Invalid notice directory entry" }
            continue
        }
        if ($unixType -notin @(0,0x8000) -or ($dos -band 0x10)) { throw "Non-regular portable archive entry: $name" }
        $notice = $name -cmatch '\Athird-party/[0-9]{4}-[0-9]{3}\.txt\z'
        if (-not ($required -ccontains $name) -and -not $notice) { throw "Unexpected portable archive path: $name" }
        $limit = if ($name -ceq "PacksmithStudio.exe") { 256MB } elseif ($notice) { 1MB } else { 32MB }
        if ($entry.Length -le 0 -or $entry.Length -gt $limit) { throw "Portable archive file size limit: $name" }
        $total += $entry.Length
        if ($total -gt 512MB) { throw "Portable archive total size limit" }
        if ($notice) {
            $noticeCount++
            $noticeBytes += $entry.Length
            if ($noticeCount -gt 8192 -or $noticeBytes -gt 64MB) { throw "Portable notice archive limit" }
        }
        $files.Add(@{name=$name;entry=$entry;length=$entry.Length})
    }
    foreach ($name in $required) {
        if (-not $seen.Contains($name)) { throw "Missing portable archive entry: $name" }
    }
    [ordered]@{files=$files;file_count=$files.Count;uncompressed_bytes=$total;notice_file_count=$noticeCount}
}
function Expand-PacksmithArchive {
    param([Parameter(Mandatory)][string]$Path,[Parameter(Mandatory)][string]$Destination)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.Length -le 0 -or $item.Length -gt 512MB) { throw "Invalid portable archive file" }
    $stream = [IO.File]::Open($item.FullName,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
    try {
        $archive = [IO.Compression.ZipArchive]::new($stream,[IO.Compression.ZipArchiveMode]::Read,$true)
        try {
            $layout = Get-PacksmithArchiveLayout -Archive $archive
            $dest = [IO.Path]::GetFullPath($Destination)
            $existing = Get-Item -LiteralPath $dest -Force -ErrorAction SilentlyContinue
            if ($null -ne $existing) {
                if (-not $existing.PSIsContainer -or ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint) -or @(Get-ChildItem -LiteralPath $dest -Force).Count -ne 0) { throw "Archive destination must be an empty regular directory" }
            } else {
                [void][IO.Directory]::CreateDirectory($dest)
            }
            [void][IO.Directory]::CreateDirectory((Join-Path $dest "third-party"))
            $buffer = [byte[]]::new(65536)
            foreach ($file in $layout.files) {
                $outputPath = Join-Path $dest $file.name
                $inputStream = $file.entry.Open()
                try {
                    $outputStream = [IO.File]::Open($outputPath,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
                    try {
                        $remaining = [long]$file.length
                        while ($remaining -gt 0) {
                            $n = $inputStream.Read($buffer,0,[int][Math]::Min([long]$buffer.Length,$remaining))
                            if ($n -le 0) { throw "Truncated portable archive entry: $($file.name)" }
                            $outputStream.Write($buffer,0,$n)
                            $remaining -= $n
                        }
                        if ($inputStream.ReadByte() -ne -1) { throw "Portable archive entry exceeds declared size: $($file.name)" }
                    } finally { $outputStream.Dispose() }
                } finally { $inputStream.Dispose() }
            }
            [ordered]@{file_count=$layout.file_count;uncompressed_bytes=$layout.uncompressed_bytes;notice_file_count=$layout.notice_file_count}
        } finally { $archive.Dispose() }
    } finally { $stream.Dispose() }
}
