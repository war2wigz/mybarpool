//! Keep the committed Mollusk table format without a separate benchmarking crate.

use std::{collections::HashMap, fmt::Write, time::SystemTime};

const RULE: &str = "|------|------|-------|";

/// Compare by name against only the newest table. A new clock or CLI version
/// alone must not dirty the working tree.
pub fn update(
    history: &str,
    rows: &[(&str, u64)],
    now: SystemTime,
    solana_version: &str,
) -> Option<String> {
    let previous: HashMap<_, u64> = history
        .lines()
        .skip_while(|line| *line != RULE)
        .skip(1)
        .take_while(|line| line.starts_with('|'))
        .map(|line| {
            let mut cells = line.split('|').skip(1).map(str::trim);
            let name = cells.next().expect("missing benchmark name");
            let units = cells
                .next()
                .expect("missing CUs")
                .parse()
                .expect("invalid CUs");
            (name, units)
        })
        .collect();
    if rows.iter().all(|(name, cu)| previous.get(name) == Some(cu)) {
        return None;
    }

    let mut report = format!(
        "#### {}\n\nSolana CLI Version: {solana_version}\n\n| Name | CUs | Delta |\n{RULE}\n",
        utc(now)
    );
    for &(name, cu) in rows {
        let delta = match previous.get(name) {
            None => "- new -".to_owned(),
            Some(&old) if old == cu => "--".to_owned(),
            Some(&old) => {
                let mut digits = cu.abs_diff(old).to_string();
                let mut pos = digits.len();
                while pos > 3 {
                    pos -= 3;
                    digits.insert(pos, ',');
                }
                format!("{}{digits}", if cu > old { '+' } else { '-' })
            }
        };
        writeln!(report, "| {name} | {cu} | {delta} |").unwrap();
    }
    report.push('\n');
    report.push_str(history);
    Some(report)
}

// SystemTime has no calendar formatter. Walk the Gregorian years and months
// since the Unix epoch; UTC needs neither a local timezone nor a `date` binary.
fn utc(now: SystemTime) -> String {
    let elapsed = now.duration_since(SystemTime::UNIX_EPOCH).unwrap();
    let seconds = elapsed.as_secs();
    let mut days = seconds / 86_400;
    let mut year = 1970;
    let february = loop {
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let length = if leap { 366 } else { 365 };
        if days < length {
            break if leap { 29 } else { 28 };
        }
        days -= length;
        year += 1;
    };
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    let mut stamp = format!(
        "{year}-{month:02}-{:02} {:02}:{:02}:{:02}",
        days + 1,
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    );
    let nanos = elapsed.subsec_nanos();
    if nanos != 0 {
        write!(stamp, ".{nanos:09}").unwrap();
        while stamp.ends_with("000") {
            stamp.truncate(stamp.len() - 3);
        }
    }
    format!("{stamp} UTC")
}
