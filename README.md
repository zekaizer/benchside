<p align="center">
  <img src="assets/icon/benchside.svg" width="112" alt="Benchside icon">
</p>

<h1 align="center">Benchside</h1>

<p align="center">See and drive the machine on your bench.</p>

<p align="center">
  <img src="docs/images/window.png" width="800" alt="The window of Benchside with a target's screen in it">
  <br>
  <sub>The target's screen is an example.</sub>
</p>

Benchside is a desktop client for NanoKVM-USB that shows a test target's screen
and sends it keyboard and mouse input, by hand or from a script. The target needs no
software: it sees a monitor, a keyboard and a mouse.

> **Status: MVP.** There are no downloads yet, so it has to be
> [built](docs/development.md). Options and behaviour still change.

## What it does

- Live video up to 1920x1080 at 60 fps, and the target's sound
- Keyboard and mouse, Ctrl+Alt+Del and the like, and typing a text for the target
- Screenshots as a file or on the clipboard
- Commands for scripts, which can also wait for a picture or a text on the screen

## Start

Connect the target's HDMI and USB to the NanoKVM-USB, and the NanoKVM-USB to your
computer. Then:

| Computer | Run | State |
|---|---|---|
| macOS | `sudo ./benchside` in a terminal | Tested with the device |
| Windows | `benchside.exe`, which offers to set the device up the first time | Tested with the device on Windows 10 |
| Linux | `./benchside` | Not tested with the device; no sound, keyboard and mouse yet |

While the window is active, your keys go to the target, and so does the mouse over the
picture. Switch to another window to use your own computer. The sound is off until you
turn it on.

## More

- [Using Benchside](docs/usage.md): the driver on Windows, several devices, the mouse, settings
- [Scripts](docs/scripts.md): all commands, with examples
- [Development](docs/development.md): building it, and how it is made

## License

[MIT](LICENSE). The font [Pretendard](assets/fonts/Pretendard-OFL.txt), the
[Tabler Icons](assets/fonts/Tabler-Icons-MIT.txt) and `vendor/nusb` have licenses of
their own. Benchside is an independent project. It is not affiliated with or endorsed
by Sipeed.
