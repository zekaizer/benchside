#!/usr/bin/env -S uv run -q
# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy", "pillow", "python-xlib"]
# ///
"""Open the window with a pretended device, use it, and take pictures of it.

    tools/window.py OUT [--pretend WORDS] [--screen PICTURE] [--size 1280x780] STEP...

It runs on Linux, on a display of its own that nobody sees (Xvfb), with software
rendering and without the settings of the user. The pictures and the events
(events.jsonl) go to the folder OUT. The words are in crates/device/src/pretend.rs.

Steps, in order:
    shot:NAME          save the display as NAME.png
    click:X,Y          also move:X,Y and drag:X,Y,X,Y
    wheel:N            more than 0 is up
    key:NAME           an X keysym, or several with + between them: key:Control_L+a
    type:TEXT          letters, digits, space, - and .
    wait:SECONDS
    run:COMMAND        run `benchside COMMAND` and print what it says

A place counts from the upper left corner of the window; one below 0 from the right
or the lower edge. There is no window manager: the window has no title bar, and
fullscreen does not make it larger. A command reaches every Benchside of this user: while
another one runs, name this one with --device 12345678.
"""

import argparse
import glob
import json
import os
import shlex
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import numpy as np
from PIL import Image
from Xlib import XK, X, display
from Xlib.ext import xtest

ROOT = Path(__file__).resolve().parent.parent
DISPLAY_SIZE = (1920, 1200)
KEYS = {" ": "space", "-": "minus", ".": "period"}


def build() -> str:
    cargo = ["cargo", "build", "--locked", "--release", "-p", "benchside"]
    subprocess.run([*cargo, "--features", "pretend"], cwd=ROOT, check=True)
    about = ["cargo", "metadata", "--no-deps", "--format-version", "1"]
    told = subprocess.run(about, cwd=ROOT, check=True, stdout=subprocess.PIPE)
    return json.loads(told.stdout)["target_directory"] + "/release/benchside"


def write_yuy2(picture: str, to: str) -> None:
    """As the device sends it: 1920x1080, BT.709 of limited range."""
    image = Image.open(picture).convert("RGB").resize((1920, 1080))
    r, g, b = np.moveaxis(np.asarray(image, float), 2, 0)
    y = 16 + 0.1826 * r + 0.6142 * g + 0.0620 * b
    u = 128 - 0.1006 * r - 0.3386 * g + 0.4392 * b
    v = 128 + 0.4392 * r - 0.3989 * g - 0.0403 * b
    out = np.empty((1080, 1920, 2))
    out[..., 0] = y
    out[:, 0::2, 1] = (u[:, 0::2] + u[:, 1::2]) / 2
    out[:, 1::2, 1] = (v[:, 0::2] + v[:, 1::2]) / 2
    out.round().astype(np.uint8).tofile(to)


class Window:
    def __init__(self, xd: display.Display, app: subprocess.Popen, size: list[int]):
        self.xd = xd
        end = time.monotonic() + 30
        while not (found := self.windows()):
            if app.poll() is not None or time.monotonic() > end:
                sys.exit("the window did not open, see events.jsonl")
            time.sleep(0.1)
        self.main = found[0]
        self.main.configure(x=40, y=40, width=size[0], height=size[1])
        self.main.set_input_focus(X.RevertToParent, X.CurrentTime)
        xd.sync()
        time.sleep(2)  # The first picture and the first state of the keyboard.

    def windows(self) -> list:
        children = self.xd.screen().root.query_tree().children
        shown = [w for w in children if w.get_attributes().map_state == X.IsViewable]
        return [w for w in shown if w.get_geometry().width > 200]

    def send(self, kind: int, detail: int = 0, **place: int) -> None:
        xtest.fake_input(self.xd, kind, detail, **place)
        self.xd.sync()

    def move(self, x: float, y: float) -> None:
        g = self.main.get_geometry()
        self.send(
            X.MotionNotify,
            x=int(g.x + x + (g.width if x < 0 else 0)),
            y=int(g.y + y + (g.height if y < 0 else 0)),
        )
        time.sleep(0.3)

    def press(self, button: int) -> None:
        self.send(X.ButtonPress, button)
        time.sleep(0.1)
        self.send(X.ButtonRelease, button)

    def click(self, x: float, y: float) -> None:
        self.move(x, y)
        self.press(1)
        time.sleep(0.5)

    def drag(self, x: float, y: float, to_x: float, to_y: float) -> None:
        self.move(x, y)
        self.send(X.ButtonPress, 1)
        self.move((x + to_x) / 2, (y + to_y) / 2)
        self.move(to_x, to_y)
        self.send(X.ButtonRelease, 1)
        time.sleep(0.5)

    def wheel(self, notches: int) -> None:
        for _ in range(abs(notches)):
            self.press(4 if notches > 0 else 5)

    def key(self, names: str) -> None:
        syms = [XK.string_to_keysym(name) for name in names.split("+")]
        if 0 in syms:
            sys.exit(f"no key is called {names}")
        codes = [self.xd.keysym_to_keycode(sym) for sym in syms]
        for code in codes:
            self.send(X.KeyPress, code)
        for code in reversed(codes):
            self.send(X.KeyRelease, code)
        time.sleep(0.1)

    def type(self, text: str) -> None:
        for c in text:
            name = KEYS.get(c, c)
            self.key(f"Shift_L+{name}" if c.isupper() else name)

    def shot(self, to: Path) -> None:
        time.sleep(0.5)
        root = self.xd.screen().root
        raw = root.get_image(0, 0, *DISPLAY_SIZE, X.ZPixmap, 0xFFFFFFFF)
        Image.frombytes("RGB", DISPLAY_SIZE, raw.data, "raw", "BGRX").save(to)


