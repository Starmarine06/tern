//! Where things go for each edge of the screen the dock can sit on.

use crate::look::Edge;
use crate::paint::Area;

/// A piece of a window `along` the dock and `depth` away from the screen edge,
/// `long` by `thick`, in a window `size` pixels in all.
pub fn rect(edge: Edge, size: (i32, i32), along: i32, long: i32, depth: i32, thick: i32) -> Area {
    let (x, y, w, h) = match edge {
        Edge::Bottom => (along, size.1 - depth - thick, long, thick),
        Edge::Top => (along, depth, long, thick),
        Edge::Left => (depth, along, thick, long),
        Edge::Right => (size.0 - depth - thick, along, thick, long),
    };
    Area { x, y, w, h }
}

/// The top left of a popup of `size` that opens from `anchor` away from `edge`,
/// keeping at least `inset` from that edge and `margin` from the others.
pub fn popup(
    edge: Edge,
    screen: (i32, i32),
    inset: i32,
    margin: i32,
    anchor: (i32, i32),
    size: (i32, i32),
) -> (i32, i32) {
    let within = |at: i32, len: i32, all: i32| at.min(all - len - margin).max(margin);
    let across_x = || within(anchor.0 - size.0 / 2, size.0, screen.0);
    let across_y = || within(anchor.1 - size.1 / 2, size.1, screen.1);
    match edge {
        Edge::Bottom => (across_x(), (anchor.1.min(screen.1 - inset) - size.1).max(0)),
        Edge::Top => (across_x(), anchor.1.max(inset)),
        Edge::Left => (anchor.0.max(inset), across_y()),
        Edge::Right => ((anchor.0.min(screen.0 - inset) - size.0).max(0), across_y()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (i32, i32) = (1000, 800);

    #[test]
    fn popups_open_away_from_the_dock_and_stay_on_screen() {
        let at = |edge, anchor| popup(edge, SCREEN, 100, 8, anchor, (200, 300));
        // A click on the dock itself is pushed clear of it.
        assert_eq!(at(Edge::Bottom, (500, 790)), (400, 400));
        assert_eq!(at(Edge::Top, (500, 10)), (400, 100));
        assert_eq!(at(Edge::Left, (10, 400)), (100, 250));
        assert_eq!(at(Edge::Right, (990, 400)), (700, 250));
        // Near a corner it slides along the edge instead of leaving the screen.
        assert_eq!(at(Edge::Bottom, (990, 790)).0, 792);
        assert_eq!(at(Edge::Left, (10, 5)).1, 8);
    }

    #[test]
    fn depth_counts_from_whichever_edge() {
        let size = (300, 200);
        let at = |edge| rect(edge, size, 10, 50, 5, 20);
        assert_eq!((at(Edge::Bottom).x, at(Edge::Bottom).y), (10, 175));
        assert_eq!((at(Edge::Top).x, at(Edge::Top).y), (10, 5));
        assert_eq!((at(Edge::Left).x, at(Edge::Left).w), (5, 20));
        assert_eq!((at(Edge::Right).x, at(Edge::Right).h), (275, 50));
    }
}
