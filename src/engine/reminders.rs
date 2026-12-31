//! The dates of a column as a calendar file, in the iCalendar form of RFC 5545.

use std::collections::HashMap;

use super::col_name;
use super::date;
use super::refs::Pos;
use super::sheet::{Results, Sheet};
use super::stable_hash;
use super::value::{Format, Value};

const DAY: i64 = 1440;
/// The longest line a calendar file may have, in bytes.
const LINE: usize = 75;

/// When the calendar speaks up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    SameDay,
    DayBefore,
    WeekBefore,
    Never,
}

impl Alert {
    pub const ALL: [Self; 4] = [
        Self::SameDay,
        Self::DayBefore,
        Self::WeekBefore,
        Self::Never,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::SameDay => "On the Day",
            Self::DayBefore => "1 Day Before",
            Self::WeekBefore => "1 Week Before",
            Self::Never => "No Alert",
        }
    }

    /// How long from the start of the event. A date without a time starts at midnight, and its
    /// alert comes at nine in the morning.
    fn trigger(self, has_time: bool) -> Option<&'static str> {
        match (self, has_time) {
            (Self::Never, _) => None,
            (Self::SameDay, true) => Some("PT0S"),
            (Self::DayBefore, true) => Some("-P1D"),
            (Self::WeekBefore, true) => Some("-P7D"),
            (Self::SameDay, false) => Some("PT9H"),
            (Self::DayBefore, false) => Some("-PT15H"),
            (Self::WeekBefore, false) => Some("-P6DT15H"),
        }
    }
}

/// What to make reminders of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ask {
    pub date: u32,
    pub name: u32,
    pub alert: Alert,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Reminder {
    pub name: String,
    /// The day, as a date's serial.
    day: i64,
    /// Minutes into the day.
    time: Option<i64>,
    /// The same each time the file is made, so a calendar can tell which event it has already.
    id: u64,
}

impl Reminder {
    pub fn date(&self) -> String {
        let minutes = self.time.unwrap_or(0) as f64;
        // Half a minute keeps a time such as 9:20 from falling just short of itself.
        let part = if minutes > 0.0 { minutes + 0.5 } else { 0.0 };
        date::display(self.day as f64 + part / DAY as f64).unwrap_or_default()
    }
}

#[derive(Default)]
pub struct Reminders {
    /// The soonest first.
    pub list: Vec<Reminder>,
    /// Dates before today, which are left out.
    pub past: usize,
    /// Filled cells of the column that aren't dates.
    pub unread: usize,
}

fn date_at(results: &Results, p: Pos) -> Option<f64> {
    let shown = results.values().get(&p)?;
    match shown.value {
        Value::Num(n) if shown.format == Format::Date && date::civil(n).is_some() => Some(n),
        _ => None,
    }
}

/// The columns most likely meant when the cell at `at` is active.
pub fn likely(sheet: &Sheet, results: &Results, at: u32) -> Ask {
    let cols = sheet.used().0;
    // A look at the first rows is enough to tell dates from names.
    let most = |col: u32, is: &dyn Fn(Pos) -> bool| {
        let is_heading = matches!(results.value(Pos::new(col, 0)), Value::Text(_));
        let first = u32::from(sheet.header || is_heading);
        let seen: Vec<Pos> = (results.values())
            .range(Pos::new(col, first)..=Pos::new(col, first + 50))
            .map(|(p, _)| *p)
            .collect();
        seen.iter().filter(|p| is(**p)).count() * 2 > seen.len()
    };
    let is_date = |col: &u32| most(*col, &|p| date_at(results, p).is_some());
    let is_name = |col: &u32| most(*col, &|p| matches!(results.value(p), Value::Text(_)));
    let date = (std::iter::once(at).chain(0..cols))
        .find(is_date)
        .unwrap_or(at);
    let name = (0..cols)
        .find(is_name)
        .or_else(|| (0..cols).find(|c| *c != date))
        .unwrap_or(date);
    Ask {
        date,
        name,
        alert: Alert::DayBefore,
    }
}

