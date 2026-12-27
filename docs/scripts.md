# Scripts

The Benchside that has the device also takes commands from scripts of the user who
started it, and so from any program of that user. Under `sudo` that is the one who ran
`sudo`. Commands of other users do not find it. It is the window, or `benchside serve`
where no window is wanted:

```sh
sudo ./benchside serve
```

The `sudo` is for macOS. Leave it running, and use another terminal for the commands.
These open the Start menu of Windows and click a pixel of the screenshot:

```sh
./benchside key win --wait 300ms
./benchside screenshot now.png
./benchside mouse click 832 540 --wait 300ms
./benchside type 'hello'
```

A script for `sh` that starts `serve` itself has to wait until the device is in use. From
then on `mode` ends with 0. `sudo -v` asks for the password first:

```sh
sudo -v
sudo ./benchside serve &
for i in $(seq 30); do ./benchside mode >/dev/null 2>&1 && break; sleep 1; done
```

If the device is still not in use after 30 tries, the next command fails and tells why.

Ctrl+C ends `serve`. On macOS and Linux so does `kill` with the number of the process,
which `./benchside devices` prints; what was started with `sudo` needs `sudo kill`. Both
let go of every key and button first; `kill -9` does not, nor does ending the process in
another way on Windows.

| Command | Does |
|---|---|
| `devices` | Lists the devices in use |
| `screenshot FILE` | Saves the target's picture as a PNG |
| `key KEYS...`, `type TEXT` | Presses keys, types on a US layout |
| `mouse move\|by\|click\|press\|release\|wheel` | Drives the mouse |
| `release` | Lets go of every key and button at once, and ends input that another command is sending |
| `connect`, `disconnect` | Takes the keyboard chip, or leaves it to other programs |
| `window-input on\|off` | Lets the person at the window control the target, or not |
| `mode`, `mode 1920x1080@30` | Lists the capture modes, or changes to one |
| `picture`, `picture --brightness 10` | Shows how the device changes the picture, or sets it |
| `wait match\|differ FILE`, `wait change`, `wait stable TIME` | Waits for the screen |
| `text`, `wait text TEXT` | Prints the text on the screen, or waits for one |
| `ocr install`, `ocr remove` | Installs or deletes the models for that |
| `state` | Prints the diagnostic values |
| `--version` | Prints the version and the build |

A command ends with 0 once the keyboard chip took the input or the screen is as
asked, with 1 when the time of a `wait` or `--wait` is over, and with 2 on an error.
`benchside help` has all options.

If the target does not see the keyboard and mouse, as with its USB cable unplugged,
`key`, `type` and `mouse` still send the input, because one that sleeps can wake from
it. They end with the same codes, and the standard error tells so. The input that wakes a
target may be lost.

## See what an input did

The picture shows what an input did about 0.1 s after the command has ended, and a
`screenshot` waits for that. Slower programs need more: `--wait 300ms` behind `key`,
`type` or `mouse` ends the command once the picture has changed and then stayed the same
for 300 ms. That is longer than the delay and shorter than the blinking of a cursor,
except on a Linux text console, where it changes every 200 ms: use `--wait 150ms`
there. The command ends with 1 if the input was sent and nothing changed within 3 s, or
the picture did not come to rest within `--timeout`; the standard error then tells which,
and where the picture last changed. The options of `wait` below go with it too.

It prints where the picture changed, up to eight parts with the largest first, as
`--region` takes them. `--save now.png --crop` saves only the first of them:

```sh
./benchside key win+r --wait 300ms --save now.png --crop
9,732,529,294
```

The target's pointer is in the picture too: a click at another place ends with 0 also if
only the pointer moved. After a `mouse move` to that place, `mouse click --wait 300ms`
tells what the click did.

## Keys and text

`benchside key --help` lists the names of the keys. Keys are typed as they are, so a
target that is set to another language than English writes something else.
`type` turns the target's Caps Lock off for a text with letters and then on again. If it
does not go off, that is an error, and nothing is typed.
Text with a character that a US keyboard does not have is an error, and none of it is
typed. What `key --hold` or `mouse press` holds stays down after the command, until
`release` or `type`, which releases all before it starts, or until Benchside ends. If
the target did not get the whole input, nothing stays down; if only the `--wait` behind
it failed, as the standard error then tells, it does. If Benchside crashes or is ended
with `kill -9`, a key may stay down until it runs again, and a button until the next
`mouse move`.

`benchside state` tells which lock keys are on at the target, as `input.caps_lock`,
`input.num_lock` and `input.scroll_lock`; they count only while `input.target_connected`
is true. Without Num Lock `kp0` to `kp9` move the cursor on Windows, for example.

## Wait for the screen

What comes later than `--wait` can tell, such as the window of a program that starts
slowly, is for `wait change`: it ends once the picture has changed since it began and
then stayed the same for 300 ms. Directly behind an input, that is what the input itself
does, such as close a dialog. So let `--wait` see that first, and compare with its
picture, which also misses nothing between the two commands:

