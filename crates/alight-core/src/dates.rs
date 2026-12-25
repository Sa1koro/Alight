//! Capture-time resolution. Many downloads, screenshots and chat images carry no
//! EXIF, so the timeline relies on a fallback chain. Every asset records which
//! step its time came from.

use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use once_cell::sync::Lazy;
use regex::Regex;

#[derive(Debug, Default, Clone)]
pub struct DateInputs {
    pub date_time_original: Option<String>,
    pub offset_time_original: Option<String>,
    /// EXIF CreateDate (images, local time) or QuickTime CreateDate (videos, UTC).
    pub create_date: Option<String>,
    /// QuickTime Keys CreationDate, e.g. iPhone "2023:05:01 10:00:00+08:00".
    pub quicktime_creation_date: Option<String>,
    /// Google Takeout sidecar photoTakenTime (unix seconds, UTC).
    pub sidecar_timestamp: Option<i64>,
    pub is_video: bool,
    pub file_name: String,
    pub mtime: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedDate {
    pub utc: DateTime<Utc>,
    pub local: NaiveDateTime,
    pub offset_min: Option<i32>,
    pub source: &'static str,
    /// 3 = EXIF with offset, 2 = EXIF/QuickTime, 1 = file name, 0 = file mtime.
    pub confidence: u8,
}

pub fn resolve(inp: &DateInputs) -> Option<ResolvedDate> {
    // 1. EXIF DateTimeOriginal (+ OffsetTimeOriginal).
    if let Some((local, off)) = inp.date_time_original.as_deref().and_then(parse_exif_datetime) {
        let off = off.or_else(|| inp.offset_time_original.as_deref().and_then(parse_offset));
        if plausible(&local) {
            return Some(build(
                local,
                off,
                if off.is_some() { "exif_offset" } else { "exif" },
                if off.is_some() { 3 } else { 2 },
            ));
        }
    }
    // 2. Videos: QuickTime Keys CreationDate carries the zone; CreateDate is UTC.
    if inp.is_video {
        if let Some((local, off)) = inp.quicktime_creation_date.as_deref().and_then(parse_exif_datetime) {
            if plausible(&local) {
                return Some(build(local, off, "quicktime", if off.is_some() { 3 } else { 2 }));
            }
        }
        if let Some((naive, _)) = inp.create_date.as_deref().and_then(parse_exif_datetime) {
            if plausible(&naive) {
                let utc = Utc.from_utc_datetime(&naive);
                let local = utc.with_timezone(&Local);
                return Some(ResolvedDate {
                    utc,
                    local: local.naive_local(),
                    offset_min: None,
                    source: "quicktime_utc",
                    confidence: 2,
                });
            }
        }
    } else if let Some((local, off)) = inp.create_date.as_deref().and_then(parse_exif_datetime) {
        if plausible(&local) {
            return Some(build(local, off, "exif_create", 2));
        }
    }
    // 3. Sidecar (Google Takeout JSON).
    if let Some(ts) = inp.sidecar_timestamp {
        if let Some(utc) = Utc.timestamp_opt(ts, 0).single() {
            if plausible(&utc.naive_utc()) {
                return Some(ResolvedDate {
                    utc,
                    local: utc.with_timezone(&Local).naive_local(),
                    offset_min: None,
                    source: "sidecar",
                    confidence: 2,
                });
            }
        }
    }
    // 4. File name patterns.
    if let Some(r) = from_file_name(&inp.file_name) {
        return Some(r);
    }
    // 5. File modification time.
    inp.mtime.map(|utc| ResolvedDate {
        utc,
        local: utc.with_timezone(&Local).naive_local(),
        offset_min: None,
        source: "mtime",
        confidence: 0,
    })
}

fn build(local: NaiveDateTime, off: Option<FixedOffset>, source: &'static str, confidence: u8) -> ResolvedDate {
    match off {
        Some(o) => {
            let dt = o
                .from_local_datetime(&local)
                .single()
                .unwrap_or_else(|| o.from_utc_datetime(&local));
            ResolvedDate {
                utc: dt.with_timezone(&Utc),
                local,
                offset_min: Some(o.local_minus_utc() / 60),
                source,
                confidence,
            }
        }
        None => {
            // TODO(phase 2): derive the zone from GPS instead of the PC's zone.
            let utc = Local
                .from_local_datetime(&local)
                .earliest()
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|| Utc.from_utc_datetime(&local));
            ResolvedDate {
                utc,
                local,
                offset_min: None,
                source,
                confidence,
            }
        }
    }
}

