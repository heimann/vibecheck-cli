#!/bin/sh
# Claim `proof-evidence-cannot-be-faked`. On code without vibecheck-proof,
# nothing turns proofs into evidence or rejects faked ones, so the claim is
# false there; say so plainly instead of letting cargo fail on a missing
# package. Any other failure (a build error) does not print CLAIM-FAILED.
set -eu
if ! cargo metadata --no-deps --format-version 1 --locked | grep -q '"name":"vibecheck-proof"'; then
  echo "CLAIM-FAILED: there is no vibecheck-proof here, so nothing checks proof evidence"
  exit 1
fi
exec cargo test -p vibecheck-proof --test tampered_proof --locked
