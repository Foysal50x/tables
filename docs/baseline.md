# Baseline

What the app did and cost before workbooks, recorded on December 28, 2026 for source identical to upstream v0.2.0 ([48d81e6](https://github.com/taylorotwell/tables/commit/48d81e6c27143803a7b525fbbc9ddf62899baf59)) plus the Phase 0 safety changes. Later phases compare against this page.

## Performance

Apple M1 Pro, 16 GB, macOS 27.3.1, Rust 1.99.1, release build. Each figure is the median of 21 runs after one warm-up. Each row holds a number, a price, a product and a running total, so half the cells are formulas and the totals form one long chain.

| Sheet | Recalculate | Write | Read | Saved size |
|---|---|---|---|---|
| 200 rows, 800 cells | 0.47 ms | 0.05 ms | 0.17 ms | 20 KB |
| 2,000 rows, 8,000 cells | 3.50 ms | 0.44 ms | 1.45 ms | 214 KB |
| 10,000 rows, 40,000 cells | 19.95 ms | 2.39 ms | 8.70 ms | 1.1 MB |

Setting up the app's state on its sample tables takes 0.14 ms. This leaves out the window and first frame. Write and read cover turning a table into text and back, not the disk.

To repeat:

```bash
cargo test --release --locked --lib measure -- --ignored --nocapture
```

Compare figures only from the same Mac. Every edit recalculates the whole sheet, so a workbook that recalculates every sheet adds these costs together.

**Not measured:** time to first frame, scrolling frame rate, and memory.

## Tests

- 60 tests in upstream v0.2.0: formulas, sync, MCP, updates, and the interface driven through a window with no screen.
- 8 added in Phase 0, and one measurement that runs only when asked.
- `fixtures/v0.2.0` holds tables written by unmodified v0.2.0 code: its four samples, an empty table, and one using every format, text style, base color, alignment and error, some shaded and Tailwind colors, and the last cell a sheet can have. They must load and save back byte for byte.
- `fixtures/unreadable` holds a file cut short, an empty file, and one from an imagined newer version.
- Two hashes from the sync code are pinned. Changing them would turn offline edits into copies and bring back deleted tables.

## Accessibility

From reading the source, not from a VoiceOver session:

- Roles in use: `button`, `toolbar`, `grid`, `status`, `listbox`, `option` and `dialog`. The search field, table name, formula bar, row and column headings, and cells with text have labels.
- Cells are labelled with what they show but not with their position, and empty cells have no label.
- The grid, sidebar and most commands work from the keyboard.

A VoiceOver pass on a real Mac is still to do. The sheet tabs added in Phase 1 use the `tablist` and `tab` roles, checked in the browser build only.

## Licensing

- Neither upstream nor this fork has a license file, and GitHub reports none. Publishing builds of this fork needs permission from upstream's author.
- Rune, the interface framework, is MIT licensed.
- All other crates in `Cargo.lock` declare permissive licenses (MIT, Apache-2.0, BSD-3-Clause, Zlib, Unlicense, Unicode-3.0). One also includes a font under OFL-1.1. A published build must carry their notices.

## Differences from the official app

- App and bundle ID `io.github.foysal50x.tables`, so saved tables and the agent socket are separate. The two run side by side.
- Update checks are off, with no menu item.
- Tables that cannot be read stay saved, and the sidebar mentions them. Before this, such a table left the list, and with a synced folder its good copy was deleted from the folder too.
- Both apps are still called Tables, and both register with Claude and ChatGPT as `tables`. Connecting from one replaces the other's entry.
- `scripts/mac-app.sh` needs full Xcode for its icon step, not only the Command Line Tools.
