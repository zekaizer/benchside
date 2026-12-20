# 1. Direct USB owns every NanoKVM-USB function by default

Date: 2026-12-19

## Status

Accepted. ADR 0004 supersedes the part about the OS drivers on macOS.

## Context

A NanoKVM-USB is a hub with two devices: the MS2131 capture chip (video, sound and
a vendor HID interface) and a CH343 serial adapter that leads to the keyboard and
mouse chip.

Each function can be reached through the drivers of the OS, or directly from user
space over USB. The functions are not independent: HID requests to the MS2131
while it streams can cost sound packets, whichever process sends them. Only an
owner that sees video, sound and HID together can schedule around that. The OS
drivers also name devices by port or by localized text instead of their USB
identity, and tell nothing about the transfers.

## Decision

Benchside reaches all functions of a NanoKVM-USB directly over USB (`nusb`), on
every platform, from one owner per device. The CH343 is driven as a CDC-ACM device
and not through a serial port of the OS.

On Windows, Benchside binds WinUSB to the device, and gives the OS drivers back on
request.

On macOS the OS drivers stay as a second path, for comparison.

## Consequences

- Devices are told apart by serial number and USB position on every platform.
- On Windows no other program can use the device while WinUSB is bound, such as
  the browser client of the NanoKVM-USB. Binding needs an administrator.
- On macOS taking the device from the system's drivers needs root.
