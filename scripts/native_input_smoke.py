"""Run the app and inject X11 events only inside a disposable Xvfb.
No fixed window/screen coordinates, no real user project, no arbitrary commands.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

def run():
    if len(sys.argv) != 3 or not os.environ.get("DISPLAY"):
        raise RuntimeError("Usage: xvfb-run ... python3 native_input_smoke.py EXE REPORT")
    exe = Path(sys.argv[1]).resolve(strict=True)
    report = Path(sys.argv[2]).resolve()
    if report.exists():
        raise RuntimeError("Report already exists")
    with tempfile.TemporaryDirectory(prefix="packsmith-input-") as tmp:
        env = dict(os.environ, PACKSMITH_NATIVE_INPUT_DIR=tmp)
        proc = subprocess.Popen([str(exe), "--native-smoke", str(report)], env=env)
        deadline = time.monotonic() + 50
        def check():
            if proc.poll() is not None:
                raise RuntimeError(f"Application exited before completing input steps: {proc.returncode}")
            if time.monotonic() > deadline:
                raise TimeoutError("Input workflow deadline exceeded")
        def xdo(*args):
            subprocess.run(["xdotool", *args], check=True, timeout=5)
        try:
            win = None
            while win is None:
                check()
                result = subprocess.run(
                    ["xdotool", "search", "--onlyvisible", "--all", "--pid", str(proc.pid), "--name", "^Packsmith Studio"],
                    capture_output=True, text=True, timeout=5,
                )
                ids = result.stdout.split()
                if result.returncode == 0 and len(ids) == 1:
                    win = ids[0]
                else:
                    time.sleep(0.1)
            xdo("windowfocus", "--sync", win)
            expected = ("click", "search", "click", "edit", "click", "click", "save", "click", "save-all", "click", "click", "click", "click", "keyboard-tab", "next-tab", "previous-tab", "click", "click", "close-tab", "click", "save", "close-tab", "click", "click", "close-tab", "click", "click", "close-tab")
            for step, action in enumerate(expected):
                path = Path(tmp) / f"step-{step}.json"
                while not path.is_file():
                    check()
                    time.sleep(0.05)
                command = json.loads(path.read_text(encoding="utf-8"))
                if command["step"] != step or command["action"] != action:
                    raise RuntimeError(f"Unexpected command at step {step}")
                x, y = command["x"], command["y"]
                if type(x) is not int or type(y) is not int or not (0 <= x < 16000 and 0 <= y < 16000):
                    raise RuntimeError("Invalid widget coordinate")
                print(f"Input step {step}: {action} ({x}, {y})", flush=True)
                check()
                if action not in ("save", "save-all", "keyboard-tab", "next-tab", "previous-tab", "close-tab"):
                    xdo("mousemove", "--window", win, str(x), str(y))
                    xdo("mousedown", "1")
                    time.sleep(0.10)
                    xdo("mouseup", "1")
                    time.sleep(0.15)
                if action == "search":
                    xdo("type", "--clearmodifiers", "--delay", "30", "test.fsh")
                elif action == "edit":
                    xdo("key", "--clearmodifiers", "ctrl+End")
                    time.sleep(0.15)
                    xdo("key", "Return")
                    xdo("type", "--clearmodifiers", "--delay", "30", "// input smoke")
                elif action == "keyboard-tab":
                    focused = False
                    for attempt in range(1, 17):
                        ack = Path(tmp) / f"tab-{step}-{attempt}.txt"
                        check()
                        focus = subprocess.run(["xdotool", "getwindowfocus"], capture_output=True, text=True, check=True, timeout=5)
                        if focus.stdout.strip() != win:
                            raise RuntimeError("Smoke window lost focus before Tab")
                        xdo("key", "--clearmodifiers", "Tab")
                        until = time.monotonic() + 3
                        while not ack.is_file():
                            check()
                            if time.monotonic() > until:
                                raise TimeoutError(f"Tab release not acknowledged at attempt {attempt}")
                            time.sleep(0.025)
                        status = ack.read_bytes()
                        if status == b"focused":
                            focused = True
                            break
                        if status != b"not-focused":
                            raise RuntimeError("Invalid Tab release acknowledgment")
                    if not focused:
                        raise RuntimeError("Document tab keyboard focus not acknowledged")
                    check()
                    focus = subprocess.run(["xdotool", "getwindowfocus"], capture_output=True, text=True, check=True, timeout=5)
                    if focus.stdout.strip() != win:
                        raise RuntimeError("Smoke window lost focus before Enter")
                    xdo("key", "--clearmodifiers", "Return")
                    print("Sent Enter after acknowledged Tab release; awaiting document activation", flush=True)
                elif action in ("next-tab", "previous-tab", "close-tab"):
                    check()
                    focus = subprocess.run(["xdotool", "getwindowfocus"], capture_output=True, text=True, check=True, timeout=5)
                    if focus.stdout.strip() != win:
                        raise RuntimeError("Smoke window lost focus before document shortcut")
                    key = {"next-tab": "Next", "previous-tab": "Prior", "close-tab": "w"}[action]
                    try:
                        xdo("key", "--clearmodifiers", "--delay", "0", "ctrl+" + key)
                    except Exception:
                        xdo("keyup", key, "Control_L")
                        raise
                elif action in ("save", "save-all"):
                    # One quick chord with no deliberate frame-sized hold.
                    # The application must still persist the edited fixture.
                    check()
                    focus = subprocess.run(["xdotool", "getwindowfocus"],
                                           capture_output=True, text=True, check=True, timeout=5)
                    if focus.stdout.strip() != win:
                        raise RuntimeError("Smoke window lost focus before save")
                    try:
                        xdo("key", "--delay", "0", "ctrl+shift+s" if action == "save-all" else "ctrl+s")
                    except Exception:
                        # Best-effort release on a partial injection failure.
                        xdo("keyup", "s", "Shift_L", "Control_L")
                        raise
                    print("Sent " + ("Ctrl+Shift+S" if action == "save-all" else "Ctrl+S") + " without a hold", flush=True)
            code = proc.wait(timeout=max(1, deadline - time.monotonic()))
            if code != 0:
                raise RuntimeError(f"Application failed after input: {code}")
            result = json.loads(report.read_text(encoding="utf-8"))
            if result.get("input_steps") != len(expected) or result.get("clean_exit") is not True:
                raise RuntimeError("Incomplete native input evidence")
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)
            error = report.with_suffix(".error.txt")
            if error.is_file():
                print(error.read_text(encoding="utf-8", errors="replace")[:4096], file=sys.stderr)

if __name__ == "__main__":
    run()
