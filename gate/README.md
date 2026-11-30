# vibecheck-gate

There is no merge step. Agents ship whenever they like, and the claim graph
is the only gate: a change goes live only if every claim in its
`claims.toml` holds, with evidence at the trust the owner's policy asks for.
The same check runs while the agent writes, at deploy time, and again
whenever production reports what it saw.

    gate/decide   the yes/no and each claim's state, proved with Verus
                  (claim gate-decision-is-proved runs the proof)
    gate/core     pure: reads claims and evidence, applies the policy
    gate/cli      the `vibecheck-gate` command: real git and a state directory

## Who holds what

- **The owner** (a person) holds a private key the agents never see. The
  gate's state directory, outside the repo and out of the agents' reach,
  holds the owner's public key (set once by `init`), the signed policy, the
  owner's approvals, what is live, earlier live versions, and a log of
  every decision.
- **The policy** is a TOML file the owner signs. It carries a serial number;
  the gate refuses any policy older than one it has accepted, so an old,
  looser policy cannot be replayed. An agent cannot edit it in place either:
  the signature would no longer match, and then nothing ships.
- **Agents** write code, claims and evidence in the repo, and run `check`.

## Commands

    vibecheck-gate keygen <dir>                         owner: make a key pair
    vibecheck-gate init <owner.pub>                     set the owner key, once
    vibecheck-gate sign-policy <policy.toml> --key <k>  owner: sign a policy
    vibecheck-gate policy <policy.toml> <policy.sig>    install it
    vibecheck-gate sign-approval --key <k> <item>...    owner: approve an exact edit
    vibecheck-gate approve <approval.json>
    vibecheck-gate check [<rev>] [--json]               write time; changes nothing
    vibecheck-gate ship <rev> --deploy <command>        deploy time
    vibecheck-gate observe <record.json> --rollback <command>   runtime
    vibecheck-gate recheck --rollback <command>
    vibecheck-gate status

`--state <dir>` (or `$VIBECHECK_GATE_STATE`) picks the state directory.
Deploy and rollback commands get the commit in `$VIBECHECK_GATE_COMMIT`.

## What the gate asks of a change

Shipping `rev` needs all of these, decided by the proved function in
`gate/decide`:

1. The policy carries the owner's signature, at or above the highest serial seen.
2. `claims.toml` parses, and lists at least one claim.
3. Every claim **holds**: valid evidence for this exact claim definition and
   the code it depends on, with every strength label the claim and the
   policy's rules ask for, at the policy's trust (self-signed, countersigned
   by a pinned ledger's receipt, or re-run by it), nothing broken, and every
   claim it `needs` holding. Claims that need each other in a loop never hold.
4. A valid passing run bundle for this exact tree, unless the policy turns that off.
5. Every changed protected file, every new, redefined or removed claim, and
   every retired record has the owner's approval for its exact content
   (`retire-record <claim> <sha>` for a record, when the policy holds
   `retired`).
6. Every changed file the policy wants covered is named by some claim.
7. No evidence that is live, or retired, was removed or edited. The one way
   out of `.vibecheck/evidence/` is `vibecheck evidence retire`: the same
   files under `.vibecheck/retired/`, with a reason in `retired.txt`. A
   retired record never counts as holding; one that says broken still
   counts as broken. A record that cannot be checked but says it was made
   for other code or another wording of its claim reads out of date and
   does not block.
8. The change builds on what is live, so shipping it removes nobody's work.

Open review notes never block. A reviewer's note such as "no claim tests the
new code in 3 files" is listed under READY or NOT READY as "N review notes
open (not counted)", and a change may ship with notes open. A review counts
only through its evidence record: a break the tests missed makes its claim
broken under rule 3. dmeh decided this on Nov 30, 2026, because nobody can
close a note like that, so blocking on one would hold up every change that
touches untested code.

`ship` holds a lock on the state directory, so two ships never interleave.

At runtime, `observe` stores production's evidence and asks again about what
is live. If a live claim is now broken, the policy decides: roll back to the
newest earlier version whose claims all hold with what is known now, or
flag it. If the rollback step fails, nothing changes and `recheck` tries again.

## Example policy

    version = 0
    serial = 3
    trust = "countersigned"           # self-signed | countersigned | re-run
    ledger_keys = ["<base64 ledger key>"]
    require_bundle = true
    protected = ["claims.toml", "vibecheck.toml", "gate/**"]
    coverage = ["src/**"]
    hold = ["added", "changed", "retired"]
    on_violation = "rollback"         # or "flag"

    [[rule]]
    paths = ["src/billing/**"]
    require = ["reviewed"]
    trust = "re-run"

## The simulation

`gate/core/src/sim` runs eight agents shipping to one in-memory repo through
one gate, from a seed. Three are honest. The others ship without evidence,
sign "holds" for code whose test fails, edit countersigned "broken" records,
tamper with `claims.toml`, `vibecheck.toml` and the policy, or delete live
evidence. Production watches what is live and reports bugs no test catches.
Deploys and rollbacks fail some of the time. After every step it checks that
no bug a test catches is live, no unapproved edit is live, the policy in
force is the owner's latest, and code production saw break is not still
live. `cargo test` runs 60 seeds; set `VIBECHECK_GATE_SIM_SEEDS` for more.
A control run with a policy that trusts self-signed evidence fails those
checks, which shows they can fail.

## Not done

- Nothing here is wired into a real deploy.
- Proof claims (`[claim.proof]`) are judged like any other kind; the gate
  does not check the pinned statement itself.
- Runtime app signatures inside source logs are not re-checked here;
  `vibecheck evidence add` is meant to do that.
