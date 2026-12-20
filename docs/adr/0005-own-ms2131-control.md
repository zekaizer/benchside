# 5. The MS2131's settings and signal are driven from our own description

Date: 2026-12-19

## Status

Accepted

## Context

The timing of the target's signal, the picture settings and the scaling of the MS2131
can be reached only through its vendor HID interface, which has no public
documentation.

The existing open implementation, libre213x, is GPL-2.0-only. Linking it would put
the whole program under that license, and Benchside is MIT.

## Decision

Benchside talks to the interface with its own code, written from
`docs/ms2131-hid.md` and nothing else.

- The description comes from recorded USB traffic, measurements on a device and
  public standards. It names what was not measured, and the program does not rely on
  that.
- Whoever writes the code does not read libre213x, nor code that was written against
  it.

## Consequences

- The program has no GPL part.
- The description has to be extended by measurement before a new register is used.
- The description holds only for the devices that were measured.
- The separation lowers the risk of a claim of derivation. It is no legal opinion.
