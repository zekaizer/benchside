# 3. Automation interface: one owner process, the CLI as the contract

Date: 2026-12-19

## Status

Accepted

## Context

Scripts have to see the target's screen, send input and get a result they can branch
on, also while a person has the window open.

Only one process can have a NanoKVM-USB open. On macOS it runs as root while the
scripts run as the user. On Windows the scripts may come from another session of the
same user, such as ssh.

## Decision

**One owner, many clients.** The process that opens the device owns it: the window,
or `benchside serve` without one. Every other command is a client of an owner and
never opens a device. All of them are one program.

**One owner per device.** It is named by the serial number of the capture chip. If
there is one device, or one owner, it is used. If there are several, one has to be
named: Benchside never picks one by itself.

**Local only.** Clients connect through a Unix socket or a named pipe. Nothing
listens on the network, not even on localhost, which other users and web pages can
reach. Remote use goes through ssh.

**For the user who started the owner.** Under `sudo` that is the one who ran it, not
root. Because the owner may be root, it never reads or writes a path that a client
names.

**The CLI is the contract.** Names of commands, options, `--json` output and these
exit codes stay compatible:

| Code | Meaning |
|---|---|
| 0 | Done; for `wait`, the screen is as asked |
| 1 | `wait`: the time is over |
| 2 | Error |

The protocol between client and owner is not part of it. It carries a version, and
different versions refuse each other.

**A command returns when its work is done**, and fails if the keyboard chip did not
take the input. The input of one command is never mixed with that of another or of
the window.

## Consequences

- Any program of the same user can see the target's screen and type on it.
- That the chip took the input does not mean that the target acted on it.
- A device without a serial number of its own cannot be named.
- On Windows the one program has to be a console program.
