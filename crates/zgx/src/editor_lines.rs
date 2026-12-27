//! A long text's layout as its lines: an editor holding a file of 100,000
//! lines shapes the few in view, not the file. Lines are shaped when asked
//! for (a caret, a hit, a line shown) and kept by their text, so an edit
//! reshapes the line it changed and no other; where each line starts is an
//! index of offsets, a few bytes a line. Unwrapped, every line is a row
//! high; wrapped, a line's height is estimated from its length until it is
//! shaped, then corrected.
//!
//! Each hard line is laid out on its own, as a shaper lays out each of a
//! text's paragraphs, so carets, hits and selections are those of the
//! whole text's layout.
//!
//! Wrapped, a hard line of many kilobytes (a document pasted as one
//! paragraph) is laid out in pieces of a few, so it too shapes only what
//! shows: each piece starts a row, as a soft wrap does. A layout's "line" is
//! a piece then; `LinesLayout::hard_line` says which of the text's it is of.
use crate::{
    scene::Rect,
    text::Text,
    text_layout::{TextAffinity, TextLayout, TextPosition},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
};
use unicode_segmentation::UnicodeSegmentation;

/// Shapes one line, wrapped at a width if given (`Scene::line_shaper`).
pub(crate) type LineShaper = Rc<dyn Fn(&str, Option<f32>) -> Box<dyn TextLayout>>;

/// A line's colours: byte ranges of the line, each with the colour its
/// text shows in (the rest, the editor's).
pub type LineColors = Vec<(Range<usize>, crate::scene::Color)>;
/// Colours a line of code (`EditorHandle::set_highlighter`), given what the
/// line before it left open (`0` before the first: a block comment or a
/// string running on are other numbers, the highlighter's own): its colours
/// and what it leaves the next line. It is asked for the lines that show
/// (and those above them, once, for what they leave), and again only for a
/// line that changes, or whose line before leaves another state; so it
/// must depend on nothing but its arguments.
pub type Highlighter = Rc<dyn Fn(&str, u32) -> (LineColors, u32)>;

/// A text this long (in bytes, or lines) is laid out by its lines; a
/// shorter one whole, as before.
pub(crate) const LONG_TEXT_BYTES: usize = 64 * 1024;
pub(crate) const LONG_TEXT_LINES: usize = 2_000;
/// Whether `text` is long enough to lay out by its lines.
pub(crate) fn is_long(text: &str) -> bool {
    text.len() > LONG_TEXT_BYTES || text.match_indices('\n').nth(LONG_TEXT_LINES).is_some()
}

/// The most of a wrapped line shaped at once, in bytes: a longer one is laid
/// out in pieces of up to this.
const PIECE: usize = 4 * 1024;

/// A hard line laid out in pieces.
#[derive(Clone)]
struct LongLine {
    /// Its number in the text.
    line: usize,
    /// How many pieces the long lines above it add to the lines.
    extra: usize,
    /// Where each piece after its first starts, from the line's start.
    cuts: Vec<usize>,
}
/// Where the pieces of the line at `range` of `text` start, after the first:
/// after a space where one is near, else between two characters.
fn cuts(text: &Text, range: Range<usize>) -> Vec<usize> {
    let mut cuts = Vec::new();
    let mut at = range.start;
    // The last piece may be half as long again, rather than a few words.
    while range.end - at > PIECE + PIECE / 2 {
        let mut end = at + PIECE;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let piece = text.slice(at..end);
        let space = piece
            .char_indices()
            .rev()
            .take_while(|(i, _)| *i >= PIECE / 2)
            .find(|(_, c)| c.is_whitespace())
            .map(|(i, c)| i + c.len_utf8());
        // The last character may go on past the piece.
        let cut = space
            .or_else(|| {
                let (last, _) = piece.grapheme_indices(true).next_back()?;
                (last > 0).then_some(last)
            })
            .unwrap_or(piece.len());
        at += cut;
        cuts.push(at - range.start);
    }
    cuts
}

/// Lines kept shaped: about a few screens' worth.
const SHAPED_LINES: usize = 1_024;

/// What the shaped lines are for: a change of any shapes them again.
#[derive(Clone, PartialEq)]
struct Shaping {
    size: u32,
    wrap: Option<u32>,
    font: crate::text_layout::FontStyle,
    revision: u64,
}

