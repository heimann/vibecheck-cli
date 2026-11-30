import { Schema } from "effect"

// One saved link. `owner` is the account that saved it: the device can hold
// several accounts' items and unsynced edits at once, and each account must
// only ever see its own.
export const Item = Schema.Struct({
  id: Schema.String,
  title: Schema.String,
  collection: Schema.String,
  owner: Schema.String
})
export type Item = typeof Item.Type

// An edit made on this device and not yet confirmed by the server. Edits
// are upserts of a whole item, so sending one twice is harmless.
export const Edit = Schema.Struct({ id: Schema.String, item: Item })
export type Edit = typeof Edit.Type

export const defaultCollection = "Inbox"

// What the server knows, plus what this device hasn't synced yet, for one
// account. A pending edit replaces the confirmed item with the same id.
export const itemsOf = (
  user: string,
  library: ReadonlyArray<Item>,
  outbox: ReadonlyArray<Edit>
): ReadonlyArray<Item & { readonly pending: boolean }> => {
  const pending = new Map<string, Item>()
  for (const edit of outbox) {
    if (edit.item.owner === user) pending.set(edit.item.id, edit.item)
  }
  const confirmed = library
    .filter((item) => item.owner === user && !pending.has(item.id))
    .map((item) => ({ ...item, pending: false }))
  return [
    ...confirmed,
    ...Array.from(pending.values(), (item) => ({ ...item, pending: true }))
  ]
}

// Collection names in first-seen order.
export const collectionsOf = (
  items: ReadonlyArray<Item>
): ReadonlyArray<string> => {
  const names: Array<string> = []
  for (const item of items) {
    if (!names.includes(item.collection)) names.push(item.collection)
  }
  return names
}
