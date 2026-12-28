# Approvals and browser settings

Each browser gates its bookmark tools itself; `surftap_list_targets`,
`surftap_get_capabilities`, and `surftap_await_approval` need no new
approval. By default a call
asks first: the browser shows a notification, the toolbar badge counts waiting
requests, and the SurfTap popup shows a card per request with Deny, Approve
once, and Approve + unlock (a window of 1 minute to 1 hour, for the
capabilities the card names, or every gated one). You can also click Unlock ahead of time.
The agent's call waits up to 45 seconds for your answer; after that it
returns `approval_pending` with a `requestId`, and the agent calls
`surftap_await_approval` to keep waiting and collect the result. A request
expires after 10 minutes, and a browser holds at most 5 at once. Pause all
denies waiting requests and blocks every gated tool until it ends or you
resume; `surftap_get_capabilities` still answers.

## Access settings

The extension's settings page (Settings in the popup, or the browser's
extension options) chooses, for each of `read`, `write`, and `delete`: Ask
first (the default), Only while unlocked (refused without asking outside an
unlock window), Always (no asking, though Pause all still blocks it, and
large batches and changes the hub admin starts still ask), or Not offered.
Setting `write` or `delete` to Always asks you to confirm. Taking a
capability out of the gated settings also takes it out of an open unlock
window. The page
also shows the hub this browser is paired with, whether it is connected, and
the hub's and extension's versions; pairing starts from the popup.

## Protected folders

The settings page can also protect folders (any folder but the top-level
ones, up to 100). Agents and the hub admin cannot see a protected folder's title or
anything in it: reads and searches leave it out, changes to it or into it
fail as if it did not exist, and its parent folders can be moved and renamed
but not deleted. Positions inside a parent still count the protected folder,
so indexes can skip a number and `childCount` leaves it out. Snapshots hold
an empty, untitled stand-in in its place; comparisons, restores, and exports
leave it out, and a bookmark moved into a protected folder since a snapshot
looks deleted to a restore of it. Protection applies from then on: snapshots
taken before it still hold the folder in full. Taking protection off asks you
to confirm.

## Top-level folders

The page also lists the browser's top-level folders, each with its ID, item
count, and first few items, as the browser reports them and as SurfTap reads
them now. A top-level folder can be given a role (`bar`, `other`, `menu`,
`mobile`, or `managed`), which sets its path, made read-only, or hidden,
which works like protecting a folder. A top-level folder the browser does
not recognize is read-only at `/x-<id>` until it has a role; giving it one,
or any change that lets agents write to a folder they could not before,
asks you to confirm. Managed bookmarks and folders the browser does not let
extensions change stay read-only whatever their role. Two folders with one
role get qualified paths, as when the browser has both account and local
ones. Every override shows as a warning in `surftap_get_capabilities`, and
Reset to detected drops them all.
