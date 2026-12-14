//! The dock's animations, as arithmetic: how much each icon grows, how high a
//! launching one hops, how far the tray panel has opened.

use std::f32::consts::{FRAC_PI_2, PI};

/// How much bigger the icon under the pointer gets.
pub const GROW: f32 = 0.45;
/// How many places away from the pointer icons still grow.
const REACH: f32 = 1.8;
/// Seconds a launching icon keeps hopping if no window appears.
pub const HOPPING: f32 = 1.6;
/// Seconds the tray panel takes to open.
pub const OPENING: f32 = 0.14;

/// The size of the `n`th icon, with the pointer `at` this many places from the
/// start of the first, and the effect `level` from 0 to 1.
pub fn scale(n: usize, at: f32, level: f32) -> f32 {
    let away = (n as f32 + 0.5 - at).abs();
    if away >= REACH {
        return 1.0;
    }
    let near = (away / REACH * FRAC_PI_2).cos();
    1.0 + GROW * level * near * near
}

/// One frame of easing towards `target`, snapping when close enough.
pub fn ease(now: f32, target: f32) -> f32 {
    let next = now + (target - now) * 0.3;
    if (target - next).abs() < 0.01 {
        target
    } else {
        next
    }
}

/// How high a launching icon is, as a part of its own height.
pub fn hop(seconds: f32) -> f32 {
    if !(0.0..HOPPING).contains(&seconds) {
        return 0.0;
    }
    let dying = 1.0 - seconds / HOPPING;
    (seconds * PI * 2.5).sin().abs() * 0.4 * dying
}

/// How far open the panel is, from 0 to 1, slowing as it arrives.
pub fn opening(seconds: f32) -> f32 {
    let part = (seconds / OPENING).clamp(0.0, 1.0);
    1.0 - (1.0 - part) * (1.0 - part)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_icons_near_the_pointer_grow() {
        // Pointer over the middle of the third icon.
        let sizes: Vec<f32> = (0..7).map(|n| scale(n, 2.5, 1.0)).collect();
        assert!((sizes[2] - (1.0 + GROW)).abs() < 1e-5);
        assert!((sizes[1] - sizes[3]).abs() < 1e-5);
        assert!(sizes[1] > 1.0 && sizes[1] < sizes[2]);
        assert_eq!((sizes[5], sizes[6]), (1.0, 1.0));
        assert_eq!(scale(2, 2.5, 0.0), 1.0);
    }

    #[test]
    fn everything_comes_to_rest() {
        let mut level = 0.0;
        for _ in 0..30 {
            level = ease(level, 1.0);
        }
        assert_eq!(level, 1.0);
        assert_eq!(hop(0.0), 0.0);
        assert!(hop(0.2) > 0.2);
        assert_eq!(hop(HOPPING), 0.0);
        assert_eq!((opening(0.0), opening(OPENING)), (0.0, 1.0));
    }
}
