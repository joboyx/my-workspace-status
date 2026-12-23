//! What a list row shows of a label that is wider than its row.
//!
//! The workspace tree, the commit-file and compare lists, the folder
//! summary, and the Explorer tree all paint their labels through
//! [`label_view`]. A cut always shows [`ELLIPSIS`], and the start and the
//! end of a name outlast its middle, so two long names that share a ticket
//! or a folder stay tellable apart. All widths are display columns.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::iter::once_with;
use std::ops::Range;
use std::rc::Rc;

use crate::helpers::{branch_without_kind, extract_ticket_id, visible_width};

use super::search::slice_cols;
use super::tree::TextSeg;

/// Mark of a cut, one column wide.
const ELLIPSIS: &str = "…";

/// What a label segment is to its row: the order in which the parts of a
/// label that does not fit give way, and how a part is cut.
///
/// Neighbouring segments of one part are cut as one text, so a highlight
/// that splits a name into pieces does not move the cut. Segments with an
/// icon tag ([`TextSeg::icon`]) are not parts: they keep their columns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SegPart {
    /// The row's name: gives way last.
    #[default]
    Name,
    /// Name of a file: gives way last and keeps its extension.
    FileName,
    /// Name of a checkout beside its sibling checkouts: gives way last, its
    /// branch-kind prefix first.
    Checkout(CheckoutName),
    /// Branch after a repo name: gives way before the name, its branch-kind
    /// prefix first.
    Branch,
    /// Text beside the name (a rename source, a folder path, the primary of
    /// a linked worktree): gives way first.
    Detail,
}

impl SegPart {
    /// Order in which parts get the columns of a narrow row.
    fn rank(&self) -> u8 {
        match self {
            Self::Name | Self::FileName | Self::Checkout(_) => 0,
            Self::Branch => 1,
            Self::Detail => 2,
        }
    }

    /// Columns of the branch-kind prefix of `text` (its leading spaces
    /// trimmed) that a narrow row drops.
    fn kind_cols(&self, text: &str) -> usize {
        match self {
            Self::Checkout(name) => name.kind_cols,
            Self::Branch => visible_width(text) - visible_width(branch_without_kind(text)),
            Self::Name | Self::FileName | Self::Detail => 0,
        }
    }
}

/// The name of one checkout among the names of its siblings
/// ([`checkout_names`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckoutName {
    /// Columns of the branch-kind prefix a narrow row drops. `0` for a name
    /// with none, and for a name that reads as a sibling's without it.
    kind_cols: usize,
    /// Place of the name in its family.
    index: usize,
    family: Rc<Family>,
}

impl CheckoutName {
    /// The cut of `name`, this checkout's name less its dropped prefix, to
    /// `width` columns. `None` for a checkout that was never named.
    fn cut(&self, name: &str, width: usize) -> Option<Vec<Piece>> {
        if self.family.names.get(self.index)? != name {
            return None;
        }
        let mut cuts = self.family.cuts.borrow_mut();
        let cuts = cuts
            .entry(width)
            .or_insert_with(|| cut_family(&self.family.names, width));
        Some(cuts[self.index].clone())
    }
}

/// The names of sibling checkouts, each less the prefix it drops.
#[derive(Debug, Default)]
struct Family {
    names: Vec<String>,
    /// The cut of every name by width. A frame that paints a width again
    /// compares no names.
    cuts: RefCell<BTreeMap<usize, Vec<Vec<Piece>>>>,
}

impl PartialEq for Family {
    fn eq(&self, other: &Self) -> bool {
        self.names == other.names
    }
}

impl Eq for Family {}

/// The [`CheckoutName`] of each of `names`, the labels of sibling checkouts.
pub fn checkout_names(names: &[&str]) -> Vec<CheckoutName> {
    let shown: Vec<&str> = names
        .iter()
        .map(|name| {
            let bare = branch_without_kind(name);
            let ambiguous = names.iter().any(|other| {
                other != name && (*other == bare || branch_without_kind(other) == bare)
            });
            if ambiguous {
                name
            } else {
                bare
            }
        })
        .collect();
    let family = Rc::new(Family {
        names: shown.iter().map(|name| name.to_string()).collect(),
        cuts: RefCell::default(),
    });
    names
        .iter()
        .zip(&shown)
        .enumerate()
        .map(|(index, (name, text))| CheckoutName {
            kind_cols: visible_width(name) - visible_width(text),
            index,
            family: Rc::clone(&family),
        })
        .collect()
}

fn char_cols(ch: char) -> usize {
    visible_width(ch.encode_utf8(&mut [0; 4]))
}

