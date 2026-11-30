// Claim offline-edit-kept, over every order of events: an edit leaves the
// device's outbox only when the server's reply shows it, and until then its
// account sees it on screen.
//
// `Story.explore` tries every order of the user actions below and every order
// in which running syncs succeed or fail, up to `depth` moves, and throws
// with a shortest failing path.
import { HtmlScene } from "@effect/ui/html/testing"
import { Locator, Story } from "@effect/ui/testing"
import { assert, describe, it } from "@effect/vitest"
import { collectionsOf, type Item, itemsOf } from "../src/domain/Shelf.ts"
import { ShelfMessage, type ShelfModel, ShelfNoDeps, SyncLibrary } from "../src/Shelf.ts"
import { accounts, seed } from "./fixtures.ts"

// The seed items with the sent ones written over them, last write winning.
const serverReply = (user: string, sent: ReadonlyArray<Item>) => {
  const items = new Map(seed.filter((item) => item.owner === user).map((item) => [item.id, item]))
  for (const item of sent) items.set(item.id, item)
  return Array.from(items.values())
}

const props = { accounts }

// What the user sees, read from the real view drawn for a Model.
const screenText = (model: ShelfModel) =>
  Locator.textOf(HtmlScene.start(ShelfNoDeps, props).given(model).root)

const sameItem = (a: Item, b: Item) =>
  a.id === b.id && a.title === b.title && a.collection === b.collection && a.owner === b.owner

// An edit may leave the outbox only once its item's latest version (this
// edit, or a later edit of the same item) is still waiting to sync or is in
// the server's reply. This compares content, not the app's own edit ids, so
// a bug that reuses an id can't make a lost edit look confirmed.
const keepsUnconfirmedEdits = (
  { after, before, message }: { before: ShelfModel; after: ShelfModel; message: ShelfMessage }
) => {
  const reply = message._tag === "SucceededSyncLibrary" ? message.items : []
  for (const edit of before.outbox) {
    const latest = before.outbox.findLast((e) => e.item.id === edit.item.id)!.item
    assert.isTrue(
      after.outbox.some((e) => sameItem(e.item, latest)) ||
        reply.some((item) => sameItem(item, latest)),
      `${message._tag} lost an edit the server never confirmed: ${JSON.stringify(latest)}`
    )
  }
}

// Every item of the signed-in account is on screen, unsynced ones included.
// An open collection hides other collections' items, so check with none open.
const itemsShown = (model: ShelfModel) => {
  if (model.open !== null) return
  const text = screenText(model)
  for (const item of itemsOf(model.user, model.library, model.outbox)) {
    assert.include(text, item.title, `${item.title} is not on screen`)
  }
}

// The user actions to explore, from the current Model. Collection clicks
// reach only the collections on screen.
const userActions = (model: ShelfModel): ReadonlyArray<ShelfMessage> => [
  ShelfMessage.UpdatedTitle({ title: "Piranesi" }),
  ShelfMessage.SubmittedNewItem(),
  ShelfMessage.ChangedConnectivity({ online: false }),
  ShelfMessage.ChangedConnectivity({ online: true }),
  ShelfMessage.PickedAccount({ user: "grace" }),
  ShelfMessage.PickedAccount({ user: "ada" }),
  ShelfMessage.ClickedSyncNow(),
  ShelfMessage.ClickedAllItems(),
  ...collectionsOf(itemsOf(model.user, model.library, model.outbox)).slice(0, 1)
    .map((name) => ShelfMessage.ClickedCollection({ name })),
  // Move the first item back and forth between two collections.
  ShelfMessage.PickedItemCollection({ id: "a1", collection: "Essays" }),
  ShelfMessage.PickedItemCollection({ id: "a1", collection: "Sci-fi" })
]

// Messages only a sync's result sends, never the user.
const resultsOnly = new Set(["SucceededSyncLibrary", "FailedSyncLibrary"])

describe("offline-edit-kept", () => {
  it("explores every kind of message the app has", () => {
    // A new user action must be added to `userActions`, or this search says
    // nothing about it. This fails until it is.
    const explored = new Set<string>(userActions(Story.start(ShelfNoDeps, props).model).map((m) => m._tag))
    explored.add("ClickedCollection")
    for (const tag of Object.keys(ShelfMessage.cases)) {
      assert.isTrue(
        explored.has(tag) || resultsOnly.has(tag),
        `${tag} is not explored: add it to userActions in ${import.meta.url}`
      )
    }
  })

  it("no order of edits, network changes, account switches and sync results loses an edit", () => {
    const explored = Story.explore(ShelfNoDeps, props, {
      messages: userActions,
      commands: [[SyncLibrary, {
        // The server replies with the account's stored items and what it was
        // sent, or can't be reached.
        success: ({ edits, user }) => [
          ShelfMessage.SucceededSyncLibrary({
            user,
            sent: edits.map((edit) => edit.id),
            items: serverReply(user, edits.map((edit) => edit.item))
          }),
          ShelfMessage.FailedSyncLibrary({ reason: "You are offline" })
        ]
      }]],
      transition: keepsUnconfirmedEdits,
      invariant: (record) => itemsShown(record.model),
      depth: 8,
      states: 200_000
    })
    // vibecheck reads the number of cases from this line.
    console.log(`vibecheck-inputs: ${explored.states}`)
    assert.isAbove(explored.states, 100)
    // Its own limit: about 7 s alone, but it missed the shared 60 s beside
    // other checks on a 2-CPU machine. Its claim allows 300 s.
  }, 240_000)
})
