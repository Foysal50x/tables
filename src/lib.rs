//! Tables: a small, quick spreadsheet.

#![forbid(unsafe_code)]

mod actions;
#[cfg(unix)]
mod agent;
mod app;
mod chart;
mod check;
mod clean;
mod commands;
#[cfg(unix)]
mod connect;
mod edit;
mod engine;
mod filter;
mod find;
mod grid;
mod health;
mod highlight;
mod import;
#[cfg(unix)]
mod mcp;
mod plot;
#[cfg(any(target_os = "macos", target_arch = "wasm32"))]
mod print;
mod region;
mod reminders;
mod review;
mod samples;
mod save;
mod scenario;
mod search;
mod sheets;
mod store;
mod summarize;
mod swipe;
#[cfg(not(target_arch = "wasm32"))]
mod sync;
mod templates;
mod theme;
mod ui;
#[cfg(test)]
mod ui_tests;
#[cfg(unix)]
mod update;
mod versions;
mod why;
mod workbook;

use app::App;
use rune::{AppSpec, Titlebar, Tx};
#[cfg(not(target_arch = "wasm32"))]
use rune::{MenuItem, Shortcut};

fn spec(init: fn() -> App) -> AppSpec<App> {
    AppSpec {
        min_size: Some((720.0, 420.0)),
        families: if cfg!(target_os = "macos") {
            ("system-ui", "ui-monospace")
        } else {
            ("Inter", "ui-monospace")
        },
        poll: Some(App::poll),
        on_key: Some(App::key),
        ..AppSpec::new("Tables", (1180.0, 760.0), init, ui::view)
    }
}

fn build(init: fn() -> App) -> rune::App<App> {
    let app = rune::App::new(spec(init))
        .titlebar(Titlebar::new(ui::BAR_H))
        .on_popup_menu(|s: &mut App, request, _| s.menu = Some(request))
        .on_close(leave)
        .on_quit(leave);
    #[cfg(not(target_arch = "wasm32"))]
    let app = menus().into_iter().fold(app, rune::App::menu_item);
    app
}

/// Keeps everything typed so far before the window goes.
fn leave(s: &mut App, tx: &mut Tx) {
    s.settle(tx);
    #[cfg(not(target_arch = "wasm32"))]
    s.flush();
}

/// The Mac menu bar. Undo, Cut, Copy, Paste and Select All are in the standard Edit menu, which
/// sends the same keys the grid listens for.
#[cfg(not(target_arch = "wasm32"))]
fn menus() -> Vec<MenuItem<App>> {
    macro_rules! item {
        ($menu:literal, $id:literal) => {{
            let (title, keys) = commands::named($id);
            let item = MenuItem::new(title, |s: &mut App, tx: &mut Tx| {
                s.command($id, tx);
            })
            .id($id)
            .menu($menu);
            match keys.parse::<Shortcut>() {
                Ok(keys) => item.key_equivalent(keys),
                Err(_) => item,
            }
        }};
    }
    let items = vec![
        item!("File", "new"),
        MenuItem::submenu(
            "New from Template",
            templates::ALL.map(|(id, name)| {
                MenuItem::with_action(name, |s: &mut App, tx: &mut Tx| {
                    s.command(id, tx);
                })
                .id(id)
            }),
        )
        .menu("File"),
        item!("File", "sheet-new"),
        item!("File", "import"),
        item!("File", "import-sheet"),
        item!("File", "import-rows"),
        item!("File", "export"),
        item!("File", "export-excel"),
        #[cfg(target_os = "macos")]
        item!("File", "export-pdf"),
        #[cfg(target_os = "macos")]
        item!("File", "print"),
        MenuItem::separator().menu("File"),
        item!("File", "folder"),
        item!("File", "agents"),
        item!("Edit", "paste-values"),
        item!("Edit", "paste-turned"),
        item!("Edit", "find"),
        item!("Edit", "find-next"),
        item!("Edit", "find-previous"),
        item!("Format", "bold"),
        item!("Format", "italic"),
        MenuItem::separator().menu("Format"),
        item!("Format", "auto"),
        item!("Format", "number"),
        item!("Format", "currency"),
        item!("Format", "percent"),
        item!("Format", "date"),
        item!("Format", "checkbox"),
        item!("Format", "text"),
        MenuItem::separator().menu("Format"),
        item!("Format", "highlight"),
        item!("Table", "row-above"),
        item!("Table", "row-below"),
        item!("Table", "col-left"),
        item!("Table", "col-right"),
        MenuItem::separator().menu("Table"),
        item!("Table", "delete-rows"),
        item!("Table", "delete-cols"),
        MenuItem::separator().menu("Table"),
        item!("Table", "merge"),
        item!("Table", "unmerge"),
        MenuItem::separator().menu("Table"),
        item!("Table", "sort-up"),
        item!("Table", "sort-down"),
        item!("Table", "fill-down"),
        item!("Table", "fill-right"),
        item!("Table", "filter"),
        item!("Table", "clear-filters"),
        item!("Table", "check"),
        item!("Table", "freeze-rows"),
        item!("Table", "freeze-cols"),
        item!("Table", "unfreeze"),
        item!("Table", "clean"),
        item!("Table", "health"),
        item!("Table", "why"),
        #[cfg(unix)]
        item!("Table", "review"),
        item!("Table", "summarize"),
        item!("Table", "reminders"),
        item!("Table", "chart"),
        item!("Table", "scenarios"),
        MenuItem::separator().menu("Table"),
        item!("Table", "sheet-rename"),
        item!("Table", "sheet-duplicate"),
        item!("Table", "sheet-delete"),
        item!("View", "commands"),
        MenuItem::separator().menu("View"),
        item!("View", "sheet-next"),
        item!("View", "sheet-previous"),
        MenuItem::separator().menu("View"),
        item!("View", "sidebar"),
    ];
    #[cfg(unix)]
    if cfg!(target_os = "macos") && update::ENABLED {
        // Without a menu named, it goes under About in the app's own.
        let updates = MenuItem::new("Check for Updates…", |s: &mut App, _| s.updates.check());
        return std::iter::once(updates).chain(items).collect();
    }
    items
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen(start))]
pub fn start() {
    let app = build(App::launch);
    #[cfg(not(target_arch = "wasm32"))]
    let app = {
        let handle = app.handle();
        app.on_ready(move |_| {
            sync::start(handle.clone());
            region::start(handle.clone());
            #[cfg(target_os = "macos")]
            {
                let own = handle.clone();
                handle.update(move |app, _| app.handle = Some(own));
            }
            #[cfg(unix)]
            {
                mcp::listen(handle.clone());
                connect::start(handle.clone());
                if cfg!(target_os = "macos") && update::ENABLED {
                    update::start(handle.clone());
                }
            }
        })
    };
    #[cfg(target_arch = "wasm32")]
    let app = {
        let handle = app.handle();
        app.on_ready(move |_| {
            let own = handle.clone();
            handle.update(move |app, _| app.handle = Some(own));
        })
    };
    #[cfg(unix)]
    let app = {
        if std::env::args().any(|a| a == mcp::BEHIND) {
            app.open_inactive()
        } else {
            app
        }
    };
    app.run();
}

/// Serves Tables to a local agent over standard input and output.
#[cfg(unix)]
pub fn serve_mcp() {
    mcp::serve();
}