/// The dates in `rows` from `today` on. An id depends on the name in the row and the heading over
/// the date, so a date that moves is still the same reminder.
pub fn find(
    sheet: &Sheet,
    results: &Results,
    ask: Ask,
    rows: impl Iterator<Item = u32>,
    today: f64,
) -> Reminders {
    let today = today.floor() as i64;
    let heading = Pos::new(ask.date, 0);
    let has_heading = matches!(results.value(heading), Value::Text(_));
    let about = match results.display(sheet, heading).trim() {
        s if has_heading && !s.is_empty() => s.to_string(),
        _ => format!("Column {}", col_name(ask.date)),
    };
    let mut found = Reminders::default();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let p = Pos::new(ask.date, row);
        if (row == 0 && (sheet.header || has_heading)) || results.value(p) == Value::Empty {
            continue;
        }
        let Some(serial) = date_at(results, p) else {
            found.unread += 1;
            continue;
        };
        let label = results.display(sheet, Pos::new(ask.name, row));
        let label = label.trim();
        let name = match label {
            _ if ask.name == ask.date => about.clone(),
            "" => about.clone(),
            label if has_heading => format!("{label}: {about}"),
            label => label.to_string(),
        };
        // Rows with the same name are told apart by their order.
        let nth = seen.entry(name.clone()).or_default();
        *nth += 1;
        let id = stable_hash(&format!("{name}\n{about}\n{nth}"));
        let minutes = (serial * DAY as f64).round() as i64;
        let (day, time) = (minutes.div_euclid(DAY), minutes.rem_euclid(DAY));
        if day < today {
            found.past += 1;
            continue;
        }
        found.list.push(Reminder {
            name,
            day,
            time: (time > 0).then_some(time),
            id,
        });
    }
    found.list.sort_by_key(|r| (r.day, r.time));
    found
}

