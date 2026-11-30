import { Command, Component, UiSchema } from "@effect/ui"
import { Html, HtmlSubscription } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import {
  collectionsOf,
  defaultCollection,
  Edit,
  Item,
  itemsOf
} from "./domain/Shelf.ts"
import { Library } from "./library/Library.ts"

export const ShelfMessage = UiSchema.TaggedEnum({
  ClickedCollection: { name: Schema.String },
  ClickedAllItems: {},
  UpdatedTitle: { title: Schema.String },
  PickedItemCollection: { id: Schema.String, collection: Schema.String },
  SubmittedNewItem: {},
  ChangedConnectivity: { online: Schema.Boolean },
  PickedAccount: { user: Schema.String },
  ClickedSyncNow: {},
  SucceededSyncLibrary: {
    user: Schema.String,
    sent: Schema.Array(Schema.String),
    items: Schema.Array(Item)
  },
  FailedSyncLibrary: { reason: Schema.String }
})
export type ShelfMessage = typeof ShelfMessage.Type

export const ShelfModel = Schema.Struct({
  user: Schema.String,
  open: Schema.NullOr(Schema.String),
  draft: Schema.String,
  nextSeq: Schema.Number,
  library: Schema.Array(Item),
  outbox: Schema.Array(Edit),
  online: Schema.Boolean,
  syncing: Schema.Boolean,
  loaded: Schema.Array(Schema.String),
  error: Schema.NullOr(Schema.String)
})
export type ShelfModel = typeof ShelfModel.Type

export const ShelfProps = Schema.Struct({
  accounts: Schema.Array(Schema.String)
})

// Sends one account's unsynced edits and reads back everything the server
// holds for it.
export class SyncLibrary extends Command.Service<SyncLibrary>()(
  "shelf/SyncLibrary",
  {
    args: { user: Schema.String, edits: Schema.Array(Edit) },
    success: ShelfMessage,
    mode: "queue"
  }
) {
  static readonly layer = this.toLayer(
    Effect.gen(function*() {
      const library = yield* Library
      return ({ edits, user }) =>
        library.sync(user, edits).pipe(
          Effect.match({
            onSuccess: (items) =>
              ShelfMessage.SucceededSyncLibrary({
                user,
                sent: edits.map((edit) => edit.id),
                items
              }),
            onFailure: (error) =>
              ShelfMessage.FailedSyncLibrary({ reason: error.reason })
          })
        )
    })
  )
}

const ShelfDef = Html.component({
  name: "Shelf",
  props: ShelfProps,
  model: ShelfModel,
  message: ShelfMessage
})

// Starts a sync when one is due: online, none running, and the signed-in
// account has edits to send or hasn't been read from the server yet.
const syncIfDue = ShelfDef.update(($) => {
  const model = $.model
  if (!model.online || model.syncing) return $.model
  const edits = model.outbox.filter((edit) => edit.item.owner === model.user)
  if (edits.length === 0 && model.loaded.includes(model.user)) return $.model
  return $.evolve({ syncing: true }).run(
    SyncLibrary.make({ user: model.user, edits })
  )
})

const shelfView = ShelfDef.view((h, model) => {
  const mine = itemsOf(model.user, model.library, model.outbox)
  const shown = model.open === null
    ? mine
    : mine.filter((item) => item.collection === model.open)
  const waiting = mine.filter((item) => item.pending).length
  return h.div.class("shelf").children(
    h.header.class("bar").children(
      h.h1("Shelf"),
      h.select.attr("aria-label", "Account").value(model.user)
        .on("change", ({ value }) => ShelfMessage.PickedAccount({ user: value }))
        .children(
          ...h.props.accounts.map((account) =>
            h.option.attr("value", account).children(account)
          )
        ),
      h.output.attr("role", "status").class(
        "sync",
        model.online ? "online" : "offline"
      ).children(
        [
          model.online ? (model.syncing ? "Syncing" : "Online") : "Offline",
          waiting > 0 &&
          `${waiting} ${waiting === 1 ? "edit" : "edits"} waiting to sync`
        ].filter((part) => part !== false).join(" · ")
      ),
      h.button.attr("type", "button")
        .disabled(!model.online || model.syncing)
        .on("click", ShelfMessage.ClickedSyncNow())
        .children("Sync now")
    ),
    h.nav.attr("aria-label", "Collections").class("collections").children(
      h.button.attr("type", "button")
        .attr("aria-current", model.open === null ? "true" : "false")
        .on("click", ShelfMessage.ClickedAllItems())
        .children("All items"),
      ...collectionsOf(mine).map((name) =>
        h.button.key(name).attr("type", "button")
          .attr("aria-current", model.open === name ? "true" : "false")
          .on("click", ShelfMessage.ClickedCollection({ name }))
          .children(name)
      )
    ),
    h.main.class("items").children(
      h.h2(model.open ?? "All items"),
      shown.length === 0
        ? h.p.class("empty").children("Nothing here yet.")
        : h.ul.attr("aria-label", "Items").children(
          ...shown.map((item) =>
            h.li.key(item.id).class(item.pending && "pending").children(
              h.span.class("title").children(item.title),
              h.span.class("collection").children(item.collection),
              item.pending && h.span.class("badge").children("Not synced yet"),
              h.select.attr("aria-label", `Move ${item.title}`).value(item.collection)
                .on("change", ({ value }) =>
                  ShelfMessage.PickedItemCollection({ id: item.id, collection: value }))
                .children(
                  ...collectionsOf(mine).map((name) =>
                    h.option.attr("value", name).children(name)
                  )
                )
            )
          )
        ),
      h.form.attr("aria-label", "Add item")
        .on("submit", ShelfMessage.SubmittedNewItem())
        .children(
          h.input.attr("aria-label", "Title")
            .attr("placeholder", `Add to ${model.open ?? defaultCollection}`)
            .value(model.draft)
            .on("input", ({ value }) => ShelfMessage.UpdatedTitle({ title: value })),
          h.button.attr("type", "submit").children("Add")
        ),
      model.error !== null && h.p.attr("role", "alert").children(model.error)
    )
  )
})

