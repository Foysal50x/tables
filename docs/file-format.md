# How tables are saved

Each table is one JSON text, kept in the app's saved data and, with a linked folder, as `<id>.table`.

## One sheet

`{title, modified, header, widths, cells}`, exactly as upstream v0.2.0 writes it. A table keeps this form while it has a single sheet with the first ID (`1`) and the name `Sheet 1`. The official app can open it, and the hashes that syncing remembers still match.

## Several sheets

`{version: 2, title, modified, sheets: [{id, name, header, widths, cells}]}`. A table changes to this form when it gets a second sheet or its only sheet is renamed. It goes back if that is undone.

- v0.2.0 refuses this form, because `header`, `widths` and `cells` are not where it needs them. It leaves the file alone instead of showing one sheet and dropping the rest.
- The last single-sheet text is kept in the app's saved data as `single.<id>` until the table is deleted for good. Nothing in the app restores it.
- Sheet IDs are numbers that never change and are not reused while the undo history remembers them. Names are unique, ignoring case.
- The visible sheet, selections and scroll positions are never saved.

## Formulas

A formula is kept as it was typed, with other sheets by name: `=SUM(Income!B2:B9)`, `='Project Costs'!C5`. The app rewrites the name in every formula when the sheet is renamed. This is not a new form: a table with one sheet can hold such a formula and is still saved the old way. v0.2.0 shows #ERROR! in that cell and keeps its text.

## Number formats

A cell's `format` is `Number`, `Currency`, `Percent`, `Date` or `Text`. `Currency` is dollars. Others have their code after it: `Currency EUR`, `Currency BDT`. Versions from before those existed refuse a table that has one and leave its file alone. A separate field for the currency would be dropped by them, turning euros into dollars.

Dates typed in numbers are saved so that they read the same on every computer. `5/4/2026` in a saved table is always May 4. Where the region puts the day first, typing it saves `2026-04-05`.

## Files it refuses

An unknown version, an unknown field, no sheets, two sheets with one ID or name, or a sheet ID above 9223372036854775807. A refused table stays saved as it is and the sidebar mentions it. Any new saved field therefore needs a new version number.
