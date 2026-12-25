//! The cards of a page: packed into as many columns as there is room for, and on a full screen
//! fitted to it, so that the page never scrolls.

use egui::{pos2, vec2, Align, Layout, Pos2, Rect, Sense, Shape, Ui, UiBuilder};

use crate::theme::*;
use crate::widgets::card_background;
use crate::zoom;

/// Packs cards into `n` columns (shortest column first) so the same tab
/// re-arranges itself when the window is resized. Every card gets an explicit
/// rectangle: the frame is painted at exactly that rectangle and the content is
/// clipped to it, so cards can never overlap or run into a neighbouring column.
///
/// With `fit` (full-screen / maximised), the heights measured in the frame before
/// are fitted so that every column fills the available height: the page never
/// scrolls, and where a column is too full its tallest cards scroll instead.
pub struct Flow<'a> {
    parent: &'a mut Ui,
    left: f32,
    top: f32,
    right: f32,
    col_w: f32,
    gap: f32,
    fit: Option<f32>,
    id: egui::Id,
    /// What the cards are known by: the same for every column count.
    cards: egui::Id,
    /// A double click opens a card as a sheet (not in the settings).
    zoomable: bool,
    prev: Vec<Size>,
    n_eff: usize,
    slots: Vec<(usize, Rect)>,
    /// Page-scroll fallback in the fitted layout: (offset, visible height).
    scroll: Option<(f32, f32)>,
    bottoms: Vec<f32>,
    measured: Vec<Size>,
    cols: Vec<usize>,
    index: usize,
    /// The next card may be as low as this, see `yielding`.
    least: Option<f32>,
    /// How many rows of each card can take more height, in the frame before and in this one.
    airy: [Vec<usize>; 2],
    /// Where the page may be drawn, while this flow scrolls and keeps to its own part of it.
    whole: Option<Rect>,
}

/// Number of card columns that fit in `width` points.
pub fn flow_columns(width: f32) -> usize {
    ((width + 8.0) / 460.0).floor().clamp(1.0, 4.0) as usize
}

/// The height that is left in a card with a height of its own: in the fitted layout, in a panel and
/// in a sheet. None where a card is as high as what is in it.
pub fn room_left(ui: &Ui) -> Option<f32> {
    Some(ui.available_height()).filter(|room| *room < 1.0e5)
}

/// Height for a chart that should use the rest of its card in the fitted
/// (full-screen) layout: `natural` elsewhere, at most `max`.
pub fn fill_height(ui: &Ui, natural: f32, max: f32) -> f32 {
    let Some(room) = room_left(ui) else { return natural };
    flow_flex(ui, ui.min_rect().height() + natural);
    room.min(max).max(40.0)
}

/// Between the edge of a card and what is in it.
pub(crate) const FLOW_MARGIN: egui::Vec2 = vec2(12.0, 8.0);

/// Called from inside a flow card whose content can use any height (history
/// fillers, long lists, charts): `min_height` is the content it needs at least.
/// In the fitted layout such a card takes the spare height of its column instead
/// of competing with the fixed cards next to it.
pub fn flow_flex(ui: &Ui, min_height: f32) {
    ui.ctx().data_mut(|d| {
        let id = egui::Id::new("flow_flex_hint");
        let current: f32 = d.get_temp(id).unwrap_or(0.0);
        d.insert_temp(id, current.max(min_height));
    });
}

/// The height that a card has beyond what is in it, for its rows to take.
#[derive(Clone, Copy, Default)]
struct Air {
    /// For every row that can use it.
    each: f32,
    /// How many can, and what they have taken together.
    rows: usize,
    taken: f32,
}

const AIR: &str = "flow_air";

/// More height for a row of a card (a bar, a large number), at most this much. A card that is
/// higher than what is in it is filled to its end that way. 0 anywhere else.
pub fn air(ui: &Ui, most: f32) -> f32 {
    let each = air_for(ui, 1, most);
    air_taken(ui, each);
    each
}

/// `air` for each of several rows that are drawn in one go; `air_taken` tells what became of it.
pub fn air_for(ui: &Ui, rows: usize, most: f32) -> f32 {
    ui.data_mut(|d| {
        let id = egui::Id::new(AIR);
        let Some(mut air) = d.get_temp::<Air>(id) else { return 0.0 };
        air.rows += rows;
        d.insert_temp(id, air);
        air.each.min(most)
    })
}

/// By how much the card has become higher with what `air_for` gave.
pub fn air_taken(ui: &Ui, height: f32) {
    if height > 0.0 {
        ui.data_mut(|d| {
            let id = egui::Id::new(AIR);
            if let Some(mut air) = d.get_temp::<Air>(id) {
                air.taken += height;
                d.insert_temp(id, air);
            }
        });
    }
}

/// Which column a card is pinned to: `Some(true)` = the rightmost, `Some(false)` = the leftmost.
type Pin = Option<bool>;

/// What the layout knows about a card from the frame before.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Size {
    /// With less than this height something of it is cut.
    least: f32,
    /// The height at which nothing of it has to scroll; infinite when it can use any.
    full: f32,
    pin: Pin,
}

impl Size {
    fn elastic(&self) -> bool {
        self.full.is_infinite()
    }

    /// What it would like to have beyond the least.
    fn wish(&self) -> f32 {
        if self.elastic() { 0.0 } else { self.full - self.least }
    }

