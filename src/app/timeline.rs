use std::collections::HashMap;
use std::ops::Range;

use diascope::db::TimelineItem;

pub const GUTTER: f32 = 4.0;
pub const DAY_HEAD: f32 = 34.0;
pub const MONTH_TITLE: f32 = 32.0;
const FIRST_GAP: f64 = 12.0;
const MONTH_GAP: f64 = 26.0;
const DAY_GAP: f64 = 16.0;
const BOTTOM_GAP: f64 = 24.0;
const FALLBACK_ASPECT: f32 = 4.0 / 3.0;
const SECONDS_PER_DAY: i64 = 86_400;

#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    pub items: Range<usize>,
    pub top: f64,
    pub has_month_title: bool,
}

impl Day {
    pub fn head_top(&self) -> f64 {
        self.top
            + if self.has_month_title {
                f64::from(MONTH_TITLE)
            } else {
                0.0
            }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub items: Range<usize>,
    pub top: f64,
    pub height: f32,
}

impl Row {
    fn bottom(&self) -> f64 {
        self.top + f64::from(self.height)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tile {
    pub index: usize,
    pub x: f32,
    pub top: f64,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub items: Vec<TimelineItem>,
    pub days: Vec<Day>,
    pub rows: Vec<Row>,
    pub width: f32,
    pub height: f64,
    /// Factor applied to the tile sizing; `<= 0.0` means `1.0`.
    pub scale: f32,
}

pub fn aspect_of(item: &TimelineItem) -> f32 {
    if item.width == 0 || item.height == 0 {
        return FALLBACK_ASPECT;
    }
    (item.width as f32 / item.height as f32).clamp(0.28, 5.5)
}

fn day_of(item: &TimelineItem) -> Option<i64> {
    (item.taken_at != 0).then_some(item.taken_at.div_euclid(SECONDS_PER_DAY))
}

impl Timeline {
    pub fn year_anchors(&self) -> Vec<(i64, f64)> {
        let mut out: Vec<(i64, f64)> = Vec::new();
        for day in &self.days {
            let Some(item) = self.items.get(day.items.start) else {
                continue;
            };
            let Some(year) = super::format::year_of(item.taken_at) else {
                continue;
            };
            if out.last().is_none_or(|(last, _)| *last != year) {
                out.push((year, day.top));
            }
        }
        out
    }

    pub fn new(items: Vec<TimelineItem>, width: f32, row_start: Option<usize>) -> Self {
        Self::with_scale(items, width, row_start, 1.0)
    }

    pub fn with_scale(
        items: Vec<TimelineItem>,
        width: f32,
        row_start: Option<usize>,
        scale: f32,
    ) -> Self {
        let mut timeline = Self {
            items,
            width,
            scale,
            ..Self::default()
        };
        let mut start = 0;
        let mut last_month = None;
        while start < timeline.items.len() {
            let day = day_of(&timeline.items[start]);
            let length = timeline.items[start..]
                .iter()
                .position(|item| day_of(item) != day)
                .unwrap_or(timeline.items.len() - start);
            let month = super::format::month_of(timeline.items[start].taken_at);
            let has_month_title = last_month != Some(month);
            let gap = match (last_month, has_month_title) {
                (None, _) => FIRST_GAP,
                (_, true) => MONTH_GAP,
                (_, false) => DAY_GAP,
            };
            last_month = Some(month);
            let day = Day {
                items: start..start + length,
                top: timeline.height + gap,
                has_month_title,
            };
            timeline.height = day.head_top() + f64::from(DAY_HEAD);
            timeline.add_rows(day.items.clone(), row_start);
            start = day.items.end;
            timeline.days.push(day);
        }
        if !timeline.items.is_empty() {
            timeline.height += BOTTOM_GAP;
        }
        timeline
    }

    fn add_rows(&mut self, items: Range<usize>, row_start: Option<usize>) {
        let scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        let target = (self.width / 5.6 * scale).clamp(118.0 * scale, 232.0 * scale);
        let highest = (target * 1.55).max(96.0);
        let width = self.width;
        let height_of =
            |count: usize, aspects: f32| (width - GUTTER * (count - 1) as f32).max(1.0) / aspects;
        let mut start = items.start;
        let mut aspects = 0.0;
        for index in items.clone() {
            let aspect = aspect_of(&self.items[index]);
            let is_full = height_of(index - start + 1, aspects + aspect) < target;
            if index > start && (is_full || row_start == Some(index)) {
                self.add_row(start..index, height_of(index - start, aspects).min(highest));
                start = index;
                aspects = 0.0;
            }
            aspects += aspect;
        }
        let last = start..items.end;
        self.add_row(last.clone(), height_of(last.len(), aspects).min(highest));
        self.height -= f64::from(GUTTER);
    }

    fn add_row(&mut self, items: Range<usize>, height: f32) {
        let row = Row {
            items,
            top: self.height,
            height,
        };
        self.height = row.bottom() + f64::from(GUTTER);
        self.rows.push(row);
    }

    pub fn tiles(&self, row: &Row) -> impl Iterator<Item = Tile> + '_ {
        let Row { items, top, height } = row.clone();
        let mut x = 0.0;
        items.map(move |index| {
            let width = (height * aspect_of(&self.items[index])).max(1.0);
            let tile = Tile {
                index,
                x,
                top,
                width,
                height,
            };
            x += width + GUTTER;
            tile
        })
    }

    pub fn rows_between(&self, from: f64, to: f64) -> &[Row] {
        let start = self.rows.partition_point(|row| row.bottom() <= from);
        let end = self.rows.partition_point(|row| row.top < to);
        &self.rows[start..end.max(start)]
    }

    pub fn days_between(&self, from: f64, to: f64) -> &[Day] {
        let start = self.days.partition_point(|day| day.top <= from);
        let end = self.days.partition_point(|day| day.top < to);
        &self.days[start.saturating_sub(1)..end]
    }

    pub fn tile_at(&self, x: f32, y: f64) -> Option<Tile> {
        let row = self.rows_between(y, y + 1.0).first()?;
        self.tiles(row)
            .find(|tile| y >= tile.top && x >= tile.x && x < tile.x + tile.width)
    }

    fn row_index(&self, item: usize) -> usize {
        self.rows.partition_point(|row| row.items.end <= item)
    }

    pub fn row_of(&self, item: usize) -> Option<&Row> {
        self.rows.get(self.row_index(item))
    }

    pub fn position(&self, id: u64) -> Option<usize> {
        self.items.iter().position(|item| item.id == id)
    }

    pub fn beside(&self, item: usize, rows: isize) -> Option<usize> {
        let index = self.row_index(item);
        let middle = |tile: &Tile| tile.x + tile.width / 2.0;
        let from = self
            .tiles(self.rows.get(index)?)
            .find(|tile| tile.index == item)?;
        let row = self.rows.get(index.checked_add_signed(rows)?)?;
        self.tiles(row)
            .min_by(|a, b| {
                let distance = |tile: &Tile| (middle(tile) - middle(&from)).abs();
                distance(a).total_cmp(&distance(b))
            })
            .map(|tile| tile.index)
    }

    pub fn replaced(&self, items: Vec<TimelineItem>, width: f32, scroll: f64) -> (Self, f64) {
        self.rescaled_with(items, width, scroll, self.scale)
    }

    /// Rebuild the timeline at another tile size, keeping what is on screen.
    pub fn rescaled(&self, width: f32, scroll: f64, scale: f32) -> (Self, f64) {
        self.rescaled_with(self.items.clone(), width, scroll, scale)
    }

    fn rescaled_with(
        &self,
        items: Vec<TimelineItem>,
        width: f32,
        scroll: f64,
        scale: f32,
    ) -> (Self, f64) {
        let covered = f64::from(DAY_HEAD);
        let is_at_top = self
            .rows
            .first()
            .is_none_or(|row| row.top >= scroll + covered);
        let anchor = self.rows_between(scroll + covered, f64::MAX).first();
        let (Some(anchor), false) = (anchor, is_at_top) else {
            return (Self::with_scale(items, width, None, scale), scroll);
        };
        let positions: HashMap<u64, usize> = items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.id, index))
            .collect();
        let kept = self.items[anchor.items.start..].iter().find_map(|old| {
            let index = *positions.get(&old.id)?;
            (items[index].taken_at == old.taken_at).then_some(index)
        });
        let Some(index) = kept else {
            return (Self::with_scale(items, width, None, scale), f64::MAX);
        };
        let row_start = (width == self.width).then_some(index);
        let timeline = Self::with_scale(items, width, row_start, scale);
        let hidden = scroll + covered - anchor.top;
        let row = &timeline.rows[timeline.row_index(index)];
        let ratio = if hidden > 0.0 {
            row.height / anchor.height
        } else {
            1.0
        };
        let scroll = row.top + hidden * f64::from(ratio) - covered;
        (timeline, scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = SECONDS_PER_DAY;
    const WIDTHS: [f32; 4] = [320.0, 786.0, 1266.0, 2546.0];

    fn item(id: u64, taken_at: i64, size: (u32, u32)) -> TimelineItem {
        TimelineItem {
            id,
            taken_at,
            mtime_ns: 1,
            size_bytes: 1,
            width: size.0,
            height: size.1,
            is_video: false,
            duration_ms: None,
        }
    }

    fn library(count: u64) -> Vec<TimelineItem> {
        let sizes = [
            (4000, 3000),
            (3000, 4000),
            (1920, 1080),
            (0, 0),
            (9000, 900),
            (400, 4000),
        ];
        let mut seed = 7_u64;
        let mut taken_at = 20_000 * DAY;
        (0..count)
            .map(|id| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let random = seed >> 33;
                taken_at -= match random % 9 {
                    0 => 40 * DAY,
                    1 | 2 => DAY,
                    _ => 60,
                };
                item(id, taken_at, sizes[(random / 9) as usize % sizes.len()])
            })
            .collect()
    }

