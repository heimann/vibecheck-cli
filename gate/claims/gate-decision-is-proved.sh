#!/bin/sh
# Claim `gate-decision-is-proved` (claims.toml). Kept in its own file so
# vibecheck can copy it onto the old code and see it fail there.
set -u
cd "$(dirname "$0")/../.."
if [ ! -f gate/decide/src/lib.rs ]; then
  echo "CLAIM-FAILED: this code has no proved gate decision"
  exit 1
fi
# scripts/verus-verify.sh reads Verus's results from its output, and Verus
# prints none when cargo finds the crate already built. Forget this crate's
# build record (in the untracked cache) so it is proved every time.
rm -rf target/verus/*/debug/build/vibecheck-gate-decide target/verus/*/debug/.fingerprint/vibecheck-gate-decide-*
if ! ./scripts/verus-verify.sh gate/decide; then
  echo "CLAIM-FAILED: Verus did not accept the gate decision's proof"
  exit 1
fi
