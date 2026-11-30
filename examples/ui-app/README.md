# Shelf: UI claims checked through vibecheck

Shelf is a small reading list built with [Effect UI](https://ui.effect.website):
collections, an offline outbox that syncs, and two accounts sharing one
device. It is here to answer one question: which promises about a user
interface can vibecheck give real evidence for?

    pnpm install
    pnpm exec vite                  # the app, over an in-memory server
    pnpm exec vitest run            # Play, exhaustive and randomized checks
    node test/browser/real-click.mjs            # real clicks in Chromium
    node scripts/claims.mjs --base origin/main  # each claim, old code vs new

## The claims

`claims.toml` here states them in the shape of the claims and evidence
contract. vibecheck reads only the repo's top-level `claims.toml`, and these
came with the app, so they couldn't be shown failing on code where the app
didn't exist. `scripts/claims.mjs` stands in for vibecheck for them.
`item-moves` came later as its own change, so it lives in the top-level
`claims.toml`, and `vibecheck verify` itself showed it failing on the old
app and passing on the new. It runs each claim's test on the new
code and, for a new claim, on the old code with the test copied in. It then
labels strength by the contract's rules.

| Claim | Evidence | What it checks |
| --- | --- | --- |
| collection-opens | Play test | Clicking a collection lists its items and no others |
| offline-edit-kept | Play tests + `Story.explore` | Every order of up to 8 user actions and sync results (8,723 distinct states). An edit leaves the outbox only once the server's reply holds its latest version, and every item stays on screen |
| own-items-only | `Story.check` | 500 random stories of up to ~100 steps, with the real view drawn after every step. No text or attribute shows another account's items |
| item-moves (top-level `claims.toml`) | Play tests | A move files the item, and offline moves reach the server in order |
| real-click-opens-collection | headless Chromium | A real click on each collection lands and opens it, at 1280 and 390 px wide |

## Five agent changes, run through `vibecheck verify`

Each was a one-line or two-line commit on top of the finished app.

| Change | Looks like | Actually | vibecheck |
| --- | --- | --- | --- |
| Key move edits by item id "like new items" | a tidy-up | Move an item, then move it again while the first move is still syncing: the first sync's reply also clears the second move, and the item silently stays where it was first moved | **fail**: the exhaustive search finds the 4-step path |
| A successful sync empties the outbox | a simplification | Edits made while a sync runs are lost | **fail**: exhaustive search |
| Simplify the pending-edit lookup | a simplification | One account's unsynced items show to the other after switching | **fail**: randomized stories. Before the stories were lengthened, they missed this |
| Sticky header | CSS only | The header's padding covers the collection buttons, so clicks miss | **fail**, but only from the real-browser check. Every Play test passed |
| Lower the search depth "to keep it fast", plus the first bug | a speed fix | Hides the first bug | **pass**. The claims step sees 66 cases instead of 8,723 and marks the claim weak, but it is advisory |

## What works for UI claims

- **State logic is fully checkable.** Every state change in Effect UI goes
  through one pure function, so `Story.explore` can try every order of
  events and sync results. It returned the shortest failing path every time.
  This is the strongest UI evidence here, and it caught the subtle bug.
- **What the user sees can be checked against the state.** Drawing the real
  view for each explored or generated state turns "the user sees X" into an
  assertion, without a browser.
- **Play tests make "fails before, passes after" cheap.** A missing button
  or a wrong heading fails with a clear `HtmlPlay.` assertion line, which a
  claim's `fails_with` can match.

## What doesn't (yet)

- **Layout and real input are invisible to Play tests.** Play delivers a
  click to the button whatever covers it. Only a real browser caught the
  sticky header. That check depends on Chromium being on the machine, and a
  missing browser fails the run rather than passing it.
- **Random stories need tuning to mean anything.** At the default length,
  `Story.check` never reached "add offline, then switch account", and passed
  a planted leak. A generated-case count of 500 said nothing about that.
- **The case count is self-reported.** `vibecheck-inputs: N` is printed by
  the test. A change can lower it (the weakened search), and nothing but the
  `≥ 100` rule notices.
- **Weakening a claim's own test isn't flagged.** Changing a test file
  doesn't change the claim's definition, so its test isn't re-run on old
  code, and the bundle doesn't call it out the way it does a change to
  `vibecheck.toml`.
- **"Shown" can't be re-earned.** A claim shown once goes weak on the next
  change to what it depends on, because the old code now has the feature
  too. A claim added with a brand-new app can never be shown at all.
- **The checks are only as good as the claim's sentence.** Each test is a
  person's reading of "never lost" or "only their own". None of this checks
  that the reading is right.
