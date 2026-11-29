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