    /// The height of what is in it, as far as that is known.
    fn content(&self) -> f32 {
        if self.elastic() { self.least } else { self.full }
    }
}

/// Where a column cuts its tallest cards so that all of them find room: the smaller ones stay
/// whole, and as few as possible scroll. Infinite when nothing has to be cut.
fn cut_height(heights: &[f32], space: f32) -> f32 {
    let mut sorted = heights.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mut rest = space;
    for (i, height) in sorted.iter().enumerate() {
        let share = rest / (sorted.len() - i) as f32;
        if *height > share + 0.5 {
            return share;
        }
        rest -= height;
    }
    f32::INFINITY
}

/// What a column of cards loses, in points.
#[derive(Clone, Copy, Default)]
struct Loss {
    /// What is cut away, with something for every card that is cut.
    cut: f32,
    /// What those are missing that may scroll.
    missing: f32,
    /// What no card can use.
    unused: f32,
}

impl Loss {
    fn of(cards: &[usize], sizes: &[Size], gap: f32, avail: f32) -> Self {
        const PER_CARD: f32 = 30.0;
        if cards.is_empty() {
            return Self::default();
        }
        let space = avail - gap * (cards.len() as f32 - 1.0);
        let least: Vec<f32> = cards.iter().map(|&i| sizes[i].least).collect();
        let limit = cut_height(&least, space);
        let cut = least.iter().filter(|h| **h > limit).map(|h| h - limit + PER_CARD).sum();
        let wishes: f32 = cards.iter().map(|&i| sizes[i].wish()).sum();
        let rest = (space - least.iter().sum::<f32>()).max(0.0) - wishes;
        let unused = if cards.iter().any(|&i| sizes[i].elastic()) { 0.0 } else { rest.max(0.0) };
        Self { cut, missing: (-rest).max(0.0), unused }
    }

    /// A cut is worst, blank space the least.
    fn sum(self) -> f32 {
        self.cut + 0.25 * self.missing + 0.2 * self.unused
    }
}

/// What all columns cut away; 0 when every card has the room it needs.
fn cut_away(columns: &[Vec<usize>], sizes: &[Size], gap: f32, avail: f32) -> f32 {
    columns.iter().map(|cards| Loss::of(cards, sizes, gap, avail).cut).sum()
}

/// The columns the cards go to: pinned ones to their side, every other to the shortest so far, and
/// from there to where the least is lost (`thorough`: the best of all ways where they are not many).
fn arrange(sizes: &[Size], n: usize, gap: f32, avail: f32, thorough: bool) -> Vec<Vec<usize>> {
    let n = n.max(1);
    let mut columns: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut filled = vec![0.0f32; n];
    let put = |columns: &mut Vec<Vec<usize>>, filled: &mut Vec<f32>, c: usize, i: usize| {
        filled[c] += sizes[i].least + if columns[c].is_empty() { 0.0 } else { gap };
        columns[c].push(i);
    };
    // pinned cards first: they own their column when they can fill it (a status panel kept to one side)
    let mut reserved = vec![false; n];
    for (i, size) in sizes.iter().enumerate() {
        if let Some(right) = size.pin {
            let c = if right { n - 1 } else { 0 };
            put(&mut columns, &mut filled, c, i);
            reserved[c] |= n > 1 && size.elastic();
        }
    }
    for i in (0..sizes.len()).filter(|i| sizes[*i].pin.is_none()) {
        let c = (0..n)
            .filter(|c| !reserved[*c] || reserved.iter().all(|r| *r))
            .min_by(|a, b| filled[*a].total_cmp(&filled[*b]))
            .unwrap_or(0);
        put(&mut columns, &mut filled, c, i);
    }
    if sizes.iter().all(|size| size.pin.is_none()) {
        improve(&mut columns, sizes, gap, avail, thorough);
    }
    columns
}

/// How many ways there are to give this many cards to `n` columns without leaving one empty, when
/// the order of the columns does not count.
fn ways(cards: usize, n: usize) -> usize {
    let mut counts = vec![0usize; n + 1];
    counts[0] = 1;
    for _ in 0..cards {
        for c in (1..=n).rev() {
            counts[c] = counts[c].saturating_mul(c).saturating_add(counts[c - 1]);
        }
        counts[0] = 0;
    }
    counts[n]
}

/// Shows every way to give the cards from `card` on to the columns. They stay in the order of
/// reading: a column begins only when the one before it has a card.
fn every_way(card: usize, count: usize, columns: &mut Vec<Vec<usize>>, each: &mut dyn FnMut(&[Vec<usize>])) {
    let empty = columns.iter().filter(|cards| cards.is_empty()).count();
    if count - card < empty {
        return;
    }
    if card == count {
        return each(columns);
    }
    for c in 0..(columns.len() - empty + 1).min(columns.len()) {
        columns[c].push(card);
        every_way(card + 1, count, columns, each);
        columns[c].pop();
    }
}

