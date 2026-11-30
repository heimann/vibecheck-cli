import { Context, Effect, Layer, Schema } from "effect"
import { type Edit, Item } from "../domain/Shelf.ts"

export class Unreachable extends Schema.TaggedError<Unreachable>()(
  "Unreachable",
  { reason: Schema.String }
) {}

// The server, as the app sees it. `sync` writes an account's edits and
// returns everything the server holds for that account.
export class Library extends Context.Service<Library, {
  sync(
    user: string,
    edits: ReadonlyArray<Edit>
  ): Effect.Effect<ReadonlyArray<Item>, Unreachable>
}>()("shelf/Library") {
  // An in-memory server, for tests and for the demo page. `reachable`
  // stands in for the network.
  static readonly memory = (seed: ReadonlyArray<Item>) => {
    const items = new Map(seed.map((item) => [item.id, item]))
    const state = { reachable: true }
    const library = Library.of({
      sync: (user, edits) =>
        Effect.suspend(() => {
          if (!state.reachable) {
            return Effect.fail(new Unreachable({ reason: "You are offline" }))
          }
          for (const edit of edits) {
            if (edit.item.owner === user) items.set(edit.item.id, edit.item)
          }
          return Effect.succeed(
            Array.from(items.values()).filter((item) => item.owner === user)
          )
        })
    })
    return {
      layer: Layer.succeed(Library, library),
      setReachable: (reachable: boolean) => {
        state.reachable = reachable
      },
      stored: (user: string) =>
        Array.from(items.values()).filter((item) => item.owner === user)
    }
  }
}