/// What an editor keeps across its long text's layouts (one an edit): the
/// lines it shaped, by their text, and its last layout.
#[derive(Default)]
pub(crate) struct LineCache {
    shaping: RefCell<Option<Shaping>>,
    lines: Rc<ShapedLines>,
    clock: Cell<u64>,
    last: RefCell<Option<Rc<LinesLayout>>>,
    /// The editor's text revision `last` is of, if it is its committed text.
    last_revision: Cell<Option<u64>>,
    highlighter: RefCell<Option<Highlighter>>,
    /// What each line leaves the next, from the first; as far as known.
    states: RefCell<Vec<u32>>,
    /// What the lines below the last edit left before it: once the lines
    /// it changed leave what they did, these hold again (the edit's
    /// colours end there).
    tail: RefCell<Option<Tail>>,
    /// Highlighted lines, by their text and what the line before left.
    colored: RefCell<HashMap<(Box<str>, u32), Colored>>,
    /// The line in pieces last highlighted, whole: its text and number, what
    /// the line before left, its colours and what it leaves.
    colored_long: RefCell<Option<LongColored>>,
}
type LongColored = (Text, usize, u32, Rc<LineColors>, u32);
/// The lines an editor shaped, shared with its layouts. They hold these and
/// not the whole cache, which holds its last layout: a cache its own layout
/// kept alive would never be freed, nor the highlighter in it and the
/// script that gave it.
#[derive(Default)]
struct ShapedLines {
    shaped: RefCell<HashMap<Box<str>, Shaped>>,
    /// A wrapped line's height once shaped, by its text: kept when its
    /// layout is evicted, so the lines above what shows keep their places.
    heights: RefCell<HashMap<Box<str>, f32>>,
    clock: Cell<u64>,
}
/// What the lines below an edit left before it (`LineCache::edited`).
struct Tail {
    /// The line the first of them is now.
    from: usize,
    /// What entered the first of them.
    entering: u32,
    states: Vec<u32>,
}
/// A shaped line, and when it was last used.
type Shaped = (Rc<dyn TextLayout>, u64);
/// A highlighted line: its colours, what it leaves the next, when used.
struct Colored {
    colors: Rc<LineColors>,
    leaves: u32,
    used: u64,
}
impl LineCache {
    /// The layout of the text `text` makes, its last one if the text and
    /// shaping are the same: known by the text's `revision`
    /// (`TextEditor::revision`) if it is an editor's committed text, before
    /// `text` is asked for, else by comparing them (a pointer, for a long
    /// editor's shared text).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn layout(
        &self,
        text: impl FnOnce() -> Text,
        text_revision: Option<u64>,
        size: f32,
        wrap: Option<f32>,
        font: &crate::text_layout::FontStyle,
        revision: u64,
        shape: impl FnOnce() -> LineShaper,
    ) -> Rc<LinesLayout> {
        let shaping = Shaping {
            size: size.to_bits(),
            wrap: wrap.map(f32::to_bits),
            font: font.clone(),
            revision,
        };
        if self.shaping.borrow().as_ref() != Some(&shaping) {
            self.lines.shaped.borrow_mut().clear();
            self.lines.heights.borrow_mut().clear();
            *self.last.borrow_mut() = None;
            self.last_revision.set(None);
            *self.shaping.borrow_mut() = Some(shaping);
        }
        let previous = self.last.borrow().clone();
        if let (Some(last), Some(now)) = (&previous, text_revision)
            && self.last_revision.get() == Some(now)
        {
            return last.clone();
        }
        let text = text();
        if let Some(last) = &previous
            && last.text == text
        {
            self.last_revision.set(text_revision);
            return last.clone();
        }
        let layout = Rc::new(match &previous {
            // An edit: the old layout's lines, those it changed found again.
            Some(old) => {
                let prefix = old.text.common_prefix(&text);
                let suffix = old.text.common_suffix(&text, prefix);
                let layout = LinesLayout::edited(old, text, prefix, suffix);
                self.edited(Some((old, prefix, suffix)), &layout);
                layout
            }
            None => {
                let layout = LinesLayout::new(text, wrap, shape(), self.lines.clone());
                self.edited(None, &layout);
                layout
            }
        });
        *self.last.borrow_mut() = Some(layout.clone());
        self.last_revision.set(text_revision);
        layout
    }
    /// The text went from `old` to `new`'s: what the lines above the edit
    /// leave holds, and what those below it left is kept for when the
    /// edited lines leave what they did.
    fn edited(&self, old: Option<(&LinesLayout, usize, usize)>, new: &LinesLayout) {
        let mut states = self.states.borrow_mut();
        let mut tail = self.tail.borrow_mut();
        *tail = None;
        let Some((old, prefix, suffix)) = old else {
            states.clear();
            return;
        };
        let first = new.text.line_of(prefix);
        let (old_last, new_last) = (
            old.text.line_of(old.text.len() - suffix),
            new.text.line_of(new.text.len() - suffix),
        );
        // The lines below the edit, as far as their states were known, with
        // what entered the first of them.
        if states.len() > old_last + 1 {
            *tail = Some(Tail {
                from: new_last + 1,
                entering: states[old_last],
                states: states[old_last + 1..].to_vec(),
            });
        }
        states.truncate(first);
    }
    /// The next line leaves `leaves`. Below an edit, once what a line
    /// leaves is what it left before, the lines below it leave what they
    /// did: those are known again, and asked for no more.
    fn push_state(&self, states: &mut Vec<u32>, leaves: u32) {
        states.push(leaves);
        let line = states.len() - 1;
        let mut tail = self.tail.borrow_mut();
        let Some(below) = tail.as_ref() else {
            return;
        };
        let holds = if line + 1 == below.from {
            (leaves == below.entering).then_some(0)
        } else if line >= below.from {
            match below.states.get(line - below.from) {
                Some(old) => (leaves == *old).then_some(line - below.from + 1),
                None => {
                    *tail = None;
                    return;
                }
            }
        } else {
            None
        };
        if let Some(from) = holds {
            states.extend_from_slice(&below.states[from..]);
            *tail = None;
        }
    }
    /// Colour lines with `highlighter` (none: the editor's colour).
    pub(crate) fn set_highlighter(&self, highlighter: Option<Highlighter>) {
        *self.highlighter.borrow_mut() = highlighter;
        self.states.borrow_mut().clear();
        *self.tail.borrow_mut() = None;
        self.colored.borrow_mut().clear();
        *self.colored_long.borrow_mut() = None;
    }
    /// Ask the highlighter for every line anew.
    pub(crate) fn rehighlight(&self) {
        let highlighter = self.highlighter.borrow().clone();
        self.set_highlighter(highlighter);
    }
    pub(crate) fn highlighted(&self) -> bool {
        self.highlighter.borrow().is_some()
    }
    /// Line `i`'s colours, if it has a highlighter: what the lines above
    /// it leave found first (each once, until one changes). The highlighter
    /// is given the text's own lines: a piece has its part of its line's.
    pub(crate) fn colors(&self, layout: &LinesLayout, i: usize) -> Option<Rc<LineColors>> {
        let highlight = self.highlighter.borrow().clone()?;
        let (line, _) = layout.hard_line(i);
        loop {
            let known = self.states.borrow().len();
            if known >= line {
                break;
            }
            let before = if known == 0 {
                0
            } else {
                self.states.borrow()[known - 1]
            };
            let (_, leaves) = self.highlight_line(&highlight, layout, known, before);
            self.push_state(&mut self.states.borrow_mut(), leaves);
        }
        let before = if line == 0 {
            0
        } else {
            self.states.borrow()[line - 1]
        };
        let (colors, leaves) = self.highlight_line(&highlight, layout, line, before);
        let mut states = self.states.borrow_mut();
        if states.len() == line {
            self.push_state(&mut states, leaves);
        }
        drop(states);
        if !layout.in_pieces(line) {
            return Some(colors);
        }
        let start = layout.text.line_start(line);
        let piece = layout.line_range(i);
        let piece = piece.start - start..piece.end - start;
        Some(Rc::new(
            colors
                .iter()
                .filter(|(range, _)| range.start < piece.end && range.end > piece.start)
                .map(|(range, color)| {
                    let (from, to) = (range.start.max(piece.start), range.end.min(piece.end));
                    (from - piece.start..to - piece.start, *color)
                })
                .collect(),
        ))
    }
    /// The text's line `line` highlighted after one that left `before`. One
    /// in pieces is kept apart, the last of them only: they are large.
    fn highlight_line(
        &self,
        highlight: &Highlighter,
        layout: &LinesLayout,
        line: usize,
        before: u32,
    ) -> (Rc<LineColors>, u32) {
        if !layout.in_pieces(line) {
            return self.highlight(highlight, &layout.text.line(line), before);
        }
        if let Some((text, at, entering, colors, leaves)) = &*self.colored_long.borrow()
            && (*at, *entering) == (line, before)
            && text.ptr_eq(&layout.text)
        {
            return (colors.clone(), *leaves);
        }
        let (colors, leaves) = Self::ask(highlight, &layout.text.line(line), before);
        *self.colored_long.borrow_mut() =
            Some((layout.text.clone(), line, before, colors.clone(), leaves));
        (colors, leaves)
    }
    /// What the highlighter says of `text`: its colours within the line, in
    /// order, on character boundaries.
    fn ask(highlight: &Highlighter, text: &str, before: u32) -> (Rc<LineColors>, u32) {
        let (mut colors, leaves) = highlight(text, before);
        colors.retain_mut(|(range, _)| {
            range.end = range.end.min(text.len());
            range.start < range.end
                && text.is_char_boundary(range.start)
                && text.is_char_boundary(range.end)
        });
        colors.sort_by_key(|(range, _)| range.start);
        (Rc::new(colors), leaves)
    }
    /// `text` highlighted after a line that left `before` (from the cache
    /// if it is there; no borrow is held while the highlighter runs).
    fn highlight(&self, highlight: &Highlighter, text: &str, before: u32) -> (Rc<LineColors>, u32) {
        let tick = self.clock.get() + 1;
        self.clock.set(tick);
        let key = (Box::<str>::from(text), before);
        if let Some(hit) = self.colored.borrow_mut().get_mut(&key) {
            hit.used = tick;
            return (hit.colors.clone(), hit.leaves);
        }
        let (colors, leaves) = Self::ask(highlight, text, before);
        let mut colored = self.colored.borrow_mut();
        if colored.len() >= SHAPED_LINES * 4 {
            let mut uses: Vec<u64> = colored.values().map(|c| c.used).collect();
            let half = uses.len() / 2;
            let (_, median, _) = uses.select_nth_unstable(half);
            let median = *median;
            colored.retain(|_, c| c.used > median);
        }
        colored.insert(
            key,
            Colored {
                colors: colors.clone(),
                leaves,
                used: tick,
            },
        );
        (colors, leaves)
    }
}
impl ShapedLines {
    /// Line `text`, shaped (from the cache if it is there).
    fn line(&self, text: &str, shape: &LineShaper, wrap: Option<f32>) -> Rc<dyn TextLayout> {
        let tick = self.clock.get() + 1;
        self.clock.set(tick);
        if let Some((layout, used)) = self.shaped.borrow_mut().get_mut(text) {
            *used = tick;
            return layout.clone();
        }
        let layout: Rc<dyn TextLayout> = shape(text, wrap).into();
        let mut shaped = self.shaped.borrow_mut();
        if shaped.len() >= SHAPED_LINES {
            // The least recently used half goes: amortized, a line a shape.
            let mut uses: Vec<u64> = shaped.values().map(|(_, used)| *used).collect();
            let (_, median, _) = uses.select_nth_unstable(SHAPED_LINES / 2);
            let median = *median;
            shaped.retain(|_, (_, used)| *used > median);
        }
        shaped.insert(text.into(), (layout.clone(), tick));
        layout
    }
}

