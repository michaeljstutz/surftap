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

## Folder limits

The settings page can limit `write`, `delete`, or both to chosen folders and
everything in them, for example writing only inside `/other/Inbox`. Outside
them the capability counts as not offered: the call fails with `not_offered`
and the browser does not ask you. Inside them the access settings above apply
as usual. `read` cannot be limited; protect folders to keep them from being
read.

- Agents can create items in a chosen folder and change anything inside it.
  They cannot rename, move, or delete the chosen folder itself.
- A move needs both the item and its destination inside the `write` folders.
- While `delete` is limited, agents cannot move items into its folders from
  outside them, even where they may write. Otherwise they could move any item
  there and delete it.
- A batch with one operation outside the limits is refused whole, and so is
  its dry run. If you narrow a limit while a batch runs, it stops there; what
  it already changed stays.
- Protected, hidden, and read-only folders stay that way when chosen.
- If you delete a chosen folder, the limit stays. With no usable folder left,
  the capability is allowed nowhere. Lifting a limit asks you to confirm.

Up to 100 folders can be chosen for each. A limit follows a folder when you
rename or move it. Agents see the limits as folder IDs, without names, in
`surftap_list_targets` and `surftap_get_capabilities`.

The limits also apply to changes the hub admin starts, so a
[restore](./backups.md#restore) that reaches outside them is refused until you
lift them.

## Protected folders

The settings page can also protect folders (any folder but the top-level
ones, up to 100). Agents and the hub admin cannot see a protected folder's title or
anything in it: reads and searches leave it out, changes to it or into it
fail as if it did not exist, and its parent folders can be moved and renamed
but not deleted. Positions inside a parent still count the protected folder,
so indexes can skip a number and `childCount` leaves it out. Backups hold
an empty, untitled stand-in in its place; comparisons, restores, and exports
leave it out, and a bookmark moved into a protected folder since a backup
looks deleted to a restore of it. Protection applies from then on: backups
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

## Export and import

The settings page can save the access settings, folder limits, protected
folders, and top-level folder overrides to a JSON file, and load them from one.
The file leaves out the hub, pairing, unlock windows, and Pause all. It does
name your protected folders, the ones you limit agents to, and the folders
above them, so keep it private. Settings
for folders that no longer exist are left out, and the page says how many.

Folder IDs differ between browsers, so the file identifies a top-level folder
by its role, or by its title if it has none, and any other folder by the
titles leading to it. A folder renamed or moved since the export is not found,
even in the browser that made the file. If several folders have the same path,
all of them are protected. An override applies only if exactly one top-level
folder fits it, and a folder limit includes a folder only if exactly one has
its path. A limit with no match allows its capability nowhere.

Importing first lists what would change, marks each change that gives agents
more access, and names everything in the file that has no match in this
browser. Nothing is saved until you choose Apply, which asks again if agents
would get more access or something would be skipped. If the settings change in
the meantime, the import is refused and the list is worked out again.

An import replaces the access settings. It adds protected folders and never
removes any, and it changes only the overrides and folder limits the file
names, so importing an older file does not undo protections or lift limits added
since. A file that is damaged, was
made by a newer version, has a field this version does not know, or would take
the browser past 100 protected folders is refused whole.
