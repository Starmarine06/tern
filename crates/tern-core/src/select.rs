//! Which rows are selected, following Explorer's rules for Ctrl and Shift.
//!
//! Items are entry indices; `shown` is the list of them in on-screen order.

use std::collections::BTreeSet;

#[derive(Debug, Default, Clone)]
pub struct Selection {
    items: BTreeSet<usize>,
    /// The row the keyboard is on.
    lead: Option<usize>,
    /// Where a Shift range starts.
    anchor: Option<usize>,
}

impl Selection {
    pub fn contains(&self, index: usize) -> bool {
        self.items.contains(&index)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn lead(&self) -> Option<usize> {
        self.lead
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.items.iter().copied()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn only(&mut self, index: usize) {
        self.items = BTreeSet::from([index]);
        self.lead = Some(index);
        self.anchor = Some(index);
    }

    pub fn all(&mut self, shown: &[usize]) {
        self.items = shown.iter().copied().collect();
        self.lead = self.lead.or_else(|| shown.first().copied());
        self.anchor = self.lead;
    }

    pub fn set(&mut self, items: impl IntoIterator<Item = usize>) {
        self.items = items.into_iter().collect();
        self.lead = self.items.first().copied();
        self.anchor = self.lead;
    }

    pub fn click(&mut self, shown: &[usize], index: usize, ctrl: bool, shift: bool) {
        let at = |i: usize| shown.iter().position(|&s| s == i);
        match (shift, self.anchor.and_then(at), at(index)) {
            (true, Some(from), Some(to)) => {
                if !ctrl {
                    self.items.clear();
                }
                self.items.extend(&shown[from.min(to)..=from.max(to)]);
                self.lead = Some(index);
            }
            _ if ctrl => {
                if !self.items.remove(&index) {
                    self.items.insert(index);
                }
                self.lead = Some(index);
                self.anchor = Some(index);
            }
            _ => self.only(index),
        }
    }

    /// Arrow, Home, End and Page keys. `step` may overshoot either end.
    pub fn step(&mut self, shown: &[usize], step: isize, shift: bool) {
        let Some(last) = shown.len().checked_sub(1) else {
            return;
        };
        let next = match self.lead.and_then(|l| shown.iter().position(|&s| s == l)) {
            Some(at) => at.saturating_add_signed(step).min(last),
            None => 0,
        };
        self.click(shown, shown[next], false, shift);
    }

    /// Drops rows that are no longer on screen, so a command never touches
    /// something the user can't see.
    pub fn retain(&mut self, shown: &[usize]) {
        let visible: BTreeSet<usize> = shown.iter().copied().collect();
        self.items.retain(|i| visible.contains(i));
        self.lead = self.lead.filter(|i| visible.contains(i));
        self.anchor = self.anchor.filter(|i| visible.contains(i));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOWN: [usize; 5] = [4, 2, 0, 3, 1];

    fn picked(s: &Selection) -> Vec<usize> {
        s.iter().collect()
    }

    #[test]
    fn ctrl_toggles_and_shift_follows_screen_order() {
        let mut s = Selection::default();
        s.click(&SHOWN, 2, false, false);
        s.click(&SHOWN, 3, false, true);
        assert_eq!(picked(&s), [0, 2, 3]);
        s.click(&SHOWN, 4, true, false);
        assert_eq!(picked(&s), [0, 2, 3, 4]);
        s.click(&SHOWN, 4, true, false);
        assert_eq!(picked(&s), [0, 2, 3]);
    }

    #[test]
    fn stepping_stops_at_the_ends_and_extends_with_shift() {
        let mut s = Selection::default();
        s.step(&SHOWN, 1, false);
        assert_eq!(picked(&s), [4]);
        s.step(&SHOWN, 2, true);
        assert_eq!(picked(&s), [0, 2, 4]);
        s.step(&SHOWN, 99, false);
        assert_eq!(picked(&s), [1]);
        s.step(&SHOWN, -99, false);
        assert_eq!(picked(&s), [4]);
    }

    #[test]
    fn hidden_rows_fall_out_of_the_selection() {
        let mut s = Selection::default();
        s.all(&SHOWN);
        s.retain(&[2, 3]);
        assert_eq!(picked(&s), [2, 3]);
        s.retain(&[]);
        assert!(s.is_empty());
        assert_eq!(s.lead(), None);
    }
}