/// The part of the label `segs` that a row with `width` columns for it
/// shows, panned `offset` columns to the right.
///
/// A label that fits is unchanged. One that does not fit first drops the
/// branch-kind prefix of a branch name, then its parts give way in the
/// order of [`SegPart`], each cut in the middle. A panned label is a plain
/// window on the whole text, prefix included, so the pan reaches every
/// column; it ends in [`ELLIPSIS`] while more text follows.
pub fn label_view(segs: &[TextSeg], offset: usize, width: usize) -> Vec<TextSeg> {
    let cols: usize = segs.iter().map(|seg| visible_width(&seg.text)).sum();
    if width == 0 || cols <= offset + width {
        return slice_segs(segs, offset, width);
    }
    let pieces = if offset > 0 {
        let end = offset + width - 1;
        vec![Piece::Keep(offset..end), Piece::Cut(end)]
    } else {
        cut_label(&label_runs(segs), width)
    };
    let mut out = Vec::new();
    for piece in pieces {
        match piece {
            Piece::Keep(range) => out.extend(slice_segs(segs, range.start, range.len())),
            // The mark takes the style of the text it stands for. Two
            // columns reach a wide glyph.
            Piece::Cut(at) => {
                out.extend(
                    slice_segs(segs, at, 2)
                        .into_iter()
                        .next()
                        .map(|seg| TextSeg {
                            text: ELLIPSIS.to_string(),
                            icon: None,
                            ..seg
                        }),
                )
            }
        }
    }
    out
}

/// `name` in a list with `width` columns for it: cut in the middle when it
/// does not fit. The branch pickers paint their rows with it. The prefix of
/// a branch name stays: these lists mix every kind of branch.
pub fn fit_name(name: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if visible_width(name) <= width {
        return name.to_string();
    }
    let glyphs = glyphs_of(name);
    cut_text(&glyphs, &middle_cut(name, &glyphs, &SegPart::Name, width))
}

/// `segs` from column `offset`, at most `width` columns.
pub fn slice_segs(segs: &[TextSeg], offset: usize, width: usize) -> Vec<TextSeg> {
    if width == 0 {
        return Vec::new();
    }
    let mut skip = offset;
    let mut remain = width;
    let mut out = Vec::new();
    for seg in segs {
        let sw = visible_width(&seg.text);
        if skip >= sw {
            skip -= sw;
            continue;
        }
        let sliced = slice_cols(&seg.text, skip, remain);
        skip = 0;
        let used = visible_width(&sliced);
        if !sliced.is_empty() {
            let mut cut = seg.clone();
            cut.text = sliced;
            out.push(cut);
        }
        remain = remain.saturating_sub(used);
        if remain == 0 {
            break;
        }
    }
    out
}

/// One stretch of a cut text, in columns of the whole text.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    /// These columns show.
    Keep(Range<usize>),
    /// [`ELLIPSIS`] in place of the text hidden from this column on.
    Cut(usize),
}

impl Piece {
    /// This piece of a text that starts at column `by` of a longer one.
    fn shifted(self, by: usize) -> Self {
        match self {
            Self::Keep(range) => Self::Keep(range.start + by..range.end + by),
            Self::Cut(at) => Self::Cut(at + by),
        }
    }
}

/// Neighbouring label segments of one part.
struct LabelRun<'a> {
    /// `None` for an icon.
    part: Option<&'a SegPart>,
    /// First column in the label.
    start: usize,
    text: String,
}

fn label_runs(segs: &[TextSeg]) -> Vec<LabelRun<'_>> {
    let mut runs: Vec<LabelRun<'_>> = Vec::new();
    let mut col = 0;
    for seg in segs {
        let part = seg.icon.is_none().then_some(&seg.part);
        match runs.last_mut() {
            Some(run) if run.part == part => run.text.push_str(&seg.text),
            _ => runs.push(LabelRun {
                part,
                start: col,
                text: seg.text.clone(),
            }),
        }
        col += visible_width(&seg.text);
    }
    runs
}

