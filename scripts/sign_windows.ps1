# Explicit local signing only. No private key import, secret handling, or publishing.
param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{40}$')][string]$CertificateThumbprint,
    [Parameter(Mandatory)][string]$SignToolPath,
    [Parameter(Mandatory)][uri]$TimestampUrl
)
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "release_signature.ps1")
if ($TimestampUrl.Scheme -ne "https" -or -not [string]::IsNullOrEmpty($TimestampUrl.UserInfo)) { throw "Use an explicit HTTPS RFC3161 timestamp URL" }
$source = Get-Item -LiteralPath $Executable -Force
if ($source.Extension -ne ".exe" -or $source.PSIsContainer -or ($source.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Expected a regular EXE" }
$tool = Get-Item -LiteralPath $SignToolPath
if ($tool.Name -ne "signtool.exe" -or $tool.PSIsContainer) { throw "Expected Windows SDK signtool.exe" }
$cert = Get-Item -LiteralPath "Cert:\CurrentUser\My\$CertificateThumbprint"
if (-not $cert.HasPrivateKey) { throw "Selected certificate has no accessible private key" }
$eku = @($cert.EnhancedKeyUsageList | Where-Object { $_.ObjectId -eq "1.3.6.1.5.5.7.3.3" })
if ($eku.Count -eq 0) { throw "Selected certificate has no code signing EKU" }
if ($cert.NotBefore -gt (Get-Date) -or $cert.NotAfter -lt (Get-Date)) { throw "Selected certificate is not currently valid" }
$destination = Join-Path $source.DirectoryName ($source.BaseName + ".signed.exe")
if (Test-Path -LiteralPath $destination) { throw "Signed destination already exists" }
$stage = Join-Path $source.DirectoryName (".sign-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $stage)
try {
    $candidate = Join-Path $stage $source.Name
    Copy-Item -LiteralPath $source.FullName -Destination $candidate
    & $tool.FullName sign /s My /sha1 $CertificateThumbprint /fd SHA256 /tr $TimestampUrl.AbsoluteUri /td SHA256 $candidate
    if ($LASTEXITCODE -ne 0) { throw "SignTool signing failed: $LASTEXITCODE" }
    & $tool.FullName verify /pa /tw $candidate
    if ($LASTEXITCODE -ne 0) { throw "SignTool verification failed: $LASTEXITCODE" }
    Assert-PacksmithSignature -Signature (Get-PacksmithSignature -Path $candidate) -RequireSigned -ExpectedThumbprint $CertificateThumbprint
    [IO.File]::Move($candidate,$destination)
    Write-Host "Verified signed copy: $destination"
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