```sh
./benchside key enter --wait 300ms --save before.png
./benchside wait differ before.png --still 300ms
```

Both print where, too. If the window can be there before the first of them ends, wait
for something in it, with `wait text` or `wait match`. Do so too where a cursor blinks,
as on a Linux text console: that alone ends a `wait change`.

Without a signal from the target, as while it restarts or sleeps, `screenshot` is an
error, and a `wait` goes on until there is one. If there is none when its time is over, it
ends with 2, not with 1, and saves nothing. The signal counts as gone once the picture has
been black for about 5 s: until then a `screenshot` is black, and `wait stable 2s` ends
with 0. `key space --wait 300ms` behind a target that sleeps ends once it shows something.

`--region` limits a `wait`, and a `screenshot`, to a part of the picture. A clock or a
blinking cursor is a change too: `wait differ` would end at once and
`wait stable` never. Name the parts to look at or the ones to leave out, as often
as needed. The first of these leaves out a clock:

```sh
./benchside wait differ before.png --ignore 1480,0,184,36
./benchside wait stable 2s --region 0,0,800,600:2 --region 900,200,400,300
```

`before.png` is of the whole picture. Take it before the script acts, and no change is
missed between two commands. Every region is judged by itself: `match` and
`stable` need all of them, `differ` one. `:2` lets 2 % of the pixels of that region
differ; `--tolerance` does so for the regions without their own. Differences as small
as the noise of a source never count.

## Small pictures and saved ones

A whole picture is large for a program that pays for what it looks at, such as an
agent. `screenshot --shrink 2` makes it two times smaller in both directions; for
`mouse`, multiply a place in it by 2. `wait match` and `wait differ` cannot compare with
such a picture: take one without `--shrink` for them.

`--save after.png` keeps the picture that ended the `wait`, or the last one when the
time is over. A `screenshot` behind it could already show something else. It is all of
the picture unless `--save-region X,Y,WIDTH,HEIGHT` or, where something changed,
`--crop` is there too; `--shrink 2` goes with each of them.

## Text on the screen

Benchside can read Latin letters and Korean from the picture. The models for it are not
part of the program. Install them once, as yourself and without `sudo`: 50 MB from
Hugging Face, or with `--from` from a folder:

```sh
./benchside ocr install
./benchside ocr install --from models
```

It prints the folder in which they are. For a computer without a network, copy that
folder from another one, or download the files that `benchside ocr install --help` lists;
their names do not matter. `ocr remove` deletes them.

`text` prints a line for each line of text:

```sh
./benchside text --region 0,0,960,540
./benchside wait text "login:" --timeout 2m
204,388,71,20
```

`wait text` ends once the text is in one line of the screen, and prints where; the line
around it, as it was read, goes to the standard error. If the time is over, so does the
line most like it. Its options are those of the other waits, and `--new`.

A part of a word or a number is enough: `ok` is found in `Looking`, and `7` in `17`. So
wait for more of the line, such as `status: ok`. A single letter or digit is often found
where it is not, because another one or an icon can look like it.

A text that was there before counts too, such as the command that was typed. With `--new`
it does not, also if it scrolls. Nor does what comes in the first half second of the
wait, so use it for what takes longer:

```sh
./benchside type 'flash.cmd & echo done'
./benchside key enter
./benchside wait text done --new --timeout 5m
```

A text that a window or a menu covered for a while is not new after that. One that was
erased or overwritten is, when it comes again. Output that repeats itself can be mistaken
if nearly a whole screen of it comes between two readings: then wait for something that
is different each time, such as a number (`echo done 7`).

A text that comes and goes while a picture is being read is missed; `--region` makes the
reading shorter. A label that goes over two lines is not found: wait for one of its
lines. `text --json`
has the place of every piece of text, and how sure it is.

What is read is a guess: 0 and O, or 1, l and I, are easily mixed up, and spaces get lost.
`wait text` takes them as the same, leaves out spaces and upper or lower case, and takes
what is nearly as likely as what was read, so one other letter may be in it. But the end
of one word and the beginning of the next are not one word: `ok` is not found in
`to keep`. Nor are two numbers one number: `100` is not found in `10 0`. Nor are letters
within a word taken for a number, unless they could well be one: `100` is not found in
`Looking`. It also
finds a backslash on Korean Windows, which draws a ₩ that `text` prints as W or #.
Do not rely on a number that `text` prints without looking at the picture.

A whole screen of text can take seconds on a slow computer. `--region` makes it less, and
a wait reads again only the lines that changed.

## Picture

The device scales the target's screen to the size of the capture mode, also if
that changes its proportions.

The device can also change the picture itself, such as sharpen it. Benchside starts
with the picture nearest to what the target sends. What `benchside picture` sets is kept
for this device, by its serial number: the next `serve` and the window have it too, and
a PNG from before may no longer match. `benchside picture --reset` undoes all of it,
also what was set in the window.
