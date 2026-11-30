# Only used by explicitly opted-in hosted Windows CI smoke.
function Invoke-PacksmithWindowsInput {
    param([Diagnostics.Process]$Process, [string]$InputDirectory)
    if ($env:GITHUB_ACTIONS -ne "true" -or $env:RUNNER_ENVIRONMENT -ne "github-hosted") { throw "Input smoke requires a disposable GitHub-hosted runner" }
    if (-not ("PacksmithSmokeInput" -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PacksmithSmokeInput {
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X,Y; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left,Top,Right,Bottom; }
    [StructLayout(LayoutKind.Sequential)] struct MOUSEINPUT { public int X,Y; public uint Data,Flags,Time; public UIntPtr Extra; }
    [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort Vk,Scan; public uint Flags,Time; public UIntPtr Extra; }
    [StructLayout(LayoutKind.Explicit)] struct UNION {
        [FieldOffset(0)] public MOUSEINPUT Mouse;
        [FieldOffset(0)] public KEYBDINPUT Key;
    }
    [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint Type; public UNION Data; }
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetKeyboardLayout(uint thread);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern short VkKeyScanEx(char ch, IntPtr layout);
    [DllImport("user32.dll")] public static extern short GetKeyState(int vk);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hwnd, ref POINT point);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT point);
    [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT point);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll", SetLastError=true)] static extern uint SendInput(uint n, INPUT[] input, int size);
    static void Send(INPUT item) {
        if (SendInput(1,new[]{item},Marshal.SizeOf<INPUT>()) != 1)
            throw new InvalidOperationException("SendInput failed: "+Marshal.GetLastWin32Error());
    }
    public static void Mouse(bool up) {
        var i=new INPUT(); i.Type=0; i.Data.Mouse.Flags=up?4u:2u; Send(i);
    }
    public static void Key(ushort vk,bool up) {
        var i=new INPUT(); i.Type=1; i.Data.Key.Vk=vk; i.Data.Key.Flags=(up?2u:0u)|((vk==0x23||vk==0x21||vk==0x22)?1u:0u); Send(i);
    }
    // Queue a complete Ctrl+S chord without a frame-sized sleep. SendInput
    // inserts the events serially, but the app may process them in one or
    // several frames. Release both keys if the OS accepts only a prefix.
    static INPUT KeyItem(ushort vk, bool up) {
        var i=new INPUT(); i.Type=1; i.Data.Key.Vk=vk; i.Data.Key.Flags=up?2u:0u; return i;
    }
    public static void QuickSave(bool all) {
        var events=all
            ? new[]{KeyItem(0x11,false),KeyItem(0x10,false),KeyItem(0x53,false),KeyItem(0x53,true),KeyItem(0x10,true),KeyItem(0x11,true)}
            : new[]{KeyItem(0x11,false),KeyItem(0x53,false),KeyItem(0x53,true),KeyItem(0x11,true)};
        uint sent=SendInput((uint)events.Length,events,Marshal.SizeOf<INPUT>());
        if (sent!=(uint)events.Length) {
            int error=Marshal.GetLastWin32Error();
            if (sent>0) {
                try { Key(0x53,true); } finally { try { if (all) Key(0x10,true); } finally { Key(0x11,true); } }
            }
            throw new InvalidOperationException("Quick save SendInput accepted "+sent+" of "+events.Length+" events: "+error);
        }
    }
    public static int KeyForCharacter(char c, IntPtr layout) {
        short mapped=VkKeyScanEx(c,layout);
        if (mapped==-1 || (mapped & 0xFE00)!=0)
            throw new InvalidOperationException("Fixture character requires unsupported keyboard mapping");
        int result=mapped;
        if (char.IsLetter(c) && (GetKeyState(0x14)&1)!=0) result^=0x100;
        return result;
    }
}
'@
    }
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    function Check-Alive {
        $Process.Refresh()
        if ($Process.HasExited) { throw "App exited during input: $($Process.ExitCode)" }
        if ($deadline.Elapsed.TotalSeconds -gt 45) { throw "Windows input deadline exceeded" }
    }
    function Assert-Focus {
        Check-Alive
        $foreground = [PacksmithSmokeInput]::GetForegroundWindow()
        [uint32]$owner = 0
        [void][PacksmithSmokeInput]::GetWindowThreadProcessId($foreground, [ref]$owner)
        if ($foreground -ne $window -or $owner -ne $Process.Id) { throw "Smoke window lost foreground; refusing input" }
    }
    function Send-Key([uint16]$Key) {
        Assert-Focus
        [PacksmithSmokeInput]::Key($Key,$false)
        try { Start-Sleep -Milliseconds 80 } finally { [PacksmithSmokeInput]::Key($Key,$true) }
    }
    function Send-Chord([uint16]$Key) {
        Assert-Focus
        [PacksmithSmokeInput]::Key(0x11,$false)
        try {
            Assert-Focus
            [PacksmithSmokeInput]::Key($Key,$false)
            try { Start-Sleep -Milliseconds 250 } finally { [PacksmithSmokeInput]::Key($Key,$true) }
        } finally { [PacksmithSmokeInput]::Key(0x11,$true) }
    }
    function Send-Text([string]$Text) {
        [uint32]$owner = 0
        $thread = [PacksmithSmokeInput]::GetWindowThreadProcessId($window,[ref]$owner)
        if ($thread -eq 0 -or $owner -ne $Process.Id) { throw "Keyboard layout target unavailable" }
        $layout = [PacksmithSmokeInput]::GetKeyboardLayout($thread)
        # Use ordinary layout-mapped virtual keys instead of VK_PACKET
        # Unicode injection; winit text handling may differ on Windows.
        foreach ($char in $Text.ToCharArray()) {
            Assert-Focus
            $mapped = [PacksmithSmokeInput]::KeyForCharacter($char,$layout)
            $shift = ($mapped -band 0x100) -ne 0
            if ($shift) { [PacksmithSmokeInput]::Key(0x10,$false) }
            try { Send-Key ([uint16]($mapped -band 0xff)) }
            finally { if ($shift) { [PacksmithSmokeInput]::Key(0x10,$true) } }
            Start-Sleep -Milliseconds 40
        }
    }
    function Show-PointerState([int]$Step) {
        $state = Join-Path $InputDirectory "pointer-state-$Step.txt"
        if (Test-Path -LiteralPath $state -PathType Leaf) {
            if ((Get-Item -LiteralPath $state).Length -le 4096) { Write-Host "App hit-test: $(Get-Content -LiteralPath $state -Raw)" }
        }
    }
    function Wait-Pointer([int]$Step) {
        $ack = Join-Path $InputDirectory "pointer-$Step.txt"
        $wait = [Diagnostics.Stopwatch]::StartNew()
        while (-not (Test-Path -LiteralPath $ack -PathType Leaf)) {
            Assert-Focus
            if ($wait.Elapsed.TotalSeconds -gt 4) { Show-PointerState $Step; throw "Widget pointer hit-test not acknowledged at step $Step" }
            Start-Sleep -Milliseconds 50
        }
        if ((Get-Item -LiteralPath $ack).Length -ne 5 -or (Get-Content -LiteralPath $ack -Raw) -cne "ready") { throw "Invalid pointer acknowledgment" }
        Assert-Focus
        Write-Host "Widget pointer hit-test acknowledged at step $Step"
    }
    function Wait-TextFocus([int]$Step) {
        $ack = Join-Path $InputDirectory "focus-$Step.txt"
        $wait = [Diagnostics.Stopwatch]::StartNew()
        while (-not (Test-Path -LiteralPath $ack -PathType Leaf)) {
            Assert-Focus
            if ($wait.Elapsed.TotalSeconds -gt 4) { Show-PointerState $Step; throw "Text widget focus not acknowledged at input step $Step" }
            Start-Sleep -Milliseconds 50
        }
        Assert-Focus
        if ((Get-Item -LiteralPath $ack).Length -ne 7 -or (Get-Content -LiteralPath $ack -Raw) -cne "focused") { throw "Invalid widget focus acknowledgment" }
        Write-Host "Text widget focus acknowledged at step $Step"
    }
    $previousDpi = [PacksmithSmokeInput]::SetThreadDpiAwarenessContext([IntPtr](-4))
    if ($previousDpi -eq [IntPtr]::Zero) { throw "Could not set per-monitor DPI context" }
    try {
        $window = [IntPtr]::Zero
        while ($window -eq [IntPtr]::Zero) {
            Check-Alive
            $window = $Process.MainWindowHandle
            if ($window -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 50 }
        }
        [void][PacksmithSmokeInput]::SetForegroundWindow($window)
        Start-Sleep -Milliseconds 200
        Assert-Focus
        $expected = @("click","search","click","edit","click","click","save","click","save-all","click","click","click","click","keyboard-tab","next-tab","previous-tab","click","click","close-tab","click","save","close-tab","click","click","close-tab","click","click","close-tab")
        for ($step=0; $step -lt $expected.Count; $step++) {
            $path = Join-Path $InputDirectory "step-$step.json"
            while (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
                Check-Alive
                Start-Sleep -Milliseconds 50
            }
            Assert-Focus
            if ((Get-Item -LiteralPath $path).Length -gt 4096) { throw "Oversized input command" }
            $command = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
            $action = $expected[$step]
            if ($command.step -ne $step -or $command.action -cne $action) { throw "Unexpected command at step $step" }
            if ($command.x -isnot [long] -and $command.x -isnot [int]) { throw "Invalid X coordinate" }
            if ($command.y -isnot [long] -and $command.y -isnot [int]) { throw "Invalid Y coordinate" }
            $rect = New-Object PacksmithSmokeInput+RECT
            if (-not [PacksmithSmokeInput]::GetClientRect($window,[ref]$rect)) { throw "Client bounds unavailable" }
            if ($command.x -lt 0 -or $command.y -lt 0 -or $command.x -ge $rect.Right -or $command.y -ge $rect.Bottom -or $command.x -ge 16000 -or $command.y -ge 16000) { throw "Widget outside client bounds" }
            Write-Host "Windows input step $($step): $action ($($command.x), $($command.y))"
            if ($action -notin @("save","save-all","keyboard-tab","next-tab","previous-tab","close-tab")) {
                $point = New-Object PacksmithSmokeInput+POINT
                $point.X = [int]$command.x
                $point.Y = [int]$command.y
                if (-not [PacksmithSmokeInput]::ClientToScreen($window,[ref]$point)) { throw "Client coordinate conversion failed" }
                if ([PacksmithSmokeInput]::GetAncestor([PacksmithSmokeInput]::WindowFromPoint($point),2) -ne $window) { throw "Widget is obscured by another window" }
                Assert-Focus
                if (-not [PacksmithSmokeInput]::SetCursorPos($point.X,$point.Y)) { throw "Pointer positioning failed" }
                # Do not enqueue the mouse press until egui has processed
                # the actual move in a rendered frame and hit-tested the widget.
                Wait-Pointer $step
                $actual = New-Object PacksmithSmokeInput+POINT
                if (-not [PacksmithSmokeInput]::GetCursorPos([ref]$actual) -or [Math]::Abs($actual.X-$point.X) -gt 2 -or [Math]::Abs($actual.Y-$point.Y) -gt 2) { throw "Cursor moved before click" }
                if ([PacksmithSmokeInput]::GetAncestor([PacksmithSmokeInput]::WindowFromPoint($actual),2) -ne $window) { throw "Widget became obscured before click" }
                Assert-Focus
                [PacksmithSmokeInput]::Mouse($false)
                try { Start-Sleep -Milliseconds 100 } finally { [PacksmithSmokeInput]::Mouse($true) }
                Start-Sleep -Milliseconds 150
            }
            switch ($action) {
                "search" { Wait-TextFocus $step; Send-Text "test.fsh" }
                "edit" { Wait-TextFocus $step; Send-Chord 0x23; Send-Key 0x0D; Send-Text "// input smoke" }
                "keyboard-tab" {
                    $focused = $false
                    for ($attempt=1; $attempt -le 16; $attempt++) {
                        $ack = Join-Path $InputDirectory "tab-$step-$attempt.txt"
                        Send-Key 0x09
                        $wait = [Diagnostics.Stopwatch]::StartNew()
                        while (-not (Test-Path -LiteralPath $ack -PathType Leaf)) {
                            Assert-Focus
                            if ($wait.Elapsed.TotalSeconds -gt 3) { throw "Tab release not acknowledged at attempt $attempt" }
                            Start-Sleep -Milliseconds 25
                        }
                        $status = Get-Content -LiteralPath $ack -Raw
                        if ($status -ceq "focused") { $focused = $true; break }
                        if ($status -cne "not-focused") { throw "Invalid Tab release acknowledgment" }
                    }
                    if (-not $focused) { throw "Document tab keyboard focus not acknowledged" }
                    Assert-Focus
                    Send-Key 0x0D
                    Write-Host "Sent Enter after acknowledged Tab release; awaiting document activation"
                }
                "next-tab" { Send-Chord 0x22 }
                "previous-tab" { Send-Chord 0x21 }
                "close-tab" { Send-Chord 0x57 }
                "save" {
                    Assert-Focus
                    [PacksmithSmokeInput]::QuickSave($false)
                    Write-Host "Queued complete Ctrl+S chord without a hold"
                }
                "save-all" {
                    Assert-Focus
                    [PacksmithSmokeInput]::QuickSave($true)
                    Write-Host "Queued complete Ctrl+Shift+S chord without a hold"
                }
            }
        }
    } finally {
        [void][PacksmithSmokeInput]::SetThreadDpiAwarenessContext($previousDpi)
    }
}
