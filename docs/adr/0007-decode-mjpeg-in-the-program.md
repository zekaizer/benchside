# 7. MJPEG is decoded in the program, with zune-jpeg

Date: 2026-12-20

## Status

Accepted

## Context

A NanoKVM-USB can offer modes only as MJPEG: the Pro those that are too large for
uncompressed video, and with some firmware all of them.

The window, the pictures of the command line and the reading of text all work on one
format, YUY2. A script has to see the same picture on every host.

## Decision

**A mode is streamed as YUY2 if the device offers it so, and as MJPEG only
otherwise**, because MJPEG loses details. What the device describes decides, not its
model.

**MJPEG is decoded to YUY2 right behind the USB stream**, so nothing else in the
program knows of it.

**The decoder is the crate `zune-jpeg`.** It is pure Rust and needs no library beside
the program. The decoders of the operating systems are not used, as each is another
interface and may give other pixels. libjpeg-turbo is not used, as it is C and needs
an assembler for every target.

## Consequences

- The processor of the host does the work, for every frame.
- Text in an MJPEG mode has the marks of the compression. A comparison of pixels
  needs more tolerance there.
- Another decoder, such as one on the graphics processor, is a new decision.