/// Gives cards other columns so that less of them is cut and less of the page stays empty. The very
/// first card stays where the reading begins, and no column is emptied.
fn improve(columns: &mut Vec<Vec<usize>>, sizes: &[Size], gap: f32, avail: f32, thorough: bool) {
    // it has to be worth the change
    const LEAST: f32 = 12.0;
    // so many ways are tried one by one within a millisecond or two
    const ALL_WAYS: usize = 2_000;
    let bad = |columns: &[Vec<usize>]| -> f32 { columns.iter().map(|cards| Loss::of(cards, sizes, gap, avail).sum()).sum() };
    let mut now = bad(columns);
    if now >= LEAST && thorough && ways(sizes.len(), columns.len()) <= ALL_WAYS {
        let mut home = vec![0; sizes.len()];
        for (c, cards) in columns.iter().enumerate() {
            cards.iter().for_each(|card| home[*card] = c);
        }
        let mut best: (f32, Option<Vec<Vec<usize>>>) = (now - LEAST, None);
        every_way(0, sizes.len(), &mut vec![Vec::new(); columns.len()], &mut |next| {
            // of two that are as good, the one that moves fewer cards
            let moved = next.iter().enumerate().map(|(c, cards)| cards.iter().filter(|card| home[**card] != c).count()).sum::<usize>();
            let of_next = bad(next) + moved as f32;
            if of_next < best.0 {
                best = (of_next, Some(next.to_vec()));
            }
        });
        if let Some(next) = best.1 {
            *columns = next;
        }
        return;
    }
    // too many ways: one card moves, or two change places, as long as that helps
    for _ in 0..sizes.len() * 2 {
        if now < LEAST {
            break;
        }
        let mut best: Option<(f32, Vec<Vec<usize>>)> = None;
        let mut consider = |mut next: Vec<Vec<usize>>| {
            next.iter_mut().for_each(|cards| cards.sort_unstable());
            let of_next = bad(&next);
            if of_next < best.as_ref().map_or(now - LEAST, |(least, _)| *least) {
                best = Some((of_next, next));
            }
        };
        for from in 0..columns.len() {
            for at in 0..columns[from].len() {
                let card = columns[from][at];
                if card == 0 {
                    continue;
                }
                for to in (0..columns.len()).filter(|to| *to != from) {
                    if columns[from].len() > 1 {
                        let mut next = columns.clone();
                        next[from].remove(at);
                        next[to].push(card);
                        consider(next);
                    }
                    if to > from {
                        for other in (0..columns[to].len()).filter(|other| columns[to][*other] != 0) {
                            let mut next = columns.clone();
                            next[from][at] = columns[to][other];
                            next[to][other] = card;
                            consider(next);
                        }
                    }
                }
            }
        }
        let Some((of_next, next)) = best else { break };
        now = of_next;
        *columns = next;
    }
    // read from left to right
    columns.sort_by_key(|cards| cards.first().copied());
}

/// The heights of the cards of one column. One that is too full cuts its tallest cards; one with
/// room to spare gives it to those that would scroll otherwise, then to those that can use any
/// height, and where there are none of these all grow a little.
fn heights_of(cards: &[Size], space: f32) -> Vec<f32> {
    /// A card that scrolls keeps at least this height.
    const LEAST: f32 = 96.0;
    /// No card without a use for it grows beyond this many times its height.
    const MOST: f32 = 2.4;
    let mut heights: Vec<f32> = cards.iter().map(|card| card.least).collect();
    let mut extra = space - heights.iter().sum::<f32>();
    if extra < -0.5 {
        let limit = cut_height(&heights, space).max(LEAST);
        heights.iter_mut().for_each(|height| *height = height.min(limit));
        return heights;
    }
    let wishes: f32 = cards.iter().map(Size::wish).sum();
    if wishes > 0.5 {
        let share = (extra / wishes).clamp(0.0, 1.0);
        heights.iter_mut().zip(cards).for_each(|(height, card)| *height += card.wish() * share);
        extra -= wishes * share;
    }
    if extra <= 0.5 {
        return heights;
    }
    let elastic = cards.iter().filter(|card| card.elastic()).count();
    if elastic > 0 {
        let share = extra / elastic as f32;
        heights.iter_mut().zip(cards).filter(|(_, card)| card.elastic()).for_each(|(height, _)| *height += share);
        return heights;
    }
    // the taller ones take most of it (weight h²)
    let natural = heights.clone();
    let weights: f32 = natural.iter().map(|h| h * h).sum::<f32>().max(1.0);
    for (height, own) in heights.iter_mut().zip(&natural) {
        *height = (own + extra * own * own / weights).min(own * MOST);
    }
    // what is left over goes to those that still have room, by how much
    let rest = extra - heights.iter().zip(&natural).map(|(height, own)| height - own).sum::<f32>();
    let room: f32 = heights.iter().zip(&natural).map(|(height, own)| own * MOST - height).sum();
    if rest > 1.0 && room > 0.0 {
        for (height, own) in heights.iter_mut().zip(&natural) {
            *height += rest.min(room) * (own * MOST - *height) / room;
        }
    }
    heights
}

/// Whether so little is left of several cards that a page is read better by scrolling all of it.
/// Happens on small screens only.
fn crammed(slots: &[(usize, Rect)], sizes: &[Size]) -> bool {
    let low = |(slot, size): &(&(usize, Rect), &Size)| slot.1.height() < 200.0 && slot.1.height() < 0.5 * size.least;
    slots.iter().zip(sizes).filter(low).count() >= 2
}

/// Column and rectangle of every card.
fn place(columns: &[Vec<usize>], sizes: &[Size], corner: Pos2, col_w: f32, gap: f32, avail: f32) -> Vec<(usize, Rect)> {
    let mut slots = vec![(0usize, Rect::NOTHING); sizes.len()];
    for (c, cards) in columns.iter().enumerate().filter(|(_, cards)| !cards.is_empty()) {
        let own: Vec<Size> = cards.iter().map(|&i| sizes[i]).collect();
        let x = corner.x + c as f32 * (col_w + gap);
        let mut y = corner.y;
        for (height, &i) in heights_of(&own, avail - gap * (cards.len() as f32 - 1.0)).iter().zip(cards) {
            slots[i] = (c, Rect::from_min_size(pos2(x, y), vec2(col_w, height.round())));
            y += height.round() + gap;
        }
    }
    slots
}

