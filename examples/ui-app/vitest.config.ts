import { defineConfig } from "vitest/config"

// Print what passing tests log too: vibecheck reads the number of generated
// cases from a `vibecheck-inputs: N` line.
export default defineConfig({ test: { silent: false, testTimeout: 60_000 } })
