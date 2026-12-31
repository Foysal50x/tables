## Tables

Tables is a minimal, native spreadsheet app for macOS. It's like Apple Notes for Excel.

- Over 100 of the functions you already know, from `SUM` and `IF` to `XLOOKUP`.
- Currency (€, £, ৳, ₹, ¥ and more), percent and date formats, text styles, and cell colors.
- Several sheets in one table, as tabs, with formulas that read across them: `=SUM(Income!B2:B9)`.
- Find and replace, sorting, filling, and undo.
- Freeze rows and columns, so they stay in view while the rest scrolls.
- Small charts: columns, bars, lines and pies of the cells you select, which follow every change.
- Merged cells, for titles and groups. What would be out of sight in one takes it apart instead.
- New tables from templates: budget, expenses, inventory, project and content planner.
- Limit what cells hold to a list of choices, or to numbers or dates in a range. A cell with a list shows it as you type.
- Filters by value, text, number or date. Copying, filling and clearing leave hidden rows alone, and formulas still count them.
- CSV import with a preview: codes keep their zeros, dates are read in one order, and nothing runs as a formula. A later file’s rows can be added to a sheet, without the ones already there. CSV export.
- Excel files, in and out, with every sheet and its formulas, number formats, colors and column widths. What a file or a table can’t hold is listed.
- Highlight rules that fill cells or whole rows: above, below, contains, duplicates and overdue. A limit can be another column, such as a budget.
- Clean Up: trim extra spaces, remove repeated rows and split a column, each with a count and a preview.
- Check for Mistakes: lists numbers and dates kept as text, formulas unlike the ones around them and totals that miss the last rows, on every sheet. Each shows its fix first.
- Why Did This Change?: compares a number with an earlier version and lists the changes that moved it, and by how much. They add up to the difference.
- Scenarios: tries sets of values for a few cells and shows what each makes of the results, side by side. The table changes only when one is used.
- Summarize: totals, averages or counts by category, on a sheet of ordinary formulas that follow the rows.
- Reminders from Dates: saves the coming dates of a column as a calendar file, with an alert on the day, a day before or a week before.
- Checkboxes: click one, or press Space to check all that are selected.
- Print, or export a PDF on the Mac: one page wide where that can be read, with the heading row on every page.
- Search in the sidebar finds what cells show on every sheet of every table, and goes to the cell.
- Find a Command (Shift-Command-P) runs any command by its name.
- Paste Values (Shift-Command-V) leaves formulas behind, and Paste Rows as Columns turns a table on its side.
- Earlier versions of each table, kept on this computer: look at one, copy cells from it, or restore it.
- Tables kept on your Mac, or in Dropbox, iCloud Drive or any other folder you choose.
- A built-in MCP server, so you can modify tables from Claude or ChatGPT.

Tables is written in Rust with [Rune](https://github.com/anomalyco/rune).

<p align="center">
<picture>
<source media="(prefers-color-scheme: dark)" srcset="assets/screenshot-dark.png">
<img src="assets/screenshot-light.png" width="750" alt="Tables showing a monthly budget">
</picture>
</p>

## Installing Tables

[Download Tables](https://github.com/taylorotwell/tables/releases/latest/download/Tables.zip), unzip it, and move it to your Applications folder. It requires a Mac with Apple silicon.

## Connecting Your Agents

Tables speaks [MCP](https://modelcontextprotocol.io), so an agent can read, search, create, add to and edit your tables while you watch. Command-Z takes back an agent's edits one step at a time, and agents can't delete a table or a sheet. A bar under the cells says when an agent changed a table. Review lists the changes with what was there before, to keep or revert one by one or all together. Your own edits stay. It can be turned off for a table, and lasts until the app quits.

To add Tables to Claude Code:

```bash
claude mcp add --scope user tables -- /Applications/Tables.app/Contents/MacOS/Tables mcp
```

To add Tables to Codex:

```bash
codex mcp add tables -- /Applications/Tables.app/Contents/MacOS/Tables mcp
```

Then ask for something like "Make a table comparing these three quotes". Tables opens by itself if it is closed.
