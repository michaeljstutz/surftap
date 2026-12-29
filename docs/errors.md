# Outcome and error codes

A failed tool call returns an MCP error whose `data.code` says why. The
browser decides some codes and the hub others. A batch reports per-operation
failures in its result instead, with the same browser codes.

## From the browser

| Code | Meaning |
|---|---|
| `not_offered` | The browser's settings do not offer the capability the call needs, or the user [limits it to folders](./approvals.md#folder-limits) and the change reaches outside them. While a limit is set, an ID that does not exist or is protected gets this code too. |
| `paused` | Pause all is on. |
| `locked` | The capability is set to Only while unlocked, and no unlock window covers it. |
| `approval_required` | The call needs the user's approval and could not ask for it, for example because the unlock window it was running under closed partway through. |
| `denied` | The user denied the request. |
| `expired` | Nobody answered the request within 10 minutes. |
| `too_many_pending` | The browser already has 5 requests waiting for approval, the waiting requests would hold more than 8 MiB, or the browser is still running 64 calls, some of which the hub may have stopped waiting for. |
| `not_found` | No bookmark or folder has that ID or path, or it is in a protected folder. |
| `ambiguous_path` | The path matches more than one folder; the message lists their IDs. |
| `read_only` | The item is a top-level folder or in a folder the browser does not let extensions change, such as managed bookmarks, or it is a folder holding a protected folder, which cannot be deleted. |
| `not_empty` | The folder has children and `recursive` was not set. |
| `backup_failed` | The hub could not save the backup taken before a change, so nothing changed. A tree over the 16 MiB backup limit always fails; see [Backups](./backups.md). |
| `conflict` | The bookmarks changed while a change's backup was saved, or a batch would now remove more than the user confirmed; nothing changed. Inside a batch's result, a delete whose folder no longer holds what the plan expected; earlier operations may have applied, so check the outcomes before retrying. |
| `batch_too_large` | The batch has more than 5,000 operations, or its result would hold more than 12 MiB of bookmarks. Split it. |
| `invalid_args` | The arguments do not match the tool's schema, or the request is invalid for another reason the message gives. |
| `unknown_tool` | The extension has no handler for the tool, for example because it is older than the hub. |
| `internal` | The extension failed, for example because a browser API call threw. |

## From the hub

| Code | Meaning |
|---|---|
| `token_access` | The agent's token does not have the access named in `data.missing`; nothing was sent to the browser. Grant it with `surftap tokens access` or on the admin UI's Tokens page. |
| `token_target` | The agent's token is limited to other browsers, whether or not one with that `instanceId` is paired; nothing was sent to a browser. From `surftap_await_approval`, the browser was taken off the token's list while the request waited, and the request may still run if approved. Change the list with `surftap tokens targets` or on the admin UI's Tokens page. |
| `approval_pending` | The browser is waiting for the user to approve, or the approved call is still running. Call `surftap_await_approval` with `data.requestId`. |
| `unknown_request` | `surftap_await_approval` has no such request for this token: it expired, belongs to another token, or the hub restarted. The call may still have run. |
| `unknown_target` | No paired browser has that `instanceId`. |
| `target_offline` | The browser is not connected to the hub. |
| `target_disconnected` | The browser disconnected before answering. |
| `target_busy` | The browser already has 64 calls in progress, counting those waiting for approval. Retry once some finish or are answered. |
| `timeout` | The browser did not answer in time. |
| `result_too_large` | The browser's answers in progress passed 16 MiB; narrow the request. |
| `invalid_result` | The browser's answer did not match the tool's result schema. |

Requests to `/mcp` without a valid token get HTTP 401, and requests carrying
an `Origin` header get HTTP 403, before any tool runs.

## Activity outcomes

[`surftap activity`](./admin.md#activity-history) and the admin UI show one
outcome per call:

| Outcome | Meaning |
|---|---|
| `done` | The browser returned a result. A batch's result can still list failed operations, and a result that does not match its type reaches the agent as `invalid_result`. |
| `waiting` | The call is waiting for the user's decision. It updates once the browser answers. |
| `no answer` | A waiting call never got an answer, for example across a hub restart. |
| `offline`, `timeout`, `disconnected`, `busy`, `too_large`, `malformed` | The hub-side failures above: `target_offline`, `timeout`, `target_disconnected`, `target_busy`, `result_too_large`, and `invalid_result` for an answer that was not valid JSON. |
| any browser code | The browser refused or failed the call, such as `denied` or `expired`. |