/// Wall-clock time to UTC, in the zone of this computer when the offset is not known.
pub fn to_utc(local: NaiveDateTime, offset_min: Option<i32>) -> DateTime<Utc> {
    build(local, offset_min.and_then(|m| FixedOffset::east_opt(m * 60)), "manual", 3).utc
}

/// Camera default clocks and epoch zero show up as 1970, 1980, 2000-01-01 and so on.
fn plausible(dt: &NaiveDateTime) -> bool {
    let max = (Utc::now() + chrono::Duration::days(2)).naive_utc();
    if dt.year() < 1995 || *dt > max {
        return false;
    }
    let suspicious_default = (dt.year() == 2000 || dt.year() == 2001 || dt.year() == 2002)
        && dt.month() == 1
        && dt.day() == 1
        && dt.format("%H").to_string() == "00";
    !suspicious_default
}

/// "2019:01:01 12:34:56", optionally with ".123", "+08:00" or "Z".
pub fn parse_exif_datetime(s: &str) -> Option<(NaiveDateTime, Option<FixedOffset>)> {
    static RE: Lazy<Regex> = Lazy::new(|| {
        Regex::new(
            r"^\s*(\d{4})[:\-](\d{2})[:\-](\d{2})[ T](\d{2}):(\d{2})(?::(\d{2}))?(?:\.\d+)?\s*(Z|[+\-]\d{2}:?\d{2})?",
        )
        .unwrap()
    });
    let c = RE.captures(s)?;
    let n = |i: usize| c.get(i).map(|m| m.as_str().parse::<u32>().unwrap_or(0)).unwrap_or(0);
    let date = NaiveDate::from_ymd_opt(n(1) as i32, n(2), n(3))?;
    let dt = date.and_hms_opt(n(4), n(5), n(6))?;
    let off = c.get(7).and_then(|m| parse_offset(m.as_str()));
    Some((dt, off))
}

pub fn parse_offset(s: &str) -> Option<FixedOffset> {
    let s = s.trim();
    if s == "Z" {
        return FixedOffset::east_opt(0);
    }
    let sign = match s.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let digits: String = s[1..].chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() != 4 {
        return None;
    }
    let h: i32 = digits[..2].parse().ok()?;
    let m: i32 = digits[2..].parse().ok()?;
    FixedOffset::east_opt(sign * (h * 3600 + m * 60))
}

