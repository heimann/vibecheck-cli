// Claim item-moves: moving an item to another collection files it there,
// online or off, and the server ends up with the last place it was moved to.
import { HtmlLocator, HtmlPlay } from "@effect/ui/html/testing"
import { Locator, TestHost } from "@effect/ui/testing"
import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { accounts, mountable, ShelfTest } from "./fixtures.ts"

const collections = HtmlLocator.role("navigation", { name: "Collections" })
const rows = Locator.inside(HtmlLocator.role("list", { name: "Items" }), Locator.tag("li"))
const open = (name: string) => Locator.inside(collections, HtmlLocator.role("button", { name }))
const move = (title: string) => HtmlLocator.role("combobox", { name: `Move ${title}` })

describe("item-moves", () => {
  it.effect("a moved item shows up in its new collection and leaves the old one", () => {
    const { layer, server } = mountable()
    return Effect.gen(function*() {
      const play = yield* HtmlPlay.make(ShelfTest, { accounts })
      yield* play.fire(move("Blindsight"), "change", { value: "Essays" })
      yield* play.click(open("Essays"))
      yield* play.expect(rows).toHaveCount(2)
      yield* play.expect(Locator.inside(rows, Locator.text("Blindsight"))).toExist()
      yield* play.click(open("Sci-fi"))
      yield* play.expect(rows).toHaveCount(1)
      assert.strictEqual(
        server.stored("ada").find((item) => item.id === "a2")?.collection,
        "Essays"
      )
    }).pipe(Effect.provide(layer))
  })

  it.effect("moves made offline reach the server in order, and the last one wins", () => {
    const { layer, server } = mountable()
    return Effect.gen(function*() {
      const play = yield* HtmlPlay.make(ShelfTest, { accounts })
      server.setReachable(false)
      yield* TestHost.setOnline(false)
      yield* play.fire(move("Blindsight"), "change", { value: "Essays" })
      yield* play.fire(move("Blindsight"), "change", { value: "Sci-fi" })
      yield* play.fire(move("Blindsight"), "change", { value: "Essays" })
      server.setReachable(true)
      yield* TestHost.setOnline(true)
      yield* play.expect(HtmlLocator.role("status")).toHaveText("Online")
      assert.strictEqual(
        server.stored("ada").find((item) => item.id === "a2")?.collection,
        "Essays"
      )
    }).pipe(Effect.provide(layer))
  })
})