    fn top_of(timeline: &Timeline, id: u64) -> f64 {
        let index = timeline.position(id).unwrap();
        timeline.row_of(index).unwrap().top
    }

    #[test]
    fn every_photo_is_in_one_row_of_its_day_and_nothing_overlaps() {
        for width in WIDTHS {
            let timeline = Timeline::new(library(3_000), width, None);
            let mut next = 0;
            let mut bottom = 0.0;
            for day in &timeline.days {
                assert_eq!(day.items.start, next);
                assert!(day.top >= bottom);
                bottom = day.head_top() + f64::from(DAY_HEAD);
                let rows = timeline
                    .rows
                    .iter()
                    .filter(|row| day.items.contains(&row.items.start));
                for row in rows {
                    assert_eq!(row.items.start, next);
                    assert!(row.items.end <= day.items.end);
                    assert!(row.top >= bottom);
                    let last = timeline.tiles(row).last().unwrap();
                    assert!(last.x + last.width <= width + 0.1, "{width}: {last:?}");
                    next = row.items.end;
                    bottom = row.bottom();
                }
                assert_eq!(day.items.end, next);
            }
            assert_eq!(next, 3_000);
            assert!(timeline.height >= bottom);
        }
    }

    #[test]
    fn finds_the_photo_under_every_tile() {
        let timeline = Timeline::new(library(500), 1266.0, None);
        for row in &timeline.rows {
            for tile in timeline.tiles(row) {
                let x = tile.x + tile.width / 2.0;
                let y = tile.top + f64::from(tile.height) / 2.0;
                assert_eq!(timeline.tile_at(x, y), Some(tile));
            }
            assert_eq!(timeline.tile_at(5.0, row.top - 1.0), None);
        }
    }

