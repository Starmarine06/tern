//! Grouping by date modified, as Explorer does in Downloads: Today, Yesterday
//! and so on, each under a heading that folds.

use std::collections::HashSet;
use std::time::SystemTime;

/// In the order shown, newest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    Today,
    Yesterday,
    ThisWeek,
    LastWeek,
    ThisMonth,
    LastMonth,
    ThisYear,
    LongAgo,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::ThisWeek => "Earlier this week",
            Self::LastWeek => "Last week",
            Self::ThisMonth => "Earlier this month",
            Self::LastMonth => "Last month",
            Self::ThisYear => "Earlier this year",
            Self::LongAgo => "A long time ago",
        }
    }
}

/// A calendar date: year, month and day.
pub type Date = (i32, u32, u32);

/// Days since 1 January 1970.
fn day_number((year, month, day): Date) -> i64 {
    // Counting years from March puts the leap day at the end of one.
    let year = i64::from(year) - i64::from(month <= 2);
    let month = i64::from((month + 9) % 12);
    let in_year = (153 * month + 2) / 5 + i64::from(day) - 1;
    year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + in_year
        - 719_468
}

/// Which heading a date belongs under. Weeks start on `first`, 0 being Monday.
pub fn group_of(then: Date, today: Date, first: u32) -> Group {
    let (day, now) = (day_number(then), day_number(today));
    // 1 January 1970 was a Thursday.
    let week = now - (now + 3 - i64::from(first)).rem_euclid(7);
    let month = |(year, month, _): Date| i64::from(year) * 12 + i64::from(month);
    if day >= now {
        Group::Today
    } else if day == now - 1 {
        Group::Yesterday
    } else if day >= week {
        Group::ThisWeek
    } else if day >= week - 7 {
        Group::LastWeek
    } else if month(then) == month(today) {
        Group::ThisMonth
    } else if month(then) == month(today) - 1 {
        Group::LastMonth
    } else if then.0 == today.0 {
        Group::ThisYear
    } else {
        Group::LongAgo
    }
}

/// The group of a file time, on this PC's calendar.
pub fn of(time: Option<SystemTime>) -> Group {
    let date = |time| {
        let (year, month, day) = tern_win::locale::date(time)?;
        Some((i32::from(year), u32::from(month), u32::from(day)))
    };
    match (time.and_then(date), date(SystemTime::now())) {
        (Some(then), Some(today)) => group_of(then, today, tern_win::locale::first_weekday()),
        _ => Group::LongAgo,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub group: Group,
    /// Where its items start among those shown.
    pub at: usize,
    /// How many it holds, folded away or not.
    pub count: usize,
    pub folded: bool,
}

/// Puts the items of each group together, keeping their order within it, and
/// leaves out the folded ones.
pub fn arrange(
    shown: &[usize],
    group: impl Fn(usize) -> Group,
    oldest_first: bool,
    folded: &HashSet<Group>,
) -> (Vec<usize>, Vec<Header>) {
    let mut sorted: Vec<(Group, usize)> = shown.iter().map(|&i| (group(i), i)).collect();
    if oldest_first {
        sorted.sort_by_key(|&(group, _)| std::cmp::Reverse(group));
    } else {
        sorted.sort_by_key(|&(group, _)| group);
    }
    let mut left = Vec::with_capacity(sorted.len());
    let mut headers = Vec::new();
    for items in sorted.chunk_by(|a, b| a.0 == b.0) {
        let group = items[0].0;
        let folded = folded.contains(&group);
        headers.push(Header {
            group,
            at: left.len(),
            count: items.len(),
            folded,
        });
        if !folded {
            left.extend(items.iter().map(|&(_, i)| i));
        }
    }
    (left, headers)
}

/// What is on one line of the list.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Heading(usize),
    /// The place among the items shown.
    Item(usize),
}

pub fn line(headers: &[Header], number: usize) -> Line {
    // Heading `i` sits after its earlier items and the `i` headings before it.
    let mut before = 0;
    for (i, header) in headers.iter().enumerate() {
        match (header.at + i).cmp(&number) {
            std::cmp::Ordering::Less => before = i + 1,
            std::cmp::Ordering::Equal => return Line::Heading(i),
            std::cmp::Ordering::Greater => break,
        }
    }
    Line::Item(number - before)
}

/// The line the n-th item shown is on.
pub fn line_of(headers: &[Header], item: usize) -> usize {
    item + headers.iter().take_while(|h| h.at <= item).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_fall_under_explorers_headings() {
        // Monday 14 December 2026, in a week starting on Sunday.
        let today = (2026, 12, 14);
        let of = |then| group_of(then, today, 6);
        assert_eq!(day_number((1970, 1, 1)), 0);
        assert_eq!(day_number((2024, 3, 1)) - day_number((2024, 2, 28)), 2);
        assert_eq!(of((2027, 1, 1)), Group::Today);
        assert_eq!(of((2026, 12, 13)), Group::Yesterday);
        assert_eq!(of((2026, 12, 12)), Group::LastWeek);
        assert_eq!(of((2026, 12, 6)), Group::LastWeek);
        assert_eq!(of((2026, 12, 5)), Group::ThisMonth);
        assert_eq!(of((2026, 11, 30)), Group::LastMonth);
        assert_eq!(of((2026, 1, 1)), Group::ThisYear);
        assert_eq!(of((2025, 12, 31)), Group::LongAgo);
        // On a Friday the start of the week is its own heading.
        assert_eq!(group_of((2026, 12, 14), (2026, 12, 18), 6), Group::ThisWeek);
    }

    #[test]
    fn folding_hides_items_and_lines_still_line_up() {
        let groups = [Group::LongAgo, Group::Today, Group::Yesterday, Group::Today];
        let folded = HashSet::from([Group::Yesterday]);
        let (shown, headers) = arrange(&[0, 1, 2, 3], |i| groups[i], false, &folded);
        assert_eq!(shown, [1, 3, 0]);
        let lines: Vec<Line> = (0..6).map(|n| line(&headers, n)).collect();
        use Line::{Heading, Item};
        assert_eq!(
            lines,
            [
                Heading(0),
                Item(0),
                Item(1),
                Heading(1),
                Heading(2),
                Item(2)
            ]
        );
        assert_eq!([0, 1, 2].map(|n| line_of(&headers, n)), [1, 2, 5]);
    }
}
