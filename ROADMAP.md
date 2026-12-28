# Tables — Product & Engineering Roadmap

**Status:** Proposed. No new features implemented yet.  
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
| Interchange | CSV import/export | No multi-sheet interchange; XLSX is a planned addition |
| Visuals | Cell sparklines, no other charts or merged cells (per agent instructions) | Small, useful charts are candidates |

## Release priorities

| Phase | Priority | Target outcome |
|---|---|---|
| 0 | P0 | Baseline fixtures, licensing review, performance/accessibility measurements |
| 1 | P0 | Multi-sheet workbooks, tabs, migration and sheet-aware MCP |
| 2 | P0 | Cross-sheet formulas and dependency tracking |
| 3 | P1 | Workbook search, filters, freeze panes, validation, XLSX interchange and small charts |
| 4 | P1 | Optional selection-aware AI: formula help, explanation, error repair and previewed edits |
| 5 | P2 | AI data cleanup, workbook creation and cited insights; evaluate local inference |
| Later | P3 | Pivots, scheduled automation and connectors only if justified by usage |

Phases are proposed milestones, not delivery dates. Ship independent, reviewable increments with regression tests. Do not add collaboration, complex dashboards or scripting to the initial scope.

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
    active_sheet_id: SheetId,
}
struct NamedSheet {
    id: SheetId,
    name: String,
    grid: Sheet,
}
~~~

Stable sheet IDs survive rename/reorder; display names are trimmed, nonempty and case-insensitively unique. Keep view state keyed by sheet ID rather than grid coordinates alone. Reuse the existing sparse Sheet engine; extend workbook-scoped edit transactions, undo/redo and cross-sheet clipboard semantics.

- Introduce explicit versioned v2 serialization. Decode existing unversioned tables as one-sheet workbooks preserving document ID, title, modification time, inputs, formulas, styles, headers and widths.
- Write atomically and preserve rollback copies. Do not overwrite linked v1 files with v2 without explaining the upgrade and handling old clients. Unsupported/corrupt formats fail safely, not as blank documents. Do not claim mixed-version sync compatibility without tests.
- Review sync hashing and conflict handling; start with workbook-level conflict copies instead of real-time collaboration. Preserve filenames and IDs.
- CSV exports the selected sheet and imports as a new workbook or sheet by explicit choice. Never imply a CSV contains all sheets.
- One workbook command/confirmed bulk edit = one undoable transaction. Test undo/redo across switch, rename, reorder, duplicate, delete/restore and paste.

### MCP API

Maintain existing table IDs as workbook IDs. Add an optional stable sheet ID to cell read/write/format/sort/row-column operations. When omitted, use a documented deterministic default (first sheet), not whichever tab is visible, and return the resolved sheet; encourage explicit sheet IDs for all multi-sheet clients. Single-sheet behavior remains backward-compatible.

Proposed tools:

