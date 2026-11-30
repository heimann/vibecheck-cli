#!/bin/sh
# Claim `gate-ships-only-proven-changes` (claims.toml). Kept in its own file so vibecheck can copy it
# onto the old code and see it fail there.
set -u
if ! cargo metadata --no-deps --format-version 1 --locked 2>/dev/null | grep -q '"name":"vibecheck-gate"'; then
  echo "CLAIM-FAILED: this code has no gate, so a change can go live without every claim holding at the trust the owner's policy asks for"
  exit 1
fi
if ! cargo test -q --locked -p vibecheck-gate --test end_to_end -- write_deploy_and_runtime unapproved_claim_edit_and_bundle_requirement; then
  echo "CLAIM-FAILED: a change can go live without every claim holding at the trust the owner's policy asks for"
  exit 1
fi