/// Text as a calendar file holds it.
fn escaped(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' | ';' | ',' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Adds a line, broken where it gets too long. What goes on starts with a space.
fn line(out: &mut String, s: &str) {
    let mut len = 0;
    for c in s.chars() {
        if len + c.len_utf8() > LINE {
            out.push_str("\r\n ");
            len = 1;
        }
        out.push(c);
        len += c.len_utf8();
    }
    out.push_str("\r\n");
}

fn day_text(day: i64) -> String {
    date::pattern(day as f64, "yyyymmdd").unwrap_or_default()
}

/// The calendar file. `table` tells this sheet's reminders from every other's, and `now` is when
/// it is made, in milliseconds since 1970.
pub fn calendar(list: &[Reminder], alert: Alert, table: &str, now: i64) -> String {
    let mut out = String::new();
    let minutes = now.div_euclid(60_000);
    let (day, time) = (minutes.div_euclid(DAY), minutes.rem_euclid(DAY));
    let day = day_text(day + date::UNIX_EPOCH as i64);
    let stamp = format!("{day}T{:02}{:02}00Z", time / 60, time % 60);
    for s in ["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Tables//EN"] {
        line(&mut out, s);
    }
    for r in list {
        line(&mut out, "BEGIN:VEVENT");
        line(&mut out, &format!("UID:tables-{table}-{:016x}", r.id));
        line(&mut out, &format!("DTSTAMP:{stamp}"));
        // Of two with one id, a calendar goes by the higher number.
        line(&mut out, &format!("SEQUENCE:{minutes}"));
        let day = day_text(r.day);
        match r.time {
            // Without a time zone, it is the time on the clock wherever the calendar is.
            Some(time) => {
                let time = format!("{:02}{:02}00", time / 60, time % 60);
                line(&mut out, &format!("DTSTART:{day}T{time}"));
            }
            None => {
                line(&mut out, &format!("DTSTART;VALUE=DATE:{day}"));
                // A date isn't time taken up.
                line(&mut out, "TRANSP:TRANSPARENT");
            }
        }
        let name = escaped(&r.name);
        line(&mut out, &format!("SUMMARY:{name}"));
        if let Some(trigger) = alert.trigger(r.time.is_some()) {
            line(&mut out, "BEGIN:VALARM");
            line(&mut out, "ACTION:DISPLAY");
            line(&mut out, &format!("DESCRIPTION:{name}"));
            line(&mut out, &format!("TRIGGER:{trigger}"));
            line(&mut out, "END:VALARM");
        }
        line(&mut out, "END:VEVENT");
    }
    line(&mut out, "END:VCALENDAR");
    out
}

#[cfg(test)]
mod tests {
    use super::super::sheet::Calc;
    use super::*;

    fn sheet(text: &str) -> (Sheet, Calc) {
        let mut s = Sheet::default();
        for (r, line) in text.lines().enumerate() {
            for (c, input) in line.split('|').enumerate() {
                s.enter(Pos::new(c as u32, r as u32), input);
            }
        }
        let mut calc = Calc::default();
        calc.run(&[("S", &s)], 0.0);
        (s, calc)
    }

    fn found(text: &str) -> Reminders {
        let (s, calc) = sheet(text);
        let ask = likely(&s, calc.on(0), 0);
        let rows = 0..s.used().1;
        find(&s, calc.on(0), ask, rows, date::serial(2026, 12, 31) + 0.6)
    }

    #[test]
    fn dates_from_today_on_are_found_and_the_rest_counted() {
        let r = found(
            "What|Due\nRent|2027-01-05\nTax|2026-12-30\nPlan|soon\nTea|2026-12-31\n|=B2+1\nJam|",
        );
        let list: Vec<_> = r.list.iter().map(|r| (r.name.as_str(), r.date())).collect();
        let want = [
            ("Tea: Due", "Dec 31, 2026"),
            ("Rent: Due", "Jan 5, 2027"),
            ("Due", "Jan 6, 2027"),
        ];
        assert_eq!(list, want.map(|(name, date)| (name, date.to_string())));
        assert_eq!((r.past, r.unread), (1, 1));
    }

    #[test]
    fn a_reminder_keeps_its_id_when_its_date_or_row_moves() {
        let ids = |text| {
            let mut ids: Vec<_> = found(text).list.into_iter().map(|r| r.id).collect();
            ids.sort();
            ids
        };
        let first = ids("What|Due\nRent|2027-01-05\nTax|2027-02-01");
        assert_eq!(first, ids("What|Due\nTax|2027-03-01\nRent|2027-01-09"));
        assert_ne!(first, ids("What|Paid\nRent|2027-01-05\nTax|2027-02-01"));
        let twice = ids("What|Due\nRent|2027-01-05\nRent|2027-02-05");
        assert_ne!(twice[0], twice[1]);
    }

    #[test]
    fn a_calendar_file_keeps_to_its_form() {
        let r = found("What|Due\nA, b; c\\d|2027-01-05\n|=B2+0.3888888888889");
        let file = calendar(&r.list, Alert::DayBefore, "7-1", 1_798_675_260_000);
        let lines: Vec<_> = file.split("\r\n").collect();
        let has = |s: &str| assert!(lines.contains(&s), "{s} not in {file}");
        has("SUMMARY:A\\, b\\; c\\\\d: Due");
        has("DTSTART;VALUE=DATE:20270105");
        has("TRIGGER:-PT15H");
        has("DTSTART:20270105T092000");
        has("TRIGGER:-P1D");
        has("DTSTAMP:20261231T000100Z");
        assert!(!calendar(&r.list, Alert::Never, "7-1", 0).contains("VALARM"));

        // Nothing typed in a cell can add a line of its own, and long lines are broken between
        // letters.
        let name = format!("{}\r\nEND:VEVENT", "é".repeat(100));
        let list = [Reminder {
            name: name.clone(),
            day: 46_000,
            time: None,
            id: 1,
        }];
        let file = calendar(&list, Alert::Never, "7-1", 0);
        assert!(file.split("\r\n").all(|l| l.len() <= LINE));
        assert_eq!(
            file.replace("\r\n ", "").matches("\r\nEND:VEVENT").count(),
            1
        );
        let whole = file.replace("\r\n ", "");
        assert!(whole.contains(&format!("SUMMARY:{}\\nEND:VEVENT\r\n", "é".repeat(100))));
    }
}