/// Heights a line at a time, and the sum of those above any line, both in
/// `O(log n)` (a Fenwick tree).
struct Heights {
    tree: Vec<f64>,
    each: Vec<f32>,
}
impl Heights {
    fn new(each: Vec<f32>) -> Self {
        let mut tree: Vec<f64> = each.iter().map(|h| *h as f64).collect();
        for i in 0..tree.len() {
            let parent = i | (i + 1);
            if parent < tree.len() {
                tree[parent] += tree[i];
            }
        }
        Self { tree, each }
    }
    /// The heights of the lines above line `i`.
    fn above(&self, i: usize) -> f64 {
        let mut sum = 0.;
        let mut at = i;
        while at > 0 {
            sum += self.tree[at - 1];
            at &= at - 1;
        }
        sum
    }
    fn set(&mut self, i: usize, height: f32) {
        let delta = height as f64 - self.each[i] as f64;
        self.each[i] = height;
        let mut at = i;
        while at < self.tree.len() {
            self.tree[at] += delta;
            at |= at + 1;
        }
    }
    /// The line at `y` (the last if below them all).
    fn line_at(&self, y: f64) -> usize {
        let n = self.tree.len();
        let (mut at, mut rest) = (0, y);
        let mut step = n.next_power_of_two();
        while step > 0 {
            let next = at + step;
            if next <= n && self.tree[next - 1] <= rest {
                at = next;
                rest -= self.tree[next - 1];
            }
            step >>= 1;
        }
        at.min(n.saturating_sub(1))
    }
    fn total(&self) -> f64 {
        self.above(self.tree.len())
    }
}