export const ShelfNoDeps = ShelfDef.make({
  init: ($) =>
    $.set({
      user: $.props.accounts[0] ?? "",
      open: null,
      draft: "",
      nextSeq: 1,
      library: [],
      outbox: [],
      online: true,
      syncing: true,
      loaded: [],
      error: null
    }).run(SyncLibrary.make({ user: $.props.accounts[0] ?? "", edits: [] })),
  update: {
    ClickedCollection: ($, { name }) => $.evolve({ open: name }),
    ClickedAllItems: ($) => $.evolve({ open: null }),
    UpdatedTitle: ($, { title }) => $.evolve({ draft: title }),
    SubmittedNewItem: ($) => {
      const title = $.model.draft.trim()
      if (title === "") return $.model
      const id = `${$.model.user}-${$.model.nextSeq}`
      const item: Item = {
        id,
        title,
        collection: $.model.open ?? defaultCollection,
        owner: $.model.user
      }
      return $.combine(
        ($) =>
          $.evolve({
            draft: "",
            nextSeq: (n) => n + 1,
            outbox: (outbox) => [...outbox, { id, item }]
          }),
        syncIfDue
      )
    },
    PickedItemCollection: ($, { collection, id }) => {
      const mine = itemsOf($.model.user, $.model.library, $.model.outbox)
      const found = mine.find((item) => item.id === id)
      if (found === undefined || found.collection === collection) return $.model
      const item: Item = {
        id: found.id,
        title: found.title,
        collection,
        owner: found.owner
      }
      // Each edit has its own id, so a sync that carried an earlier edit of
      // this item can't take this one out of the outbox with it.
      const edit = { id: `${$.model.user}-${$.model.nextSeq}`, item }
      return $.combine(
        ($) =>
          $.evolve({
            nextSeq: (n) => n + 1,
            outbox: (outbox) => [...outbox, edit]
          }),
        syncIfDue
      )
    },
    ChangedConnectivity: ($, { online }) =>
      $.combine(($) => $.evolve({ online }), syncIfDue),
    PickedAccount: ($, { user }) =>
      $.combine(($) => $.evolve({ user, open: null, draft: "" }), syncIfDue),
    ClickedSyncNow: ($) =>
      $.combine(($) => $.evolve({ loaded: [] }), syncIfDue),
    SucceededSyncLibrary: ($, { items, sent, user }) =>
      $.combine(
        ($) =>
          $.evolve({
            syncing: false,
            error: null,
            outbox: (outbox) => outbox.filter((edit) => !sent.includes(edit.id)),
            library: (library) => [
              ...library.filter((item) => item.owner !== user),
              ...items
            ],
            loaded: (loaded) => loaded.includes(user) ? loaded : [...loaded, user]
          }),
        syncIfDue
      ),
    FailedSyncLibrary: ($, { reason }) =>
      $.evolve({ syncing: false, error: reason })
  },
  subscriptions: () => [
    HtmlSubscription.onConnectivity((online) =>
      ShelfMessage.ChangedConnectivity({ online })
    )
  ],
  view: shelfView
})

export const Shelf = ShelfNoDeps.pipe(Component.provide(SyncLibrary.layer))
