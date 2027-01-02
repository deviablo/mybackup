use crate::l10n::{code, f, number, t};
use backup_core::models::*;
use backup_core::service::day;
use gtk::glib;

fn local(at: Time) -> glib::DateTime {
    glib::DateTime::from_unix_local(at.timestamp()).unwrap_or_else(|_| glib::DateTime::now_local().unwrap())
}

pub fn date(at: Time) -> String {
    local(at).format("%x").map(|s| s.to_string()).unwrap_or_default()
}

pub fn time(at: Time) -> String {
    let d = local(at);
    let twelve = d.format("%p").is_ok_and(|p| !p.is_empty()) && d.format("%X").is_ok_and(|x| d.format("%p").is_ok_and(|p| x.contains(p.as_str())));
    d.format(if twelve { "%-I:%M %p" } else { "%H:%M" }).map(|s| s.to_string()).unwrap_or_default()
}

pub fn hour(h: u32) -> String {
    glib::DateTime::from_local(2026, 1, 15, h as i32, 0, 0.0).ok().map(|d| time(chrono::DateTime::from_timestamp(d.to_unix(), 0).unwrap().fixed_offset())).unwrap_or_default()
}

pub fn size(b: u64) -> String {
    if b < 1000 {
        return format!("{} {}", b, t("bytes"));
    }
    let mut v = b as f64;
    let units = [t("KB"), t("MB"), t("GB"), t("TB")];
    let mut unit = 0;
    v /= 1024.0;
    while v >= 1000.0 && unit < 3 {
        v /= 1024.0;
        unit += 1;
    }
    let digits = if unit == 3 { 2 } else if v >= 100.0 { 0 } else { 1 };
    let mut s = format!("{v:.digits$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if code() != "en" {
        s = s.replace('.', ",");
    }
    format!("{s} {}", units[unit])
}

pub fn files(n: usize) -> String {
    if n == 1 { t("1 file") } else { f("{0:N0} files", &[&n]) }
}
pub fn days(n: usize) -> String {
    if n == 1 { t("1 day") } else { f("{0} days", &[&n]) }
}

fn near(at: Time, now: Time) -> Option<String> {
    match (day(at) - day(now)).num_days() {
        0 => Some(t("today")),
        -1 => Some(t("yesterday")),
        1 => Some(t("tomorrow")),
        _ => None,
    }
}
pub fn when(at: Time, now: Time) -> String {
    format!("{}, {}", near(at, now).unwrap_or_else(|| date(at)), time(at))
}
/// Like [`when`], but without the year while it is the current one.
pub fn short(at: Time, now: Time) -> String {
    format!("{}, {}", near(at, now).unwrap_or_else(|| day_of(at, now)), time(at))
}
pub fn day_of(at: Time, now: Time) -> String {
    let (d, year) = (date(at), day(at).format("%Y").to_string());
    if day(now).format("%Y").to_string() != year { d } else { without_year(&d, &year) }
}
fn without_year(date: &str, year: &str) -> String {
    for y in [year, &year[2..]] {
        for sep in ["/", "-", "."] {
            // 28.12.2026 keeps its last dot, 12/28/2026 does not.
            let end = format!("{sep}{y}");
            if let Some(d) = date.strip_suffix(end.as_str()) {
                return if sep == "." { format!("{d}.") } else { d.into() };
            }
            if let Some(d) = date.strip_prefix(&format!("{y}{sep}")) {
                return d.trim_start().into();
            }
        }
    }
    date.into()
}

pub fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|x| x.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// How long ago the last backup was, for people who start it themselves.
pub fn ago(at: Time, now: Time) -> String {
    match (day(now) - day(at)).num_days() {
        i64::MIN..=0 => t("Backed up today"),
        1 => t("Backed up yesterday"),
        n => f("Backed up {0} days ago", &[&(n as usize)]),
    }
}

pub fn outcome(l: &LogEntry) -> String {
    match l.outcome {
        Outcome::Missing if l.far => t("Not reachable"),
        Outcome::Missing => t("Drive was missing"),
        Outcome::Interrupted => t("Interrupted"),
        Outcome::Cancelled => t("Stopped"),
        Outcome::Full => t("Drive full"),
        Outcome::Gone => t("Backup was missing"),
        _ => t("Error"),
    }
}
pub fn item(i: &LogItem) -> String {
    match i.op {
        Op::New => t("New"),
        Op::Changed => t("Changed"),
        Op::Deleted => t("Deleted"),
        Op::Purged => t("Removed for good"),
        Op::Recovered => t("Brought back"),
        Op::Repaired => t("Repaired"),
        Op::Skipped => reason(i.reason),
    }
}
pub fn reason(r: SkipReason) -> String {
    match r {
        SkipReason::ChangedWhileReading => t("Was being changed"),
        SkipReason::TooLarge => t("Too large for FAT32"),
        SkipReason::Damaged => t("Drive stores faulty data"),
        SkipReason::Denied => t("No permission to read"),
        SkipReason::Name => t("Name cannot be stored"),
        _ => t("Not readable"),
    }
}
pub fn percent(x: f64) -> String {
    let n = number((x.clamp(0.0, 1.0) * 100.0) as usize);
    if code() == "en" { format!("{n}%") } else { format!("{n} %") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_without_year() {
        for (d, s) in [("28.12.2026", "28.12."), ("12/28/2026", "12/28"), ("28/12/26", "28/12"), ("2026-12-28", "12-28"), ("28 Dec", "28 Dec")] {
            assert_eq!(without_year(d, "2026"), s);
        }
    }

    #[test]
    fn sizes() {
        for (b, s) in [(0, "0 bytes"), (999, "999 bytes"), (1024, "1 KB"), (12_500_000, "11.9 MB"), (172_000_000, "164 MB"), (1_331_439_861_760, "1.21 TB")] {
            assert_eq!(size(b), s);
        }
    }
}