/// Cut a label wider than `width` columns to that width.
///
/// The parts get their columns in rank order. The first one that does not
/// fit whole is cut, and the parts after it show nothing: its mark stands
/// for them too.
fn cut_label(runs: &[LabelRun<'_>], width: usize) -> Vec<Piece> {
    let icon_cols: usize = runs
        .iter()
        .filter(|run| run.part.is_none())
        .map(|run| visible_width(&run.text))
        .sum();
    if icon_cols >= width {
        return vec![Piece::Keep(0..width - 1), Piece::Cut(width - 1)];
    }
    let mut parts: Vec<(usize, &SegPart)> = runs
        .iter()
        .enumerate()
        .filter_map(|(index, run)| run.part.map(|part| (index, part)))
        .collect();
    parts.sort_by_key(|(_, part)| part.rank());

    let mut shown: Vec<Vec<Piece>> = runs
        .iter()
        .map(|run| match run.part {
            None => vec![Piece::Keep(run.start..run.start + visible_width(&run.text))],
            Some(_) => Vec::new(),
        })
        .collect();
    let dropped: Vec<usize> = runs
        .iter()
        .map(|run| {
            run.part
                .map_or(0, |part| part.kind_cols(run.text.trim_start()))
        })
        .collect();
    let mut room = width - icon_cols;
    let mut left: usize = parts
        .iter()
        .map(|&(index, _)| visible_width(&runs[index].text) - dropped[index])
        .sum();
    for (index, part) in parts {
        let run = &runs[index];
        let name = run.text.trim_start();
        // The spaces that part this run from the one before it.
        let gap = visible_width(&run.text) - visible_width(name);
        let name_start = gap + dropped[index];
        let name = slice_cols(name, dropped[index], usize::MAX);
        let name_cols = visible_width(&name);
        let cols = gap + name_cols;
        left -= cols;
        // What follows needs a column for the mark when it does not fit.
        let fits = cols + left <= room || cols < room;
        let pieces = if fits {
            vec![Piece::Keep(0..name_cols)]
        } else if room <= gap + 1 {
            shown[index] = vec![Piece::Cut(run.start)];
            break;
        } else {
            cut_name(&name, part, room - gap)
        };
        if gap > 0 {
            shown[index].push(Piece::Keep(run.start..run.start + gap));
        }
        shown[index].extend(
            pieces
                .into_iter()
                .map(|piece| piece.shifted(run.start + name_start)),
        );
        if !fits {
            break;
        }
        room -= cols;
    }
    shown.into_iter().flatten().collect()
}

/// Cut `name` to `width` columns with the mark: a checkout name beside its
/// siblings ([`cut_family`]), any other in the middle.
fn cut_name(name: &str, part: &SegPart, width: usize) -> Vec<Piece> {
    let beside_siblings = match part {
        SegPart::Checkout(checkout) => checkout.cut(name, width),
        _ => None,
    };
    beside_siblings.unwrap_or_else(|| {
        let glyphs = glyphs_of(name);
        pieces_of(&glyphs, &middle_cut(name, &glyphs, part, width))
    })
}

/// Cut each of `names`, sibling checkouts, to `width` columns.
///
/// A cut is good when no sibling's name could be cut to the same text, so
/// two rows differ also when their widths do. Each name takes the first
/// good one of: the middle cut, the cut that keeps the columns where it
/// departs from its siblings, and every cut of [`other_cuts`].
///
/// A name can have no good cut: `aaaa…` beside a longer run of `a`, or more
/// differences than the width has columns for. It then takes the first cut
/// that no earlier sibling shows at this width, and reads as a sibling only
/// when there are more such names than cuts.
///
/// A name as wide as `width` is cut too: its mark stands for the hidden text
/// beside it ([`cut_label`]).
fn cut_family(names: &[String], width: usize) -> Vec<Vec<Piece>> {
    let family: Vec<Vec<Glyph<'_>>> = names.iter().map(|name| glyphs_of(name)).collect();
    let mut taken: Vec<String> = Vec::new();
    names
        .iter()
        .zip(&family)
        .map(|(name, glyphs)| {
            if visible_width(name) < width {
                return pieces_of(glyphs, &vec![true; glyphs.len()]);
            }
            let siblings: Vec<&[Glyph<'_>]> = family
                .iter()
                .filter(|other| *other != glyphs)
                .map(Vec::as_slice)
                .collect();
            let ticket = ticket_glyphs(name, glyphs);
            let differences = || keep_differences(glyphs, &siblings, ticket, width);
            let cuts = || {
                once_with(|| middle_cut(name, glyphs, &SegPart::Name, width))
                    .chain(once_with(differences))
                    .chain(other_cuts(glyphs, ticket, width))
                    .filter(|kept| kept.contains(&false))
            };
            let good = cuts().find(|kept| {
                !siblings
                    .iter()
                    .any(|sibling| could_read_as(glyphs, kept, sibling))
            });
            let kept = good.unwrap_or_else(|| {
                let kept = cuts()
                    .find(|kept| !taken.contains(&cut_text(glyphs, kept)))
                    .unwrap_or_else(differences);
                taken.push(cut_text(glyphs, &kept));
                kept
            });
            pieces_of(glyphs, &kept)
        })
        .collect()
}

/// One character of a name with the zero-width characters after it. A cut
/// shows or hides it whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Glyph<'a> {
    text: &'a str,
    cols: usize,
}

fn glyphs_of(name: &str) -> Vec<Glyph<'_>> {
    let mut starts: Vec<usize> = name
        .char_indices()
        .filter(|(at, ch)| *at == 0 || char_cols(*ch) > 0)
        .map(|(at, _)| at)
        .collect();
    starts.push(name.len());
    starts
        .windows(2)
        .map(|ends| &name[ends[0]..ends[1]])
        .map(|text| Glyph {
            text,
            cols: visible_width(text),
        })
        .collect()
}

