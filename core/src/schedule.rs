use chrono::{DateTime, Days, Duration, NaiveTime, TimeZone, Utc};

/// Next daily time strictly after `after`, in local time and correct across clock changes.
pub fn next<Z: TimeZone>(hour: u32, after: DateTime<Utc>, zone: &Z) -> DateTime<Utc> {
    let day = after.with_timezone(zone).date_naive();
    let time = NaiveTime::from_hms_opt(hour.min(23), 0, 0).unwrap();
    for i in 0.. {
        let mut t = (day + Days::new(i)).and_time(time);
        // In spring one hour does not exist, in autumn one exists twice: then the first one counts.
        let at = loop {
            if let Some(at) = zone.from_local_datetime(&t).earliest() {
                break at.with_timezone(&Utc);
            }
            t += Duration::minutes(30);
        };
        if at > after {
            return at;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, Timelike};

    #[test]
    fn daily_time_survives_clock_changes() {
        let berlin = chrono_tz::Europe::Berlin;
        let mut t = berlin.with_ymd_and_hms(2027, 3, 26, 12, 0, 0).unwrap().with_timezone(&Utc);
        let mut hours = vec![];
        for _ in 0..4 {
            t = next(2, t, &berlin);
            hours.push(t.with_timezone(&berlin).hour());
        }
        assert_eq!(hours, [2, 3, 2, 2]);
        t = berlin.with_ymd_and_hms(2027, 10, 30, 12, 0, 0).unwrap().with_timezone(&Utc);
        let mut days = vec![];
        for _ in 0..3 {
            t = next(2, t, &berlin);
            days.push(t.with_timezone(&berlin).day());
        }
        assert_eq!(days, [31, 1, 2]);
    }
}
