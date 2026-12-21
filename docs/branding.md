# Benchside branding

Approved 2026-12-19.

## Basics

- Name: **Benchside**.
- Main use: operating test targets (DUTs) on a bench, by hand and from scripts or CI.
- Hardware is stated as "for NanoKVM-USB". The product name does not contain "NanoKVM".
- No Sipeed marks or logos.
- UI font: Pretendard (embedded, SIL OFL 1.1).

## Wording

| Use | Text |
|---|---|
| Tagline | See and drive the machine on your bench. |
| One line | Benchside is a desktop client for NanoKVM-USB that shows a test target's screen and sends it keyboard and mouse input, by hand or from a script. |
| Korean one line | Benchside는 NanoKVM-USB로 테스트 대상 장치의 화면을 보고 키보드·마우스를 조작하는 데스크톱 앱입니다. 손으로도, 스크립트로도 씁니다. |
| Affiliation | Benchside is an independent project. It is not affiliated with or endorsed by Sipeed. |

Terms, used the same way in the UI, the CLI and the docs:

- **target**: the machine being operated. Not "remote", "client" or "slave".
- **host**: the machine that runs Benchside.
- **device**: the NanoKVM-USB itself.

Voice: short and factual. Errors say what failed and what to do next. No exclamation marks, no superlatives.

## Names in code and on disk

| Where | Name |
|---|---|
| Prose, and in the titles of the windows | `Benchside` |
| Binary, app crate, CLI | `benchside` |
| Build ID variables | `BENCHSIDE_BUILD`, `BENCHSIDE_BUILD_ID` |
| Output files | `benchside-*` |

- Written "Benchside": one word, capital B only. Not "BenchSide" or "Bench Side".
- Library crates keep their functional names (`ms2131`, `ch9329`, ...). They describe the part, not the product.
- UI text that means the hardware keeps saying "NanoKVM-USB".

The names, the icon and the colours are in use. How the window is laid out is in
[design.md](design.md).

## Colour

Neutral greys, so the target's picture stands out, and one violet accent kept apart from the status colours.

| Role | Light | Dark |
|---|---|---|
| Background | `#F6F7F8` | `#14171A` |
| Panel | `#FFFFFF` | `#1D2226` |
| Text | `#1A1E21` | `#E6E9EB` |
| Muted text | `#5A646B` | `#9AA4AB` |
| Accent | `#6447C2` | `#A99AF2` |
| OK | `#1F7A3F` | `#5BBF7A` |
| Warning | `#8A5A00` | `#E0A83A` |
| Error | `#B3322B` | `#F07A72` |
| Divider | `#D5DADD` | `#343B41` |
| Video edge | `#7C868D` | `#76818A` |

- Light is the default, because target screens are usually light. Dark is an option.
- Accent marks what the person chose or opened, what has the focus, and the one main button of a screen. It never means a status: that a setting differs or the mouse is locked is said by an icon, a dot or words.
- The video always has an edge line in the video edge colour. Without it, a white target screen blends into the light theme (1.07:1).
- Status is never shown by colour alone. A word goes with it.
- Every text, accent and status colour has a contrast of at least 5.0:1 on both the background and the panel of its theme (calculated; WCAG AA asks 4.5:1). The video edge has at least 3.4:1 against the background, a white target and a black target.

Why violet: teal is too close to the OK green and, with red-green colour blindness, to muted text. Blue works as well on the numbers, but many remote-control apps are blue.

## Icon

A large target screen and a smaller, dimmer host screen face each other, and the pointer crosses from the host to the target.

In `assets/icon/`:

- `benchside.svg`: the source for 20 px and up.
- `benchside-16.svg`: the source for 16 px. Flat, with a simpler pointer.
- `benchside-256.png` (window), `benchside-macos-512.png` (Dock, with a margin), `benchside.ico` (Windows file and window icon, 16 to 256 px, with the sizes for every scaling up to 500 %): rendered from the SVGs with Chromium. Render them again when an SVG changes.
- A one-colour version (macOS menu bar) is not drawn.

Avoid: Sipeed or NanoKVM shapes, a photo-like device, a generic play or camera symbol.
