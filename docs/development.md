# Development

Build with `cargo build --release`, which makes `target/release/benchside`, and test
with `cargo test --workspace`. The tests need a GPU or a software Vulkan driver. On
Linux the build needs the ALSA headers (`libasound2-dev`).

On Linux the program needs glibc 2.35 (Ubuntu 22.04) or newer and ALSA, and for the
window the libraries of a desktop.

`tools/dist.sh linux`, `windows` or `macos` builds the program to give to others
in `target/programs`: without debug information and without paths of the
computer that built it. It stops if the program needs a library that a system
may not have. The script says what each needs. The licenses of what is in the program
go beside it, in a file whose name ends in `-licenses.txt`: give both to others.

To check a device without a window, run `cargo run --release -p device
--example watch -- 10`. The example `input` moves the target's pointer and
presses Shift; `listen -- 10 0.5` plays the target's sound for 10 seconds at
half volume.

Without a device, build with `--features pretend` and set `BENCHSIDE_PRETEND`: the
window, `serve` and the commands then use a device that is not there. The variable is
empty or has words with commas between them for what is wrong with the device, such as
`no-signal,unseen`; `crates/device/src/pretend.rs` lists them. Released programs do
not have this feature.

`tools/window.py` opens the window that way on a Linux display that nobody sees, clicks and
types in it, runs commands and saves pictures. It needs [uv](https://docs.astral.sh/uv/),
Xvfb and Mesa's software Vulkan driver. This opens the Send menu:

```sh
tools/window.py /tmp/window click:740,20 shot:send
```

| Crate | Holds |
|---|---|
| `benchside` | The window, `serve` and the command line |
| `ipc` | Requests to the process that has the device, over a Unix socket or a named pipe |
| `device` | One NanoKVM-USB in use: choosing it, reconnecting, its newest picture, its sound, its input |
| `ms2131` | The HDMI capture chip |
| `ch9329` | The keyboard and mouse chip |
| `playback` | Plays a live stream on the computer's output |
| `usb` | USB devices by identity, opened once; isochronous transfers |
| `diag` | Diagnostic values and events |
| `ocr` | Reads the text in a picture, with models that are installed |

## Licenses of what is in it

The Pretendard font is under the [SIL Open Font License](../assets/fonts/Pretendard-OFL.txt),
the icons of [Tabler Icons](https://tabler.io/icons) are under the
[MIT license](../assets/fonts/Tabler-Icons-MIT.txt), and `vendor/nusb` keeps its own
licenses. The Hack font comes with the crate `epaint_default_fonts`. The models for
reading text are not part of Benchside and have licenses of their own.

`tools/licenses.py` collects the texts of all crates, the fonts, the icons and the
Rust library. It stops at a crate that brings no text and has none in
`tools/licenses`: put the text from its repository there.

## Releases

Set the version in `Cargo.toml`, which all crates have, let `cargo check` put it in
`Cargo.lock`, and publish a GitHub release with the tag `v` and that version, such as
`v0.1.0`. The workflow
[release](../.github/workflows/release.yml) then runs the tests on each system, builds
the programs with `tools/dist.sh` and attaches one archive for each system, with the
version in its name, and `SHA256SUMS`. An archive holds the program and the licenses of
what is in it. A tag that is not the version gets no programs, nor does a release whose
tests fail.

After a push to `main` that changes more than documents, or started by hand, the
workflow only tests and builds. The archives are then in the run, under Artifacts,
with the first seven digits of the commit in place of the version.

GitHub cancels a job when it has no runner for it in 15 minutes, which happens with
macOS. The workflow [rerun](../.github/workflows/rerun.yml) then starts that job
again, twice at most. It leaves a run alone in which anything else failed.

The workflow names the version of Rust, in `RUST`, and the commit of each action, so
that a release does not change with them. Raise them there.

## Documents

| Document | Holds |
|---|---|
| [adr](adr) | Decisions; [ADR 0000](adr/0000-record-architecture-decisions.md) says what belongs there |
| [usage.md](usage.md) | Using the window |
| [scripts.md](scripts.md) | The commands |
| [design.md](design.md) | The window |
| [branding.md](branding.md) | Name, wording, colours and icon |
| [ms2131-hid.md](ms2131-hid.md) | What is known of the capture chip |
