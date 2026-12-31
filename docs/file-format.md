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

## Highlight rules

A table where any sheet has highlight rules is saved as version 3, which is version 2 with `rules` in the sheets that have them. A table with one sheet takes this form too. It goes back to its older form when the last rule is removed.

`rules: [{range: [0, 1, 0, 99999], test: {"Above": {"Value": "500"}}, fill: "Red", row: false}]`

- `range` is the first column and row, then the last ones, counted from 0. A range that ends at row 99999 or column 701 is a whole column or row, and stays whole when rows or columns are inserted.
- `test` is `{"Above": limit}`, `{"Below": limit}`, `{"Contains": "text"}`, `"Duplicate"` or `"Overdue"`. A limit is `{"Value": "500"}`, as typed in a cell, or `{"Column": 2}`, the same row's value in that column.
- `row` fills the whole row. Where rules overlap, the first one wins, and any rule wins over a cell's own `fill`.
- Versions from before there were rules refuse a table that has them and leave its file alone.

## Scenarios

A table where any sheet has scenarios is saved as version 9, with `scenarios` in the sheets that have them. It goes back to its older form when the last one is removed.

`scenarios: {cells: [[1, 0]], results: [[1, 5]], sets: [{name: "High rate", values: ["9%"]}]}`

- `cells` are the cells that the scenarios change and `results` the ones they compare, each its column and row, counted from 0. There are at most 12 of each, and at least one of `cells`.
- `values` has one for each of `cells`, as typed in a cell. None is a formula. A sheet has at most 8 scenarios.
- They follow their cells when rows or columns are inserted or deleted. A deleted cell takes its values with it.
- Versions from before there were scenarios refuse a table that has them and leave its file alone.

## Formulas

A formula is kept as it was typed, with other sheets by name: `=SUM(Income!B2:B9)`, `='Project Costs'!C5`. The app rewrites the name in every formula when the sheet is renamed. This is not a new form: a table with one sheet can hold such a formula and is still saved the old way. v0.2.0 shows #ERROR! in that cell and keeps its text.

## Number formats

A cell's `format` is `Number`, `Currency`, `Percent`, `Date`, `Checkbox` or `Text`. `Currency` is dollars. Others have their code after it: `Currency EUR`, `Currency BDT`. Versions from before those existed refuse a table that has one and leave its file alone. A separate field for the currency would be dropped by them, turning euros into dollars.

`Checkbox` draws a cell that holds `TRUE` or `FALSE` as a box. The text in `cells` stays `TRUE` or `FALSE`. As with the currencies, versions from before it refuse a table that has one and leave its file alone.

Dates typed in numbers are saved so that they read the same on every computer. `5/4/2026` in a saved table is always May 4. Where the region puts the day first, typing it saves `2026-04-05`.

## Earlier versions

A version is a table's saved text from before a later save replaced it, in the same forms as above. On a Mac each is a file, `versions/<id>/<edited>-<kept>.json`, beside the app's saved data. In a browser they are in `localStorage` with the tables. They are never put in a linked folder.

- One is kept at the first change after the app opens, then at most every 10 minutes while a table changes. One is always kept before a synced copy or a restored version replaces a table.
- After a day, the last version of each day (UTC) stays. All versions together take at most 50 MB, or 1 MB in a browser. Past that, the table whose versions take the most room loses its oldest.
- Empty tables, and changes to only a table's name, make no version. Deleting a table for good deletes its versions.

## Files it refuses

An unknown version, an unknown field, no sheets, two sheets with one ID or name, a sheet ID above 9223372036854775807, more than 20 rules on a sheet, or a rule that makes no sense. A refused table stays saved as it is and the sidebar mentions it. Any new saved field therefore needs a new version number.
