# Launch the actual packaged Windows binary; never use user's settings.
param([string]$Executable = "dist/PacksmithStudio.exe")
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
$exe = (Get-Item -LiteralPath $Executable).FullName
$root = Join-Path ([IO.Path]::GetTempPath()) ("packsmith-native-smoke-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $root)
$report = Join-Path $root "native-smoke.json"
$process = $null
try {
    $process = Start-Process -FilePath $exe -ArgumentList @("--native-smoke",('"' + $report + '"')) -PassThru
    if (-not $process.WaitForExit(60000)) {
        $process.Kill()
        $process.WaitForExit()
        throw "Native smoke timed out"
    }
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
} finally {
    if ($process -and -not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    if ($process) { $process.Dispose() }
    Remove-Item -LiteralPath $root -Recurse -Force
}
