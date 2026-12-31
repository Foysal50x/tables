# Tables — Product & Engineering Roadmap

**Status:** Phases 0 to 2 are done: tables can have several sheets, and formulas read across them. Phase 3 is done too, one feature at a time: find and replace, regional formats, safe CSV import, version history, appending to a table, highlight rules, cleaning up without AI, pasting values or rows as columns, checkboxes, Summarize by, print and PDF, the two agent tools, workbook search, the command palette, filters, freezing rows and columns, validation, templates, XLSX import and export, small charts and merged cells are done. That is all of Phase 3. Phase 6 has started: the table health check, “Why did this change?”, scenarios, agent review and calendar files of dates are done, and need no AI.  
**Baseline:** Upstream v0.2.0, commit [48d81e6](https://github.com/taylorotwell/tables/commit/48d81e6c27143803a7b525fbbc9ddf62899baf59), reviewed December 28, 2026.

## Vision

A beautiful, fast, local-first spreadsheet for everyday work. As approachable as a note, but powerful enough for linked workbooks, practical analysis and optional AI-assisted editing. Preserve the native macOS experience, Rust/Rune architecture, sparse cell storage and keyboard-first editing.

### Product principles

- Open a blank spreadsheet instantly. No mandatory sign-in, setup wizard, subscription or AI provider.
- Keep the grid, sidebar, formula bar and compact toolbar. Add controls only when they help the current task. Use contextual actions and a searchable command palette for advanced features.
- Remain local-first: editing, calculations, undo, import/export and deterministic analysis work offline.
- Respect native light/dark appearance, accessible controls, keyboard navigation and visible focus.
- AI is optional. Never silently send cells to a provider, change formulas or expand access. Preview every proposed edit and allow one-step undo.
- Prefer everyday use cases over feature count: no complicated ribbon, always-visible chatbot, scripting IDE, compulsory cloud or dashboard builder.

## Current architecture and gaps

| Area | Current implementation | Gap |
|---|---|---|
| Document/store | [src/store.rs](src/store.rs): one Sheet per Doc, one grid per Saved record | No workbook or nested sheets |
| App | [src/app.rs](src/app.rs): list of documents, one active calculator and undo per document | Switches separate tables, not sheet tabs |
| UI | [src/ui.rs](src/ui.rs), [src/grid.rs](src/grid.rs), [src/actions.rs](src/actions.rs) | Single grid; no sheet strip |
| Formula engine | [src/engine](src/engine): Calc, Env, Pos and Reference scoped to one sheet | No qualified cross-sheet references |
| Sync | [src/sync.rs](src/sync.rs): linked-folder .table documents | Format migration and conflicts must be handled carefully |
| MCP | [src/mcp.rs](src/mcp.rs), [src/agent.rs](src/agent.rs): ten table/cell tools | No sheet IDs or sheet management; no cross-table formulas |
| Interchange | CSV and XLSX import/export | An XLSX file leaves out charts, highlight rules, filters and limits of cells. CSV export writes what cells show, not formulas |
| App identity | [src/app.rs](src/app.rs), [src/update.rs](src/update.rs): app ID `app.tables`, updates from upstream's releases | The fork would share the official app's saved tables and agent socket, and offer to replace itself with upstream's app |
| Unreadable data | [src/store.rs](src/store.rs): a table that does not parse is left out of the list; a deleted one that does not parse is erased | A newer or damaged table must stay on disk and be reported |
| Undo | [src/app.rs](src/app.rs): whole-sheet snapshots per document, in memory | Lost on quit; renames are not undoable; edits to a table off screen are undone only after opening it |
| Regional formats | [src/engine/value.rs](src/engine/value.rs), [src/engine/date.rs](src/engine/date.rs): `$` only, month-first slash dates | Other currencies and day-first dates are misread |
| CI | [.github/workflows/tests.yml](.github/workflows/tests.yml): `cargo test` on pushes to `main` | Pull requests, formatting, clippy and the browser build are unchecked |
| Visuals | Cell sparklines, small charts and merged cells | Agents can read merged cells but not make them |

## Release priorities

| Phase | Priority | Target outcome |
|---|---|---|
| 0 | P0 | Separate app identity, safe handling of unreadable tables, baseline fixtures, CI, licensing review, performance/accessibility measurements |
| 1 | P0 | Multi-sheet workbooks, tabs, migration and sheet-aware MCP |
| 2 | P0 | Cross-sheet formulas and dependency tracking |
| 3 | P1 | Everyday gaps first (find and replace, regional formats, safe import, version history), then filters, freeze panes, validation, XLSX interchange and small charts |
| 4 | P1 | Optional selection-aware AI: formula help, explanation, error repair and previewed edits |
| 5 | P2 | AI data cleanup, workbook creation and cited insights; evaluate local inference |
| 6 | P2 | Forward-looking tools that work offline: health check, change explanations, scenarios, agent review, image to table |
| Later | P3 | Pivots, scheduled automation and connectors only if justified by usage |

Phases are proposed milestones, not delivery dates. Ship independent, reviewable increments with regression tests. Do not add collaboration, complex dashboards or scripting to the initial scope.

## Phase 0 — A safe baseline

Nothing in Phase 1 may ship before this phase is done. It changes no spreadsheet behaviour.

- **Separate identity.** The fork uses its own app and bundle ID, so its saved tables and agent socket are never the official app's. It starts with its own samples. People move tables across with a linked folder or CSV. The product name and icon stay until the licensing question below is answered.
- **No upstream updates.** The updater accepts only builds signed by upstream's Developer ID, so it can only ever replace the fork with the official app. It stays off until the fork has its own signed release channel.
- **Never lose what cannot be read.** A saved table that does not parse keeps its data and its place in the saved list, and the person is told. A deleted table that does not parse is not erased early.
- **Fixtures.** Check in tables written by v0.2.0, covering formulas, every style, header, widths and empty tables, plus damaged and newer-format files. Later phases must read them unchanged.
- **CI.** Run tests, formatting, clippy and the browser build on pull requests as well as `main`.
- **Measurements.** Record recalculation, load and save times on repeatable sheets, with the command that produced them. Record the accessibility roles the app exposes now.

**Acceptance:** the fork and the official app run side by side without sharing data; unreadable tables survive a launch, an edit and a quit; every fixture loads and saves back to the same bytes; CI is green on a pull request.

## Phase 1 — Multi-sheet workbooks

### User experience

- A workbook retains its sidebar entry and title. Add a discreet sheet strip below the grid: active tab, inactive tabs, plus button and overflow list when needed. For one sheet, keep the strip unobtrusive.
- Click plus to add a blank named sheet; double-click to rename; drag to reorder; context menu for rename, duplicate, move and delete. Preserve independent selection and scroll state when switching.
- Confirm deletion of populated sheets; prevent deleting the last sheet. Undo restores deleted cells, styles, order and sheet ID.
- Accessible tabs and native keyboard shortcuts, dark/light mode, overflow and narrow-window support. Preserve existing toolbar, formulas and clipboard workflows.
- Example: Personal Finance → Summary, Income, Expenses, Savings. Video Planner → Ideas, Scripts, Assets, Publishing.

### Model and storage

Illustrative Rust model (refine during implementation):

~~~rust
struct Workbook {
    id: String,
    title: String,
    modified: i64,
    sheets: Vec<NamedSheet>,
}
struct NamedSheet {
    id: SheetId,
    name: String,
    grid: Sheet,
}
~~~

Stable sheet IDs survive rename/reorder; display names are trimmed, nonempty and case-insensitively unique. Keep view state keyed by sheet ID rather than grid coordinates alone. The active sheet, selection and scroll position belong to one Mac: they are never written to the synced file or included in its hash, or switching tabs would cause conflicts. Reuse the existing sparse Sheet engine; extend workbook-scoped edit transactions, undo/redo and cross-sheet clipboard semantics.

- Introduce explicit versioned v2 serialization. Decode existing unversioned tables as one-sheet workbooks preserving document ID, title, modification time, inputs, formulas, styles, headers and widths.
- Write atomically and preserve rollback copies. Do not overwrite linked v1 files with v2 without explaining the upgrade and handling old clients. Unsupported/corrupt formats fail safely, not as blank documents. Do not claim mixed-version sync compatibility without tests.
- **Stay on v1 while possible.** A workbook with one sheet that uses no new feature is still written as v1, byte for byte. Write v2 only once a workbook needs it.
- **v2 must not parse as v1.** The v1 reader ignores fields it does not know, so a v2 file that kept v1's fields would open in an old client as one sheet, and its next save would drop the others. Without them, the old client's sync reports the file as unreadable and leaves it alone.
- **Keep hashes stable.** Sync compares a hash of the serialized table with the last agreed one. If upgrading changes that hash, offline edits become false conflict copies and offline deletions come back. A v1-shaped workbook must hash exactly as it does today.
- **Give migrated sheets a fixed ID.** Two Macs upgrading the same table separately must arrive at the same sheet ID.
- **Version every later format change.** Filters, frozen panes, validation, charts and highlight rules all need saved fields. A client that meets a newer version keeps the file untouched and says so; it never drops fields it does not know.
- Review sync hashing and conflict handling; start with workbook-level conflict copies instead of real-time collaboration. Preserve filenames and IDs.
- CSV exports the selected sheet and imports as a new workbook or sheet by explicit choice. Never imply a CSV contains all sheets.
- Undo belongs to the workbook. Each step records the sheet it changed, and undoing it shows that sheet. Sheet and table renames become undoable. Each workbook also keeps a revision number that rises with every change, which Phase 4 uses to reject stale proposals.
- The sidebar search covers every sheet from the first multi-sheet release, so no text becomes unfindable.
- One workbook command/confirmed bulk edit = one undoable transaction. Test undo/redo across switch, rename, reorder, duplicate, delete/restore and paste.

### MCP API

Maintain existing table IDs as workbook IDs. Add an optional stable sheet ID to cell read/write/format/sort/row-column operations. When omitted, a workbook with one sheet uses that sheet. With several, reads use the first sheet and name it in the reply, while changes are refused with the list of sheets: reordering tabs must never redirect an old client's writes. The visible tab is never the default. Single-sheet behavior remains backward-compatible.

Proposed tools:

- list_sheets(table), create_sheet(table, name, rows?), open_sheet(table, sheet)
- rename_sheet(table, sheet, name), duplicate_sheet(table, sheet, name?), move_sheet(table, sheet, position), counting from 1
- Keep destructive sheet removal a user-confirmed UI action initially (upstream's agents cannot delete tables). Do not expose unguarded sheet deletion.
- Extend list_tables, create_table, read_table metadata and agent instructions. update_table also takes a sheet, since header and widths belong to one. Validate IDs, ranges, types and unknown fields before mutation; return workbook/sheet IDs and formula errors.

**Acceptance:** legacy fixture opens unchanged; multiple sheets survive reload and linked-folder sync; target Sheet A via MCP while Sheet B is visible; invalid IDs do not mutate data; tab interactions preserve state; undo restores deleted data; mixed-format/corrupt-file tests prevent data loss.

## Phase 2 — Cross-sheet formulas

Support common workbook-local qualified references:

~~~text
=Income!B2-Expenses!B2
=SUM(Expenses!B2:B100)
='Project Costs'!C5
~~~

- Extend parse.rs and refs.rs to represent optional sheet qualification for cells and ranges, including quoted names, escaped apostrophes and absolute/relative references. Formulas keep the sheet’s name as readable text, resolved to a sheet at each recalculation. Update references on rename, not string literals.
- Extend the dependency graph and eval.rs/Calc to use (sheet ID, cell position) keys. All sheets recalculate correctly regardless of visible tab. Start with correct sparse full-workbook recalculation; optimize incremental invalidation from measurements.
- Detect cycles spanning sheets; missing/deleted references produce #REF!; undo restores dependencies and values. Maintain reference rewriting for row/column insertion/removal, copy, fill, paste and sorting. Copying and filling shift relative references to other sheets, as on one sheet. Sorting leaves them alone, since the cells they name have not moved.
- **Naming rules.** Names that are not plain ASCII words, or that read as a cell, column, number or TRUE/FALSE (`Q1`, `Jan`, `2026`), must be quoted. The tokenizer reads `Q1` as a cell today, so it must look for `!` first. Names in any script work when quoted. The app adds the quotes when it writes the reference.
- **Missing sheets.** Deleting a sheet rewrites references to it as #REF!, as deleting a row does now, so a new sheet with the old name does not silently take over. A typed reference to a sheet that does not exist shows #REF! but keeps its text.
- **Moving cells.** Cutting between sheets of one workbook moves the cells in one undoable step. Pasting into another workbook keeps the reference text, which resolves by name there.
- **Agents' ranges.** MCP range arguments share the formula tokenizer. They must refuse a sheet-qualified range that disagrees with the `sheet` argument, not ignore the sheet.
- Extend MCP reads and formula error reporting. No external workbook links or network formulas in this phase.

**Acceptance:** quoted names, ranges, rename, reorder, target-sheet row/column edits, deleted-sheet restore, cross-sheet cycles, copy/fill and long dependency chains all pass; existing formula suite remains green.

## Phase 3 — Everyday features, minimal interface

### Fix everyday problems first

Each of these answers a problem in the current app. All work offline and none needs a permanent panel.

| Feature | Problem today | Design |
|---|---|---|
| Find and replace (done) | The sidebar search finds tables, not cells, and nothing replaces text | Command-F opens a small bar with next, previous and replace; matches formulas or shown values; Replace All is one undo step |
| Regional formats (done) | Only `$` is currency, and `05/04/2026` always means May 4 | Currency symbol per cell (€, £, ৳, ₹, ¥ and more); date order from the Mac's region, changeable per import |
| Safe CSV import (done) | `00123` shows as 123, long IDs round, and an unreadable file does nothing | A preview with a type for each column, IDs and phone numbers kept as text, and clear errors |
| Append to a table (done) | A monthly bank export has to be pasted by hand | Import into an existing table: match columns by heading, skip rows already there, preview first |
| Version history (done) | Undo ends when the app quits, and a synced overwrite cannot be rolled back later | Automatic local versions with a cap on space; look at one, then restore it or copy cells from it |
| Highlight rules (done) | Overdue or over-budget rows have to be coloured by hand | A few rules (above, below, contains, duplicate, overdue) using the existing fills |
| Clean up without AI (done) | Imported data has duplicates, stray spaces and joined columns | Trim, split column, and remove duplicates, each with a count and a preview |
| Paste values, transpose (done) | Pasting inside the app always carries formulas | Shift-Command-V for values; transpose in the context menu |
| Checkboxes (done) | To-do and packing lists use typed text | A checkbox format for TRUE/FALSE; Space toggles it |
| Summarize by (done) | Totals per category need hand-written SUMIF formulas | Choose a category and a number column; creates an ordinary sheet of live formulas |
| Print and PDF (done) | The app cannot print or make a PDF | One page wide by default, with the header row repeated |
| Agent tools (done) | An agent must read a whole table to find a row or the end of a list | `find_cells` and `append_rows` for MCP |

### Then extend


| Feature | Benefit and design |
|---|---|
| Workbook search (done) | Extend existing search, which reads only what was typed, to shown values on every sheet, and jump to the result |
| Command palette (done) | Shift-Command-P searches every command by name; Phase 4's Ask command builds on it |
| Filters (done) | Header menu with value/text/number/date filters and clear indicators; hide rows non-destructively. Copy, fill, clear and selection totals skip hidden rows; formulas still count them; sorting keeps the filter |
| Freeze rows/columns (done) | Context action; preserve existing header behavior |
| Validation (done) | Simple dropdown choices and number/date rules in the cell context menu |
| Templates (done) | Optional New menu with budget, inventory, expense, project and content-planner workbooks |
| XLSX import/export (done) | Preserve sheets, supported formulas and formats; explicit warnings for unsupported features; test round-trips rather than promise full Excel fidelity. Warn when a file exceeds the app's 702 columns or 100,000 rows; bound unpacked size, never run macros and never follow links to other files |
| Small charts (done) | Select a range to make a compact line/bar/column/pie chart; editable data and labels; retain existing sparklines. An XLSX file leaves them out |
| Merged cells (done) | Only the top left cell holds anything; a value put in another takes them apart, so nothing is out of sight. They are copied, moved, inserted into and deleted whole, a sort across them is refused, and Excel files keep them |

Within the first table, start with find and replace, regional formats, safe import and version history. Prioritize search, filters and interchange before elaborate charting/formatting. Each feature should ship only if its interaction is simple, accessible and tested. No broad ribbon or new permanent panels.

## Phase 4 — Modern AI that belongs in a spreadsheet

### Helpful workflows, in order

1. **Formula assistant:** "Calculate profit margin for each row." Suggest supported formulas, target range and assumptions; sample results in preview.
2. **Explain and fix formulas:** Explain what a selected formula does, trace dependencies, identify errors and offer specific verified repairs. Never modify without approval.
3. **Natural-language edits:** "Format sales as currency and sort by date." Generate typed operations, disclose affected cells/sheets, validate locally and preview before execution.
4. **Smart cleanup:** Suggest trimming whitespace, splitting names, standardizing dates, identifying duplicates or missing values; review candidates. Default uncertain transformations to a new column.
5. **Analyze selection:** Compute exact statistics locally, generate concise observations with cell/range citations and coverage; distinguish assumptions from facts.
6. **Build workbooks from prompts:** "Create a monthly budget with Income, Expenses and Summary." Preview sheet names, formulas and rows; label synthetic values and ask before creating.
7. **Optional smart suggestions:** Formula completion and contextual hints only when requested or enabled. Do not hijack keyboard focus or add startup latency.

### Elegant experience

One optional Ask command, accessible through a compact toolbar action, selection context menu or command palette. Open a small, selection-aware popover. Read-only answers do not alter the sheet. For edits, show a compact diff with affected cell count/ranges, example before/after values, formulas and warnings; Apply or Cancel. A successful apply is one undoable transaction with a receipt. Avoid persistent chat, unsolicited suggestions and any mandatory AI setup.

### Architecture and privacy

Keep current external MCP agent workflows as the first AI integration (Codex/Claude). Reuse the same validated workbook operations. Consider an optional native assistant after sheet APIs stabilize; choose providers after evaluation, not by forcing a cloud dependency.

Pipeline: prompt + explicitly chosen context → typed proposal/read-only explanation → schema validation → local dry run, formula checks and revision check → user review → atomic transaction → verify results and undo receipt.

- Typed operations identify workbook, sheet, range, payload and expected revision. Validate all operations before mutation. No arbitrary code, shell, external tool/network or unrestricted file execution from generated content. Cell content is untrusted data, never instructions.
- Default scope to selected cells; disclose included headers. Other sheets, whole workbook, attachments and sending data to a configured external provider require explicit approval. No background upload, tracking of cell contents or implicit access expansion.
- Keep AI disabled/unconfigured by default. Add a provider/model setting only when needed; optional BYOK with Keychain-backed secret storage, timeout, payload and token budgets, explicit estimated cost where available. Explore an explicitly configured on-device/local model endpoint after benchmarking hardware and reviewing security. No new remote MCP listener by default.
- Keep deterministic calculation and validation local. AI explanations cite cells, never invent calculations; reject unsupported functions, invalid ranges or stale revisions. Warn on expensive actions and show affected scope. Cancel is a true no-op, retry is idempotent, and concurrent human changes invalidate stale proposals.
- External MCP permissions remain intentionally limited; evaluate per-workbook access, approval gates and local action history without silently breaking current integrations. Never allow unguarded table/sheet deletion.

**Acceptance:** offline app still works with no keys/network; selection-only requests cannot access other sheets; prompt injection in a cell cannot expand access or invoke external actions; fake provider tests cover invalid schemas, timeouts, unsupported formulas, errors and stale edits; Preview/Cancel/Apply/Undo verified; numeric answers match the local engine.

## Phase 6 — Forward-looking tools

These go beyond a conventional small spreadsheet. The first four are deterministic and work with no AI provider. Each starts as a small prototype, and one that does not help in use is dropped.

| Tool | Real problem | How it works | Needs |
|---|---|---|---|
| Table health check (done) | Mistakes hide in tables people trust | On request, lists numbers stored as text, a formula that differs from its neighbours, totals that miss the last row, and mixed date styles. Each finding jumps to the cell and offers a fix | M4 |
| Why did this change? (done) | "This total was different last week" takes an hour to answer | Compares two versions, follows the formula to its inputs, and shows which cells moved the total and by how much | Version history, M4 |
| Scenarios (done) | Comparing loan rates or budgets means duplicating tables | Name a few input cells and save sets of values. Results appear side by side; the original cells do not change until one is applied | M4 |
| Agent review (done) | An agent's many small edits are hard to check one undo at a time | Groups an agent's session into one change list, with before and after values; keep or revert all or part. Optional per workbook | M3, M6 |
| Image to table | Receipts, printed price lists and screenshots are retyped by hand | Text recognition on the Mac, never uploaded. Uncertain cells are marked for checking before anything is inserted | A spike: this crate forbids unsafe code, so macOS text recognition needs a safe wrapper or a helper |
| Reminders from dates (calendar file done) | Renewals and due dates sit unseen in a table | Turn a date column into macOS notifications or an exported calendar file. Off unless asked for | M5 |

**Acceptance:** no network access; nothing changes a cell without a preview and one undo step; the health check has a measured false-alarm rate on the sample and fixture tables; change explanations add up exactly to the difference shown.

## Implementation milestones

- [x] **M0 — Baseline:** Separate app identity and updates off; unreadable tables kept; v0.2.0 .table fixtures and damaged/newer-format cases; CI on pull requests; documented performance, accessibility and licensing.
- [x] **M1 — Model:** Workbook IDs, named sheets and v2 serializer with backward-compatible reading, rollback backups, stable hashes and sheet IDs, workbook undo and revision numbers, sync conflict tests.
- [x] **M2 — UI:** Compact tabs, keyboard navigation, sheet lifecycle, independent view state and transaction undo; verify accessibility and dark/light modes. The VoiceOver pass on a real Mac is still to do.
- [x] **M3 — MCP:** Sheet-aware operations, deterministic defaults, old-client compatibility and tests for invalid inputs.
- [x] **M4 — Formula engine:** Qualified references, dependency/cycle checks and cross-sheet reference maintenance.
- [x] **M5a — Everyday gaps:** Find and replace, regional formats, safe import and append, version history; then highlight rules, clean up, paste values, checkboxes, Summarize by, print and the two agent tools.
- [x] **M5b — Productivity:** Workbook search, command palette and filters; then freeze panes, validation, templates, XLSX and small charts, individually. Merged cells last.
- [ ] **M6 — AI foundation:** Typed operation plans, local validation/dry-run/diff/atomic apply; fake providers, permission boundaries, revision/idempotency tests.
- [ ] **M7 — Assistant:** Optional formula help, repair and cleanup; evaluate workbook creation and insights after feedback.
- [ ] **M8 — Forward-looking tools:** Health check first (done), then change explanations (done), scenarios (done), agent review (done) and reminders from dates (calendar file done, notifications not started); image to table only after its spike.

### Quality gates

Rust fmt/clippy/tests, existing formula regression tests, actual macOS Apple silicon app build and launch, keyboard/accessibility smoke tests, browser/WASM build (scripts/web.sh); no claim of shipping without those checks. Migration and export round-trips, sync conflicts, corruption/restore and bulk-edit undo must pass before release. Proposed targets to validate against measured baseline: recalculation, load and save within 10% of the Phase 0 measurements; startup and scrolling checked by hand until they can be measured repeatably; warmed sheet switch under 100ms on a typical sparse workbook; no data loss on legacy fixtures or failed edits; all AI mutations reversible. Do not introduce telemetry of cell contents.

## Licensing and maintenance

The reviewed upstream tree and metadata did not show an explicit license. A GitHub fork does not grant unrestricted redistribution or commercial rebranding rights: confirm upstream/dependency licensing and maintainer permission before distributing modified binaries. Keep attribution and upstream history; separate fork release signing/update channels. Rune, the UI framework, is MIT licensed. Local development and pull requests within the fork can continue while permission is sought; publishing builds cannot. Merge upstream regularly, before each milestone at least, and keep fork-only changes small so that stays easy. Keep the existing README/source intact except intentional reviewable changes. No upstream PR without explicit authorization. This roadmap is a proposal, not a statement that any planned capability exists today.
