// The demo page: Shelf over an in-memory server that lives in this tab.
import { BrowserHost } from "@effect/ui/html"
import { Effect, Layer } from "effect"
import { Library } from "./library/Library.ts"
import { Shelf } from "./Shelf.ts"

const server = Library.memory([
  { id: "a1", title: "The Dispossessed", collection: "Sci-fi", owner: "ada" },
  { id: "a2", title: "Blindsight", collection: "Sci-fi", owner: "ada" },
  { id: "a3", title: "Notes on Structure", collection: "Essays", owner: "ada" },
  { id: "g1", title: "Compiler Diaries", collection: "Work", owner: "grace" },
  { id: "g2", title: "Tax Letters 2026", collection: "Private", owner: "grace" }
])

// The browser's offline switch also cuts the pretend server.
window.addEventListener("offline", () => server.setReachable(false))
window.addEventListener("online", () => server.setReachable(true))

const Main = Layer.suspend(() =>
  BrowserHost.mount(Shelf, { accounts: ["ada", "grace"] }, document.getElementById("app")!)
).pipe(Layer.provide(server.layer))

Layer.launch(Main).pipe(Effect.runFork)
