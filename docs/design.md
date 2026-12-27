# Benchside design

Approved 2026-12-19. How the window looks and where things are. Names, words
and the base colours are in [branding.md](branding.md).

## Principles

- The target's picture gets the room. Controls cover it only while a menu is open,
  or in fullscreen and with a hidden bar while the bar is wanted.
- What needs the picture while it is changed opens beside it, not over it.
- The window is quiet while all is well. A problem is said in words, at one
  place.

## Layout

```
+------------------------------------------------------------------------------+
| serial  status             Send v  Mouse v  Sound v  View v | ⎘ ⌾ | ⛶ … ▯    |  bar
+-----------------------------------------------------------------+------------+
|                                                                 |            |
|                         target's picture                        |   panel    |
|                                                                 |            |
+-----------------------------------------------------------------+------------+
```

**The title** is `12345678 - Benchside`, with the name or the serial number of
the device that the window is for, so that several windows can be told apart. It stays
while that device is not attached. Without a device or a serial number the title
is `Benchside`.

**The bar** is at the top.

- On the left: the device, then one status. The device is its serial number, or
  the name that the person gave it in More, with the serial number as the
  tooltip.
- On the right, in three groups with a line between them: what opens a menu (Send,
  Mouse, Sound, View), what keeps the picture (Copy, Save), and the window's own
  (Fullscreen, More, the panel).
- Copy puts all of the target's picture on the clipboard, as large as the device
  delivers it. Save writes it to `Benchside` in the folder for pictures. The size
  in the window and what is over the picture do not matter. The file is named
  after the serial number and the time.
- The first group has an icon, a name and a small arrow down at the end. The others
  have icons only. If there is no room for the names, none is shown. An icon
  without a name has it as a tooltip.
- Without a picture only the third group is left.
- The window is at least 640x400. If the name of the device and the status do not
  fit beside the tools, they are cut, and the status keeps at least half of the
  room. The whole text is the tooltip.

**One status** is shown, the first that applies:

1. The keyboard and mouse cannot be used, or the target does not see them.
2. They are disconnected. With a button to connect them.
3. A script controls the target. With a button to take over.
4. The mouse is locked to the target, and how to get it back: with the right Ctrl
   key, on a Mac also with the right Option key, which a MacBook has.
5. The target sends no signal.
6. Changing the driver of the device needs a restart.
7. There is no sound.
8. How to start moving the target's mouse, in relative mode.
9. Caps Lock is on at the target.
10. The capture mode and the frame rate.

For 6 seconds after Copy and Save it says instead how that went. After Save there
is a button to show the file. A text from Send is told the same way: how far it is,
with a button to stop it, and then how it went. So is why a change of the driver of
the device failed.

**Without a signal** the picture is black and says so: "No signal from the target",
with what to do about it. Keys and clicks still go to the target, because one that
is asleep has no signal either. The device is not asked regularly, which disturbs
the sound: only when the stream starts, once when the picture has been black
for 5 seconds or is back for as long, and when the person asks for it with the ratio
or in "Recovery". Anything that is not black ends the message at once.

**Without a device in use** the middle of the window says what is missing: none is
attached, it was unplugged, or why it cannot be used. If several are attached, it has a
button for each. If another Benchside of the same user and version has the device, its
process is named. On Windows, a device that is not set up has the button "Set up". If
the last change of the driver of this device failed, the reason is below until the
device is in use. A restart of Windows that is still needed is said there too.