/// A long text laid out by its lines (see the module).
pub(crate) struct LinesLayout {
    /// The text, shared with its editor (its lines, and where each starts).
    text: Text,
    wrap: Option<f32>,
    /// The lines laid out in pieces, in order (only a wrapped text has any).
    long: Vec<LongLine>,
    /// A row's height, and an estimate of a byte's advance (for unwrapped
    /// width and wrapped heights before a line is shaped).
    row: f32,
    advance: f32,
    /// A byte's advance in the pieces of long lines, as the first of them
    /// shaped: a digit's (`advance`) is wider than most text, which over a
    /// piece's hundred rows would put what's below it many rows off.
    piece_advance: Option<f32>,
    /// The longest line's bytes, for the unwrapped width.
    longest: usize,
    widest: Cell<f32>,
    heights: Option<RefCell<Heights>>,
    shape: LineShaper,
    lines: Rc<ShapedLines>,
}
impl LinesLayout {
    fn new(text: Text, wrap: Option<f32>, shape: LineShaper, lines: Rc<ShapedLines>) -> Self {
        let longest = text.longest_line();
        let sample = shape("0", None);
        let (advance, row) = sample.size();
        let mut long = Vec::new();
        if wrap.is_some() && longest > PIECE {
            Self::cut_lines(&text, 0..text.line_count(), &mut long);
        }
        let mut layout = Self {
            text,
            wrap,
            long,
            row: row.max(1.),
            advance: advance.max(0.),
            piece_advance: None,
            longest,
            widest: Cell::new(0.),
            heights: None,
            shape,
            lines,
        };
        layout.measure_pieces();
        if let Some(width) = wrap {
            let known = layout.lines.heights.borrow();
            let each = (0..layout.line_count())
                .map(|i| {
                    let line = layout.line_text(i);
                    known
                        .get(&*line)
                        .copied()
                        .unwrap_or_else(|| layout.estimate(&line, width))
                })
                .collect();
            drop(known);
            layout.heights = Some(RefCell::new(Heights::new(each)));
        }
        layout
    }
    /// `old`'s layout of the text it became, `text`: the same as `text`'s
    /// own. The text starts with `prefix` bytes of `old`'s and ends with
    /// `suffix`: the lines between are measured again, the rest kept.
    fn edited(old: &LinesLayout, text: Text, prefix: usize, suffix: usize) -> Self {
        let (old_len, new_len) = (old.text.len(), text.len());
        // Lines starting before the edit; those after it, moved.
        let kept = old.text.line_of(prefix) + 1;
        let moved = old.text.line_of(old_len - suffix) + 1;
        let first_moved = text.line_of(new_len - suffix) + 1;
        // Those in pieces: the edited cut again, the rest as they were.
        let mut long = Vec::new();
        if old.wrap.is_some() {
            let above = old.long.partition_point(|long| long.line < kept - 1);
            long.extend_from_slice(&old.long[..above]);
            Self::cut_lines(&text, kept - 1..first_moved, &mut long);
            let below = old.long.partition_point(|long| long.line < moved);
            for old in &old.long[below..] {
                Self::push_long(&mut long, old.line - moved + first_moved, old.cuts.clone());
            }
        }
        let mut layout = Self {
            text,
            wrap: old.wrap,
            long,
            row: old.row,
            advance: old.advance,
            piece_advance: old.piece_advance,
            longest: old.longest,
            widest: Cell::new(old.widest.get()),
            heights: None,
            shape: old.shape.clone(),
            lines: old.lines.clone(),
        };
        layout.measure_pieces();
        // The edited lines' lengths count for the longest.
        for i in kept - 1..first_moved.min(layout.text.line_count()) {
            layout.longest = layout.longest.max(layout.text.line_range(i).len());
        }
        if let (Some(width), Some(heights)) = (old.wrap, &old.heights) {
            let old_each = &heights.borrow().each;
            let known = layout.lines.heights.borrow();
            let mut each = Vec::with_capacity(layout.line_count());
            each.extend_from_slice(&old_each[..old.first_piece(kept - 1)]);
            for i in layout.first_piece(kept - 1)..layout.first_piece(first_moved) {
                let line = layout.line_text(i);
                each.push(
                    known
                        .get(&*line)
                        .copied()
                        .unwrap_or_else(|| layout.estimate(&line, width)),
                );
            }
            each.extend_from_slice(&old_each[old.first_piece(moved)..]);
            drop(known);
            layout.heights = Some(RefCell::new(Heights::new(each)));
        }
        layout
    }
    /// Shape a piece, for the rest's estimated heights, if there are any and
    /// none was.
    fn measure_pieces(&mut self) {
        let (Some(width), Some(long), None) = (self.wrap, self.long.first(), self.piece_advance)
        else {
            return;
        };
        let start = self.text.line_start(long.line);
        let piece = self.text.slice(start..start + long.cuts[0]);
        let rows = self.lines.line(&piece, &self.shape, self.wrap).size().1 / self.row;
        self.piece_advance = Some(rows * width.max(1.) / piece.len() as f32);
    }
    /// A wrapped line's height before it is shaped: its rows at the
    /// estimated advance.
    fn estimate(&self, line: &str, width: f32) -> f32 {
        let advance = self
            .piece_advance
            .filter(|_| line.len() >= PIECE / 2)
            .unwrap_or(self.advance);
        let rows = ((line.len() as f32 * advance) / width.max(1.))
            .ceil()
            .max(1.);
        rows * self.row
    }
    /// Add those of `text`'s `lines` too long to shape whole to `long`.
    fn cut_lines(text: &Text, lines: Range<usize>, long: &mut Vec<LongLine>) {
        for line in lines {
            let range = text.line_range(line);
            if range.len() > PIECE {
                Self::push_long(long, line, cuts(text, range));
            }
        }
    }
    fn push_long(long: &mut Vec<LongLine>, line: usize, cuts: Vec<usize>) {
        if !cuts.is_empty() {
            let extra = long.last().map_or(0, |last| last.extra + last.cuts.len());
            long.push(LongLine { line, extra, cuts });
        }
    }
    /// The first piece of the text's line `line`: its number here.
    fn first_piece(&self, line: usize) -> usize {
        let above = self.long.partition_point(|long| long.line < line);
        line + above
            .checked_sub(1)
            .map_or(0, |i| self.long[i].extra + self.long[i].cuts.len())
    }
    /// The text's line that line `i` is of, and which of its pieces (`0`:
    /// where it starts, as every line not in pieces does).
    pub(crate) fn hard_line(&self, i: usize) -> (usize, usize) {
        let to = self.long.partition_point(|l| l.line + l.extra <= i);
        let Some(long) = to.checked_sub(1).map(|to| &self.long[to]) else {
            return (i, 0);
        };
        let piece = i - (long.line + long.extra);
        if piece <= long.cuts.len() {
            (long.line, piece)
        } else {
            (i - long.extra - long.cuts.len(), 0)
        }
    }
    /// The pieces of the text's line `line` after its first, where each
    /// starts from the line's start.
    fn cuts_of(&self, line: usize) -> &[usize] {
        self.long
            .binary_search_by_key(&line, |long| long.line)
            .map_or(&[], |at| &self.long[at].cuts)
    }
    fn in_pieces(&self, line: usize) -> bool {
        !self.cuts_of(line).is_empty()
    }
    /// How many lines it has (a long one's pieces each counted).
    pub(crate) fn line_count(&self) -> usize {
        self.first_piece(self.text.line_count())
    }
    /// Line `i`'s bytes in the text, its line break excluded.
    pub(crate) fn line_range(&self, i: usize) -> Range<usize> {
        let (line, piece) = self.hard_line(i);
        let range = self.text.line_range(line);
        let cuts = self.cuts_of(line);
        let start = piece.checked_sub(1).map_or(0, |before| cuts[before]);
        let end = cuts.get(piece).copied().unwrap_or(range.len());
        range.start + start..range.start + end
    }
    pub(crate) fn line_text(&self, i: usize) -> std::borrow::Cow<'_, str> {
        self.text.slice(self.line_range(i))
    }
    /// The line holding byte `offset` (a line's end, before its break, is
    /// its own; the offset after the break, the next line's, and so is where
    /// a long line's next piece starts).
    pub(crate) fn line_of(&self, offset: usize) -> usize {
        let line = self.text.line_of(offset);
        let first = self.first_piece(line);
        let cuts = self.cuts_of(line);
        if cuts.is_empty() {
            return first;
        }
        let within = offset.min(self.text.len()) - self.text.line_start(line);
        first + cuts.partition_point(|cut| *cut <= within)
    }
    /// The line a caret at `position` is on: before where a piece starts, it
    /// is at the end of the one above, as before a soft wrap.
    fn line_at_position(&self, position: TextPosition) -> usize {
        let offset = position.byte_offset.min(self.text.len());
        let i = self.line_of(offset);
        let wraps = position.affinity == TextAffinity::Before
            && self.hard_line(i).1 > 0
            && self.line_range(i).start == offset;
        if wraps { i - 1 } else { i }
    }
    /// Where line `i` starts down the layout.
    pub(crate) fn top(&self, i: usize) -> f32 {
        match &self.heights {
            Some(heights) => heights.borrow().above(i) as f32,
            None => i as f32 * self.row,
        }
    }
    /// Line `i`'s height (as shaped, or estimated if it is not yet).
    pub(crate) fn height(&self, i: usize) -> f32 {
        match &self.heights {
            Some(heights) => heights.borrow().each[i],
            None => self.row,
        }
    }
    /// The line at `y` down the layout.
    pub(crate) fn line_at(&self, y: f32) -> usize {
        let y = y.max(0.);
        match &self.heights {
            Some(heights) => heights.borrow().line_at(y as f64),
            None => ((y / self.row) as usize).min(self.line_count() - 1),
        }
    }
    /// The lines that show between `top` and `bottom`, shaped: their
    /// numbers, the first and the last but one.
    pub(crate) fn lines_between(&self, top: f32, bottom: f32) -> Range<usize> {
        let mut first = self.line_at(top);
        // Shaped, it may end above `top`: the one there then is the first.
        if self.heights.is_some() {
            loop {
                self.line(first);
                let now = self.line_at(top);
                if now <= first {
                    break;
                }
                first = now;
            }
        }
        let mut end = first;
        // Shaping a wrapped line corrects its height, which moves those
        // below: each is placed after the one above it is shaped.
        while end < self.line_count() && self.top(end) < bottom {
            self.line(end);
            end += 1;
        }
        first..end.max(first + 1).min(self.line_count())
    }
    /// Shape a wrapped text's lines up to `height` above the caret at
    /// `position`, so scrolling to it shows them where they are: shaped only
    /// once shown, their corrected heights would move the caret out of view.
    pub(crate) fn settle_above(&self, position: TextPosition, height: f32) {
        if self.heights.is_none() {
            return;
        }
        let mut i = self.line_at_position(position);
        let mut above = 0.;
        while i > 0 && above < height {
            i -= 1;
            self.line(i);
            above += self.height(i);
        }
    }
    /// Line `i`, shaped.
    pub(crate) fn line(&self, i: usize) -> Rc<dyn TextLayout> {
        let text = self.line_text(i);
        let layout = self.lines.line(&text, &self.shape, self.wrap);
        let (width, height) = layout.size();
        if width > self.widest.get() {
            self.widest.set(width);
        }
        if let Some(heights) = &self.heights {
            let height = height.max(self.row);
            if heights.borrow().each[i] != height {
                heights.borrow_mut().set(i, height);
                self.lines
                    .heights
                    .borrow_mut()
                    .insert((*text).into(), height);
            }
        }
        layout
    }
    /// Line `i`'s local position for text position `position`.
    fn local(&self, i: usize, position: TextPosition) -> TextPosition {
        let range = self.line_range(i);
        TextPosition {
            byte_offset: position.byte_offset.clamp(range.start, range.end) - range.start,
            affinity: position.affinity,
        }
    }
    fn shift(&self, i: usize, rect: Rect) -> Rect {
        Rect::new(rect.x, rect.y + self.top(i), rect.width, rect.height)
    }
    /// The selection of `range`, only on the lines between `top` and
    /// `bottom`: what an editor draws of a selection of the whole file.
    pub(crate) fn selection_between(
        &self,
        range: Range<usize>,
        top: f32,
        bottom: f32,
    ) -> Vec<Rect> {
        let (start, end) = (range.start.min(range.end), range.start.max(range.end));
        if start == end {
            return Vec::new();
        }
        let shown = self.lines_between(top, bottom);
        let lines = shown.start.max(self.line_of(start))..shown.end.min(self.line_of(end) + 1);
        self.selection_on(start..end, lines)
    }
    /// The selection of `range` on `lines`, each shaped.
    fn selection_on(&self, range: Range<usize>, lines: Range<usize>) -> Vec<Rect> {
        let (start, end) = (range.start, range.end);
        let mut rects = Vec::new();
        for i in lines {
            let line = self.line_range(i);
            let (a, b) = (start.max(line.start), end.min(line.end));
            if a >= b {
                continue;
            }
            let layout = self.line(i);
            rects.extend(
                layout
                    .selection(a - line.start..b - line.start)
                    .into_iter()
                    .map(|rect| self.shift(i, rect)),
            );
        }
        rects
    }
}
impl TextLayout for LinesLayout {
    fn size(&self) -> (f32, f32) {
        let height = match &self.heights {
            Some(heights) => heights.borrow().total() as f32,
            None => self.line_count() as f32 * self.row,
        };
        let width = match self.wrap {
            Some(width) => width,
            None => self.widest.get().max(self.longest as f32 * self.advance),
        };
        (width, height)
    }
    fn hit_test(&self, x: f32, y: f32) -> usize {
        self.hit_position(x, y).byte_offset
    }
    fn hit_position(&self, x: f32, y: f32) -> TextPosition {
        let i = self.line_at(y);
        let layout = self.line(i);
        let local = layout.hit_position(x, y.max(0.) - self.top(i));
        let range = self.line_range(i);
        TextPosition {
            byte_offset: range.start + local.byte_offset.min(range.len()),
            // Its line's end is before its break, which a caret sits after; a
            // piece's has none, and is where the next starts.
            affinity: if local.byte_offset >= range.len() && i + 1 < self.line_count() {
                if self.hard_line(i + 1).1 > 0 {
                    TextAffinity::Before
                } else {
                    TextAffinity::After
                }
            } else {
                local.affinity
            },
        }
    }
    fn caret(&self, byte_offset: usize) -> Rect {
        self.caret_position(TextPosition {
            byte_offset,
            affinity: TextAffinity::After,
        })
    }
    fn caret_position(&self, position: TextPosition) -> Rect {
        let i = self.line_at_position(position);
        let layout = self.line(i);
        self.shift(i, layout.caret_position(self.local(i, position)))
    }
    /// The selection of `range`: its own lines shaped, not those above it
    /// (a composition's underline, a few characters of a long file).
    fn selection(&self, range: Range<usize>) -> Vec<Rect> {
        let (start, end) = (range.start.min(range.end), range.start.max(range.end));
        if start == end {
            return Vec::new();
        }
        self.selection_on(start..end, self.line_of(start)..self.line_of(end) + 1)
    }
    fn selection_within(&self, range: Range<usize>, top: f32, bottom: f32) -> Vec<Rect> {
        self.selection_between(range, top, bottom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_layout::{FallbackTextLayout, FontStyle};

    fn shaper() -> LineShaper {
        Rc::new(|text, width| Box::new(FallbackTextLayout::new(text, 14., width)))
    }
    fn lines(text: &str, wrap: Option<f32>) -> Rc<LinesLayout> {
        Rc::new(LineCache::default()).layout(
            || Text::new(text),
            None,
            14.,
            wrap,
            &FontStyle::default(),
            0,
            shaper,
        )
    }

    /// An editor gone, its highlighter goes with it, though its cache holds
    /// a layout: a script's keeps the whole script alive.
    #[test]
    fn a_cache_dropped_lets_its_highlighter_go() {
        let held = Rc::new(());
        let cache = Rc::new(LineCache::default());
        let keep = held.clone();
        cache.set_highlighter(Some(Rc::new(move |_, _| {
            let _ = &keep;
            (Vec::new(), 0)
        })));
        for text in ["one", "one\ntwo"] {
            let font = FontStyle::default();
            let layout = cache.layout(|| Text::new(text), None, 14., None, &font, 0, shaper);
            cache.colors(&layout, 0);
        }
        drop(cache);
        assert_eq!(Rc::strong_count(&held), 1);
    }

    /// Laid out by its lines, a text has the carets, hits and selections it
    /// has laid out whole, wrapped or not.
    #[test]
    fn lines_lay_out_as_the_whole_text_does() {
        let text =
            "fn main() {\n\n    let wide = \"a line long enough to wrap twice over\";\n}\nend";
        for wrap in [None, Some(120.)] {
            let whole = FallbackTextLayout::new(text, 14., wrap);
            let lines = lines(text, wrap);
            assert_eq!(whole.size().1, lines.size().1, "{wrap:?}");
            for offset in 0..=text.len() {
                if !text.is_char_boundary(offset) {
                    continue;
                }
                for affinity in [TextAffinity::Before, TextAffinity::After] {
                    let position = TextPosition {
                        byte_offset: offset,
                        affinity,
                    };
                    assert_eq!(
                        whole.caret_position(position),
                        lines.caret_position(position),
                        "caret {offset} {affinity:?} {wrap:?}"
                    );
                }
                for end in offset..=text.len() {
                    assert_eq!(
                        whole.selection(offset..end),
                        lines.selection(offset..end),
                        "selection {offset}..{end} {wrap:?}"
                    );
                }
            }
            let (_, height) = whole.size();
            let mut y = -5.;
            while y < height + 10. {
                let mut x = -5.;
                while x < 400. {
                    assert_eq!(
                        whole.hit_position(x, y).byte_offset,
                        lines.hit_position(x, y).byte_offset,
                        "hit {x} {y} {wrap:?}"
                    );
                    x += 7.;
                }
                y += 5.;
            }
        }
    }

    /// An edit finds the lines it changed and moves those after it: the
    /// same lines a layout of the new text has, wrapped or not.
    #[test]
    fn an_edit_lays_out_as_the_text_it_makes_does() {
        let mut text = String::from("one\ntwo\n\nthree four five six seven\neight");
        let edits: [(usize, usize, &str); 8] = [
            (0, 0, "zero\n"),
            (4, 9, ""),
            (7, 7, "a\nb\nc"),
            (3, 12, "x"),
            (0, 5, ""),
            (2, 2, "\n\n"),
            (1, 3, "long line that wraps around and around"),
            (0, 0, ""),
        ];
        for wrap in [None, Some(60.)] {
            let cache = Rc::new(LineCache::default());
            let mut current = text.clone();
            cache.layout(
                || Text::new(&current),
                None,
                14.,
                wrap,
                &FontStyle::default(),
                0,
                shaper,
            );
            for (start, end, insert) in edits {
                let (start, end) = (start.min(current.len()), end.min(current.len()));
                current.replace_range(start.min(end)..end, insert);
                let layout = cache.layout(
                    || Text::new(&current),
                    None,
                    14.,
                    wrap,
                    &FontStyle::default(),
                    0,
                    shaper,
                );
                let fresh = lines(&current, wrap);
                assert_eq!(
                    (0..layout.line_count())
                        .map(|i| layout.line_range(i))
                        .collect::<Vec<_>>(),
                    (0..fresh.line_count())
                        .map(|i| fresh.line_range(i))
                        .collect::<Vec<_>>(),
                    "{current:?} {wrap:?}"
                );
                assert_eq!(layout.size().1, fresh.size().1, "{current:?} {wrap:?}");
                assert!(layout.longest >= fresh.longest);
            }
            text = current;
        }
    }

    /// A document pasted as one paragraph shapes the pieces shown, its
    /// carets and hits those of its text, and an edit of it lays out as the
    /// text it makes does.
    #[test]
    fn a_long_paragraph_shapes_only_the_pieces_it_shows() {
        let paragraph = "words that wrap, é and all, ".repeat(20_000);
        for paragraph in [paragraph.clone(), paragraph.replace(' ', "")] {
            let text = format!("first\n{paragraph}\nlast");
            let shaped = Rc::new(Cell::new(0));
            let count = shaped.clone();
            let shape: LineShaper = Rc::new(move |text, width| {
                count.set(count.get() + text.len());
                Box::new(FallbackTextLayout::new(text, 14., width))
            });
            let cache = LineCache::default();
            let lay = |text: &Text| {
                let (text, shape) = (text.clone(), shape.clone());
                cache.layout(
                    || text,
                    None,
                    14.,
                    Some(300.),
                    &FontStyle::default(),
                    0,
                    || shape,
                )
            };
            let mut whole = Text::new(&text);
            let mut layout = lay(&whole);
            // Every byte in one piece, in order; the text's lines found again.
            let pieces: Vec<_> = (0..layout.line_count())
                .map(|i| layout.line_range(i))
                .collect();
            assert!(pieces.len() > 50);
            assert!(pieces.iter().all(|p| p.len() <= PIECE + PIECE / 2));
            for (i, pair) in pieces.windows(2).enumerate() {
                let hard = layout.hard_line(i + 1).1 == 0;
                assert_eq!(pair[1].start, pair[0].end + usize::from(hard));
                assert_eq!(layout.line_of(pair[1].start), i + 1);
            }
            assert_eq!(pieces.last().unwrap().end, text.len());
            assert_eq!(layout.hard_line(pieces.len() - 1), (2, 0));
            // A screen of it, the caret at its end and a selection of it all.
            layout.lines_between(5_000., 5_200.);
            layout.caret(text.len() - 5);
            layout.selection_between(0..text.len(), 5_000., 5_200.);
            assert!(shaped.get() < 12 * PIECE, "{}", shaped.get());
            // Scrolled to its end, the caret is where the last lines say.
            let end = TextPosition {
                byte_offset: text.len(),
                affinity: TextAffinity::After,
            };
            layout.settle_above(end, 200.);
            let caret = layout.caret_position(end);
            layout.lines_between(caret.y + caret.height - 200., caret.y + caret.height);
            assert_eq!(layout.caret_position(end), caret);
            assert!(shaped.get() < 20 * PIECE, "{}", shaped.get());
            // Where a piece starts: after it on its row, before it at the end
            // of the row above.
            let at = pieces[3].start;
            let caret = |affinity| {
                layout.caret_position(TextPosition {
                    byte_offset: at,
                    affinity,
                })
            };
            let (before, after) = (caret(TextAffinity::Before), caret(TextAffinity::After));
            assert!(before.y < after.y && before.x > after.x);
            let hit = layout.hit_position(f32::MAX, before.y + 1.);
            assert_eq!((hit.byte_offset, hit.affinity), (at, TextAffinity::Before));
            // Edits in it, above it, splitting it, joining it and undoing it.
            for (range, with) in [
                (300_000..300_000, "typed "),
                (0..2, "a\nb"),
                (200_000..200_003, "\n"),
                (100_000..400_000, ""),
                (0..whole.len(), &text[..]),
                (5..6, " "),
            ] {
                let mut range = range.start..range.end.min(whole.len());
                while !whole.is_char_boundary(range.start) {
                    range.start -= 1;
                }
                while !whole.is_char_boundary(range.end) {
                    range.end += 1;
                }
                whole.replace_range(range, with);
                layout = lay(&whole);
                let new = Text::new(&whole.to_cow());
                let fresh = LinesLayout::new(new, Some(300.), shape.clone(), Default::default());
                assert_eq!(layout.line_count(), fresh.line_count());
                for i in 0..fresh.line_count() {
                    assert_eq!(layout.line_range(i), fresh.line_range(i));
                }
                let heights = layout.heights.as_ref().unwrap().borrow().each.len();
                assert_eq!(heights, fresh.line_count());
            }
        }
    }

    /// The highlighter is given a long line whole, and each piece its part.
    #[test]
    fn a_long_lines_pieces_have_their_part_of_its_colours() {
        let text = format!("first\n{}\nlast", "word ".repeat(4_000));
        let shape: LineShaper =
            Rc::new(|text, width| Box::new(FallbackTextLayout::new(text, 14., width)));
        let cache = LineCache::default();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let seen = asked.clone();
        let red = crate::scene::Color(255, 0, 0, 255);
        cache.set_highlighter(Some(Rc::new(move |line, before| {
            seen.borrow_mut().push((line.len(), before));
            (vec![(5..line.len(), red)], before + 1)
        })));
        let layout = cache.layout(
            || Text::new(&text),
            None,
            14.,
            Some(300.),
            &FontStyle::default(),
            0,
            || shape,
        );
        let last = layout.line_count() - 1;
        for i in 0..=last {
            let len = layout.line_range(i).len();
            let start = if layout.hard_line(i).1 == 0 { 5 } else { 0 };
            let want: LineColors = if start < len {
                vec![(start..len, red)]
            } else {
                vec![]
            };
            assert_eq!(*cache.colors(&layout, i).unwrap(), want, "{i}");
        }
        assert_eq!(*asked.borrow(), [(5, 0), (20_000, 1), (4, 2)]);
    }

    /// A file of 100,000 lines shapes the lines asked for, not the file,
    /// and keeps a few bytes a line.
    #[test]
    fn a_long_file_shapes_only_the_lines_it_shows() {
        let shaped = Rc::new(Cell::new(0));
        let count = shaped.clone();
        let shape: LineShaper = Rc::new(move |text, width| {
            count.set(count.get() + 1);
            Box::new(FallbackTextLayout::new(text, 14., width))
        });
        let text: String = (0..100_000).map(|i| format!("line {i}\n")).collect();
        let cache = Rc::new(LineCache::default());
        let layout = cache.layout(
            || Text::new(&text),
            None,
            14.,
            None,
            &FontStyle::default(),
            0,
            || shape,
        );
        let shown = layout.lines_between(50_000. * layout.row, 50_000. * layout.row + 600.);
        assert_eq!(shown.start, 50_000);
        assert!(shown.len() < 40, "{shown:?}");
        let caret = layout.caret(text.find("line 99999").unwrap());
        assert_eq!(caret.y, 99_999. * layout.row);
        // The sample row, the lines shown and the caret's.
        assert!(shaped.get() < 45, "{}", shaped.get());
        // A selection (a composition's underline) shapes its own lines, not
        // every line above it.
        let at = text.find("line 70000").unwrap();
        let before = shaped.get();
        assert_eq!(layout.selection(at..at + 4).len(), 1);
        assert!(shaped.get() - before <= 1, "{}", shaped.get() - before);
    }
}
