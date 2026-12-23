//! What a list row shows of a label that is wider than its row.
//!
//! The workspace tree, the commit-file and compare lists, the folder
//! summary, and the Explorer tree all paint their labels through
//! [`label_view`]. A cut always shows [`ELLIPSIS`], and the start and the
//! end of a name outlast its middle, so two long names that share a ticket
//! or a folder stay tellable apart. All widths are display columns.

use std::ops::Range;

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

/// How the name of one checkout relates to the names of its siblings
/// ([`checkout_names`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckoutName {
    /// Columns of the branch-kind prefix a narrow row drops. `0` for a name
    /// with none, and for a name that equals a sibling's without it.
    kind_cols: usize,
    /// What the name, less `kind_cols`, shares with each sibling.
    siblings: Vec<SharedCols>,
}

/// Columns two names have in common.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SharedCols {
    /// At the start: the names differ at this column.
    start: usize,
    /// At the end.
    end: usize,
}

/// The [`CheckoutName`] of each of `names`, the labels of sibling checkouts.
pub fn checkout_names(names: &[&str]) -> Vec<CheckoutName> {
    let shown: Vec<&str> = names
        .iter()
        .map(|name| {
            let bare = branch_without_kind(name);
            let ambiguous = names
                .iter()
                .any(|other| other != name && branch_without_kind(other) == bare);
            if ambiguous {
                name
            } else {
                bare
            }
        })
        .collect();
    names
        .iter()
        .zip(&shown)
        .map(|(name, text)| CheckoutName {
            kind_cols: visible_width(name) - visible_width(text),
            siblings: shown
                .iter()
                .filter(|other| *other != text)
                .map(|other| SharedCols {
                    start: shared_cols(text.chars(), other.chars()),
                    end: shared_cols(text.chars().rev(), other.chars().rev()),
                })
                .collect(),
        })
        .collect()
}

/// Columns of the characters `a` and `b` have in common before they differ.
fn shared_cols(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
    a.zip(b)
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| char_cols(ch))
        .sum()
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

/// Cut `name` in the middle, to `width` columns with the mark.
///
/// The start and the end share the columns. The start keeps a ticket id
/// whole, and the end keeps the extension of a file name, each when it
/// fits. A checkout name that would then read as a sibling's shows the
/// columns where they differ instead ([`keep_differences`]).
fn cut_name(name: &str, part: &SegPart, width: usize) -> Vec<Piece> {
    let keep = width - 1;
    let ticket = ticket_end_col(name).filter(|cols| *cols <= keep);
    let mut end = keep / 2;
    if let Some(ticket) = ticket {
        end = end.min(keep - ticket);
    }
    if *part == SegPart::FileName {
        let extension = name.rfind('.').map_or(0, |dot| visible_width(&name[dot..]));
        if extension < keep {
            end = end.max(extension);
        }
    }
    let start = keep - end;
    let cols = visible_width(name);
    if let SegPart::Checkout(checkout) = part {
        let siblings = &checkout.siblings;
        if siblings.iter().any(|s| s.start >= start && s.end >= end) {
            return pieces_of(
                name,
                &keep_differences(cols, siblings, ticket.unwrap_or(0), width),
            );
        }
    }
    let mut kept = vec![false; cols];
    kept[..start].fill(true);
    kept[cols - end..].fill(true);
    pieces_of(name, &kept)
}

/// Column after the ticket id in `name`.
fn ticket_end_col(name: &str) -> Option<usize> {
    let ticket = extract_ticket_id(name)?;
    let at = name.find(ticket)?;
    Some(visible_width(&name[..at + ticket.len()]))
}

/// Columns of a name `cols` wide to keep in `width` columns so that it
/// reads different from each of `siblings`.
///
/// Every column where the name departs from a sibling comes first, then the
/// ticket id (the first `ticket` columns) and the last column. What is left
/// goes in turn to the text after each of those columns and to the end of
/// the name.
fn keep_differences(
    cols: usize,
    siblings: &[SharedCols],
    ticket: usize,
    width: usize,
) -> Vec<bool> {
    let mut kept = vec![false; cols];
    let mut points: Vec<usize> = siblings
        .iter()
        .map(|sibling| sibling.start)
        .filter(|col| *col < cols)
        .collect();
    points.sort_unstable();
    points.dedup();
    for col in points.iter().copied().chain(0..ticket).chain([cols - 1]) {
        keep_col(&mut kept, col, width);
    }
    loop {
        let mut grew = false;
        for &point in &points {
            let next = (point..cols).find(|col| !kept[*col]);
            grew |= next.is_some_and(|col| keep_col(&mut kept, col, width));
        }
        let before_end = (0..cols).rev().find(|col| !kept[*col]);
        grew |= before_end.is_some_and(|col| keep_col(&mut kept, col, width));
        if !grew {
            return kept;
        }
    }
}

/// Keep `col` too when the text then still fits in `width` columns.
fn keep_col(kept: &mut [bool], col: usize, width: usize) -> bool {
    let was = std::mem::replace(&mut kept[col], true);
    // A gap of any width costs the one column of its mark.
    let marks = kept.chunk_by(|a, b| a == b).filter(|run| !run[0]).count();
    if kept.iter().filter(|kept| **kept).count() + marks > width {
        kept[col] = was;
    }
    kept[col] && !was
}

/// The pieces of `text` for its `kept` columns. A wide glyph shows only
/// when all its columns do.
fn pieces_of(text: &str, kept: &[bool]) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut col = 0;
    for ch in text.chars() {
        let end = col + char_cols(ch);
        let keep = kept[col..end].iter().all(|kept| *kept);
        match pieces.last_mut() {
            // A zero-width character belongs to the glyph before it.
            Some(_) if end == col => {}
            Some(Piece::Keep(range)) if keep => range.end = end,
            Some(Piece::Cut(_)) if !keep => {}
            _ if keep => pieces.push(Piece::Keep(col..end)),
            _ => pieces.push(Piece::Cut(col)),
        }
        col = end;
    }
    pieces
}

#[cfg(test)]
mod tests;