- list_sheets(table), create_sheet(table, name, rows?), open_sheet(table, sheet)
- rename_sheet(table, sheet, name), duplicate_sheet(table, sheet, name?), move_sheet(table, sheet, index)
- Keep destructive sheet removal a user-confirmed UI action initially (upstream's agents cannot delete tables). Do not expose unguarded sheet deletion.
- Extend list_tables, create_table, read_table metadata and agent instructions. Validate IDs, ranges, types and unknown fields before mutation; return workbook/sheet IDs and formula errors.

**Acceptance:** legacy fixture opens unchanged; multiple sheets survive reload and linked-folder sync; target Sheet A via MCP while Sheet B is visible; invalid IDs do not mutate data; tab interactions preserve state; undo restores deleted data; mixed-format/corrupt-file tests prevent data loss.

## Phase 2 — Cross-sheet formulas

Support common workbook-local qualified references:

~~~text
=Income!B2-Expenses!B2
=SUM(Expenses!B2:B100)
='Project Costs'!C5
~~~

- Extend parse.rs and refs.rs to represent optional sheet qualification for cells and ranges, including quoted names, escaped apostrophes and absolute/relative references. Resolve to stable IDs while retaining readable formula text. Update references on rename, not string literals.
- Extend the dependency graph and eval.rs/Calc to use (sheet ID, cell position) keys. All sheets recalculate correctly regardless of visible tab. Start with correct sparse full-workbook recalculation; optimize incremental invalidation from measurements.
- Detect cycles spanning sheets; missing/deleted references produce #REF!; undo restores dependencies and values. Maintain reference rewriting for row/column insertion/removal, copy, fill, paste and sorting. Specify cross-sheet relative/absolute behavior.
- Extend MCP reads and formula error reporting. No external workbook links or network formulas in this phase.

**Acceptance:** quoted names, ranges, rename, reorder, target-sheet row/column edits, deleted-sheet restore, cross-sheet cycles, copy/fill and long dependency chains all pass; existing formula suite remains green.

## Phase 3 — Everyday features, minimal interface

| Feature | Benefit and design |
|---|---|
| Workbook search | Extend existing search to all sheet values/formulas and jump to the result |
| Filters | Header menu with value/text/number/date filters and clear indicators; hide rows non-destructively |
| Freeze rows/columns | Context action; preserve existing header behavior |
| Validation | Simple dropdown choices and number/date rules in the cell context menu |
| Templates | Optional New menu with budget, inventory, expense, project and content-planner workbooks |
| XLSX import/export | Preserve sheets, supported formulas and formats; explicit warnings for unsupported features; test round-trips rather than promise full Excel fidelity |
| Small charts | Select a range to make a compact line/bar/column/pie chart; editable data and labels; retain existing sparklines |
| Merged cells | Lower priority; implement only after sort, clipboard, reference and undo semantics are clear |

Prioritize search, filters and interchange before elaborate charting/formatting. Each feature should ship only if its interaction is simple, accessible and tested. No broad ribbon or new permanent panels.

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

## Implementation milestones

- [ ] **M0 — Baseline:** Pin upstream revision; legacy .table fixtures, formula and UI test inventory, synced conflict/migration fixtures; document performance, accessibility and licensing.
- [ ] **M1 — Model:** Workbook IDs, named sheets and v2 serializer with backward-compatible reading, rollback backups, sync conflict tests.
- [ ] **M2 — UI:** Compact tabs, keyboard navigation, sheet lifecycle, independent view state and transaction undo; verify accessibility and dark/light modes.
- [ ] **M3 — MCP:** Sheet-aware operations, deterministic defaults, old-client compatibility and tests for invalid inputs.
- [ ] **M4 — Formula engine:** Qualified references, dependency/cycle checks and cross-sheet reference maintenance.
- [ ] **M5 — Productivity:** Search and filters, then small validation/interchange features individually.
- [ ] **M6 — AI foundation:** Typed operation plans, local validation/dry-run/diff/atomic apply; fake providers, permission boundaries, revision/idempotency tests.
- [ ] **M7 — Assistant:** Optional formula help, repair and cleanup; evaluate workbook creation and insights after feedback.

### Quality gates

Rust fmt/clippy/tests, existing formula regression tests, actual macOS Apple silicon app build and launch, keyboard/accessibility smoke tests, browser/WASM build if supported upstream; no claim of shipping without those checks. Migration and export round-trips, sync conflicts, corruption/restore and bulk-edit undo must pass before release. Proposed targets to validate against measured baseline: startup and scrolling within 10% of upstream; warmed sheet switch under 100ms on a typical sparse workbook; no data loss on legacy fixtures or failed edits; all AI mutations reversible. Do not introduce telemetry of cell contents.

## Licensing and maintenance

The reviewed upstream tree and metadata did not show an explicit license. A GitHub fork does not grant unrestricted redistribution or commercial rebranding rights: confirm upstream/dependency licensing and maintainer permission before distributing modified binaries. Keep attribution and upstream history; separate fork release signing/update channels. Keep the existing README/source intact except intentional reviewable changes. No upstream PR without explicit authorization. This roadmap is a proposal, not a statement that any planned capability exists today.
