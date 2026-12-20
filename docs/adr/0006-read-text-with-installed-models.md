# 6. Text is read on the host, with models that the user installs

Date: 2026-12-20

## Status

Accepted

## Context

Scripts and agents have to find and wait for text on the target's screen. Nothing may
be installed on the target, so the text has to be read from the picture.

Most users do not need this, and the models are larger than the program itself. Test
PCs are often without a network. The same screen has to give the same text on every
host, or a script works on one and fails on the other.

## Decision

**The engine is `rten`, built into the program**, with recognition models of the
PP-OCR family. It is pure Rust and needs no library beside the program. The readers
of the operating systems are not used, as each gives another text; nor is
onnxruntime, which brings libraries of its own for each platform.

**The models are not part of the program.** They are installed by a command of the
user and by nothing else. Without them everything else works, and a command that
needs them ends with an error that names the command to install them.

**Only the models that the program was made for.** It holds their checksums and takes
no others, so it does not matter where they come from: the address in the program, or
a file that the user names.

**The client reads, not the owner.** The command that asks for text runs the engine
itself. The owner, which may be root, never opens a model.

**Text that was read is a guess.** The output says so, and a search takes letters that
look alike as the same.

## Consequences

- The program grows by the engine for everybody.
- A program that needs other models needs a new installation of them.
- The engine uses the processor only. Another engine for graphics processors is a new
  decision.
