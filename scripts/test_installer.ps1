# Run only on a disposable Windows CI account with no existing Packsmith install.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
$setups = @(Get-ChildItem -LiteralPath "dist" -Filter "PacksmithStudio-*-windows-x64-setup.exe" -File)
if ($setups.Count -ne 1) { throw "Expected one x64 installer" }
$setup = $setups[0].FullName
$base = $setups[0].Name -replace '-setup\.exe$',''
$zip = Join-Path $setups[0].DirectoryName "$base.zip"
$expected = (Get-Content -LiteralPath "$setup.sha256" -Raw).Trim().Split(' ')[0]
if ((Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash -ne $expected) { throw "Setup checksum mismatch" }
$reg = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{B047B07F-1F34-4B89-AFF0-1F0C3D9E2D60}_is1"
$shortcut = Join-Path ([Environment]::GetFolderPath("Programs")) "Packsmith Studio.lnk"
if ((Test-Path -LiteralPath $reg) -or (Test-Path -LiteralPath $shortcut)) { throw "Existing installation detected; use a disposable account" }
$root = Join-Path ([IO.Path]::GetTempPath()) ("packsmith-installer-test-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $root)
$dir = Join-Path $root "custom install"
$data = Join-Path $env:LOCALAPPDATA "PacksmithStudioRust"
[void](New-Item -ItemType Directory -Path $data -Force)
$sentinel = Join-Path $data ("installer-test-" + [Guid]::NewGuid().ToString("N") + ".txt")
[IO.File]::WriteAllText($sentinel,"preserve user data")
function Invoke-Setup {
    $arguments = @("/VERYSILENT","/SUPPRESSMSGBOXES","/NORESTART","/TASKS=",('/DIR="' + $dir + '"'))
    $p = Start-Process -FilePath $setup -ArgumentList $arguments -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "Setup failed: $($p.ExitCode)" }
}
function Invoke-Uninstall {
    $u = Join-Path $dir "unins000.exe"
    if (-not (Test-Path -LiteralPath $u -PathType Leaf)) { throw "Uninstaller missing" }
    $p = Start-Process -FilePath $u -ArgumentList @("/VERYSILENT","/SUPPRESSMSGBOXES","/NORESTART") -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "Uninstall failed: $($p.ExitCode)" }
}
try {
    $payload = Join-Path $root "expected"
    Expand-Archive -LiteralPath $zip -DestinationPath $payload
    Invoke-Setup
    foreach ($file in Get-ChildItem -LiteralPath $payload -Recurse -File) {
        $relative = $file.FullName.Substring($payload.Length+1)
        $installed = Join-Path $dir $relative
        if ((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ne (Get-FileHash -LiteralPath $installed -Algorithm SHA256).Hash) { throw "Installed payload mismatch: $relative" }
    }
    if (-not (Test-Path -LiteralPath $reg) -or -not (Test-Path -LiteralPath $shortcut -PathType Leaf)) { throw "Missing per-user registry or Start Menu shortcut" }
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($shortcut)
    if ($link.TargetPath -ne (Join-Path $dir "PacksmithStudio.exe")) { throw "Incorrect shortcut target" }
    $keep = Join-Path $dir "user-owned.txt"
    [IO.File]::WriteAllText($keep,"do not delete")
    Invoke-Setup
    if ([IO.File]::ReadAllText($keep) -ne "do not delete") { throw "Reinstall damaged extra file" }
    # Simulate newer registration (not a real cross-version binary upgrade).
    $originalVersion = (Get-ItemProperty -LiteralPath $reg -Name DisplayVersion).DisplayVersion
    $originalHash = (Get-FileHash -LiteralPath (Join-Path $dir "PacksmithStudio.exe") -Algorithm SHA256).Hash
    try {
        Set-ItemProperty -LiteralPath $reg -Name DisplayVersion -Value "65535.65535.65535"
        $arguments = @("/VERYSILENT","/SUPPRESSMSGBOXES","/NORESTART","/TASKS=",('/DIR="' + $dir + '"'))
        $attempt = Start-Process -FilePath $setup -ArgumentList $arguments -Wait -PassThru
        if ($attempt.ExitCode -eq 0) { throw "Downgrade was not blocked" }
        if ((Get-FileHash -LiteralPath (Join-Path $dir "PacksmithStudio.exe") -Algorithm SHA256).Hash -ne $originalHash) { throw "Rejected downgrade altered executable" }
        if ([IO.File]::ReadAllText($keep) -ne "do not delete") { throw "Rejected downgrade altered user file" }
    } finally {
        Set-ItemProperty -LiteralPath $reg -Name DisplayVersion -Value $originalVersion
    }
    Invoke-Uninstall
    if ((Test-Path -LiteralPath (Join-Path $dir "PacksmithStudio.exe")) -or (Test-Path -LiteralPath $reg) -or (Test-Path -LiteralPath $shortcut)) { throw "Uninstall left application registration or binary" }
    if ([IO.File]::ReadAllText($sentinel) -ne "preserve user data" -or [IO.File]::ReadAllText($keep) -ne "do not delete") { throw "Uninstall damaged user files" }
    Write-Host "Installer install/reinstall/uninstall and user data preservation smoke passed"
} finally {
    if (Test-Path -LiteralPath (Join-Path $dir "unins000.exe")) {
        try { Invoke-Uninstall } catch { Write-Warning "Installer test cleanup failed: $_" }
    }
    Remove-Item -LiteralPath $sentinel -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
