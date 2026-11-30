# Retro style

vibecheck's web app and CLI share a small Commodore 64 look: fun, not loud,
and readable with colour off. The source of truth is
the web app's `web/src/theme/Retro.ts`, in the server repo.

## Palette

| Role | Hex | 16-colour ANSI |
| --- | --- | --- |
| text | `#e6e1ff` on the web; the CLI keeps the terminal's default foreground | default |
| dim | `#7869c4` | 90 |
| frame | `#40318d` | 34 |
| panel | `#1b1546` | (web only) |
| background | `#0e0b24` | (web only; the CLI leaves the terminal's) |
| holds | `#9ae29b` | 92 |
| weak | `#ede171` | 93 |
| broken | `#cb7e75` | 91 |
| stale | `#c79a59` | 33 |
| unproven | `#9d9d9d` | 90 |
| blocked | `#b67dc0` | 95 |
| can't tell | `#cb7e75` bold | 1;91 |
| trust and ledger words | `#6abfc6` | 96 |

No colour when `NO_COLOR` is set or output isn't a terminal.

## Words

States are an ASCII glyph and an uppercase word, everywhere:
`[+] HOLDS`, `[~] WEAK`, `[X] BROKEN`, `[.] STALE`, `[ ] UNPROVEN`,
`[#] BLOCKED`, `[-] RETIRED`, `[?] CAN'T TELL`.

Strengths are CHECKED, SHOWN, SHOWN BROADLY, REVIEWED, PROVED, OBSERVED, and
are always followed by a trust word: SELF-SIGNED, COUNTERSIGNED, RE-RUN.

## Frames

    +-[ VIBECHECK ]------------------------------------+
    | [+] HOLDS     docking-seal-before-pressure       |
    |     SHOWN / COUNTERSIGNED                        |
    +--------------------------------------------------+

Screens do not end with `READY.`: READY is the gate's word for a change that
can ship, so it never follows a failed run.

## Sound and motion

- Sound is off until the reader turns it on (the web remembers the choice).
  Cues are a few quiet square-wave notes: boot, select, holds, broken,
  can't tell, export. The CLI's only echo is an opt-in terminal bell on
  BROKEN and CAN'T TELL.
- The web shows a short boot screen once per tab, skipped by any key or
  click and never shown when the reader prefers reduced motion. The CLI
  never delays output for animation.
