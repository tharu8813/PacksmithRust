# Collect original notice bytes from the locally resolved Cargo package sources.
# Conservative discovery, not a legal interpretation of license obligations.
# Repository-maintained upstream license texts for packages whose published
# crate source has none. Every file is checked against sources.json first.
function Get-NoticeSupplement {
    param([string]$Supplement)
    $map = @{}
    if ([string]::IsNullOrWhiteSpace($Supplement)) { return $map }
    $base = [IO.Path]::GetFullPath($Supplement).TrimEnd([char[]]@('\','/'))
    $manifest = Get-Content -LiteralPath (Join-Path $base "sources.json") -Raw | ConvertFrom-Json
    if ($manifest.schema_version -ne 1) { throw "Unsupported notice supplement schema" }
    foreach ($source in $manifest.sources) {
        if ($source.repository -cnotmatch '\Ahttps://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+\z' -or $source.commit -cnotmatch '\A[0-9a-f]{40}\z') { throw "Invalid notice supplement source" }
        foreach ($file in $source.files) {
            if ($file.path -cnotmatch '\A[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+\z') { throw "Invalid notice supplement path: $($file.path)" }
            $full = [IO.Path]::GetFullPath((Join-Path $base $file.path))
            if (-not $full.StartsWith($base + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) { throw "Notice supplement escapes its directory" }
            $item = Get-Item -LiteralPath $full -Force
            if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.Length -ne $file.bytes -or $item.Length -le 0) { throw "Invalid notice supplement file: $($file.path)" }
            if ((Get-FileHash -LiteralPath $full -Algorithm SHA256).Hash.ToLowerInvariant() -ne $file.sha256) { throw "Notice supplement hash mismatch: $($file.path)" }
        }
        foreach ($pkg in $source.packages) {
            $key = "$($pkg.name)@$($pkg.version)"
            if (-not $map.ContainsKey($key)) { $map[$key] = [System.Collections.Generic.List[object]]::new() }
            foreach ($file in $source.files) {
                $map[$key].Add([pscustomobject]@{
                    full = [IO.Path]::GetFullPath((Join-Path $base $file.path))
                    original = "upstream:$($source.repository)@$($source.commit)/$($file.upstream_path)"
                    source = "$($source.repository)@$($source.commit)"
                })
            }
        }
    }
    return $map
}

function New-DependencyNotices {
    param([object[]]$Packages, [string]$Payload, [string]$Supplement)
    $ErrorActionPreference = "Stop"
    $supplements = Get-NoticeSupplement -Supplement $Supplement
    $rootOut = Join-Path $Payload "third-party"
    [void](New-Item -ItemType Directory -Path $rootOut)
    $rows = [System.Collections.Generic.List[object]]::new()
    $totalBytes = 0L
    $totalFiles = 0
    $totalVisited = 0
    $incomplete = 0
    $noText = 0
    $ordinal = 0
    foreach ($pkg in $Packages) {
        $ordinal++
        $files = [System.Collections.Generic.List[object]]::new()
        $notes = [System.Collections.Generic.List[string]]::new()
        $root = Split-Path -Parent $pkg.manifest_path
        $root = [IO.Path]::GetFullPath($root).TrimEnd([char[]]@('\','/'))
        $prefix = $root + [IO.Path]::DirectorySeparatorChar
        $explicit = $null
        $explicitFound = $false
        if (-not [string]::IsNullOrWhiteSpace($pkg.license_file)) {
            try {
                $candidate = if ([IO.Path]::IsPathRooted($pkg.license_file)) { $pkg.license_file } else { Join-Path $root $pkg.license_file }
                $candidate = [IO.Path]::GetFullPath($candidate)
                if ($candidate.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { $explicit = $candidate }
                else { $notes.Add("Declared license file is outside package root; not copied.") }
            } catch { $notes.Add("Declared license file path is invalid.") }
        }
        $queue = [System.Collections.Generic.Stack[string]]::new()
        $visited = 0
        try {
            $rootItem = Get-Item -LiteralPath $root -Force
            if (-not $rootItem.PSIsContainer -or ($rootItem.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                $notes.Add("Package root is not a regular directory.")
            } else { $queue.Push($root) }
        } catch { $notes.Add("Package source directory is unavailable.") }
        $limited = $false
        while ($queue.Count -gt 0 -and -not $limited) {
            $dir = $queue.Pop()
            try { $children = @(Get-ChildItem -LiteralPath $dir -Force | Sort-Object Name) }
            catch { $notes.Add("A package directory could not be enumerated."); continue }
            foreach ($item in $children) {
                $visited++; $totalVisited++
                if ($visited -gt 20000 -or $totalVisited -gt 400000) {
                    $notes.Add("Notice discovery traversal limit reached."); $limited = $true; break
                }
                if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                    if (-not $notes.Contains("Linked package entries skipped.")) { $notes.Add("Linked package entries skipped.") }
                    continue
                }
                if ($item.PSIsContainer) {
                    if ($item.Name -notin @(".git","target")) { $queue.Push($item.FullName) }
                    continue
                }
                $relative = $item.FullName.Substring($prefix.Length).Replace('\','/')
                $isExplicit = ($null -ne $explicit -and [string]::Equals($item.FullName,$explicit,[StringComparison]::OrdinalIgnoreCase))
                $isNotice = $item.Name -match '^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|THIRD[-_ ]?PARTY)([._ -].*|S)?$'
                # Font and asset licenses use names such as OFL.txt, UFL.txt or *-license.txt.
                if (-not $isNotice) { $isNotice = $item.Name -match '^(OFL|UFL)\.txt$' -or $item.Name -match 'licen[cs]e[^/]*\.(txt|md)$' }
                # Include files beneath conventional license directories, except nested source trees named "license".
                $inLicenses = $relative -match '(?i)(^|/)(licenses|licences|third-party-licenses)/'
                if (-not ($isExplicit -or $isNotice -or $inLicenses)) { continue }
                if ($files.Count -ge 128 -or $totalFiles -ge 8192 -or $totalBytes -ge 67108864) {
                    $notes.Add("Notice file/byte collection limit reached."); $limited = $true; break
                }
                if ($item.Length -gt 1048576 -or $item.Length -gt (67108864 - $totalBytes)) {
                    if (-not $notes.Contains("Oversized notice files omitted.")) { $notes.Add("Oversized notice files omitted.") }
                    continue
                }
                # Read at most the inspected length plus one byte; avoid unbounded
                # reads if a local file grows between metadata and collection.
                try {
                    $stream = [IO.File]::OpenRead($item.FullName)
                    try {
                        $length = [int]$item.Length
                        $bytes = New-Object byte[] $length
                        $offset = 0
                        while ($offset -lt $length) {
                            $n = $stream.Read($bytes,$offset,$length-$offset)
                            if ($n -eq 0) { throw "File shortened" }
                            $offset += $n
                        }
                        if ($stream.ReadByte() -ne -1) { throw "File grew" }
                    } finally { $stream.Dispose() }
                } catch {
                    if (-not $notes.Contains("Notice file could not be read consistently.")) { $notes.Add("Notice file could not be read consistently.") }
                    continue
                }
                if ($bytes.Length -eq 0) {
                    if (-not $notes.Contains("Empty notice files omitted.")) { $notes.Add("Empty notice files omitted.") }
                    continue
                }
                # Short generated names avoid path length, collision and ZIP
                # hidden-file issues; original package-relative name is indexed.
                $fileName = "{0:D4}-{1:D3}.txt" -f $ordinal,($files.Count+1)
                $dest = Join-Path $rootOut $fileName
                [IO.File]::WriteAllBytes($dest,$bytes)
                $files.Add([ordered]@{
                    original_path = $relative
                    path = "third-party/$fileName"
                    bytes = $bytes.Length
                    sha256 = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash.ToLowerInvariant()
                })
                $totalFiles++; $totalBytes += $bytes.Length
                if ($isExplicit) { $explicitFound = $true }
            }
        }
        $supplementSources = [System.Collections.Generic.List[string]]::new()
        $key = "$($pkg.name)@$($pkg.version)"
        if ($supplements.ContainsKey($key)) {
            foreach ($extra in $supplements[$key]) {
                $bytes = [IO.File]::ReadAllBytes($extra.full)
                if ($files.Count -ge 128 -or $totalFiles -ge 8192 -or $totalBytes + $bytes.Length -gt 67108864) { throw "Notice supplement exceeds collection limits" }
                $fileName = "{0:D4}-{1:D3}.txt" -f $ordinal,($files.Count+1)
                $dest = Join-Path $rootOut $fileName
                [IO.File]::WriteAllBytes($dest,$bytes)
                $files.Add([ordered]@{
                    original_path = $extra.original
                    path = "third-party/$fileName"
                    bytes = $bytes.Length
                    sha256 = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash.ToLowerInvariant()
                })
                $totalFiles++; $totalBytes += $bytes.Length
                if (-not $supplementSources.Contains($extra.source)) { $supplementSources.Add($extra.source) }
            }
        }
        if ($null -ne $explicit -and -not $explicitFound) { $notes.Add("Declared license file was not collected.") }
        if ($files.Count -eq 0) { $noText++; $notes.Add("No nonempty notice text collected; manual review required.") }
        if ($notes.Count -gt 0) { $incomplete++ }
        $rows.Add([ordered]@{
            package = $pkg.name
            version = $pkg.version
            declared_license = $pkg.license
            files = @($files.ToArray())
            upstream_supplement = @($supplementSources.ToArray())
            review_notes = @($notes.ToArray())
        })
    }
    $index = [ordered]@{
        schema_version = 1
        scope = "heuristic_local_cargo_package_notice_collection_not_legal_clearance"
        package_count = $rows.Count
        notice_file_count = $totalFiles
        notice_bytes = $totalBytes
        packages_without_collected_text = $noText
        packages_with_collection_warnings = $incomplete
        packages = @($rows.ToArray())
    }
    $index | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $Payload "third-party-index.json") -Encoding UTF8
    $summary = [System.Collections.Generic.List[string]]::new()
    $summary.Add("Packsmith Studio - third-party notice inventory")
    $summary.Add("Original upstream notice bytes are stored under third-party/; third-party-index.json maps original paths and hashes.")
    $summary.Add("This is heuristic collection from the resolved target Cargo graph, including possible build/dev dependencies.")
    $summary.Add("It does not determine license obligations, cover all bundled native code, or grant a license to Packsmith Studio.")
    $summary.Add("Packages: $($rows.Count); files: $totalFiles; no text: $noText; collection warnings: $incomplete.")
    $summary.Add("")
    foreach ($row in $rows) {
        $license = if ([string]::IsNullOrWhiteSpace($row.declared_license)) { "(not declared)" } else { $row.declared_license }
        $summary.Add("$($row.package) $($row.version) - $license - $(@($row.files).Count) file(s)")
        foreach ($src in $row.upstream_supplement) { $summary.Add("  Text from upstream: $src") }
        foreach ($note in $row.review_notes) { $summary.Add("  Review: $note") }
    }
    $summary | Set-Content -LiteralPath (Join-Path $Payload "THIRD-PARTY-NOTICES.txt") -Encoding UTF8
    return $index
}

function Test-DependencyNotices {
    param([string]$Payload)
    $ErrorActionPreference = "Stop"
    $index = Get-Content -LiteralPath (Join-Path $Payload "third-party-index.json") -Raw | ConvertFrom-Json
    $seen = @{}
    $bytes = 0L
    if (@($index.packages).Count -ne $index.package_count) { throw "Notice package count mismatch" }
    foreach ($row in $index.packages) {
        foreach ($file in $row.files) {
            if ($file.path -cnotmatch '^third-party/[0-9]{4}-[0-9]{3}\.txt$' -or $seen.ContainsKey($file.path)) { throw "Invalid or duplicate notice path" }
            $seen[$file.path] = $true
            $p = Join-Path $Payload $file.path
            $item = Get-Item -LiteralPath $p -Force
            if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.Length -ne $file.bytes) { throw "Invalid notice file: $($file.path)" }
            if ((Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() -ne $file.sha256) { throw "Notice hash mismatch: $($file.path)" }
            $bytes += $item.Length
        }
    }
    $actual = @(Get-ChildItem -LiteralPath (Join-Path $Payload "third-party") -Force)
    if ($actual.Count -ne $seen.Count -or $seen.Count -ne $index.notice_file_count -or $bytes -ne $index.notice_bytes) { throw "Notice readback count/size mismatch" }
}