/// Glyphs of `name` up to the end of its ticket id, `0` without one.
fn ticket_glyphs(name: &str, glyphs: &[Glyph<'_>]) -> usize {
    let Some(ticket) = extract_ticket_id(name) else {
        return 0;
    };
    let end = name.find(ticket).map_or(0, |at| at + ticket.len());
    let mut bytes = 0;
    glyphs
        .iter()
        .take_while(|glyph| {
            bytes += glyph.text.len();
            bytes <= end
        })
        .count()
}

fn cols_of(glyphs: &[Glyph<'_>]) -> usize {
    glyphs.iter().map(|glyph| glyph.cols).sum()
}

/// The glyphs a cut of `name` in the middle keeps in `width` columns.
///
/// The start and the end share the columns. The start keeps a ticket id
/// whole, and the end keeps the extension of a file name, each when it
/// fits.
fn middle_cut(name: &str, glyphs: &[Glyph<'_>], part: &SegPart, width: usize) -> Vec<bool> {
    let keep = width - 1;
    let mut end = keep / 2;
    let ticket = cols_of(&glyphs[..ticket_glyphs(name, glyphs)]);
    if ticket <= keep {
        end = end.min(keep - ticket);
    }
    if *part == SegPart::FileName {
        let extension = name.rfind('.').map_or(0, |dot| visible_width(&name[dot..]));
        if extension < keep {
            end = end.max(extension);
        }
    }
    let start = keep - end;
    let cols = cols_of(glyphs);
    let mut col = 0;
    glyphs
        .iter()
        .map(|glyph| {
            let from = col;
            col += glyph.cols;
            col <= start || from >= cols - end
        })
        .collect()
}

/// The glyphs of a name to keep in `width` columns so that it shows where
/// it departs from each of `siblings`.
///
/// Those glyphs come first, then the ticket id (the first `ticket` glyphs)
/// and the last glyph. What is left goes in turn to the text after each of
/// those places and to the end of the name.
fn keep_differences(
    glyphs: &[Glyph<'_>],
    siblings: &[&[Glyph<'_>]],
    ticket: usize,
    width: usize,
) -> Vec<bool> {
    let last = glyphs.len() - 1;
    let mut places: Vec<Range<usize>> = siblings
        .iter()
        .map(|sibling| difference(glyphs, sibling))
        .filter(|place| !place.is_empty())
        .collect();
    places.sort_unstable_by_key(|place| (place.start, place.end));
    places.dedup();
    let mut kept = vec![false; glyphs.len()];
    let wanted = places.iter().cloned().flatten();
    for index in wanted.chain(0..ticket).chain([last]) {
        keep_glyph(&mut kept, index, glyphs, width);
    }
    loop {
        let mut grew = false;
        for place in &places {
            let next = (place.start..=last).find(|index| !kept[*index]);
            grew |= next.is_some_and(|index| keep_glyph(&mut kept, index, glyphs, width));
        }
        let before_end = (0..=last).rev().find(|index| !kept[*index]);
        grew |= before_end.is_some_and(|index| keep_glyph(&mut kept, index, glyphs, width));
        if !grew {
            return kept;
        }
    }
}

/// The glyphs of `name` that show it is not `sibling`: the first one that
/// differs. When the text up to there repeats at the end of the shared
/// tail (`step-1-` beside `step-11-`), the whole repeat, since a part of it
/// reads the same in both names. Empty when `sibling` starts with `name`.
fn difference(name: &[Glyph<'_>], sibling: &[Glyph<'_>]) -> Range<usize> {
    let shared = |pairs: &mut dyn Iterator<Item = (&Glyph<'_>, &Glyph<'_>)>| {
        pairs.take_while(|(a, b)| a == b).count()
    };
    let start = shared(&mut name.iter().zip(sibling));
    let end = shared(&mut name.iter().rev().zip(sibling.iter().rev()));
    let before_tail = (name.len() - end).saturating_sub(1);
    before_tail.min(start)..(start + 1).min(name.len())
}

/// Cuts of a name to `width` columns that keep its start, one more stretch,
/// and its end, then the same with a longer stretch in place of the end.
///
/// Starts that hold the ticket id (the first `ticket` glyphs) come before
/// shorter ones.
fn other_cuts<'a>(
    glyphs: &'a [Glyph<'a>],
    ticket: usize,
    width: usize,
) -> impl Iterator<Item = Vec<bool>> + 'a {
    let count = glyphs.len();
    [3, 0].into_iter().flat_map(move |end| {
        (ticket..count)
            .chain(0..ticket)
            .filter_map(move |start| {
                // A mark on each side of the stretch.
                let shown = cols_of(&glyphs[..start]) + cols_of(&glyphs[count - end.min(count)..]);
                Some((start, width.checked_sub(shown + 2)?))
            })
            .flat_map(move |(start, room)| {
                (start + 1..count.saturating_sub(end)).map(move |from| {
                    let mut left = room;
                    let stretch = glyphs[from..]
                        .iter()
                        .take_while(|glyph| {
                            let fits = glyph.cols <= left;
                            left = left.saturating_sub(glyph.cols);
                            fits
                        })
                        .count();
                    (0..count)
                        .map(|index| {
                            index < start
                                || (from..from + stretch).contains(&index)
                                || index >= count - end
                        })
                        .collect()
                })
            })
    })
}

/// Keep the glyph at `index` too when the text then still fits in `width`
/// columns.
fn keep_glyph(kept: &mut [bool], index: usize, glyphs: &[Glyph<'_>], width: usize) -> bool {
    let was = std::mem::replace(&mut kept[index], true);
    if !fits(kept, glyphs, width) {
        kept[index] = was;
    }
    kept[index] && !was
}

/// Whether the `kept` glyphs and their marks fit in `width` columns.
fn fits(kept: &[bool], glyphs: &[Glyph<'_>], width: usize) -> bool {
    // A gap of any width costs the one column of its mark.
    let marks = kept.chunk_by(|a, b| a == b).filter(|run| !run[0]).count();
    let shown: usize = kept
        .iter()
        .zip(glyphs)
        .filter(|(kept, _)| **kept)
        .map(|(_, glyph)| glyph.cols)
        .sum();
    shown + marks <= width
}

/// Whether some cut of `sibling`, or the whole of it, reads as the `kept`
/// glyphs of a name with a mark for each gap.
fn could_read_as(glyphs: &[Glyph<'_>], kept: &[bool], sibling: &[Glyph<'_>]) -> bool {
    // Where in `sibling` the text after the runs so far can start.
    let mut at = 0;
    let mut index = 0;
    let mut after_gap = false;
    for run in kept.chunk_by(|a, b| a == b) {
        let text = &glyphs[index..index + run.len()];
        index += run.len();
        if !run[0] {
            // A mark stands for one glyph or more.
            at += 1;
            after_gap = true;
            continue;
        }
        let rest = sibling.get(at..).unwrap_or(&[]);
        let found = if index == glyphs.len() && after_gap {
            rest.ends_with(text).then(|| rest.len() - text.len())
        } else if after_gap {
            rest.windows(text.len()).position(|window| window == text)
        } else {
            rest.starts_with(text).then_some(0)
        };
        let Some(found) = found else {
            return false;
        };
        at += found + text.len();
    }
    at <= sibling.len()
}

/// The text of the `kept` glyphs with a mark for each gap.
fn cut_text(glyphs: &[Glyph<'_>], kept: &[bool]) -> String {
    let mut text = String::new();
    for (index, glyph) in glyphs.iter().enumerate() {
        if kept[index] {
            text.push_str(glyph.text);
        } else if index == 0 || kept[index - 1] {
            text.push_str(ELLIPSIS);
        }
    }
    text
}

/// The pieces of a text for its `kept` glyphs, in columns.
fn pieces_of(glyphs: &[Glyph<'_>], kept: &[bool]) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut col = 0;
    for (glyph, keep) in glyphs.iter().zip(kept) {
        let end = col + glyph.cols;
        match pieces.last_mut() {
            Some(Piece::Keep(range)) if *keep => range.end = end,
            Some(Piece::Cut(_)) if !keep => {}
            _ if *keep => pieces.push(Piece::Keep(col..end)),
            _ => pieces.push(Piece::Cut(col)),
        }
        col = end;
    }
    pieces
}

#[cfg(test)]
mod tests;
