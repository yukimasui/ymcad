//! 時刻を「今日 14:32」の形にする計算。

use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const DAY: i64 = 24 * 60 * 60;

/// いまの時刻（UNIX 時刻の秒）。
#[must_use]
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 時刻 `at`（UNIX 時刻の秒）を、いまから見た言い方にする。
///
/// 別のプログラム（[`local_offset`]）を何度か動かすので、毎フレームは呼ばない。
#[must_use]
pub fn since_now(at: u64) -> String {
    describe(at, now(), local_offset)
}

/// 時刻 `at` を、`now` から見た言い方にする（どちらも UNIX 時刻の秒）。
///
/// `offset` は、その時刻のこのパソコンの時差（秒）。分からなければ UTC で出し、そう書く。
#[must_use]
pub fn describe(at: u64, now: u64, offset: impl Fn(u64) -> Option<i64>) -> String {
    let local = |time: u64| {
        let seconds = i64::try_from(time).unwrap_or(i64::MAX / 2);
        seconds + offset(time).unwrap_or(0)
    };
    let (at_local, now_local) = (local(at), local(now));
    let (day, today) = (at_local.div_euclid(DAY), now_local.div_euclid(DAY));
    let minutes = at_local.rem_euclid(DAY) / 60;
    let clock = format!("{}:{:02}", minutes / 60, minutes % 60);
    let zone = if offset(at).is_none() {
        "（UTC）"
    } else {
        ""
    };
    let ((year, month, date), (this_year, ..)) = (civil(day), civil(today));
    match today - day {
        0 => format!("今日 {clock}{zone}"),
        1 => format!("昨日 {clock}{zone}"),
        _ if year == this_year => format!("{month}月{date}日 {clock}{zone}"),
        _ => format!("{year}年{month}月{date}日 {clock}{zone}"),
    }
}

/// 1970-01-01 からの日数を、年月日にする。
///
/// 3 月を年の始めとして数えると、うるう日が年の終わりに来て場合分けが要らない
/// （Howard Hinnant の `civil_from_days`）。
fn civil(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let (era, day_of_era) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `time` のときの、このパソコンの時差（秒）。
///
/// 標準ライブラリには無いので `date` に聞く。`/etc/localtime` を自分で読むには、夏時間の規則まで
/// 解釈しないといけない。
#[must_use]
pub fn local_offset(time: u64) -> Option<i64> {
    let out = Command::new("date")
        .args(["-d", &format!("@{time}"), "+%z"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    parse_offset(std::str::from_utf8(&out.stdout).ok()?.trim())
}

/// `+0900` を秒にする。
fn parse_offset(text: &str) -> Option<i64> {
    let sign = match text.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digits: i64 = text.get(1..5)?.parse().ok()?;
    (text.len() == 5).then_some(sign * (digits / 100 * 3600 + digits % 100 * 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    const JST: i64 = 9 * 3600;

    /// 2026-12-24 05:32 UTC（日本では 14:32）。
    const AT: u64 = 1_798_090_320;

    #[test]
    fn says_today_and_yesterday_in_local_time() {
        let say = |now: u64| describe(AT, now, |_| Some(JST));
        assert_eq!(say(AT), "今日 14:32");
        assert_eq!(say(AT + 9 * 3600), "今日 14:32", "日本ではまだ同じ日");
        assert_eq!(say(AT + 10 * 3600), "昨日 14:32", "日付が変わった");
        assert_eq!(say(AT + 2 * 86_400), "12月24日 14:32");
        assert_eq!(say(AT + 10 * 86_400), "2026年12月24日 14:32");
        // 時計が戻っていても、日付で出す。
        assert_eq!(say(AT - 86_400), "12月24日 14:32");
    }

    /// 時差はそれぞれの時刻のもの（夏時間の切り替えをまたぐ）。分からなければ UTC と書く。
    #[test]
    fn offsets_belong_to_each_time_and_unknown_is_utc() {
        let summer_until = AT + 3600;
        let offset = |t: u64| Some(if t < summer_until { 3600 } else { 0 });
        assert_eq!(describe(AT, AT + 86_400, offset), "昨日 6:32");
        assert_eq!(describe(AT, AT, |_| None), "今日 5:32（UTC）");
        assert_eq!(describe(0, AT, |_| Some(0)), "1970年1月1日 0:00");
    }

    #[test]
    fn dates_match_the_calendar() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(-1), (1969, 12, 31));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(11_017), (2000, 3, 1));
        assert_eq!(civil(20_454), (2026, 1, 1));
    }

    #[test]
    fn reads_the_offset_from_date() {
        assert_eq!(parse_offset("+0900"), Some(JST));
        assert_eq!(parse_offset("-0330"), Some(-(3 * 3600 + 30 * 60)));
        for bad in ["", "0900", "+09", "+09000", "+0x00", "JST"] {
            assert_eq!(parse_offset(bad), None, "{bad}");
        }
        assert!(local_offset(AT).is_some_and(|s| s.abs() <= 14 * 3600));
    }
}
