# 4. Direct USB is the only path to the device

Date: 2026-12-19

## Status

Accepted. Supersedes the part of ADR 0001 that keeps the OS drivers on macOS.

## Context

On macOS the device can also be reached through the drivers of the system, and then
without root.

Two paths mean two ways to find, open and pair every function of the device, and an
abstraction over both that nothing else needs.

## Decision

Benchside reaches a NanoKVM-USB over Direct USB only, on every platform. There is no
interface for choosing between paths.

Playing sound on the host and drawing still go through the OS.

## Consequences

- There is one code path to test on each platform.
- On macOS nothing works without root, or an entitlement that Apple grants. On
  Windows nothing works until WinUSB is bound.
- A fault of Direct USB cannot be told from one of the device by switching paths.
