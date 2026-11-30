import { Component } from "@effect/ui"
import { TestHost } from "@effect/ui/testing"
import { Layer } from "effect"
import type { Item } from "../src/domain/Shelf.ts"
import { Library } from "../src/library/Library.ts"
import { ShelfNoDeps, SyncLibrary } from "../src/Shelf.ts"

export const accounts = ["ada", "grace"]

export const seed: ReadonlyArray<Item> = [
  { id: "a1", title: "The Dispossessed", collection: "Sci-fi", owner: "ada" },
  { id: "a2", title: "Blindsight", collection: "Sci-fi", owner: "ada" },
  { id: "a3", title: "Notes on Structure", collection: "Essays", owner: "ada" },
  { id: "g1", title: "Compiler Diaries", collection: "Work", owner: "grace" },
  { id: "g2", title: "Tax Letters 2026", collection: "Private", owner: "grace" }
]

// The real component with its real sync Command, over an in-memory server,
// on the test host. `server` lets a test cut the network and read what the
// server stored.
export const mountable = () => {
  const server = Library.memory(seed)
  const layer = server.layer.pipe(Layer.provideMerge(TestHost.layer()))
  return { server, layer }
}

export const ShelfTest = ShelfNoDeps.pipe(Component.provide(SyncLibrary.layer))
