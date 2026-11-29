# Launch the actual packaged Windows binary; never use user's settings.
param([string]$Executable = "dist/PacksmithStudio.exe", [switch]$SoftwareGl, [switch]$InputSmoke)
$ErrorActionPreference = "Stop"
if ($InputSmoke -and (-not $SoftwareGl -or $env:GITHUB_ACTIONS -ne "true" -or $env:RUNNER_ENVIRONMENT -ne "github-hosted")) { throw "Input smoke is restricted to isolated hosted Windows CI with SoftwareGl" }
Set-Location (Join-Path $PSScriptRoot "..")
$exe = (Get-Item -LiteralPath $Executable).FullName
$root = Join-Path ([IO.Path]::GetTempPath()) ("packsmith-native-smoke-" + [Guid]::NewGuid().ToString("N"))
[void](New-Item -ItemType Directory -Path $root)
$report = Join-Path $root "native-smoke.json"
$process = $null
$diagnostic = Join-Path (Get-Location) $(if ($SoftwareGl) { "dist/windows-software-gl-diagnostic" } else { "dist/native-gui-diagnostic" })
[void](New-Item -ItemType Directory -Path $diagnostic -Force)
foreach ($name in @("native-smoke.json","native-smoke.trace.txt","native-smoke.error.txt","status.json")) {
    $old = Join-Path $diagnostic $name
    if (Test-Path -LiteralPath $old -PathType Leaf) { Remove-Item -LiteralPath $old -Force }
}
$status = [ordered]@{ schema_version = 1; passed = $false; exit_code = $null; error = $null; user_interactive = [Environment]::UserInteractive; session_id = [Diagnostics.Process]::GetCurrentProcess().SessionId; software_gl = [bool]$SoftwareGl; input_smoke = [bool]$InputSmoke; mesa_version = $null; renderer = $null }
$oldDriver = $env:GALLIUM_DRIVER
$oldSoftware = $env:LIBGL_ALWAYS_SOFTWARE
$oldInput = $env:PACKSMITH_NATIVE_INPUT_DIR
try {
    if ($InputSmoke) {
        $inputDir = Join-Path $root "input"
        [void](New-Item -ItemType Directory -Path $inputDir)
        $env:PACKSMITH_NATIVE_INPUT_DIR = $inputDir
        . (Join-Path $PSScriptRoot "native_input_windows.ps1")
    } else {
        Remove-Item Env:PACKSMITH_NATIVE_INPUT_DIR -ErrorAction SilentlyContinue
    }
    if ($SoftwareGl) {
        # Pinned third-party CI-only Mesa build. Hashes recorded in the public
        # marcschier/openusd-dotnet eng/mesa-wgl-test-runtime.lock.json (26.2.4).
        # Never install a driver globally or modify the distribution executable.
        $version = "26.2.4"
        $status.mesa_version = $version
        $archive = Join-Path $root "mesa.7z"
        $url = "https://github.com/mmozeiko/build-mesa/releases/download/26.2.4/mesa-llvmpipe-x64-26.2.4.7z"
        $archiveHash = "6EFF97DC5B33C8017A67EB617A1B010341B1569863CAA8638B508983645DAEEC"
        $dllHash = "F58FAB8CFFDF02A2B9FF21F4A0DC2162196D84AB08D6C0EAB3315E774EA33082"
        Invoke-WebRequest -Uri $url -OutFile $archive -TimeoutSec 120
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $archiveHash) { throw "Mesa archive SHA-256 mismatch" }
        $extract = Join-Path $root "extract"
        [void](New-Item -ItemType Directory -Path $extract)
        $sevenZip = (Get-Command 7z.exe -ErrorAction Stop).Source
        & $sevenZip e $archive "-o$extract" opengl32.dll -r -y
        if ($LASTEXITCODE -ne 0) { throw "Mesa archive extraction failed" }
        $dll = Join-Path $extract "opengl32.dll"
        if ((Get-FileHash -LiteralPath $dll -Algorithm SHA256).Hash -ne $dllHash) { throw "Mesa DLL SHA-256 mismatch" }
        $launchDir = Join-Path $root "app"
        [void](New-Item -ItemType Directory -Path $launchDir)
        $copy = Join-Path $launchDir "packsmith-studio.exe"
        Copy-Item -LiteralPath $exe -Destination $copy
        if ((Get-FileHash -LiteralPath $copy).Hash -ne (Get-FileHash -LiteralPath $exe).Hash) { throw "Smoke executable copy mismatch" }
        Copy-Item -LiteralPath $dll -Destination (Join-Path $launchDir "opengl32.dll")
        $exe = $copy
        $env:GALLIUM_DRIVER = "llvmpipe"
        $env:LIBGL_ALWAYS_SOFTWARE = "1"
        Write-Host "Verified Mesa llvmpipe $version (isolated executable copy)"
    }
    Write-Host "Windows GUI smoke: interactive=$($status.user_interactive), session=$($status.session_id)"
    $process = Start-Process -FilePath $exe -ArgumentList @("--native-smoke",('"' + $report + '"')) -PassThru
    if ($InputSmoke) { Invoke-PacksmithWindowsInput -Process $process -InputDirectory $inputDir }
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
    $expectedInputSteps = if ($InputSmoke) { 28 } else { 0 }
    if ($r.input_steps -ne $expectedInputSteps) { throw "Incomplete native input evidence" }
    if ($InputSmoke) {
        if ($null -eq $r.idle -or $r.idle.elapsed_ms -lt 2000 -or $r.idle.elapsed_ms -gt 5000 -or $r.idle.updates -lt 0 -or $r.idle.updates -gt 20) { throw "Invalid welcome idle repaint evidence" }
    } elseif ($null -ne $r.idle) { throw "Unexpected welcome idle evidence" }
    if ($r.app_version -ne [Diagnostics.FileVersionInfo]::GetVersionInfo($exe).ProductVersion) { throw "Smoke version mismatch" }
    if ($SoftwareGl) {
        $trace = Get-Content -LiteralPath ([IO.Path]::ChangeExtension($report,"trace.txt"))
        $renderer = @($trace | Where-Object { $_ -match '^gl_renderer=' })
        if ($renderer.Count -ne 1 -or $renderer[0] -notmatch '^gl_renderer=.*llvmpipe') { throw "Actual OpenGL renderer is not verified llvmpipe" }
        $status.renderer = $renderer[0]
        Write-Host $renderer[0]
    } else {
        Copy-Item -LiteralPath $report -Destination "dist/native-smoke.json" -Force
    }
    Get-Content -LiteralPath $report | Write-Host
    $status.passed = $true
} catch {
    $status.error = $_.Exception.Message
    throw
} finally {
    $env:PACKSMITH_NATIVE_INPUT_DIR = $oldInput
    $env:GALLIUM_DRIVER = $oldDriver
    $env:LIBGL_ALWAYS_SOFTWARE = $oldSoftware
    if ($process -and -not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
    if ($process) { $status.exit_code = $process.ExitCode; $process.Dispose() }
    foreach ($name in @("native-smoke.json","native-smoke.trace.txt","native-smoke.error.txt")) {
        $source = Join-Path $root $name
        if (Test-Path -LiteralPath $source -PathType Leaf) {
            if ((Get-Item -LiteralPath $source).Length -le 65536) {
                Copy-Item -LiteralPath $source -Destination (Join-Path $diagnostic $name) -Force
                if ($name -eq "native-smoke.trace.txt" -or $name -eq "native-smoke.error.txt") { Get-Content -LiteralPath $source | Write-Host }
            }
        }
    }
    $status | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $diagnostic "status.json") -Encoding utf8
    Remove-Item -LiteralPath $root -Recurse -Force
}
