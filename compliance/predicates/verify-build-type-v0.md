# vibecheck verify build type, v0

`buildType`: `https://github.com/heimann/vibecheck-cli/blob/main/compliance/predicates/verify-build-type-v0.md`

Used in SLSA Provenance v1 statements whose subject is one `attestation.json` (by SHA-256). The "build" is a `vibecheck verify` run: it checks out the head commit in a clean worktree, runs the setup steps and checks from `vibecheck.toml`, and writes the signed bundle.

- `externalParameters`: `head_commit`, `base_commit`, `config_sha256` (the `vibecheck.toml` that defined the checks).
- `internalParameters`: `steps` (`id`, `kind`, `command`, `required`), `env_passed`, `caches_shared`, `platform`.
- `resolvedDependencies`: the attested tree (`gitTree`) and the repo URL with the head commit (`gitCommit`). The URL is self-reported.
- `runDetails.builder.id`: `urn:vibecheck:local-signer:<key id>`. This names a key on the machine that ran the checks, not a hosted build platform.
- `runDetails.byproducts`: every log, by SHA-256.

**No SLSA Build level is claimed.** Level 2 needs a hosted platform that signs provenance; vibecheck's key sits on the agent's own machine.
