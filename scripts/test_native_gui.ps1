# Launch the actual packaged Windows binary; never use user's settings.
param([string]$Executable = "dist/PacksmithStudio.exe")
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
$exe = (Get-Item -LiteralPath $Executable).FullName
$root = Join-Path ([IO.Path]::GetTempPath()) ("packsmith-native-smoke-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $root)
$report = Join-Path $root "native-smoke.json"
$process = $null
$diagnostic = Join-Path (Get-Location) "dist/native-gui-diagnostic"
[void](New-Item -ItemType Directory -Path $diagnostic -Force)
foreach ($name in @("native-smoke.json","native-smoke.trace.txt","native-smoke.error.txt","status.json")) {
    $old = Join-Path $diagnostic $name
    if (Test-Path -LiteralPath $old -PathType Leaf) { Remove-Item -LiteralPath $old -Force }
}
$status = [ordered]@{ schema_version = 1; passed = $false; exit_code = $null; error = $null; user_interactive = [Environment]::UserInteractive; session_id = [Diagnostics.Process]::GetCurrentProcess().SessionId }
try {
    Write-Host "Windows GUI smoke: interactive=$($status.user_interactive), session=$($status.session_id)"
    $process = Start-Process -FilePath $exe -ArgumentList @("--native-smoke",('"' + $report + '"')) -PassThru
    if (-not $process.WaitForExit(60000)) {
        $process.Kill()
        $process.WaitForExit()
        throw "Native smoke timed out"
    }
    $status.exit_code = $process.ExitCode
    if ($process.ExitCode -ne 0) {
        $failure = [IO.Path]::ChangeExtension($report,"error.txt")
        if (Test-Path -LiteralPath $failure -PathType Leaf) {
            Write-Host "Native application error:"
            Get-Content -LiteralPath $failure | Write-Host
        } else {
            Write-Host "No structured application error was produced (argument error, panic, or abnormal process termination possible)."
        }
        throw "Native smoke exited with code $($process.ExitCode)"
    }
    if (-not (Test-Path -LiteralPath $report -PathType Leaf)) { throw "Missing native readback report" }
    $r = Get-Content -LiteralPath $report -Raw | ConvertFrom-Json
    if ($r.schema_version -ne 1 -or $r.clean_exit -ne $true -or $r.frames -lt 3 -or $r.width -lt 320 -or $r.height -lt 240 -or $r.sampled_distinct_colors -lt 8 -or $r.editor_steps -ne 10) { throw "Invalid native smoke evidence" }
    if ($r.app_version -ne [Diagnostics.FileVersionInfo]::GetVersionInfo($exe).ProductVersion) { throw "Smoke version mismatch" }
    Copy-Item -LiteralPath $report -Destination "dist/native-smoke.json" -Force
    Get-Content -LiteralPath $report | Write-Host
    $status.passed = $true
} catch {
    $status.error = $_.Exception.Message
    throw
} finally {
    if ($process -and -not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    if ($process) { $process.Dispose() }
    foreach ($name in @("native-smoke.json","native-smoke.trace.txt","native-smoke.error.txt")) {
        $source = Join-Path $root $name
        if (Test-Path -LiteralPath $source -PathType Leaf) {
            if ((Get-Item -LiteralPath $source).Length -le 65536) {
                Copy-Item -LiteralPath $source -Destination (Join-Path $diagnostic $name) -Force
                if ($name -eq "native-smoke.trace.txt") { Get-Content -LiteralPath $source | Write-Host }
            }
        }
    }
    $status | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $diagnostic "status.json") -Encoding utf8
    Remove-Item -LiteralPath $root -Recurse -Force
}
