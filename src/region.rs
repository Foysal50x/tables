//! The order this computer's region writes dates in.

use crate::engine::date::Order;

/// The regions that write the month before the day. The rest write the day first, or the year,
/// and dates that start with the year read the same everywhere.
#[cfg(not(target_arch = "wasm32"))]
const MONTH_FIRST: [&str; 13] = [
    "US", "PH", "PR", "GU", "AS", "MP", "VI", "UM", "FM", "MH", "PW", "CA", "PA",
];
/// The regions that start with the year. A date with the year last isn't their own form, so it
/// goes on being read month first.
#[cfg(not(target_arch = "wasm32"))]
const YEAR_FIRST: [&str; 10] = ["CN", "JP", "KR", "KP", "TW", "MN", "HU", "LT", "SE", "IR"];

/// The order in a locale such as `en_GB`, or `en_US@rg=bdzzzz`, whose region was changed in
/// System Settings.
#[cfg(not(target_arch = "wasm32"))]
fn of_locale(locale: &str) -> Order {
    let locale = locale.trim();
    let (name, extra) = locale.split_once('@').unwrap_or((locale, ""));
    let chosen = (extra.split(';'))
        .find_map(|e| e.strip_prefix("rg="))
        .and_then(|r| r.get(..2));
    let own = (name.split(['_', '-', '.']).skip(1))
        .find(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_alphabetic()));
    match chosen.or(own).map(str::to_uppercase) {
        Some(r) if !MONTH_FIRST.contains(&&*r) && !YEAR_FIRST.contains(&&*r) => Order::Day,
        _ => Order::Month,
    }
}

/// The order in a date format such as `d/M/yy`.
#[cfg(not(target_arch = "wasm32"))]
fn of_pattern(pattern: &str) -> Option<Order> {
    let (d, m) = (pattern.find('d')?, pattern.find('M')?);
    let y = pattern.find('y')?;
    Some(if d < m && d < y {
        Order::Day
    } else {
        Order::Month
    })
}

/// Asks the Mac once the window is open, since that takes a moment.
#[cfg(not(target_arch = "wasm32"))]
pub fn start(app: rune::AppHandle<crate::app::App>) {
    std::thread::spawn(move || {
        let order = system();
        app.update(move |app, _| app.dates = order);
    });
}

#[cfg(target_os = "macos")]
fn system() -> Order {
    let read = |key: &str| {
        let out = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", key])
            .output()
            .ok()
            .filter(|out| out.status.success())?;
        String::from_utf8(out.stdout).ok()
    };
    // The short format, when it was changed by hand: `1 = "d/M/yy";`.
    let changed = read("AppleICUDateFormatStrings").and_then(|formats| {
        let line = (formats.lines()).find(|l| l.trim_start().starts_with("1 ="))?;
        of_pattern(line)
    });
    changed.unwrap_or_else(|| read("AppleLocale").map_or(Order::Month, |l| of_locale(&l)))
}

#[cfg(not(any(target_os = "macos", target_arch = "wasm32")))]
fn system() -> Order {
    ["LC_ALL", "LC_TIME", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .map_or(Order::Month, |l| of_locale(&l))
}

/// How the browser writes 3 February.
#[cfg(target_arch = "wasm32")]
pub fn system() -> Order {
    let options = js_sys::Object::new();
    // Bangla and Arabic, among others, may have digits of their own.
    js_sys::Reflect::set(&options, &"numberingSystem".into(), &"latn".into()).ok();
    let date = js_sys::Date::new_with_year_month_day(2001, 1, 3);
    let shown = String::from(date.to_locale_date_string("default", &options));
    match (shown.find('3'), shown.find('2')) {
        (Some(d), Some(m)) if d < m => Order::Day,
        _ => Order::Month,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_tell_the_order_of_dates() {
        for (locale, order) in [
            ("en_US", Order::Month),
            ("en_US@rg=bdzzzz\n", Order::Day),
            ("en_GB", Order::Day),
            ("bn_BD", Order::Day),
            ("en_GB@rg=uszzzz", Order::Month),
            ("en_BD@calendar=gregorian;rg=gbzzzz", Order::Day),
            ("zh-Hans_CN", Order::Month),
            ("de_DE.UTF-8", Order::Day),
            ("C.UTF-8", Order::Month),
            ("en", Order::Month),
            ("", Order::Month),
        ] {
            assert_eq!(of_locale(locale), order, "{locale:?}");
        }
        assert_eq!(of_pattern("    1 = \"dd/MM/yy\";"), Some(Order::Day));
        assert_eq!(of_pattern("1 = \"M/d/yy\";"), Some(Order::Month));
        assert_eq!(of_pattern("1 = \"y-MM-dd\";"), Some(Order::Month));
        assert_eq!(of_pattern("1 = \"\";"), None);
    }
}
