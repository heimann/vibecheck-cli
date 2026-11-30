// Claim own-items-only: whoever is signed in sees only their own items and
// collections, even right after switching accounts on a shared device and
// while other accounts still have unsynced edits on it.
//
// `Story.check` generates random stories (messages, and sync results in any
// order) and draws the real view after every step.
import { HtmlScene } from "@effect/ui/html/testing"
import { Locator, Story } from "@effect/ui/testing"
import { assert, describe, it } from "@effect/vitest"
import { Arbitrary, Effect, Schema } from "effect"
import { collectionsOf, defaultCollection, itemsOf } from "../src/domain/Shelf.ts"
import { ShelfMessage, type ShelfModel, ShelfNoDeps, SyncLibrary } from "../src/Shelf.ts"
import { accounts, seed } from "./fixtures.ts"

const props = { accounts }
const runs = 500

// Every string the user could see or a screen reader could read: text and
// attribute values, from the real view drawn for a Model.
const visibleStrings = (model: ShelfModel): string => {
  const parts: Array<string> = []
  const walk = (node: Locator.Node) => {
    if (node.text !== undefined) parts.push(node.text)
    for (const value of Object.values(node.attrs ?? {})) {
      if (value !== undefined) parts.push(value)
    }
    for (const child of node.children ?? []) walk(child)
  }
  walk(HtmlScene.start(ShelfNoDeps, props).given(model).root)
  return parts.join("\n")
}

const seesOnlyOwnItems = (model: ShelfModel) => {
  const all = [...model.library, ...model.outbox.map((edit) => edit.item)]
  const own = all.filter((item) => item.owner === model.user)
  // "Inbox" is the app's own word for where new items go, shown to everyone.
  const ownWords = new Set([
    defaultCollection,
    ...own.flatMap((item) => [item.title, item.collection])
  ])
  const screen = visibleStrings(model)
  for (const item of all) {
    if (item.owner === model.user) continue
    for (const word of [item.title, item.collection]) {
      if (ownWords.has(word)) continue
      assert.notInclude(screen, word, `${model.user} can see ${item.owner}'s "${word}"`)
    }
  }
}

const choices = [
  ShelfMessage.UpdatedTitle({ title: "Piranesi" }),
  ShelfMessage.UpdatedTitle({ title: "Payroll export" }),
  ShelfMessage.SubmittedNewItem(),
  ShelfMessage.ClickedAllItems(),
  ShelfMessage.ChangedConnectivity({ online: false }),
  ShelfMessage.ChangedConnectivity({ online: true }),
  ShelfMessage.PickedAccount({ user: "ada" }),
  ShelfMessage.PickedAccount({ user: "grace" }),
  ShelfMessage.ClickedSyncNow()
]

const pick = <A>(values: ReadonlyArray<A>) =>
  Arbitrary.schema(Schema.Int.check(Schema.isBetween({ minimum: 0, maximum: values.length - 1 })))
    .pipe(Arbitrary.map((i) => values[i]!))

describe("own-items-only", () => {
  it.effect("no generated story shows one account another account's items", () =>
    Story.check(ShelfNoDeps, props, {
      runs,
      seed: 20261128,
      // Stories of up to about 100 steps. The default is a handful, too few
      // to reach "add offline, then switch account".
      size: 100,
      // Clicks only reach collections the screen offers this account.
      messages: (model) =>
        pick([
          ...choices,
          ...collectionsOf(itemsOf(model.user, model.library, model.outbox)).map((name) =>
            ShelfMessage.ClickedCollection({ name })
          )
        ]),
      commands: [[SyncLibrary, {
        // The server returns the account's stored items plus what it was sent,
        // or can't be reached.
        success: ({ edits, user }) =>
          pick([
            ShelfMessage.SucceededSyncLibrary({
              user,
              sent: edits.map((edit) => edit.id),
              items: [
                ...seed.filter((item) => item.owner === user),
                ...edits.map((edit) => edit.item)
              ]
            }),
            ShelfMessage.FailedSyncLibrary({ reason: "You are offline" })
          ])
      }]],
      invariant: (record) => seesOnlyOwnItems(record.model)
    }).pipe(
      Effect.tap(() => Effect.sync(() => console.log(`vibecheck-inputs: ${runs}`)))
    ))
})