/// What a flow in the fitted layout remembers from frame to frame besides the heights of its cards.
#[derive(Clone, Copy, Default)]
struct Fitted {
    /// Number of cards, and the width and height of the place they are arranged for.
    shape: (usize, i32, i32),
    /// Fewer columns than these have run over with this shape.
    floor: usize,
    /// The frame in which it was drawn last; when and in which frame it came on screen like this.
    drawn: u64,
    first: u64,
    since: f64,
    /// Heights and column count that were thought about last.
    thought: u64,
    /// Heights and columns for which a better arrangement was looked for last.
    arranged: u64,
    /// The screen is too small for these cards: the page scrolls until all of them fit.
    scrolls: bool,
}

impl Fitted {
    /// The first moments of a page or of a window size: only then cards may change their column.
    fn settling(&self, now: f64) -> bool {
        self.drawn < self.first + 10 || now - self.since < 0.7
    }
}

/// A flow of cards that fills a part of the page, for pages on a large screen whose parts are not
/// all one column wide.
pub fn flow_in(ui: &mut Ui, name: &str, place: Rect, columns: usize, cards: impl FnOnce(&mut Flow)) {
    let mut part = ui.new_child(UiBuilder::new().id_salt(("part", name)).max_rect(place).layout(Layout::top_down(Align::Min)));
    cards(&mut Flow::with_fit(&mut part, columns, Some(place.height()), 0));
}

impl<'a> Flow<'a> {
    pub fn new(parent: &'a mut Ui, n: usize) -> Self {
        Self::with_fit(parent, n, None, 0)
    }

