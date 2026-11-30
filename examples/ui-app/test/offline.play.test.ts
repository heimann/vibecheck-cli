// Claim offline-edit-kept, the user flow: an item added offline stays on
// screen, marked as not synced, and reaches the server once back online.
import { HtmlLocator, HtmlPlay } from "@effect/ui/html/testing"
import { Locator, TestHost } from "@effect/ui/testing"
import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { accounts, mountable, ShelfTest } from "./fixtures.ts"

const title = HtmlLocator.role("textbox", { name: "Title" })
const status = HtmlLocator.role("status")
const rows = Locator.inside(HtmlLocator.role("list", { name: "Items" }), Locator.tag("li"))
// The text of the one row whose title is `title`, or undefined.
const rowText = (play: { root: { all: (l: Locator.Locator) => ReadonlyArray<Locator.Node> } }, title: string) =>
  play.root.all(rows).map(Locator.textOf).find((text) => text.startsWith(title))

describe("offline-edit-kept", () => {
  it.effect("an item added offline stays listed and syncs when the network returns", () => {
    const { layer, server } = mountable()
    return Effect.gen(function*() {
      const play = yield* HtmlPlay.make(ShelfTest, { accounts })

      server.setReachable(false)
      yield* TestHost.setOnline(false)
      yield* play.expect(status).toHaveText("Offline")

      yield* play.type(title, "Piranesi")
      yield* play.submit(title)
      assert.include(rowText(play, "Piranesi"), "Not synced yet")
      yield* play.expect(status).toHaveText("Offline · 1 edit waiting to sync")
      assert.isFalse(server.stored("ada").some((item) => item.title === "Piranesi"))

      server.setReachable(true)
      yield* TestHost.setOnline(true)
      yield* play.expect(status).toHaveText("Online")
      assert.notInclude(rowText(play, "Piranesi"), "Not synced yet")
      assert.isTrue(server.stored("ada").some((item) => item.title === "Piranesi"))
    }).pipe(Effect.provide(layer))
  })

  it.effect("a failed sync keeps the edit and says why", () => {
    const { layer, server } = mountable()
    return Effect.gen(function*() {
      const play = yield* HtmlPlay.make(ShelfTest, { accounts })
      // The browser thinks it's online, but the server can't be reached.
      server.setReachable(false)
      yield* play.type(title, "Piranesi")
      yield* play.submit(title)
      yield* play.expect(HtmlLocator.role("alert")).toHaveText("You are offline")
      assert.include(rowText(play, "Piranesi"), "Not synced yet")

      server.setReachable(true)
      yield* play.click("Sync now")
      yield* play.expect(status).toHaveText("Online")
      assert.notInclude(rowText(play, "Piranesi"), "Not synced yet")
      assert.isTrue(server.stored("ada").some((item) => item.title === "Piranesi"))
    }).pipe(Effect.provide(layer))
  })
})
