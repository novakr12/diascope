use std::borrow::Cow;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];
const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];

struct Moment {
    year: i64,
    month: u32,
    day: u32,
    weekday: &'static str,
    seconds: i64,
}

impl Moment {
    fn of(taken_at: i64) -> Option<Self> {
        if taken_at == 0 {
            return None;
        }
        let days = taken_at.div_euclid(86_400);
        let (year, month, day) = date_of(days);
        Some(Self {
            year,
            month,
            day,
            weekday: WEEKDAYS[days.rem_euclid(7) as usize],
            seconds: taken_at.rem_euclid(86_400),
        })
    }

    fn month_name(&self) -> &'static str {
        MONTHS[self.month as usize - 1]
    }

    fn day_label(&self) -> String {
        format!(
            "{}, {} {}",
            &self.weekday[..3],
            &self.month_name()[..3],
            self.day
        )
    }

    fn time(&self) -> String {
        format!("{}:{:02}", self.seconds / 3600, self.seconds / 60 % 60)
    }
}

fn date_of(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = era * 400 + year + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

pub fn year_of(taken_at: i64) -> Option<i64> {
    Moment::of(taken_at).map(|m| m.year)
}

pub fn month_of(taken_at: i64) -> Option<(i64, u32)> {
    Moment::of(taken_at).map(|moment| (moment.year, moment.month))
}

pub fn month_label(taken_at: i64) -> String {
    Moment::of(taken_at).map_or_else(
        || "Undated".to_owned(),
        |moment| format!("{} {}", moment.month_name(), moment.year),
    )
}

pub fn day_label(taken_at: i64) -> String {
    Moment::of(taken_at).map_or_else(|| "Undated".to_owned(), |moment| moment.day_label())
}

pub fn date_label(taken_at: i64) -> String {
    Moment::of(taken_at).map_or_else(
        || "Unknown date".to_owned(),
        |moment| {
            format!(
                "{}, {} · {}",
                moment.day_label(),
                moment.year,
                moment.time()
            )
        },
    )
}

pub fn full_date(taken_at: i64) -> String {
    Moment::of(taken_at).map_or_else(
        || "Unknown".to_owned(),
        |moment| {
            format!(
                "{}, {} {}, {} at {}:{:02}",
                moment.weekday,
                moment.month_name(),
                moment.day,
                moment.year,
                moment.time(),
                moment.seconds % 60,
            )
        },
    )
}

pub fn count(number: usize) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

pub fn duration(ms: u64) -> String {
    let seconds = ms.saturating_add(500) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

pub fn resolution(width: usize, height: usize) -> Option<String> {
    if width == 0 || height == 0 {
        return None;
    }
    let size = format!("{} × {}", count(width), count(height));
    let megapixels = (width * height) as f64 / 1e6;
    if megapixels < 0.1 {
        return Some(size);
    }
    Some(format!("{size} · {} MP", rounded(megapixels)))
}

pub fn camera(make: &str, model: &str) -> Option<String> {
    let (make, model) = (make.trim(), model.trim());
    let name = if model.to_lowercase().starts_with(&make.to_lowercase()) {
        model.to_owned()
    } else {
        format!("{make} {model}").trim().to_owned()
    };
    (!name.is_empty()).then_some(name)
}

pub fn bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{} {}", rounded(value), UNITS[unit])
}

fn rounded(value: f64) -> String {
    if value < 10.0 {
        format!("{:.1}", (value * 10.0).round() / 10.0)
    } else {
        format!("{:.0}", value.round())
    }
}

pub fn one_line(name: &str) -> Cow<'_, str> {
    if name.contains(char::is_control) {
        name.replace(char::is_control, " ").into()
    } else {
        name.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    #[test]
    fn dates_are_right_around_leap_days_and_year_ends() {
        for (taken_at, label) in [
            (i64::from(i32::MIN), "Fri, Dec 13, 1901 · 20:45"),
            (-152_668_800, "Mon, Mar 1, 1965 · 0:00"),
            (-DAY, "Wed, Dec 31, 1969 · 0:00"),
            (-1, "Wed, Dec 31, 1969 · 23:59"),
            (1, "Thu, Jan 1, 1970 · 0:00"),
            (DAY - 1, "Thu, Jan 1, 1970 · 23:59"),
            (365 * DAY - 1, "Thu, Dec 31, 1970 · 23:59"),
            (365 * DAY, "Fri, Jan 1, 1971 · 0:00"),
            (951_782_400, "Tue, Feb 29, 2000 · 0:00"),
            (951_868_800, "Wed, Mar 1, 2000 · 0:00"),
            (1_709_209_800, "Thu, Feb 29, 2024 · 12:30"),
            (1_735_689_599, "Tue, Dec 31, 2024 · 23:59"),
            (1_735_689_600, "Wed, Jan 1, 2025 · 0:00"),
            (4_107_542_399, "Sun, Feb 28, 2100 · 23:59"),
            (4_107_542_400, "Mon, Mar 1, 2100 · 0:00"),
        ] {
            assert_eq!(date_label(taken_at), label);
        }
    }

    #[test]
    fn every_day_follows_the_one_before() {
        let mut last = date_of(-800_000);
        for days in -799_999..200_000 {
            let (year, month, day) = date_of(days);
            let is_next = match (month, day) {
                (1, 1) => last == (year - 1, 12, 31),
                (_, 1) => last.0 == year && last.1 == month - 1 && last.2 >= 28,
                _ => last == (year, month, day - 1),
            };
            assert!(is_next, "{last:?} is followed by {year}-{month}-{day}");
            last = (year, month, day);
        }
    }

    #[test]
    fn a_photo_taken_late_in_the_evening_stays_on_its_day() {
        let taken_at = 1_749_771_000;
        assert_eq!(month_of(taken_at), Some((2025, 6)));
        assert_eq!(month_label(taken_at), "June 2025");
        assert_eq!(day_label(taken_at), "Thu, Jun 12");
        assert_eq!(
            full_date(taken_at + 5),
            "Thursday, June 12, 2025 at 23:30:05"
        );
    }

    #[test]
    fn items_without_a_date_say_so() {
        assert_eq!(month_of(0), None);
        assert_eq!(month_label(0), "Undated");
        assert_eq!(day_label(0), "Undated");
        assert_eq!(date_label(0), "Unknown date");
        assert_eq!(full_date(0), "Unknown");
        for taken_at in [i64::MIN, i64::MAX] {
            assert!(month_of(taken_at).is_some());
        }
    }

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(count(0), "0");
        assert_eq!(count(999), "999");
        assert_eq!(count(1234), "1,234");
        assert_eq!(count(1_234_567), "1,234,567");
    }

    #[test]
    fn durations_show_hours_only_when_there_are_any() {
        assert_eq!(duration(0), "0:00");
        assert_eq!(duration(59_600), "1:00");
        assert_eq!(duration(65_000), "1:05");
        assert_eq!(duration(3_723_000), "1:02:03");
        assert!(!duration(u64::MAX).is_empty());
    }

    #[test]
    fn sizes_use_the_largest_fitting_unit() {
        const MB: u64 = 1024 * 1024;
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.0 KB");
        assert_eq!(bytes(10 * MB), "10 MB");
        assert_eq!(bytes(5000 * 1024 * 1024 * MB), "5000 TB");
    }

    #[test]
    fn line_breaks_in_names_become_spaces() {
        assert_eq!(one_line("a\nb\tc.jpg"), "a b c.jpg");
        assert_eq!(one_line("plain name.jpg"), "plain name.jpg");
    }

    #[test]
    fn labels_are_the_same_in_every_app() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/same_everywhere.json")).unwrap();
        for case in cases["dates"].as_array().unwrap() {
            let taken_at = case[0].as_i64().unwrap();
            let month = case[1].as_str().unwrap();
            let day = case[2].as_str().unwrap();
            let date = case[3].as_str().unwrap();
            let full = case[4].as_str().unwrap();
            assert_eq!(month_label(taken_at), month);
            assert_eq!(day_label(taken_at), day);
            assert_eq!(date_label(taken_at), date);
            assert_eq!(full_date(taken_at), full);
        }
        for case in cases["sizes"].as_array().unwrap() {
            let size = case[0].as_u64().unwrap();
            assert_eq!(bytes(size), case[1].as_str().unwrap());
        }
        for case in cases["durations"].as_array().unwrap() {
            let ms = case[0].as_u64().unwrap();
            assert_eq!(duration(ms), case[1].as_str().unwrap());
        }
        for case in cases["counts"].as_array().unwrap() {
            let number = case[0].as_u64().unwrap() as usize;
            assert_eq!(count(number), case[1].as_str().unwrap());
        }
        for case in cases["resolutions"].as_array().unwrap() {
            let width = case[0].as_u64().unwrap() as usize;
            let height = case[1].as_u64().unwrap() as usize;
            let text = case[2].as_str().unwrap();
            assert_eq!(resolution(width, height).unwrap_or_default(), text);
        }
        for case in cases["cameras"].as_array().unwrap() {
            let make = case[0].as_str().unwrap();
            let model = case[1].as_str().unwrap();
            let text = case[2].as_str().unwrap();
            assert_eq!(camera(make, model).unwrap_or_default(), text);
        }
    }
}