    /// `fit` = the height the cards must fill (full-screen tabs); `salt` keeps the
    /// measurements of several flows drawn in the same place apart.
    pub fn with_fit(parent: &'a mut Ui, n: usize, fit: Option<f32>, salt: usize) -> Self {
        let rect = parent.available_rect_before_wrap();
        let gap = 12.0;
        let cards = parent.id().with("flow_card").with(salt);
        let id = parent.id().with("flow_heights").with(salt).with(n);
        let (prev, prev_n): (Vec<Size>, usize) = parent.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
        let prev_cols: Vec<usize> = parent.ctx().data(|d| d.get_temp(id.with("cols"))).unwrap_or_default();
        let airy: Vec<usize> = parent.ctx().data(|d| d.get_temp(id.with("airy"))).unwrap_or_default();
        let pinned = prev.iter().any(|size| size.pin.is_some());
        let n = n.max(1);
        // full screen: the fewest columns that hold the cards at their natural height (a few short
        // cards get wide columns instead of a mostly empty screen; four tall cards go two per
        // column instead of one stretched card per column), with hysteresis so the count is stable
        // while text re-wraps
        let mut fitted: Fitted = parent.ctx().data(|d| d.get_temp(id.with("fitted"))).unwrap_or_default();
        let n_eff = match fit {
            Some(avail) if !prev.is_empty() => {
                let (frame, now) = (parent.ctx().cumulative_pass_nr(), parent.input(|i| i.time));
                let shape = (prev.len(), (rect.width() / 40.0).round() as i32, (avail / 40.0).round() as i32);
                if fitted.shape != shape || fitted.drawn + 1 < frame {
                    if fitted.shape != shape {
                        fitted.floor = 1;
                    }
                    (fitted.shape, fitted.first, fitted.since) = (shape, frame, now);
                }
                fitted.drawn = frame;
                let max_n = n.min(prev.len()).max(1);
                let k = prev_n.clamp(1, max_n);
                let rounded: Vec<[i32; 2]> = prev.iter().map(|size| [size.least, size.full].map(|h| (h / 2.0).round() as i32)).collect();
                let thought = egui::util::hash((rounded, k, max_n, shape));
                if fitted.thought == thought {
                    k
                } else {
                    fitted.thought = thought;
                    // a pinned card means "keep it on one side": never a single column then, and
                    // no line of text is read well across a whole large screen
                    let wide = rect.width() > 1100.0 && prev.len() > 2;
                    let least = if (pinned || wide) && max_n >= 2 { 2 } else { 1 };
                    let floor = fitted.floor.clamp(least, max_n);
                    let col_width = |cols: usize| (rect.width() - gap * (cols as f32 - 1.0)) / cols as f32;
                    // heights were measured at the current column width; text re-wraps when the
                    // width changes, gauges and bars do not: scale by the square root in between
                    let lost = |cols: usize, avail: f32| {
                        let scale = (col_width(k) / col_width(cols)).sqrt().clamp(0.85, 1.45);
                        let scaled: Vec<Size> = prev.iter().map(|size| Size { least: size.least * scale, full: size.full * scale, ..*size }).collect();
                        cut_away(&arrange(&scaled, cols, gap, avail, false), &scaled, gap, avail)
                    };
                    // one wide column is the biggest visual change, so it needs a clear margin
                    let ideal = (floor..=max_n).find(|cols| lost(*cols, avail * if *cols == 1 { 0.85 } else { 0.95 }) == 0.0).unwrap_or(max_n);
                    if k < max_n && lost(k, avail * 1.02) > 0.0 {
                        // overflow (a scrollbar would appear): one column more, and never fewer again
                        fitted.floor = k + 1;
                        ((k + 1)..=max_n).find(|cols| lost(*cols, avail) == 0.0).unwrap_or(max_n)
                    } else {
                        ideal.min(k)
                    }
                }
            }
            _ => n,
        };
        let col_w = ((rect.width() - gap * (n_eff as f32 - 1.0)) / n_eff as f32).max(60.0).floor();
        let heights: Vec<[i32; 2]> = prev.iter().map(|size| [size.least, size.full].map(|h| h.round() as i32)).collect();
        let arranged = egui::util::hash((heights, &prev_cols, n_eff, fit.map(|avail| avail.round() as i32)));
        if let Some(avail) = fit.filter(|_| fitted.scrolls && fitted.arranged != arranged) {
            fitted.arranged = arranged;
            fitted.scrolls = cut_away(&arrange(&prev, n_eff, gap, avail, false), &prev, gap, avail) > 0.0;
        }
        let mut slots = match fit {
            Some(avail) if !prev.is_empty() && !fitted.scrolls => {
                // cards keep their columns from frame to frame, so none of them hops when a neighbour's
                // text re-wraps; pinned ones decide the columns themselves
                let kept = n_eff == prev_n && prev_cols.len() == prev.len() && prev_cols.iter().all(|c| *c < n_eff) && !pinned;
                let columns = if kept {
                    let mut columns = vec![Vec::new(); n_eff];
                    prev_cols.iter().enumerate().for_each(|(i, c)| columns[*c].push(i));
                    if fitted.settling(parent.input(|i| i.time)) && fitted.arranged != arranged {
                        fitted.arranged = arranged;
                        improve(&mut columns, &prev, gap, avail, true);
                    }
                    columns
                } else {
                    arrange(&prev, n_eff, gap, avail, true)
                };
                crate::layoutlog::columns(id, &columns, parent.input(|i| i.time));
                let slots = place(&columns, &prev, rect.min, col_w, gap, avail);
                // told by heights measured in as many columns as there can be
                fitted.scrolls = n_eff == prev_n && n_eff == n.min(prev.len()) && crammed(&slots, &prev);
                slots
            }
            _ => Vec::new(),
        };
        if fit.is_some() {
            parent.ctx().data_mut(|d| d.insert_temp(id.with("fitted"), fitted));
        }
        // more cards than the screen can hold even at their minimum height (the 24 h
        // history with every metric), or a small screen: this flow scrolls as a page instead
        let mut scroll = None;
        if let Some(avail) = fit {
            if fitted.scrolls || slots.iter().any(|(_, r)| r.bottom() > rect.top() + avail + 1.0) {
                slots.clear();
                let scroll_id = id.with("scroll");
                let content_h: f32 = parent.ctx().data(|d| d.get_temp(scroll_id)).unwrap_or(0.0);
                let offset: f32 = parent.ctx().data(|d| d.get_temp(scroll_id.with("offset"))).unwrap_or(0.0);
                scroll = Some((offset.clamp(0.0, (content_h - avail).max(0.0)), avail));
            }
        }
        // what scrolls stays below the head of the page
        let whole = scroll.map(|(_, avail)| {
            let whole = parent.clip_rect();
            let own = Rect::from_min_max(pos2(whole.left(), rect.top() - 1.0), pos2(whole.right(), rect.top() + avail));
            parent.set_clip_rect(whole.intersect(own));
            whole
        });
        let mut bottoms = vec![rect.top(); n_eff];
        for (c, r) in &slots {
            bottoms[*c] = bottoms[*c].max(r.bottom() + gap);
        }
        Self {
            parent,
            left: rect.left(),
            top: rect.top(),
            right: rect.right(),
            col_w,
            gap,
            fit,
            id,
            cards,
            zoomable: true,
            prev,
            n_eff,
            slots,
            scroll,
            bottoms,
            measured: Vec::new(),
            cols: Vec::new(),
            index: 0,
            least: None,
            airy: [airy, Vec::new()],
            whole,
        }
    }

    /// The cards of this flow are not opened by a double click.
    pub fn plain(mut self) -> Self {
        self.zoomable = false;
        self
    }

    /// The next card gives way before any other: where room is short it goes down to this height
    /// and scrolls. For long lists of facts beside the things the page is about.
    pub fn yielding(&mut self, least: f32) -> &mut Self {
        self.least = Some(least);
        self
    }

    pub fn card<R>(&mut self, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
        zoom::by_reference(add_contents, |add| self.card_impl(None, None, add))
    }

    /// A card kept to one side of the flow: the rightmost column (`right`) or the leftmost.
    pub fn card_pinned<R>(&mut self, right: bool, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
        let pinned = self.measured.iter().filter(|size| size.pin.is_some()).count();
        zoom::by_reference(add_contents, |add| self.card_impl(Some(right), Some(egui::Id::new(("pinned", pinned))), add))
    }

