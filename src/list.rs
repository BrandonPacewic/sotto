//! Lists of any length on a fixed set of rows.
//!
//! The interface has one element per visible line, a "slot". Line `i` always lives in slot
//! `i % slots`, so scrolling only rewrites the slots whose line left the view.

use std::{ops::Range, rc::Rc};

use slint::{Model, VecModel};

use crate::RowData;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Hero,
    Heading {
        text: Box<str>,
        uri: Box<str>,
        page: bool,
    },
    /// Cards `from..to` of a shelf; the grid is shelf `GRID`.
    Cards {
        shelf: usize,
        from: usize,
        to: usize,
        stride: f32,
    },
    Track(usize),
    Episode(usize),
    /// An entry of the library.
    Entry(usize),
}

pub const GRID: usize = usize::MAX;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: Kind,
    pub y: f32,
    pub h: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct Slot {
    line: usize,
    /// Shown without a picture that is on its way.
    waiting: bool,
}

const FREE: Slot = Slot {
    line: usize::MAX,
    waiting: false,
};
/// Lines are ready this far outside the view.
const MARGIN: f32 = 120.0;

pub struct List {
    pub lines: Vec<Line>,
    pub offset: f32,
    pub view: f32,
    pub rows: Rc<VecModel<RowData>>,
    slots: Vec<Slot>,
}

impl List {
    pub fn new() -> Self {
        Self {
            lines: vec![],
            offset: 0.0,
            view: 0.0,
            rows: Rc::new(VecModel::default()),
            slots: vec![],
        }
    }

    pub fn push(&mut self, kind: Kind, h: f32) {
        let y = self.height();
        self.lines.push(Line { kind, y, h });
    }

    pub fn height(&self) -> f32 {
        self.lines.last().map_or(0.0, |l| l.y + l.h)
    }

    /// Nothing is shown any more; the lines are to be filled in anew.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.invalidate();
    }

    pub fn invalidate(&mut self) {
        self.slots.fill(FREE);
    }

    pub fn range(&self) -> Range<usize> {
        let (top, bottom) = (self.offset - MARGIN, self.offset + self.view + MARGIN);
        let first = self.lines.partition_point(|l| l.y + l.h <= top);
        let last = self.lines.partition_point(|l| l.y < bottom);
        first..last.max(first)
    }

    /// The slots to fill, each with its line. `None` empties one.
    fn stale(&mut self, pictures: bool) -> Vec<(usize, Option<usize>)> {
        let range = self.range();
        if range.len() > self.slots.len() {
            self.slots = vec![FREE; range.len()];
            self.rows.set_vec(vec![RowData::default(); range.len()]);
        }
        let n = self.slots.len();
        let mut out = vec![];
        for slot in 0..n {
            let first = range.start + (slot + n - range.start % n) % n;
            let now = self.slots[slot];
            if first < range.end {
                if now.line != first || (pictures && now.waiting) {
                    out.push((slot, Some(first)));
                }
            } else if now.line != usize::MAX
                || self.rows.row_data(slot).is_some_and(|r| r.kind != 0)
            {
                out.push((slot, None));
            }
        }
        out
    }

    /// Brings the rows up to date. `fill` makes a row of a line and tells if a picture is missing.
    pub fn update(&mut self, pictures: bool, mut fill: impl FnMut(&Line) -> (RowData, bool)) {
        for (slot, line) in self.stale(pictures) {
            let (row, state) = match line {
                Some(i) => {
                    let line = &self.lines[i];
                    let (mut row, waiting) = fill(line);
                    (row.y, row.h) = (line.y, line.h);
                    (row, Slot { line: i, waiting })
                }
                None => (RowData::default(), FREE),
            };
            self.slots[slot] = state;
            self.rows.set_row_data(slot, row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> List {
        let mut l = List::new();
        for i in 0..n {
            l.push(Kind::Track(i), 50.0);
        }
        l.view = 300.0;
        l
    }

    fn shown(l: &List) -> Vec<i32> {
        let mut all: Vec<i32> = l
            .rows
            .iter()
            .filter(|r| r.kind != 0)
            .map(|r| r.index)
            .collect();
        all.sort_unstable();
        all
    }

    fn fill(line: &Line) -> (RowData, bool) {
        let Kind::Track(i) = line.kind else { panic!() };
        (
            RowData {
                kind: 4,
                index: i as i32,
                ..Default::default()
            },
            false,
        )
    }

    #[test]
    fn scrolling_shows_each_line_in_view_once_and_rewrites_little() {
        let mut l = list(10_000);
        l.update(false, fill);
        for offset in [0.0, 25.0, 333.0, 250_000.0, 499_700.0, 100.0] {
            l.offset = offset;
            l.update(false, fill);
            let range = l.range();
            assert_eq!(shown(&l), range.map(|i| i as i32).collect::<Vec<_>>());
        }
        assert!(l.rows.row_count() < 14);
        let mut writes = 0;
        l.offset += 50.0;
        l.update(false, |line| {
            writes += 1;
            fill(line)
        });
        assert!(writes <= 2);
    }

    #[test]
    fn a_shorter_list_leaves_nothing_behind() {
        let mut l = list(100);
        l.update(false, fill);
        l.clear();
        l.push(Kind::Track(0), 50.0);
        l.update(false, fill);
        assert_eq!(shown(&l), [0]);
        l.clear();
        l.update(false, fill);
        assert!(shown(&l).is_empty());
    }

    #[test]
    fn rows_without_their_picture_are_filled_again() {
        let mut l = list(3);
        l.update(false, |line| (fill(line).0, true));
        let mut n = 0;
        l.update(true, |line| {
            n += 1;
            fill(line)
        });
        l.update(true, |_| unreachable!());
        assert_eq!(n, 3);
    }
}
