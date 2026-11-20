//! The dictation subscription: the hours left and the sentences the user reads about
//! them. The sentences are the ones of the Android keyboard.

use serde_json::Value;

/// The subscription of the signed-in user (`GET /dictation/subscription`): the online
/// dictation seconds left, when they end, and how many subscription dictations run now
/// of the most allowed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Subscription {
    pub active: bool,
    pub seconds_left: u64,
    /// ISO time, or nothing.
    pub expires_at: Option<String>,
    pub active_sessions: u64,
    pub max_sessions: Option<u64>,
}

impl Subscription {
    /// Reads the server's answer; a missing field is "nothing", as on Android. `None`
    /// when the answer is not a JSON object.
    pub fn parse(raw: &str) -> Option<Self> {
        let json: Value = serde_json::from_str(raw).ok()?;
        let object = json.as_object()?;
        let count = |key: &str| {
            object.get(key).and_then(|value| {
                value
                    .as_u64()
                    .or_else(|| value.as_f64().map(|n| n.max(0.0) as u64))
            })
        };
        Some(Self {
            active: object
                .get("active")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            seconds_left: count("seconds_left").unwrap_or(0),
            expires_at: object
                .get("expires_at")
                .and_then(Value::as_str)
                .filter(|at| !at.is_empty())
                .map(str::to_string),
            active_sessions: count("active_sessions").unwrap_or(0),
            max_sessions: count("max_sessions"),
        })
    }

    /// One line about the subscription for its card.
    pub fn describe(&self) -> String {
        if !self.active {
            return "اشتراک فعالی ندارید. دیکتهٔ آنلاین با سکه کار می‌کند.".to_string();
        }
        let left = hours_left_text(self.seconds_left);
        let until = self
            .expires_at
            .as_deref()
            .and_then(jalali_date)
            .map(|date| format!("، تا {date}"))
            .unwrap_or_default();
        let busy = self
            .max_sessions
            .filter(|max| self.active_sessions >= *max)
            .map(|max| {
                format!(
                    ". اکنون {} دیکتهٔ هم‌زمان در حال اجراست",
                    persian_digits(&max.to_string())
                )
            })
            .unwrap_or_default();
        format!("{left} دیکتهٔ آنلاین باقی مانده{until}{busy}.")
    }
}

