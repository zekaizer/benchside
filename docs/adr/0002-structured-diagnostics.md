# 2. Structured diagnostics: typed metric snapshots and tracing events

Date: 2026-12-19

## Status

Accepted

## Context

Faults of a capture device come and go. They can be studied only if values and events
are kept while they happen. Text that every component formats by
itself cannot be compared over time or read by a script.

A request to the device can disturb the stream that is being watched.

## Decision

- Components report typed values under stable names. They do not format text and do
  not compute rates. The app takes snapshots and derives every rate from two of
  them, in one way.
- Reporting reads only what the component already holds. Diagnostics never cause a
  request to the device.
- Events are structured and go through `tracing`. Libraries only emit them; the app
  decides what is kept.
- The window, `benchside state` and saved reports show the same snapshot. Each
  names the build.

## Consequences

- A new value is added in one place and appears in every output.
- Every crate that reports events depends on `tracing`.
- The names of the values are read by scripts, so renaming one breaks them.
