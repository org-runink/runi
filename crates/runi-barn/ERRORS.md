<!-- SPDX-FileCopyrightText: 2026 Daniel Paes -->
<!-- SPDX-License-Identifier: Apache-2.0 -->

# runi-barn multi-table commit: error codes

Format `BARN-MT-NNN`. Every code appears in the error message (`barn: BARN-MT-NNN: ...`) and in the `error_code` field of the log event. Each is defined here once. Events and metrics are written to stderr as JSON lines, filtered by `BARN_LOG` (for example `BARN_LOG=info,barn.group=debug`); they are diagnostics, not a stable API.

| Code | Meaning | Severity | Likely causes | What to do |
|---|---|---|---|---|
| BARN-MT-001 | A group record does not decode, or does not chain (seq/parent) | error | corruption, a foreign object under `_tx/`, truncated upload | Do not edit `_tx/`. Restore the object from a backup; reads of the group stop at this seq until then. |
| BARN-MT-003 | Gap in `_tx/` (head is not the count of records) | error | an object deleted by hand or a store that lost a committed create | Restore the missing `_tx/<seq>` object. Never renumber. |
| BARN-MT-004 | A direct table write was refused: the table belongs to a commit group | warn | an old writer or a caller using `Table::put` on a member | Commit through `Group::begin`. If the marker is stale (adopt crashed before its record), run `Group::adopt` again. |
| BARN-MT-005 | A participant table is not a member of the group | error | `Group::adopt` was not called for it | Call `Group::adopt(&[table])` first. |
| BARN-MT-006 | A member table's `_log/<v>` differs from what the group record says | error | a writer outside the group committed to a member table (a fork) | Stop that writer. Only that table stops rolling forward (others continue; maintain reports it in `faulted_tables`). The group stays the truth; repair the table's `_log/<v>` from the record (delete the stray object and run `Group::maintain`). |
| BARN-MT-007 | An adopt record names a table version its log does not hold | error | the table was purged or restored after adoption | Restore the table log; do not re-adopt. |
| BARN-MT-008 | The record landed but replays as void (lost a deterministic rule) | warn | concurrent compaction removed a file the record removes; base_version mismatch | Nothing is visible. Re-plan and commit again. The record stays in the audit view. |
| BARN-MT-009 | Commit retries exhausted | error | heavy contention on one group | Retry later; split the group so unrelated tables stop sharing one stream. |
| BARN-MT-010 | The transaction's data files are older than `MAX_COMMIT_AGE` | warn | a stalled writer | Start a new transaction (data files are rewritten). |
| BARN-MT-011 | Store failure around the commit point, or roll-forward could not finish | error / warn | network or store error | Call `Tx::commit` again: the same transaction id is recognised if it landed, nothing is applied twice. `roll_forward_failed` (warn) needs no action unless it repeats. |
| BARN-MT-012 | Invalid input: empty transaction, bad table name, empty key, too many tables, bad `orphan_grace` | error | caller bug | Fix the call. |
| BARN-MT-014 | A group checkpoint could not be read or written | warn | corrupt or missing checkpoint object | None needed (replay from an older base); delete the bad object and run `Group::maintain`. |
| BARN-MT-017 | `adopt` called without the `writers_upgraded` acknowledgement | error | caller has not confirmed every writer is marker-aware | Upgrade every writer of the member tables first (see MULTITABLE.md, rolling deploy), then pass `true`. |
| BARN-MT-016 | The table already belongs to another commit group | error | two groups claiming one table | A table has one group. Adopt it only where it already belongs. |