def use(window: Window, steps: list[str], out: Path, program: str, env: dict) -> None:
    for step in steps:
        what, _, value = step.partition(":")
        match what:
            case "shot":
                window.shot(out / f"{value}.png")
            case "move" | "click" | "drag":
                getattr(window, what)(*map(float, value.split(",")))
            case "wheel":
                window.wheel(int(value))
            case "key" | "type":
                getattr(window, what)(value)
            case "wait":
                time.sleep(float(value))
            case "run":
                print(f"$ benchside {value}", flush=True)
                ended = subprocess.run(
                    [program, *shlex.split(value)], env=env, timeout=60, check=False
                )
                print(f"[{ended.returncode}]", flush=True)
            case _:
                sys.exit(f"there is no step {what}")


def main() -> None:
    parser = argparse.ArgumentParser(
        usage=__doc__.split("\n\n")[1].strip(), description=__doc__.partition("\n\n")[0]
    )
    parser.add_argument("out", type=Path)
    parser.add_argument("--pretend", default="", metavar="WORDS")
    parser.add_argument("--screen", metavar="PICTURE")
    parser.add_argument("--size", default="1280x780")
    parser.add_argument("steps", nargs="*")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    program = build()

    # A socket in it must have a short path.
    with tempfile.TemporaryDirectory(prefix="bs-") as home:
        env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}
        folders = ["HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_RUNTIME_DIR", "XDG_STATE_HOME"]
        env.update(dict.fromkeys(folders, home), BENCHSIDE_PRETEND=args.pretend)
        env["VK_DRIVER_FILES"] = ":".join(glob.glob("/usr/share/vulkan/icd.d/lvp_icd*.json"))
        env["LIBGL_ALWAYS_SOFTWARE"] = "1"
        if args.screen:
            env["BENCHSIDE_PRETEND_SCREEN"] = f"{home}/screen"
            write_yuy2(args.screen, env["BENCHSIDE_PRETEND_SCREEN"])

        told, number = os.pipe()
        screen = "x".join(map(str, DISPLAY_SIZE)) + "x24"
        server = subprocess.Popen(
            ["Xvfb", "-displayfd", str(number), "-screen", "0", screen],
            pass_fds=[number],
            stderr=subprocess.DEVNULL,
        )
        os.close(number)
        app = None
        try:
            env["DISPLAY"] = ":" + os.fdopen(told).readline().strip()
            with open(args.out / "events.jsonl", "w") as events:
                app = subprocess.Popen([program], env=env, stdout=events, stderr=events)
            window = Window(
                display.Display(env["DISPLAY"]), app, [int(n) for n in args.size.split("x")]
            )
            use(window, args.steps, args.out, program, env)
            if app.poll() is not None:
                sys.exit(f"the program ended by itself with {app.returncode}, see events.jsonl")
        finally:
            for process in filter(None, [app, server]):
                process.terminate()
                process.wait(10)


main()