/// Times embedded in file names: IMG_20190101_123456, Screenshot_2020-05-01-10-20-30,
/// 微信图片_20210101123456, mmexport1546300800000 (unix milliseconds), etc.
pub fn from_file_name(name: &str) -> Option<ResolvedDate> {
    static EPOCH_MS: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?:^|\D)(1[2-9]\d{11})(?:\D|$)").unwrap());
    static DATE_TIME: Lazy<Regex> = Lazy::new(|| {
        Regex::new(
            r"(?:^|\D)((?:19|20)\d{2})[-_.]?(0[1-9]|1[0-2])[-_.]?(0[1-9]|[12]\d|3[01])(?:[ _T.\-]?([01]\d|2[0-3])[-_.:]?([0-5]\d)[-_.:]?([0-5]\d)\d{0,3})?(?:\D|$)",
        )
        .unwrap()
    });

    if let Some(c) = DATE_TIME.captures(name) {
        let n = |i: usize| c.get(i).map(|m| m.as_str().parse::<u32>().unwrap_or(0));
        if let Some(date) = NaiveDate::from_ymd_opt(n(1)? as i32, n(2)?, n(3)?) {
            let has_time = c.get(4).is_some();
            let dt = date.and_hms_opt(n(4).unwrap_or(12), n(5).unwrap_or(0), n(6).unwrap_or(0))?;
            if plausible(&dt) {
                let mut r = build(dt, None, if has_time { "filename" } else { "filename_date" }, 1);
                r.confidence = 1;
                return Some(r);
            }
        }
    }
    if let Some(c) = EPOCH_MS.captures(name) {
        let ms: i64 = c[1].parse().ok()?;
        let utc = Utc.timestamp_millis_opt(ms).single()?;
        if plausible(&utc.naive_utc()) {
            return Some(ResolvedDate {
                utc,
                local: utc.with_timezone(&Local).naive_local(),
                offset_min: None,
                source: "filename_epoch",
                confidence: 1,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    #[test]
    fn exif_with_offset() {
        let r = resolve(&DateInputs {
            date_time_original: Some("2019:03:04 10:20:30".into()),
            offset_time_original: Some("+08:00".into()),
            file_name: "x.jpg".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(r.source, "exif_offset");
        assert_eq!(r.local, local("2019-03-04 10:20:30"));
        assert_eq!(r.utc.naive_utc(), local("2019-03-04 02:20:30"));
        assert_eq!(r.offset_min, Some(480));
    }

    #[test]
    fn bogus_exif_falls_back_to_filename() {
        let r = resolve(&DateInputs {
            date_time_original: Some("0000:00:00 00:00:00".into()),
            file_name: "IMG_20190101_123456.jpg".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(r.source, "filename");
        assert_eq!(r.local, local("2019-01-01 12:34:56"));

        let r = resolve(&DateInputs {
            date_time_original: Some("2000:01:01 00:00:05".into()),
            file_name: "DSC0001.JPG".into(),
            mtime: Some(Utc.with_ymd_and_hms(2015, 6, 1, 0, 0, 0).unwrap()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(r.source, "mtime");
    }

    #[test]
    fn filename_patterns() {
        let cases = [
            (
                "Screenshot_2020-05-01-10-20-30-123_com.tencent.mm.png",
                "2020-05-01 10:20:30",
            ),
            ("微信图片_20210102030405.jpg", "2021-01-02 03:04:05"),
            ("PXL_20230615_081530123.jpg", "2023-06-15 08:15:30"),
            ("VID_20180809_201010.mp4", "2018-08-09 20:10:10"),
            ("IMG_20230101_120000_00_001.insp", "2023-01-01 12:00:00"),
            ("2016-07-04 18.30.00.jpg", "2016-07-04 18:30:00"),
        ];
        for (name, want) in cases {
            let r = from_file_name(name).unwrap_or_else(|| panic!("no date in {name}"));
            assert_eq!(r.local, local(want), "{name}");
        }
        let r = from_file_name("mmexport1546300800000.jpg").unwrap();
        assert_eq!(r.source, "filename_epoch");
        assert_eq!(r.utc, Utc.with_ymd_and_hms(2019, 1, 1, 0, 0, 0).unwrap());
        assert!(from_file_name("DSC01234.ARW").is_none());
        assert!(from_file_name("IMG_1234.HEIC").is_none());
    }

    #[test]
    fn video_utc_create_date() {
        let r = resolve(&DateInputs {
            create_date: Some("2022:08:01 04:00:00".into()),
            is_video: true,
            file_name: "clip.mp4".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(r.source, "quicktime_utc");
        assert_eq!(r.utc, Utc.with_ymd_and_hms(2022, 8, 1, 4, 0, 0).unwrap());

        let r = resolve(&DateInputs {
            quicktime_creation_date: Some("2022:08:01 12:00:00+08:00".into()),
            create_date: Some("2022:08:01 04:00:00".into()),
            is_video: true,
            file_name: "IMG_0001.MOV".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(r.source, "quicktime");
        assert_eq!(r.offset_min, Some(480));
    }
}
