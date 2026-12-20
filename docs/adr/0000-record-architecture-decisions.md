# 0. What an ADR is for, and what it holds

Date: 2026-12-20

## Status

Accepted

## Context

A record is of use only if it can be trusted without comparing it with the code.
Usage, implementation and measurements change without a decision, so a record that
holds them goes stale, and has to be edited although nobody decided anything.

## Decision

**Most decisions get no ADR.** One is written only for

1. the choice of a library, a framework or a toolchain,
2. a change of a public interface or contract, or
3. a structure that is hard to undo.

If that is in doubt, the maintainer is asked before one is written. Nothing else is
written into an ADR: not how to use it, how the code works, what was measured or what
is left to do.

**A sentence belongs in an ADR only if it stays true until somebody decides
otherwise.** One that a change of the code or a new measurement can make false does
not.

**No history.** A record does not tell what was there before, what was tried or how
the decision came about. It gives the reasons that hold now.

**Form.** One decision a record, in `docs/adr/NNNN-title.md`, at most 400 words:

- *Status*: Proposed, Accepted, or Superseded by another record, and which part.
- *Context*: only what would have led to another decision if it were different.
- *Decision*: what holds from now on. A rejected alternative gets one sentence.
- *Consequences*: what it costs and what it obliges to. No list of work.

**An accepted record is not edited.** A record is written before the code, as
Proposed, and can change until the maintainer accepts it. From then on only its
status changes. Another decision is a new record that supersedes the old one, or a
part of it. Records are not merged, and numbers are not used again.

## Consequences

- A record that needs more than 400 words holds two decisions, or something that
  belongs elsewhere.
