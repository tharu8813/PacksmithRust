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
    Write-Host "Signature policy fixtures and checksum tamper tests passed (no real signing certificate)"
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
