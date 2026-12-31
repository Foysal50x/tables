//! The dialog that adds a sheet of totals by category.

use rune::{El, PopupItem, PopupMenu, Tx, col, row, text};
use rune_kit::{Dialog, Kit};

use crate::app::{App, now_serial};
use crate::engine::summarize::{self, Ask, How, Summary};
use crate::engine::value::grouped;
use crate::engine::{Calc, Pos, col_name};
use crate::theme::{Theme, font};
use crate::ui;

/// The most rows shown before the sheet is made.
const SAMPLES: u32 = 8;

pub struct Summarizing {
    /// The table, and its revision that was looked at.
    on: (String, u64),
    ask: Ask,
    made: Result<Summary, String>,
    /// The first categories with their results.
    samples: Vec<(String, String)>,
    /// The table changed since the last look, so this one is new.
    is_anew: bool,
}

impl App {
    pub fn open_summarize(&mut self) {
        let at = self.sel().active.col;
        self.work_out(summarize::likely(self.sheet(), self.calc(), at));
    }

    /// Works out the sheet and what it would show.
    fn work_out(&mut self, ask: Ask) {
        let doc = self.doc();
        let name = &doc.sheet().name;
        let made = summarize::summarize(name, self.sheet(), self.calc(), ask);
        let mut samples = Vec::new();
        if let Ok(made) = &made {
            let mut book = doc.book();
            // No sheet can have an empty name, so it takes no other's place.
            book.push(("", &made.sheet));
            let mut calc = Calc::default();
            calc.run(&book, now_serial());
            let results = calc.on(book.len() - 1);
            let shown = |col, row| results.display(&made.sheet, Pos::new(col, row));
            samples = (1..made.sheet.used().1.min(SAMPLES + 1))
                .map(|row| (shown(0, row), shown(1, row)))
                .collect();
        }
        self.summarizing = Some(Summarizing {
            on: (doc.id.clone(), doc.revision),
            ask,
            made,
            samples,
            is_anew: false,
        });
    }

    fn finish_summarize(&mut self, tx: &mut Tx) {
        let Some(s) = &self.summarizing else { return };
        if s.on != (self.doc().id.clone(), self.doc().revision) {
            // An agent or the shared folder changed it, and what was shown may be wrong now.
            self.work_out(s.ask);
            if let Some(s) = &mut self.summarizing {
                s.is_anew = true;
            }
            return;
        }
        if !matches!(&s.made, Ok(made) if made.count > 0) {
            return;
        }
        let Some(Summarizing {
            ask,
            made: Ok(made),
            ..
        }) = self.summarizing.take()
        else {
            return;
        };
        let name = format!("By {}", self.column_title(ask.category));
        self.new_sheet(&name, made.sheet, tx);
    }

    pub fn column_title(&self, c: u32) -> String {
        match self.column_name(c) {
            name if name == col_name(c) => format!("Column {name}"),
            name => name,
        }
    }

    /// Opens a menu of the sheet's columns, to change what is asked.
    fn pick_column(&self, now: u32, key: &'static str, set: fn(&mut Ask, u32), tx: &mut Tx) {
        let items = (0..self.sheet().used().0)
            .map(|c| PopupItem::new(c.to_string(), self.column_title(c)).checked(c == now));
        tx.popup_menu(
            PopupMenu::new().items(items),
            key,
            move |s: &mut App, id, _| {
                let col = id.and_then(|id| id.parse().ok());
                if let (Some(col), Some(mut ask)) = (col, s.summarizing.as_ref().map(|s| s.ask)) {
                    set(&mut ask, col);
                    s.work_out(ask);
                }
            },
        );
    }
}

fn counted(n: usize, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        grouped(n as f64, 0),
        if n == 1 { one } else { many }
    )
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let Some(s) = &app.summarizing else { return };
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.summarizing = None;
    let words = |s: String, muted: bool| {
        text(s)
            .font(font(12.0, 400.0))
            .color(if muted { t.muted } else { t.text })
    };
    let ask = s.ask;
    let how = ui::picker(t, "sum-how", ask.how.name(), ask.how.name()).on_press(
        move |_: &mut App, tx: &mut Tx| {
            let items = (How::ALL.iter().enumerate())
                .map(|(i, how)| PopupItem::new(i.to_string(), how.name()).checked(*how == ask.how));
            tx.popup_menu(
                PopupMenu::new().items(items),
                "sum-how",
                |s: &mut App, id, _| {
                    let how =
                        (id.and_then(|id| id.parse().ok())).and_then(|i: usize| How::ALL.get(i));
                    if let (Some(how), Some(ask)) = (how, s.summarizing.as_ref().map(|s| s.ask)) {
                        s.work_out(Ask { how: *how, ..ask });
                    }
                },
            );
        },
    );
    let column = |key: &'static str, now: u32, set: fn(&mut Ask, u32)| {
        let title = app.column_title(now);
        ui::picker(t, key, &title, &title)
            .on_press(move |s: &mut App, tx: &mut Tx| s.pick_column(now, key, set, tx))
    };
    let number = (ask.how != How::Count).then(|| {
        [
            words("of".into(), true),
            column("sum-number", ask.number, |ask, c| ask.number = c),
        ]
    });
    let options = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(how)
        .children(number.into_iter().flatten())
        .child(words("by".into(), true))
        .child(column("sum-category", ask.category, |ask, c| {
            ask.category = c;
        }));

    let mut notes = Vec::new();
    if s.is_anew {
        notes.push("The table has changed. Check the summary again.".into());
    }
    let count = match &s.made {
        Err(why) => {
            notes.push(why.clone());
            0
        }
        Ok(made) => {
            if made.without > 0 {
                let rows = counted(made.without, "row has", "rows have");
                notes.push(format!("{rows} no category, and won’t be counted."));
            }
            if made.unfit > 0 {
                let some = counted(made.unfit, "category", "categories");
                notes.push(format!(
                    "{some} left out, because a formula can’t look for text such as “5*” or “007”."
                ));
            }
            if made.is_mixed {
                notes.push("Amounts in different currencies are put together.".into());
            }
            made.count
        }
    };
    if count > 0 {
        notes.push(
            "Changes to the rows show up by themselves. A new category needs a new summary.".into(),
        );
    }
    let notes = notes.into_iter().enumerate().map(|(i, note)| {
        words(note, false)
            .key(format!("sum-note-{i}"))
            .wrap()
            .w_full()
    });
    let samples = (s.samples.iter().enumerate()).map(|(i, (label, result))| {
        row()
            .key(format!("sum-sample-{i}"))
            .w_full()
            .h(24.0)
            .gap(12.0)
            .items_center()
            .child(words(label.clone(), false).truncate().grow(1.0).min_w(0.0))
            .child(words(result.clone(), false))
    });
    let more = count.saturating_sub(SAMPLES as usize);
    let more = (more > 0).then(|| words(format!("And {} more.", grouped(more as f64, 0)), true));
    let go = ui::push(t, "sum-go", "Add Sheet", true);
    let go = if count > 0 {
        go.default_button()
            .autofocus()
            .on_press(App::finish_summarize)
    } else {
        go.opacity(0.4).disabled(true)
    };
    Dialog::new("summarize", "Summarize")
        .open(true)
        .close_button(false)
        .fit()
        .width(480.0)
        .body_padded(true)
        .body_scrollable(true)
        .on_close(close)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .child(options)
                .child(col().w_full().children(samples).children(more))
                .children(notes),
        )
        .footer(
            row()
                .gap(8.0)
                .child(ui::push(t, "sum-cancel", "Cancel", false).on_press(close))
                .child(go),
        )
        .build(&kit, layer);
}
