# vibecheck for agents

An MCP server and an agent skill. Agents use them to ask which claims cover a file, specify a new claim with its test, check a change before pushing, and dig into why something isn't proven. Every answer is the vibecheck CLI's own `--json`, passed through unchanged.

## MCP server

`mcp/server.mjs` needs Node 18 or later and has no dependencies. It runs the `vibecheck` binary on `PATH`, or the one `VIBECHECK_BIN` names, in the repo given by `VIBECHECK_REPO`. Without that, it uses its working directory.

Amp (`settings.json`):

    "amp.mcpServers": {
      "vibecheck": { "command": "node", "args": ["/path/to/vibecheck-cli/agent/mcp/server.mjs"] }
    }

Claude Code:

    claude mcp add vibecheck -- node /path/to/vibecheck-cli/agent/mcp/server.mjs

| Tool | CLI it runs |
| --- | --- |
| `vibecheck_status` | `vibecheck <ref> --json` |
| `vibecheck_claims_for_file` | `vibecheck covers <path>... --json` |
| `vibecheck_specify_claim` | adds a `[[claim]]` to `claims.toml`, then has `vibecheck covers` parse it. It puts the file back if the CLI rejects it |
| `vibecheck_check` | `vibecheck --json [--nothing-to-show why]` |
| `vibecheck_explain` | `vibecheck explain <ref> [--claim id] --json` |
| `vibecheck_logs` | `vibecheck logs <ref> <check>` |
| `vibecheck_history` | `vibecheck history <branch> --json` |

`ready` is true only when the CLI exits 0, which means the state is `proven_here`.

No tool runs `vibecheck review`. A reviewing agent runs it with the CLI, and writes a guide to the change for `--guide <file.json>`. The skill's "Reviewing someone else's change" section shows how.

Tests: `VIBECHECK_BIN=target/debug/vibecheck node --test agent/mcp/`

## Skill

`skills/using-vibecheck/SKILL.md` is the workflow an agent follows. It works with or without the MCP server. Install it in another repo with:

    amp skill add heimann/vibecheck-cli/agent/skills/using-vibecheck
