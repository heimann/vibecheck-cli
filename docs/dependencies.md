# Dependencies

The spec asks for few, audited dependencies, each listed with its reason.
Versions are pinned in `Cargo.lock`; the full tree has about 58 crates,
mostly the RustCrypto and serde families.

| Crate | Used by | Why |
|---|---|---|
| `vstd`, `verus_builtin`, `verus_builtin_macros` (pinned `=0.0.0-2026-11-22-0344`) | `vibecheck-result` | Let the Verus-proved result function compile with plain `cargo build`, so the binary runs the exact code that was proved. Must match the Verus release in `AGENTS.md`. |
| `vstd` (feature `alloc`) | `examples/health/core` | The same pin as above, with `Vec` specs, so the sample's records store can be proved. |
| `serde` | core, `proofs`, `examples/health/service` | Typed config and bundle structs with `deny_unknown_fields`. |
| `serde_json` | core | Bundle parsing and canonical serialization (keys sorted, no whitespace). |
| `toml` | core, `proofs` | Parsing `vibecheck.toml`. |
| `ed25519-dalek` | core, `proofs` | The signature primitive. Trusted, not proved (spec). Uses `verify_strict`. |
| `sha2` | core | Tree-independent hashes: logs, config, key ids. |
| `base64` | core | Encoding keys and signatures. |
| `libc` | shell only | `kill(2)` on a process group, so a timed-out or interrupted check's children die too, and `sigaction(2)`, so Ctrl-C cleans up instead of leaving the worktree. These two blocks are the only `unsafe` in the workspace. The core also reaches `libc` indirectly through `cpufeatures` (CPU feature detection in the crypto crates). |
| `vibecheck-sim` (no default features) | `gate/core` | Recomputes a `simulation` record's numbers with the simulation part's own `summarize`, so the gate and the simulation part read a driver log the same way. Only its pure parts. |

Argument parsing, RFC 3339 formatting, and hex are hand-written to avoid
more dependencies.

The core's full dependency closure is pinned in
`crates/vibecheck/tests/core_purity.rs`; a new crate reaching the core fails
that test until it is reviewed and listed there.

`adopt/` (`vibecheck adopt`), `proofs/` (`vibecheck-proof`) and `examples/health/` add no new crates;
they reuse the ones above through the workspace. `adopt/` reads GitHub's
YAML with its own small reader (`adopt/src/yaml.rs`) rather than adding a YAML crate.
