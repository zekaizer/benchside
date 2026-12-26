# Using Benchside

How to start it is in the [README](../README.md).

## Setting up the device on Windows

The first time on a computer, Benchside offers to set the device up. That gives the
device to the WinUSB driver of Windows and needs an administrator. Other programs
cannot use the device then; **Give the device back to Windows** in the menu with the
three dots undoes it.

## Several devices

With one device attached, Benchside uses it. With several, it asks which one,
or takes it from `--device <serial number>`. **…** has the others, to change to
one of them.

## Keyboard and mouse

While the window is the active one, keys go to the target, and so does the mouse
over the picture: the target's pointer follows yours. Switch to another window to
use your own computer. The click that brings Benchside back only does that.

Some targets ignore a pointer that is placed. For those, choose **Move by
steps** under **Mouse** and click the picture: the mouse then belongs to the
target until you press the right Ctrl key, or on a Mac the right Option key.

**Send** has combinations that your own computer may keep for itself, like
Ctrl+Alt+Del, Alt+Tab and Win+L, and a field for a line of text. Win is Cmd on a Mac.
The text is typed as on a US keyboard, so the target needs that layout. If Caps Lock is
on at the target, it is turned off for the text and then on again. Your own keys and
mouse do not reach the target until the text is typed or you stop it.

**Send** also shows which of the lock keys are on at the target, and a click on one turns
it on or off. They can differ from those of your own keyboard.

The keys of the numeric keypad arrive as those of the main part of the keyboard. Two
differ: the + arrives as itself, and the * does not arrive. The Hangul/English key
arrives if your keyboard sends it as the right Alt key, which Korean Windows usually
takes for it; one with a code of its own does not. `benchside key` can send
all of these, see [Scripts](scripts.md).

## Picture and sound

**View** has the size of the picture: fitted to the window, filling it, or half, full or
double size. It also leaves out the black bars that
a target adds at the edges, and hides the bar with the tools.

**Sound** plays the target's sound on the default output of your computer, once it is
turned on there.

## Settings

Benchside remembers how each device is shown and driven, by its serial number.
The sound is always off at the start. To start afresh, close Benchside and delete
its settings:

| Host | File |
|---|---|
| macOS | `~/Library/Application Support/Benchside/settings.json` |
| Windows | `%APPDATA%\Benchside\settings.json` |
| Linux | `~/.config/benchside/settings.json` |