    #[test]
    fn what_is_on_screen_is_what_a_full_search_finds() {
        let timeline = Timeline::new(library(2_000), 786.0, None);
        let mut from = 0.0;
        while from < timeline.height {
            let to = from + 700.0;
            let rows: Vec<Row> = timeline
                .rows
                .iter()
                .filter(|row| row.bottom() > from && row.top < to)
                .cloned()
                .collect();
            assert_eq!(timeline.rows_between(from, to), rows);
            from += 333.0;
        }
        assert!(
            timeline
                .rows_between(timeline.height, timeline.height + 1.0)
                .is_empty()
        );
    }

    #[test]
    fn an_empty_library_has_no_height() {
        let timeline = Timeline::new(Vec::new(), 800.0, None);
        assert_eq!((timeline.height, timeline.rows.len()), (0.0, 0));
        assert_eq!(timeline.tile_at(1.0, 1.0), None);
        assert_eq!(timeline.beside(0, 1), None);
    }

    #[test]
    fn new_photos_above_do_not_move_what_is_on_screen() {
        let items = library(1_000);
        let old = Timeline::new(items.clone(), 1266.0, None);
        for looked_at in [40, 333, 900] {
            let row = old.row_of(looked_at).unwrap().clone();
            let scroll = row.top - f64::from(DAY_HEAD) + 11.0;
            let shown = old.items[row.items.start].id;
            let mut more: Vec<_> = (0..37)
                .map(|n| item(10_000 + n, items[0].taken_at + 37 - n as i64, (3000, 2000)))
                .collect();
            more.extend(&items);
            let (new, moved) = old.replaced(more, 1266.0, scroll);
            let before = row.top - scroll;
            assert!((top_of(&new, shown) - moved - before).abs() < 0.01);
        }
    }

    #[test]
    fn stays_near_when_the_photo_on_screen_is_deleted() {
        let items = library(1_000);
        let old = Timeline::new(items.clone(), 1266.0, None);
        let row = old.row_of(500).unwrap().clone();
        let scroll = row.top - f64::from(DAY_HEAD);
        let left: Vec<_> = items
            .into_iter()
            .enumerate()
            .filter(|(index, _)| !row.items.contains(index))
            .map(|(_, item)| item)
            .collect();
        let next = old.items[row.items.end].id;
        let (new, moved) = old.replaced(left, 1266.0, scroll);
        assert!((top_of(&new, next) - moved - f64::from(DAY_HEAD)).abs() < 0.01);
    }

