#!/usr/bin/env python3
"""Write the licences of everything that is in the program for a target:

  tools/licenses.py TARGET FILE

Run it on the computer that builds the program: the notices of the Rust library
are those of its toolchain. Fails if a crate brings no text and there is none
for it in tools/licenses.
"""

import html
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TEXTS = ROOT / "tools/licenses"
IS_TEXT = re.compile(r"licen[sc]e|copying|copyright|notice", re.I)

# Where the text is, for crates that bring none in their own folder. A crate that
# may be used under the Apache License 2.0 needs no entry.
ELSEWHERE = {
    "https://github.com/madsmtm/objc2": TEXTS / "objc2.txt",
    "https://github.com/DoumanAsh/clipboard-win": TEXTS / "clipboard-win.txt",
    "http://github.com/SSheldon/rust-dispatch": TEXTS / "dispatch.txt",
}
# Texts that a crate keeps below its own folder.
BELOW = {
    "epaint_default_fonts": "fonts/*.txt",
    "tracing-core": "src/spin/LICENSE",
    "wayland-protocols": "protocols/COPYING",
    "wayland-protocols-plasma": "plasma-wayland-protocols/COPYING*",
}


def run(*command):
    return subprocess.run(
        command, cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True
    ).stdout


def linked(target):
    """The packages whose code is in the program for `target`."""
    meta = json.loads(
        run("cargo", "metadata", "--locked", "--format-version=1", "--filter-platform", target)
    )
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    found = {}
    todo = [i for i, p in packages.items() if p["name"] == "benchside"]
    while todo:
        package = packages[todo.pop()]
        macro = any("proc-macro" in t["kind"] for t in package["targets"])
        if macro or package["id"] in found:
            continue
        found[package["id"]] = package
        for dep in nodes[package["id"]]["deps"]:
            if any(k["kind"] is None for k in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    return found


def texts(package):
    """The files with the licences of `package`."""
    folder = Path(package["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir() if f.is_file() and IS_TEXT.search(f.name))
    if not files:
        if package["repository"] in ELSEWHERE:
            files = [ELSEWHERE[package["repository"]]]
        elif "Apache-2.0" in package["license"]:
            files = [TEXTS / "Apache-2.0.txt"]
        else:
            sys.exit(f"licenses.py: no licence text for {package['name']} {package['version']}")
    if package["name"] in BELOW:
        below = sorted(folder.glob(BELOW[package["name"]]))
        if not below:
            sys.exit(f"licenses.py: {package['name']} moved its licence texts")
        files += below
    return files


def rust_library():
    """The notices that come with the Rust toolchain, without the HTML."""
    page = Path(run("rustc", "--print", "sysroot").strip()) / "share/doc/rust/COPYRIGHT-library.html"
    text = re.sub(r"<head>.*?</head>", "", page.read_text("utf-8"), flags=re.S)
    text = html.unescape(re.sub(r"</?[a-zA-Z!][^>]*>", "", text))
    return re.sub(r"\n(\s*\n){2,}", "\n\n", text)


def read(file):
    text = file.read_text("utf-8", errors="replace").replace("\r\n", "\n")
    return "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    target, out_file = sys.argv[1:]

    # Text -> what is under it. Many crates share one text.
    sections = {}
    for package in linked(target).values():
        if package["source"] is None and package["name"] != "nusb":
            continue  # Under the licence of Benchside, which comes first.
        name = f"{package['name']} {package['version']} ({package['license']})"
        for file in texts(package):
            sections.setdefault(read(file), set()).add(name)
    others = [
        ("Pretendard, the font of the window", ROOT / "assets/fonts/Pretendard-OFL.txt"),
        ("Tabler Icons", ROOT / "assets/fonts/Tabler-Icons-MIT.txt"),
    ]
    if target.endswith("windows-gnu"):
        others.append(("mingw-w64 runtime", TEXTS / "mingw-w64.txt"))
    for name, file in others:
        sections.setdefault(read(file), set()).add(name)

    line = "=" * 80
    out = ["Benchside", "", read(ROOT / "LICENSE"), "", line, ""]
    out += ["Benchside contains the following works of others, under their licences.", ""]
    for text, names in sorted(sections.items(), key=lambda s: sorted(s[1], key=str.lower)[0].lower()):
        out += [line, *sorted(names, key=str.lower), "-" * 80, "", text, ""]
    out += [line, "The Rust standard library", "-" * 80, rust_library().strip("\n"), ""]
    Path(out_file).write_text("\n".join(out), "utf-8")


main()
