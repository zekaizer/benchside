# The HID interface of the MS2131

What Benchside knows about it, and how. ADR 0005 says why this is the only
source for the code.

Measured on 2026-12-19 on one NanoKVM-USB (345F:2131, `bcdDevice` 31.00) on
macOS. Every statement is marked: **measured**, **standard** (the data follows
a public standard), or **open** (a guess, or not measured yet). Code must not
rely on what is open. The last section is about the Pro, which nobody here has had.

## Transport

Interface 4. Its report descriptor has one feature report of 8 bytes without a
report ID, on a vendor usage page (measured).

Both requests are the class requests of USB HID 1.11, to the interface:

| Request | `bmRequestType` | `bRequest` | `wValue` | `wIndex` | Length |
|---|---|---|---|---|---|
| SET_REPORT | 21 | 09 | 0300 | 4 | 8 |
| GET_REPORT | A1 | 01 | 0300 | 4 | 8 |

Registers are bytes with a 16-bit address. All numbers are hexadecimal, and
the address is sent high byte first (measured).

| Operation | Bytes |
|---|---|
| Read | SET_REPORT `B5 hi lo 00 00 00 00 00`, then GET_REPORT `B5 hi lo v0 v1 v2 v3 00` |
| Write | SET_REPORT `B6 hi lo v 00 00 00 00` |

- A read returns the four bytes from the address on (measured).
- A read takes about 6.5 ms, a write about 3 ms (measured).
- The read is two requests, so nothing else may come between them.
- A write changes one byte, whatever follows it in the report (measured).

### What access costs the sound

With video and sound running, at 1000 sound packets a second (measured):

| Access | Broken packets |
|---|---|
| None, 12 s | 0 |
| 45 reads, 250 ms or 1 s apart | 4 to 8 a read |
| 20 writes, 250 ms apart | 0 |
| 125 writes, 16 ms apart | 0 |
| 60 writes without a pause | 2 a write |

A running video lost nothing, but a stream that was started while registers
were read without a pause gave no frame in 4 s (measured). So registers are not to be read regularly while there
is sound: read before the sound starts, when somebody asks, or once for a reason.

## Signal

Values of more than one byte are little-endian. With the target sending
1920x1080 at 60 Hz, they are those of that timing in CTA-861 (measured):

| Address | Meaning | Value |
|---|---|---|
| E184 | Active pixels of a line | 0780 = 1920 |
| E186 | Blank pixels of a line | 0118 = 280 |
| E188 | Horizontal front porch | 0058 = 88 |
| E18A | Horizontal sync | 002C = 44 |
| E18C | Active lines | 0438 = 1080 |
| E18E | Blank lines | 002D = 45 |
| E190 | Vertical front porch | 0004 = 4 |
| E192 | Vertical sync | 0005 = 5 |
| E194 | Vertical back porch | 0024 = 36 |
| E170 | Lines of a frame | 0465 = 1125 |
| E160, 3 bytes | Length of a frame in periods of 24 MHz | 061A84 = 400004 |

They also fit 1920x1080 at 30, 50 and 120 Hz and 4096x2160 at 30 Hz, and E180
is 07 with each of them (measured). Other sizes were not tried. A target may
scale a smaller mode to 1920x1080 itself; the chip then tells 1920x1080.

E180 is 07 while there is a signal. When it goes away, it passes through 02
and ends at 00, and the sizes become 0 (E18E: FFFF) (measured). The single
bits are open. While it changes, a read can return sizes of which some are
already 0, or others wrong by a little, so one reading is not enough.

E3A0 holds the AVI InfoFrame of the target (standard, CTA-861): version,
length, checksum, then its data bytes from E3A4 on. `02 0D 65`, `52 A8 00 10`
is version 2, 13 bytes, YCbCr 4:4:4, BT.709, 16:9, VIC 16. All bytes are 0
without a signal (measured).

The chip can fail to find the signal again. Seen once, when the target went
from 60 Hz to 50 Hz while E140 to F820 were read without a pause: E180 stayed
00 with short moments of 01, although the target sent 1920x1080 at 60 Hz
again in the same colour format. A new connection of the HDMI cable, a USB
reset, a re-enumeration, a new USB configuration and 5 s of USB suspend did
not help, taking the power of the host's USB away did (measured). More than ten
changes of the rate and the size during which nothing was read went well, so
do not read while the signal changes; that the reading caused it is likely, not
proven. A running stream goes on over such a change (measured).

## Scaling

Bits 0 and 1 of F601 make the chip scale the source to the size of the capture
mode. They count when a stream starts (measured, 1280x720 with a source of
1920x1080):

| Bits 1 and 0 when the stream starts | Picture |
|---|---|
| 11, as after power on | All of the source |
| 00 | Its top left part, not scaled |
| 01 | Its top left part |

- A new stream and another mode keep the two bits (measured). A chip that
  another program has used may have them off: seen once, until its power was
  taken away.