**Menus** hold what is done in one or two clicks: Send, Mouse, Sound, View,
More. Send has the combinations that the system of this computer may keep for
itself, the three lock keys, and a field for text. Until such a text is typed or
stopped, the target gets no mouse and no other keys, because one in between
would change what the rest of the text does. A lock key is marked while it is on
at the target, and the menu stays open behind it to show that. While one is
open, the target gets no mouse and no keys, so that the click that closes it
does nothing there. For 0.3 seconds more it gets no click where the menu was, as
that is the second one of a double click. It closes by itself after a
combination of keys, after a text was typed to its end and after another way for
the mouse to move, because the target is used next. The field for text is empty
then: it may have had a password. A key that is still down from before is not
the target's until it is pressed anew. The sound is off until it is turned on in
its menu, and is not received before that. More has the other devices that are
attached, if there are any: a click closes the one in use and opens that one.
They are listed when the menu is opened. On Windows More also gives the device
back to Windows, or sets it up again. It ends with About, a card in the middle
of the window with the version, the build and the licence, and a button to copy
the version. While it is open the target gets no keys and clicks. **The panel**
holds what is changed while looking at the picture, or read for longer. It is
beside the picture, 280 wide, and its button opens and closes it. It has two
tabs, the picture settings and the basic diagnostics, and opens with the one it
had last. Without a picture only the diagnostics can be chosen.

The picture settings are those of the device: brightness, contrast, saturation, hue,
sharpness, and the processing of the edges of colours. Two buttons set all of them:
"Device default", which sharpens the picture, and "Unprocessed", which is nearest to what
the target sends.

**Fullscreen** hides the bar while a target is shown. It comes back, over the
picture, when the pointer rests at the top edge for half a second with no
button held, and goes when the pointer leaves it and no menu is open. It comes
by itself for 4 seconds when the input no longer reaches the target (status 1 to 3),
and goes again, because the picture is of use without the input. On a Mac the place of
the menu bar above the window counts as the top edge, and the menu bar itself does not
come, because it would cover this one. How to get the bar back is
said over the picture for 4 seconds when fullscreen starts, and in the tooltip of the
Fullscreen button. How to get the mouse back is said there in the same way when it is
locked, also with a hidden bar.

**A hidden bar** is for a window that is only the picture. "Hide this bar" in the
View menu turns it on and off. While the pointer is within 40 of the top, a
handle hangs there, 52 wide and 16 high, with a shadow and no line. A click on it brings the bar, over the
picture, until the pointer leaves it and no menu is open. The handle is in the
middle at first and can be dragged to the side, off what the target has there. As
in fullscreen, the bar comes for 4 seconds when the input no longer reaches the target. Resting at
the top edge is only for fullscreen: in a window the pointer does not stop there.

## Size and ratio of the picture

In the View menu.

- **Size**: Fit (the default), Fill, or 0.5x, 1x or 2x in pixels of the screen per
  pixel of the target. Fill takes the width or the height of the window, so that
  nothing of it is left beside the picture. Where a pixel of the frame covers whole pixels of the screen,
  it is repeated, not filtered.
- A picture that is larger than its room follows the pointer: 40 from an edge of
  the room, or a quarter of a small room, it is at that edge of the picture.
  There are no scroll bars, and the wheel stays the target's. A locked mouse moves the picture by its steps, which is a guess:
  the target does not say where its pointer is. Pushed into a corner, both are
  there.
- **Ratio**: as on the target (the default) or as captured. The device stretches
  every picture to the capture mode, so a 4:3 screen comes out wide. The size of
  the target's screen is read when the stream starts, when the ratio is chosen
  again, 5 seconds after the picture was black for 0.7 seconds or more, as
  when the target changes its resolution, and as "Without a signal" says. Not
  regularly, because reading disturbs the sound.
- **Leave out black bars** (on at first) cuts off those that the target adds at the
  edges, also from what Copy and Save keep. It cannot be chosen while the picture has
  none.
- The ratio of the window is free. "Fit the window to the picture" removes once
  what is beside the picture.

## What the target gets

Only the active window drives a target. Its keys go there wherever the pointer is,
unless a text field has the focus or a menu is open. Its mouse does over the
picture, and a press there takes the focus from a text field. The click that
activates the window is not passed on, because it is meant for the window: a press
within 0.2 seconds after the window became active counts as that click.

## The pointer over the picture