    fn card_impl(&mut self, pin: Pin, key: Option<egui::Id>, add_contents: &mut dyn FnMut(&mut Ui)) {
        let i = self.index;
        self.index += 1;
        let least = self.least.take();
        let margin = FLOW_MARGIN;
        let (col, slot_top, slot_h) = match self.slots.get(i) {
            Some((c, r)) => (*c, r.top(), Some(r.height())),
            None => {
                let c = match pin {
                    Some(true) => self.bottoms.len() - 1,
                    Some(false) => 0,
                    None => (0..self.bottoms.len())
                        .min_by(|a, b| self.bottoms[*a].partial_cmp(&self.bottoms[*b]).unwrap())
                        .unwrap_or(0),
                };
                (c, self.bottoms[c], None)
            }
        };
        let x = self.left + col as f32 * (self.col_w + self.gap);
        let logical_top = slot_top;
        let slot_top = slot_top - self.scroll.map(|(o, _)| o).unwrap_or(0.0);
        let inner_bottom = match (slot_h, self.fit, self.scroll) {
            (Some(h), _, _) => slot_top + h - margin.y,
            (None, Some(avail), None) => (self.top + avail - margin.y).max(slot_top + margin.y + 40.0),
            _ => slot_top + 1.0e6,
        };
        let inner = Rect::from_min_max(pos2(x + margin.x, slot_top + margin.y), pos2(x + self.col_w - margin.x, inner_bottom));
        let card = self.cards.with(key.unwrap_or_else(|| egui::Id::new(i)));
        if self.zoomable && zoom::is_open(self.parent.ctx(), card) {
            // the content is in the sheet; its place in the page stays as it was
            let known = self.prev.get(i).copied().unwrap_or(Size { least: 120.0, full: 120.0, pin });
            let height = slot_h.unwrap_or(known.content());
            let outer = Rect::from_min_size(pos2(x, slot_top), vec2(self.col_w, height));
            let background = card_background(self.parent.painter(), outer);
            self.parent.painter().add(background);
            self.measured.push(known);
            self.cols.push(col);
            self.airy[1].push(self.airy[0].get(i).copied().unwrap_or(0));
            if slot_h.is_none() {
                self.bottoms[col] = logical_top + height + self.gap;
            }
            let ctx = self.parent.ctx().clone();
            zoom::show(&ctx, card, outer, add_contents);
            return;
        }
        let needs_scroll = matches!((slot_h, self.prev.get(i)), (Some(h), Some(size)) if size.content() > h + 1.0);
        let bg_idx = self.parent.painter().add(Shape::Noop);
        let mut child = self
            .parent
            .new_child(UiBuilder::new().id_salt(("flow_card", i)).max_rect(inner).layout(Layout::top_down(Align::Min)));
        let clip_bottom = match (slot_h, self.scroll) {
            (Some(_), _) => inner.bottom(),
            (None, Some((_, avail))) => self.top + avail,
            _ => f32::INFINITY,
        };
        child.set_clip_rect(self.parent.clip_rect().intersect(Rect::from_min_max(inner.min, pos2(inner.right(), clip_bottom))));
        child.set_min_width(inner.width());
        let returning = if self.zoomable { zoom::returning(self.parent.ctx(), card) } else { None };
        if let Some(opacity) = returning {
            child.set_opacity(opacity);
        }
        if self.zoomable {
            zoom::begin_card(self.parent);
        }
        // rows that can use it share the height which the card has to spare, in half points
        let spare = match (slot_h, self.prev.get(i)) {
            (Some(height), Some(size)) if !size.elastic() => (height - size.full).max(0.0),
            _ => 0.0,
        };
        let each = match self.airy[0].get(i) {
            Some(rows) if *rows > 0 => (spare / *rows as f32 * 2.0).floor() / 2.0,
            _ => 0.0,
        };
        self.parent.ctx().data_mut(|d| {
            d.remove_temp::<f32>(egui::Id::new("flow_flex_hint"));
            d.insert_temp(egui::Id::new(AIR), Air { each, ..Air::default() });
        });
        let (content_h, cut) = if needs_scroll {
            child.spacing_mut().scroll = egui::style::ScrollStyle::floating();
            let width = inner.width();
            let out = egui::ScrollArea::vertical()
                .id_salt(("flow_scroll", self.id, i))
                .auto_shrink([false, false])
                .max_height(inner.height())
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(&mut child, |ui| {
                    ui.set_min_width(width);
                    add_contents(ui);
                });
            let below = out.content_size.y - out.state.offset.y - out.inner_rect.height();
            (out.content_size.y, below > 4.0)
        } else {
            add_contents(&mut child);
            let content_h = child.min_rect().bottom() - inner.top();
            (content_h, slot_h.is_some() && content_h > inner.height() + 4.0)
        };
        if slot_h.is_some() {
            crate::layoutlog::card(content_h, inner.height());
        }
        let hint: Option<f32> = self.parent.ctx().data_mut(|d| d.remove_temp(egui::Id::new("flow_flex_hint")));
        let air: Air = self.parent.ctx().data_mut(|d| d.remove_temp(egui::Id::new(AIR))).unwrap_or_default();
        self.airy[1].push(air.rows);
        let with_edge = |height: f32| (height.max(12.0) + 2.0 * margin.y).round();
        let natural = with_edge(content_h - air.taken);
        let size = match (hint, least) {
            // content for any height: its minimum is what the layout plans with
            (Some(min_h), _) if self.fit.is_some() => Size { least: with_edge(min_h), full: f32::INFINITY, pin },
            (_, Some(least)) => Size { least: natural.min(least), full: natural, pin },
            _ => Size { least: natural, full: natural, pin },
        };
        let height = slot_h.unwrap_or(natural);
        let outer = Rect::from_min_size(pos2(x, slot_top), vec2(self.col_w, height));
        self.parent.painter().set(bg_idx, card_background(self.parent.painter(), outer));
        self.measured.push(size);
        self.cols.push(col);
        if slot_h.is_none() {
            self.bottoms[col] = logical_top + height + self.gap;
        }
        if self.zoomable {
            let on_screen = match self.scroll {
                Some((_, avail)) => Rect::from_min_max(pos2(self.left, self.top), pos2(self.right, self.top + avail)),
                None => Rect::EVERYTHING,
            };
            zoom::offer(self.parent, card, outer, on_screen, egui::layers::ShapeIdx(bg_idx.0 + 1), cut && returning.is_none());
        }
    }
}

