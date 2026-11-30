// Claim collection-opens: clicking a collection's name opens it.
import { HtmlLocator, HtmlPlay } from "@effect/ui/html/testing"
import { Locator } from "@effect/ui/testing"
import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { accounts, mountable, ShelfTest } from "./fixtures.ts"

const collections = HtmlLocator.role("navigation", { name: "Collections" })
const items = HtmlLocator.role("list", { name: "Items" })
const rows = Locator.inside(items, Locator.tag("li"))

describe("collection-opens", () => {
  it.effect("clicking a collection lists that collection's items and no others", () => {
    const { layer } = mountable()
    return Effect.gen(function*() {
      const play = yield* HtmlPlay.make(ShelfTest, { accounts })
      yield* play.expect(rows).toHaveCount(3)

      yield* play.click(
        Locator.inside(collections, HtmlLocator.role("button", { name: "Sci-fi" }))
      )
      yield* play.expect(HtmlLocator.role("heading", { level: 2 })).toHaveText("Sci-fi")
      yield* play.expect(rows).toHaveCount(2)
      const titles = play.root.all(rows).map((row) => Locator.textOf(row))
      assert.isTrue(titles.every((text) => text.includes("Sci-fi")), titles.join(" | "))
      yield* play.expect(
        HtmlLocator.role("button", { name: "Sci-fi" })
      ).toHaveAttribute("aria-current", "true")

      yield* play.click(
        Locator.inside(collections, HtmlLocator.role("button", { name: "Essays" }))
      )
      yield* play.expect(HtmlLocator.role("heading", { level: 2 })).toHaveText("Essays")
      yield* play.expect(rows).toHaveCount(1)
      yield* play.expect(rows).toHaveText(/Notes on Structure/)

      yield* play.click(HtmlLocator.role("button", { name: "All items" }))
      yield* play.expect(rows).toHaveCount(3)
    }).pipe(Effect.provide(layer))
  })
})