The target's own pointer is in the picture, a little behind. So that there are
not two arrows, the pointer of this computer is a dot where it is the target's:
6 wide, white, with a dark line of 1 around it. It is the arrow again where the
mouse does not reach the target: beside the picture, over a menu, while another
window is active, while the keyboard and mouse are disconnected and while a script controls the target. A
locked mouse shows no pointer.

## What stays from one run to the next

| For each device, by its serial number | For all devices |
|---|---|
| Size and ratio of the picture | Dark colours |
| Whether black bars are left out | Volume |
| How the mouse moves | |
| Whether the bar is hidden, and where its handle is | Where the window is and how large |
| The picture settings | |
| Its name | |

- The sound is off and the capture mode is 1920x1080 at every start.
- The picture settings start at "Unprocessed", and what the person changed goes on
  top. Only those changes are kept. They apply before the first frame is shown, also with
  `benchside serve` and after `benchside picture`.
- Nothing is kept for a device without a serial number.
- The window comes back where it was, and maximized if it was so, but never
  in fullscreen. All of it is in one screen, on Windows off the taskbar: if it does not fit,
  it is moved first and then made smaller. The first start has 1280x780. On Linux
  with Wayland the system chooses the place.
- They are saved half a second after the last change and at the end. There is
  no button to save.
- If the graphics device is lost, as after an update of its driver, the window closes,
  lets go of the keys and opens again by itself, as at any other start. If it is lost
  within 10 seconds after the start, Benchside ends with an error instead.

They are in `settings.json` in the settings folder of the user, which under
`sudo` is the one who ran it. Several processes share the file, so each writes
only what it changed, one after the other: who writes has a lock on the empty
`settings.lock` beside it. What a version does not know stays in it. A file that
makes no sense is renamed to `settings.broken.json`, and an event says so.

## Colours

Added to those of the branding:

| Role | Light | Dark |
|---|---|---|
| Hover | `#EBEEF0` | `#2A3136` |
| Selected | `#ECE8F8` | `#2F2B47` |
| On accent | `#FFFFFF` | `#14171A` |
| Title edge | `#C3CACF` | `#485158` |

- Hover is behind what the pointer is over. Selected is behind what is on or
  open, with the accent as its text colour. The two tabs of the panel are the other way
  round: the row has the colour of hover, and the chosen tab that of the panel.
- On accent is the text of the one main button that a screen may have.
- Text and accent on hover and selected, and on accent, have a contrast of at
  least 5.0:1, like the colours of the branding. A test checks those that
  are used.
- A locked mouse is given back when the target no longer sees it.
- Title edge is the line at the top of the bar, below the title bar of the system,
  which is white on Windows like the bar. A bar over the picture has none.
- A box that is checked is filled with the accent.
- Light is the default. Dark is chosen in More.

## Text

| Use | Font | Size |
|---|---|---|
| Title of a message | Pretendard | 20 |
| Title of a card of the diagnostics | Pretendard | 14 |
| Body, bar, buttons | Pretendard | 13 |
| Secondary | Pretendard | 12 |
| Names, values and events of the diagnostics | Hack | 12 |

One weight. What matters less is smaller or muted, nothing is bold.

## Sizes

| What | Size |
|---|---|
| Space between things | 4, 8, 12 or 16 |
| Space between groups | 16 |
| From the edge of the window or panel | 12 |
| Menu | 220 wide, 8 inside, 4 under the bar |
| Box to check | 16 |
| Handle of a slider | 16, on a line of 4 |
| Bar | 40 high |
| Button | 28 high |
| Corner of a button | 4 |
| Corner of a menu | 6 |
| Line | 1 |
| Icon | 18, the arrow of a menu 12 |

Things in a row are level: the middle of an icon is at most one pixel from the
middle of the capitals beside it. A test checks it at four display scales.

## Icons

The icon of a tool follows its setting. Its name stays.