/// "123" becomes "۱۲۳".
pub fn persian_digits(text: &str) -> String {
    text.chars()
        .map(|c| match c.to_digit(10) {
            Some(digit) if c.is_ascii_digit() => char::from_u32('۰' as u32 + digit).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// «۴ ساعت و ۱۲ دقیقه» from seconds.
pub fn hours_left_text(seconds: u64) -> String {
    let minutes = seconds / 60;
    let (hours, rest) = (minutes / 60, minutes % 60);
    let text = if hours > 0 && rest > 0 {
        format!("{hours} ساعت و {rest} دقیقه")
    } else if hours > 0 {
        format!("{hours} ساعت")
    } else {
        format!("{rest} دقیقه")
    };
    persian_digits(&text)
}

const JALALI_MONTHS: [&str; 12] = [
    "فروردین",
    "اردیبهشت",
    "خرداد",
    "تیر",
    "مرداد",
    "شهریور",
    "مهر",
    "آبان",
    "آذر",
    "دی",
    "بهمن",
    "اسفند",
];

/// A Gregorian date as (year, month, day) of the Iranian calendar. Good for the years
/// 1600 to 3000, far more than an end date of a subscription needs.
fn to_jalali(year: i64, month: i64, day: i64) -> (i64, i64, i64) {
    const DAYS_BEFORE_MONTH: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let leap_from = if month > 2 { year + 1 } else { year };
    let mut days = 355_666 + 365 * year + (leap_from + 3) / 4 - (leap_from + 99) / 100
        + (leap_from + 399) / 400
        + day
        + DAYS_BEFORE_MONTH[(month - 1) as usize];
    let mut jalali_year = -1595 + 33 * (days / 12_053);
    days %= 12_053;
    jalali_year += 4 * (days / 1461);
    days %= 1461;
    if days > 365 {
        jalali_year += (days - 1) / 365;
        days = (days - 1) % 365;
    }
    if days < 186 {
        (jalali_year, 1 + days / 31, 1 + days % 31)
    } else {
        (jalali_year, 7 + (days - 186) / 30, 1 + (days - 186) % 30)
    }
}

/// «۳۰ آبان ۱۴۰۵» from the date at the start of an ISO time (`2026-11-21T12:00:00Z`).
/// The day is the one written in the time, as on Android. `None` when it is not a date.
pub fn jalali_date(iso: &str) -> Option<String> {
    let date = iso.get(..10)?;
    if iso.len() > 10 && !iso[10..].starts_with(['T', ' ']) {
        return None;
    }
    let mut parts = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some()
        || !(1600..=3000).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
    {
        return None;
    }
    let (jalali_year, jalali_month, jalali_day) = to_jalali(year, month, day);
    let name = JALALI_MONTHS.get((jalali_month - 1) as usize)?;
    Some(persian_digits(&format!(
        "{jalali_day} {name} {jalali_year}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_servers_answer() {
        let raw = r#"{"active":true,"seconds_left":15120,"expires_at":"2026-11-21T12:00:00Z","active_sessions":1,"max_sessions":2}"#;
        assert_eq!(
            Subscription::parse(raw),
            Some(Subscription {
                active: true,
                seconds_left: 15_120,
                expires_at: Some("2026-11-21T12:00:00Z".into()),
                active_sessions: 1,
                max_sessions: Some(2),
            })
        );
        // No subscription: nulls and a fraction of a second.
        let raw = r#"{"active":false,"seconds_left":0.4,"expires_at":null,"active_sessions":0,"max_sessions":null}"#;
        assert_eq!(Subscription::parse(raw), Some(Subscription::default()));
        assert_eq!(Subscription::parse("{}"), Some(Subscription::default()));
        assert_eq!(Subscription::parse("[]"), None);
        assert_eq!(Subscription::parse("<html>"), None);
    }

    #[test]
    fn time_left_in_hours_and_minutes_with_persian_digits() {
        assert_eq!(hours_left_text(15_120), "۴ ساعت و ۱۲ دقیقه");
        assert_eq!(hours_left_text(3_600), "۱ ساعت");
        assert_eq!(hours_left_text(36_000), "۱۰ ساعت");
        assert_eq!(hours_left_text(150), "۲ دقیقه");
        assert_eq!(hours_left_text(59), "۰ دقیقه");
    }

    #[test]
    fn iso_dates_become_jalali_dates() {
        assert_eq!(
            jalali_date("2026-11-21T12:00:00Z").as_deref(),
            Some("۳۰ آبان ۱۴۰۵")
        );
        // The first and the last day of a year, and a leap year (1403 has 30 Esfand).
        assert_eq!(
            jalali_date("2025-03-21T00:00:00+03:30").as_deref(),
            Some("۱ فروردین ۱۴۰۴")
        );
        assert_eq!(jalali_date("2025-03-20").as_deref(), Some("۳۰ اسفند ۱۴۰۳"));
        assert_eq!(
            jalali_date("2026-03-20T23:59:59.123456").as_deref(),
            Some("۲۹ اسفند ۱۴۰۴")
        );
        assert_eq!(
            jalali_date("2024-03-19T10:00:00Z").as_deref(),
            Some("۲۹ اسفند ۱۴۰۲")
        );
        assert_eq!(
            jalali_date("2026-09-23T10:00:00Z").as_deref(),
            Some("۱ مهر ۱۴۰۵")
        );
        for bad in [
            "",
            "not-a-date",
            "2026-13-01",
            "2026-11-2",
            "2026-11-211",
            "۲۰۲۶-۱۱-۲۱",
        ] {
            assert_eq!(jalali_date(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_card_line_of_an_active_subscription() {
        let mut subscription = Subscription {
            active: true,
            seconds_left: 15_120,
            expires_at: Some("2026-11-21T12:00:00Z".into()),
            active_sessions: 1,
            max_sessions: Some(2),
        };
        assert_eq!(
            subscription.describe(),
            "۴ ساعت و ۱۲ دقیقه دیکتهٔ آنلاین باقی مانده، تا ۳۰ آبان ۱۴۰۵."
        );
        // Both places are in use.
        subscription.active_sessions = 2;
        assert_eq!(
            subscription.describe(),
            "۴ ساعت و ۱۲ دقیقه دیکتهٔ آنلاین باقی مانده، تا ۳۰ آبان ۱۴۰۵. اکنون ۲ دیکتهٔ هم‌زمان در حال اجراست."
        );
        // No end date, or one that cannot be read: the line goes without it.
        subscription.active_sessions = 0;
        subscription.expires_at = Some("soon".into());
        assert_eq!(
            subscription.describe(),
            "۴ ساعت و ۱۲ دقیقه دیکتهٔ آنلاین باقی مانده."
        );
    }

    #[test]
    fn the_card_line_without_a_subscription() {
        assert_eq!(
            Subscription::default().describe(),
            "اشتراک فعالی ندارید. دیکتهٔ آنلاین با سکه کار می‌کند."
        );
    }
}