impl Drop for Flow<'_> {
    fn drop(&mut self) {
        let content_bottom = self.bottoms.iter().copied().fold(self.top, f32::max) - self.gap;
        let bottom = match (self.fit, self.scroll) {
            (Some(avail), _) if !self.slots.is_empty() => self.top + avail,
            (Some(avail), Some(_)) => self.top + avail,
            _ => content_bottom,
        };
        let bottom = bottom.max(self.top);
        if let Some((offset, avail)) = self.scroll {
            // page-scroll fallback: remember the content height and draw a thin scrollbar
            let content_h = (content_bottom - self.top).max(1.0);
            let scroll_id = self.id.with("scroll");
            // what a list in one of the cards has not used of the wheel moves the page
            let area = Rect::from_min_max(pos2(self.left, self.top), pos2(self.right, self.top + avail));
            let wheel = if self.parent.rect_contains_pointer(area) { self.parent.ctx().input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
            let next = (offset - wheel).clamp(0.0, (content_h - avail).max(0.0));
            self.parent.ctx().data_mut(|d| {
                d.insert_temp(scroll_id, content_h);
                d.insert_temp(scroll_id.with("offset"), next);
            });
            if next != offset {
                self.parent.ctx().request_repaint();
            }
            if content_h > avail {
                let track = Rect::from_min_max(pos2(self.right - 6.0, self.top + 2.0), pos2(self.right - 2.0, self.top + avail - 2.0));
                let handle_h = (track.height() * avail / content_h).max(24.0);
                let handle_y = track.top() + (track.height() - handle_h) * (offset / (content_h - avail).max(1.0));
                let painter = self.parent.painter();
                painter.rect_filled(track, 2.0, faint(6));
                painter.rect_filled(Rect::from_min_size(pos2(track.left(), handle_y), vec2(track.width(), handle_h)), 2.0, faint(40));
            }
        }
        if let Some(whole) = self.whole {
            self.parent.set_clip_rect(whole);
        }
        self.parent
            .allocate_rect(Rect::from_min_max(pos2(self.left, self.top), pos2(self.right, bottom)), Sense::hover());
        // the stored column count must always be the one the cards were measured with
        let same = |a: f32, b: f32| a == b || (a - b).abs() <= 1.0;
        let changed = self.measured.len() != self.prev.len()
            || self.measured.iter().zip(&self.prev).any(|(a, b)| !same(a.least, b.least) || !same(a.full, b.full) || a.pin != b.pin)
            || self.parent.ctx().data(|d| d.get_temp::<(Vec<Size>, usize)>(self.id)).is_none_or(|(_, n)| n != self.n_eff);
        if changed {
            let measured = std::mem::take(&mut self.measured);
            let (id, n_eff) = (self.id, self.n_eff);
            self.parent.ctx().data_mut(|d| d.insert_temp(id, (measured, n_eff)));
        }
        // the columns are remembered every frame (they only matter while the card count is the same)
        if !self.cols.is_empty() {
            let cols = std::mem::take(&mut self.cols);
            let id = self.id.with("cols");
            self.parent.ctx().data_mut(|d| d.insert_temp(id, cols));
            let [before, airy] = std::mem::take(&mut self.airy);
            let other_rows = before != airy;
            if other_rows {
                let id = self.id.with("airy");
                self.parent.ctx().data_mut(|d| d.insert_temp(id, airy));
            }
            // another frame only while the measurements still move (first frames of a tab);
            // a settled layout must not keep the window redrawing
            if self.fit.is_some() && (changed || other_rows || self.slots.is_empty()) {
                self.parent.ctx().request_repaint();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAP: f32 = 12.0;

    fn fixed(height: f32) -> Size {
        Size { least: height, full: height, pin: None }
    }

    fn elastic(least: f32) -> Size {
        Size { full: f32::INFINITY, ..fixed(least) }
    }

    #[test]
    fn only_the_tallest_cards_are_cut() {
        assert_eq!(cut_height(&[100.0, 120.0], 300.0), f32::INFINITY);
        assert_eq!(cut_height(&[400.0, 100.0, 120.0], 500.0), 280.0);
        // two tall ones share what is missing
        assert_eq!(cut_height(&[400.0, 100.0, 500.0], 600.0), 250.0);
        assert_eq!(heights_of(&[fixed(100.0), fixed(200.0)], 250.0), [100.0, 150.0]);
    }

    #[test]
    fn a_card_moves_to_the_column_with_room() {
        // the page of the memory: shortest column first would cut two cards of the third one
        let sizes = [300.0, 230.0, 250.0, 350.0, 330.0, 100.0].map(fixed);
        let columns = arrange(&sizes, 3, GAP, 685.0, true);
        assert_eq!(cut_away(&columns, &sizes, GAP, 685.0), 0.0);
        assert_eq!(columns[0][0], 0, "reading begins with the first card");
        let mut all: Vec<usize> = columns.concat();
        all.sort_unstable();
        assert_eq!(all, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn cards_with_room_stay_where_they_are() {
        let sizes = [100.0, 120.0, 90.0, 60.0].map(fixed);
        let mut columns = vec![vec![0, 3], vec![1, 2]];
        for thorough in [false, true] {
            improve(&mut columns, &sizes, GAP, 400.0, thorough);
            assert_eq!(columns, [vec![0, 3], vec![1, 2]]);
        }
    }

    #[test]
    fn a_card_for_any_height_goes_where_most_is_empty() {
        // the page of the local network before its first run: a list half as high as the page beside
        // the graphs
        let sizes = [fixed(90.0), fixed(70.0), elastic(190.0), fixed(180.0), fixed(60.0)];
        for thorough in [false, true] {
            assert_eq!(arrange(&sizes, 2, GAP, 610.0, thorough), [vec![0, 1, 3, 4], vec![2]]);
        }
        // facts that may scroll fill a column as well
        let facts = Size { least: 150.0, ..fixed(410.0) };
        let sizes = [elastic(390.0), fixed(396.0), fixed(298.0), fixed(369.0), fixed(274.0), facts];
        let columns = arrange(&sizes, 4, GAP, 614.0, true);
        assert_eq!(cut_away(&columns, &sizes, GAP, 614.0), 0.0);
        let unused: f32 = columns.iter().map(|cards| Loss::of(cards, &sizes, GAP, 614.0).unused).sum();
        assert!(unused < 280.0, "{unused} points of {columns:?} stay empty");
        assert!(columns.is_sorted_by_key(|cards| cards[0]), "{columns:?} are read from left to right");
    }

    #[test]
    fn a_pinned_card_keeps_its_side() {
        let sizes = [fixed(500.0), Size { pin: Some(true), ..elastic(80.0) }, fixed(300.0)];
        assert_eq!(arrange(&sizes, 2, GAP, 600.0, true), [vec![0, 2], vec![1]]);
    }

    #[test]
    fn a_small_screen_scrolls_the_page() {
        // the page System in two columns of a small screen: four cards of which a third is left
        let sizes = [140.0, 100.0, 150.0, 130.0, 356.0, 290.0, 292.0, 262.0, 260.0].map(fixed);
        let slots = |n: usize, avail: f32| place(&arrange(&sizes, n, GAP, avail, true), &sizes, Pos2::ZERO, 400.0, GAP, avail);
        assert!(crammed(&slots(2, 560.0), &sizes));
        // a large one, where one list scrolls
        assert!(!crammed(&slots(4, 560.0), &sizes));
        let long = [fixed(300.0), fixed(1_400.0), fixed(200.0)];
        assert!(!crammed(&place(&[vec![0, 1], vec![2]], &long, Pos2::ZERO, 400.0, GAP, 460.0), &long));
    }

    #[test]
    fn a_better_way_behind_a_worse_one_is_found() {
        // the storage page before its first run: no single move helps, two of them do
        let sizes = [fixed(86.0), fixed(335.0), fixed(54.0), elastic(190.0)];
        assert_eq!(arrange(&sizes, 2, GAP, 565.0, true), [vec![0, 1, 2], vec![3]]);
        // seven cards in four columns, nine in three: as many as there are, each one once
        for (cards, n, all) in [(7, 4, 350), (9, 3, 3_025), (4, 4, 1), (3, 4, 0)] {
            assert_eq!(ways(cards, n), all);
            let mut seen = Vec::new();
            every_way(0, cards, &mut vec![Vec::new(); n], &mut |columns| seen.push(columns.to_vec()));
            assert!(seen.iter().all(|columns| columns.is_sorted_by_key(|cards| cards[0]) && columns.iter().all(|cards| cards.is_sorted())));
            seen.sort();
            seen.dedup();
            assert_eq!(seen.len(), all);
        }
    }

    #[test]
    fn a_column_is_filled_to_the_bottom() {
        // an elastic card takes everything that is left
        assert_eq!(heights_of(&[fixed(100.0), elastic(200.0)], 488.0), [100.0, 388.0]);
        // one that may scroll gives way first, and gets no more than it can use
        let facts = Size { least: 150.0, ..fixed(400.0) };
        assert_eq!(heights_of(&[fixed(300.0), facts], 500.0), [300.0, 200.0]);
        assert_eq!(heights_of(&[elastic(100.0), facts], 700.0), [300.0, 400.0]);
        // without either all of them grow, but not beyond measure
        let grown = heights_of(&[fixed(100.0), fixed(200.0)], 400.0);
        assert!((grown.iter().sum::<f32>() - 400.0).abs() < 0.5 && grown[1] > grown[0], "{grown:?}");
        assert!((heights_of(&[fixed(100.0)], 900.0)[0] - 240.0).abs() < 0.1);
    }

    #[test]
    fn cards_stand_below_each_other() {
        let sizes = [fixed(100.0), elastic(200.0), fixed(150.0)];
        let slots = place(&[vec![0, 1], vec![2]], &sizes, Pos2::ZERO, 300.0, GAP, 500.0);
        assert_eq!(slots[1], (0, Rect::from_min_max(pos2(0.0, 112.0), pos2(300.0, 500.0))));
        assert_eq!((slots[2].0, slots[2].1.left()), (1, 312.0));
    }
}