| Tool | Icon |
|---|---|
| Send | A keyboard, crossed out if the target does not see it |
| Mouse | A mouse if it is followed, four arrows if it moves by steps, a lock while it is locked, crossed out if the target does not see it |
| Sound | Fewer waves from half of the volume down, crossed out if off or at zero. In the error colour if the sound is on and cannot be heard |
| View | The frame for Fit, two arrows for Fill, else 0.5x, 1x or 2x |
| The panel | A dot if a picture setting differs from Unprocessed |

[Tabler Icons](https://tabler.io/icons) 3.60.0, outline (MIT). The app has only
those it uses, in `assets/fonts/tabler-icons-subset.ttf`. The script beside it
makes that file. It also enlarges 0.5x, 1x and 2x, which fill only half of their
square, and puts every icon in the middle of its square. To add one, add its code
point there and in `window/symbols.rs`, unpack `@tabler/icons-webfont` and run:

```sh
uv run assets/fonts/tabler-icons-subset.py package/dist/fonts \
  assets/fonts/tabler-icons-subset.ttf
```

## Diagnostics

Two levels. Without a device in use the basic one says why
there is none.

**Basic**, in the panel: is each part working, and if not, what is wrong?
One line each for the signal, the video, the sound, the input and the USB
connection, with what it is based on below it. Then the last event.

- OK is in the OK colour, what is wrong in the error colour. What somebody
  wanted so, like the sound being off, is muted. There is always a word.
- Counts are of the last minute, so old trouble is forgotten.
- A graph is only for what one value cannot say: when it happened. There are
  two, a bar per second for the last minute. The frame rate has one while a
  second of that minute was slow, the lost packets of the sound while there are
  any. A bar that is wrong is in the error colour. Resting the pointer on a bar
  tells its time and value.
- The signal is what the device said when it was last read. It is not read
  again for the diagnostics, because that disturbs the sound.

| Part | Wrong when |
|---|---|
| signal | There was none |
| video | No frames, less than 90% of the rate of the capture mode, or more than 1% of a minute's frames dropped |
| sound | It cannot be received or played, more than 60 packets (60 ms) were lost in a minute, or the player ran out of it more than twice |
| input | The keyboard chip is gone, the target does not see it, or a command failed |
| usb | Slower than SuperSpeed, which the video needs |

**Detailed**, in a window of its own that "All details" opens: every value with
its total and its change per second, the parts of the device with their drivers,
and the events. Keys and clicks in this window do not go to the target.

- A card for each first part of the names that `benchside state` prints: a strip
  with its title and that part, then the values, then below a line the counters
  with their total and change per second. Only the counters have these columns.
- Names are muted and values are not, except a zero of a counter. Numbers are
  aligned to the right and have separators for thousands. A value that is too
  long is below its name.
- The card "Recovery" is above the others, over the whole width. Each of its
  buttons starts a part anew that went wrong, and beside it is when that helps
  and what it costs. Each press is in the events.
- As many columns of cards as fit, at least 320 wide, over the whole width. The
  events are in a card of the same kind at the bottom.
- "Pause" keeps what is on show while the app goes on counting.
- "Black bars" tells what was found and why, and what it rests on: how many dark
  pixels are at the left, right, top and bottom of the newest frame, of the last
  second and of all frames that count, the brightest luma at each edge, and the
  luma up to which a pixel is black.
- "Reading text" tells whether the models are installed, how long the last command that
  read the text took, and how much was read since the start. The commands tell it, as
  they do the reading. Neither what was read nor what was looked for is in it or in the
  events, because reports are given to others.
- Libraries are in the events only with warnings and errors.
- The first 500 events since the start stay, and the newest 1000. An event with
  the number of those left out is between them.
- `picture.latency_ms` is from the arrival of a frame in the app to its first
  painting. The way from the target to the app, and the screen, are not in it.
  A frame that waited because the window was hidden does not count.

"Save report", in both, writes the values of the last minute and the events to
the downloads of the user as a JSON file. The values start again with every
stream, so it also has those of the last minute of the stream before, where the
trouble may have been. It has the serial number in it, and its hint says so.