- Written while a stream runs, bit 0 off stops the scaling of the width only,
  on brings it back, and bit 1 does nothing. If the stream started with both
  off, turning them on changes nothing until the next one (measured). So write
  them before a stream starts.
- The chip sets the other bits of F601 itself at the start of a stream; they
  differ with the source and the mode (44 to 53, measured). Write them back as
  read.
- With both bits on, sources of 1920x1080 at 30, 50, 60 and 120 Hz and of
  4096x2160 at 30 Hz were shown whole in 1920x1080, 1600x1200 and 1280x720,
  stretched to the proportions of the mode (measured).
- F604 to F607 are the widths of the source and of the mode, F60C to F60F the
  heights (measured, one pair).

## Picture settings

One byte each. Measured by changing one at a time and comparing the picture
with the one before, at 1920x1080. Y is the luma of the picture, 0 to 255; U
and V are taken from 128.

| Address | After power on | Effect |
|---|---|---|
| F6C0 | 00 | Brightness: a signed number that is added to Y. 20 gives Y + 32, FF gives Y - 1 |
| F6C1 | 80 | Contrast: Y is multiplied by value / 128 |
| F6C2 | 80 | Saturation: U and V are multiplied by value / 128; 00 is grey |
| F6C3 | 00 | Hue: turns (U, V) clockwise, with U to the right and V up, by value / 256 of a full turn |
| F6B0, bit 0 | see below | Sharpening of Y on |
| F6B4 | 7A | Its strength: 40 changes nothing, less makes soft, more makes sharp |
| F6B6, bit 0 | 1 | Processing of the colours on. Off, colour edges are softer by about 9 % |

- Results are limited to 0 to 255. Contrast comes before brightness:
  Y x contrast / 128 + brightness.
- A frame has the new values at the latest if it is the second one to arrive
  after the write (measured, 29 changes).
- With sharpening off, the picture is the same as with a strength of 40. With
  the 7A of the chip, neighbouring pixels differ 1.4 times as much.
- F6B0 is 00 after power on and becomes 01 when the first stream starts.
- A new stream in the same mode keeps all of them. A new stream in another
  mode sets F6B0 to 01 and F6C0 to F6C3 to their values after power on, and
  keeps F6B4 and F6B6. That is over when the first frame arrives, about 67 ms
  after the start; what is written from then on stays (measured, 18 starts). What
  is written before may be lost.
- The other bits of F6B0 and F6B6 are to be written as 0.

Open: F6B7 bit 0 and F6BF bit 4 change the picture a little, F6B5 from 10 on
weakens the sharpening. F6B1 to F6B3, F6B8 to F6BE, F600, F602 and F603 showed
no effect or were not tried.

## MJPEG

The frames of the MJPEG modes are baseline JPEG in 4:2:2 with Huffman tables and
without a JFIF header. Their levels are those of the YUY2 modes: black is Y = 16, not
the 0 of JFIF (measured at 1920x1080 with a black picture and ten values of the
brightness).

## The Pro

The NanoKVM-USB Pro, also sold as NanoKVM-USB 4K, is 345F:2133. None of this was
measured by us. **Reported** is what others measured on a 345F:2133, which need not
have been a NanoKVM-USB. **Analysed** comes from an analysis of the firmware that was
given to us, and was not seen on a device.

| What | How it differs | Known from |
|---|---|---|
| Feature reports | Three with IDs: 1 of 8 bytes, 2 of 63, 3 of 4095 | reported [1] |
| Commands | In report 1: `wValue` 0301, 9 bytes, of which the first is the ID. The other 8 are as above | reported [1] [2] |
| At Full Speed | One report of 8 bytes without an ID, as above | analysed |
| E170, E184, E18C | As above; followed the source from 2560x1440 to 1920x1080 | reported [2] |
| A source of 4K | Is told as 1920x2160, as HDMI can send two pixels a clock | reported [2] |
| Reading | About 8 ms; the video stops meanwhile, and eight reads lost about three frames | reported [2] |
| Video formats | Depend on the firmware: YUY2 and MJPEG, or MJPEG only | reported [3] [4] |
| Largest modes of MJPEG | 3840x2160 at 60 Hz, 1920x1080 at 240 Hz | analysed |

Open, so the program does not rely on it:

- What E180 holds. The signal of a Pro is a size that is the same twice.
- Whether F601 and F6B0 to F6C3 are the same registers. The program writes none of them
  on a Pro, so it neither changes the picture nor switches the scaling on.
- The numbers of the interfaces. They are found by their class.
- The levels of the MJPEG pictures. They are taken to be those of the MS2131, see
  above.

[1]: https://github.com/cryomachine/ms2133-webhid-flasher/issues/1
[2]: https://github.com/acupofjose/PortaCap/blob/main/docs/DECISIONS.md
[3]: https://github.com/sipeed/NanoKVM-USB/issues/129
[4]: https://github.com/aquasock/Tang-Build/blob/main/evidence/hdmi-capture-card.txt