    #[test]
    fn a_new_width_keeps_the_photo_at_the_top() {
        let items = library(1_000);
        let old = Timeline::new(items.clone(), 1266.0, None);
        let row = old.row_of(700).unwrap().clone();
        let (new, moved) = old.replaced(items, 786.0, row.top - f64::from(DAY_HEAD));
        let shown = new
            .rows_between(moved + f64::from(DAY_HEAD), f64::MAX)
            .first()
            .unwrap();
        assert!(shown.items.contains(&row.items.start));
    }

    #[test]
    fn at_the_top_new_photos_appear() {
        let items = library(100);
        let old = Timeline::new(items.clone(), 1266.0, None);
        let mut more = vec![item(9_999, items[0].taken_at + DAY, (4000, 3000))];
        more.extend(items);
        assert_eq!(old.replaced(more, 1266.0, 0.0).1, 0.0);
    }

    #[test]
    fn rows_are_the_same_in_every_app() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/same_everywhere.json")).unwrap();
        let taken_at = 1_749_771_000;
        for case in cases["rows"].as_array().unwrap() {
            let photos = case["photos"].as_u64().unwrap();
            let size = (
                case["size"][0].as_u64().unwrap() as u32,
                case["size"][1].as_u64().unwrap() as u32,
            );
            let width = case["width"].as_f64().unwrap() as f32;
            let mut items = Vec::new();
            for id in 0..photos {
                items.push(item(id, taken_at, size));
            }
            let timeline = Timeline::new(items, width, None);
            let expected = case["rows"].as_array().unwrap();
            assert_eq!(timeline.rows.len(), expected.len());
            for (row, wanted) in timeline.rows.iter().zip(expected) {
                let height = wanted[1].as_f64().unwrap();
                assert_eq!(row.items.len(), wanted[0].as_u64().unwrap() as usize);
                assert!(
                    (f64::from(row.height) - height).abs() < 0.02,
                    "{row:?} {height}"
                );
            }
        }
    }

    #[test]
    fn year_anchors_are_one_per_year_and_go_down_the_page() {
        let items = vec![
            // Two days of 2025, one day each of 2024 and 2023, one undated photo.
            item(1, 1_749_771_000, (4000, 3000)),
            item(2, 1_749_771_000 - DAY, (3000, 4000)),
            item(3, 1_704_067_200, (1920, 1080)),
            item(4, 1_672_531_200, (1920, 1080)),
            item(5, 0, (4000, 3000)),
        ];
        let timeline = Timeline::new(items, 1266.0, None);
        let anchors = timeline.year_anchors();

        let years: Vec<i64> = anchors.iter().map(|(year, _)| *year).collect();
        assert_eq!(years, [2025, 2024, 2023], "{anchors:?}");
        for pair in anchors.windows(2) {
            assert!(pair[0].1 < pair[1].1, "{anchors:?}");
        }
        for (year, top) in &anchors {
            let day = timeline
                .days
                .iter()
                .find(|day| day.top == *top)
                .expect("an anchor sits on the top of a day");
            let taken_at = timeline.items[day.items.start].taken_at;
            assert_eq!(super::super::format::year_of(taken_at), Some(*year));
        }
        assert_eq!(timeline.days.len(), 5, "four dated days and one undated");
        assert_eq!(anchors.len(), 3, "the undated photo gets no anchor");
    }

    #[test]
    fn photos_from_before_1970_keep_their_days() {
        let items = [1, 0, -1, -DAY, -DAY - 1, -400 * DAY]
            .into_iter()
            .zip(1..)
            .map(|(taken_at, id)| item(id, taken_at, (4000, 3000)))
            .collect();
        let timeline = Timeline::new(items, 1266.0, None);
        let days: Vec<_> = timeline.days.iter().map(|day| day.items.clone()).collect();
        assert_eq!(days, [0..1, 1..2, 2..4, 4..5, 5..6]);
    }

    #[test]
    fn arrow_keys_move_between_rows() {
        let timeline = Timeline::new(library(300), 1266.0, None);
        for row in timeline.rows.windows(2) {
            let below = timeline.beside(row[0].items.start, 1).unwrap();
            assert!(row[1].items.contains(&below));
            let above = timeline.beside(row[1].items.start, -1).unwrap();
            assert!(row[0].items.contains(&above));
        }
        assert_eq!(timeline.beside(0, -1), None);
        assert_eq!(timeline.beside(299, 1), None);
    }
}
