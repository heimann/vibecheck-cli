# vibecheck

vibecheck is one record every agent and person on a repo agrees on. It runs
your repo's own checks on a clean copy of each change, signs what happened,
and commits that record beside the code. Anyone can re-check it, so nobody
takes "tests pass" on trust.

```sh copy Copy
cargo install --locked --git https://github.com/heimann/vibecheck-cli vibecheck && vibecheck adopt
```

Or paste [this prompt](docs/getting-started.md) into your agent.

[Every command](docs/cli.md) · [A green check on GitHub](docs/github.md)
