use super::super::icons::IconKind;
use super::super::tree::SegRole;
use super::*;

fn seg(text: &str, part: SegPart) -> TextSeg {
    TextSeg {
        text: text.into(),
        role: SegRole::File,
        hex: None,
        bold: false,
        dim: false,
        icon: None,
        part,
    }
}

fn icon(text: &str) -> TextSeg {
    TextSeg {
        icon: Some(IconKind::Branch),
        ..seg(text, SegPart::Name)
    }
}

fn text(segs: &[TextSeg]) -> String {
    segs.iter().map(|seg| seg.text.as_str()).collect()
}

fn view(segs: &[TextSeg], width: usize) -> String {
    text(&label_view(segs, 0, width))
}

/// The label of each checkout of one family in `width` columns.
fn checkouts(names: &[&str], width: usize) -> Vec<String> {
    checkout_names(names)
        .into_iter()
        .zip(names)
        .map(|(name, text)| view(&[seg(text, SegPart::Checkout(name))], width))
        .collect()
}

#[test]
fn a_label_that_fits_is_unchanged() {
    let name = "feature/ABC-123-invoice-export-csv";
    assert_eq!(checkouts(&[name], 34), [name]);
}

#[test]
fn a_checkout_drops_its_kind_prefix_before_it_is_cut() {
    for (name, bare) in [
        ("feature/ABC-123-invoice-export", "ABC-123-invoice-export"),
        ("bugfix/ABC-123-invoice-export", "ABC-123-invoice-export"),
        ("chore/ABC-123-invoice-export", "ABC-123-invoice-export"),
        ("release/ABC-123-invoice-export", "ABC-123-invoice-export"),
        ("hotfix/ABC-123-invoice-export", "ABC-123-invoice-export"),
    ] {
        assert_eq!(checkouts(&[name], 22), [bare]);
    }
    assert_eq!(
        checkouts(&["feature/ABC-123-invoice-monthly-export-csv"], 22),
        ["ABC-123-inv…export-csv"]
    );
}

#[test]
fn siblings_that_differ_at_the_end_keep_ticket_and_end() {
    let names = [
        "feature/ABC-123-invoice-monthly-export-as-csv",
        "feature/ABC-123-invoice-monthly-export-as-pdf",
    ];
    for (width, shown) in [
        (
            36,
            [
                "ABC-123-invoice-mo…hly-export-as-csv",
                "ABC-123-invoice-mo…hly-export-as-pdf",
            ],
        ),
        (24, ["ABC-123-invo…port-as-csv", "ABC-123-invo…port-as-pdf"]),
        (16, ["ABC-123-…-as-csv", "ABC-123-…-as-pdf"]),
    ] {
        assert_eq!(checkouts(&names, width), shown, "{width} columns");
    }
}

#[test]
fn siblings_that_differ_in_the_middle_show_where_they_differ() {
    let names = [
        "feature/ABC-123-monthly-invoice-export-for-accounts",
        "feature/ABC-123-monthly-invoice-import-for-accounts",
    ];
    for (width, shown) in [
        (
            36,
            [
                "ABC-123…-invoice-export-for-accounts",
                "ABC-123…-invoice-import-for-accounts",
            ],
        ),
        (24, ["ABC-123…export-f…ccounts", "ABC-123…import-f…ccounts"]),
        (16, ["ABC-123…expo…nts", "ABC-123…impo…nts"]),
    ] {
        assert_eq!(checkouts(&names, width), shown, "{width} columns");
    }
}

#[test]
fn siblings_that_differ_only_in_their_kind_keep_it() {
    let names = [
        "feature/ABC-123-invoice-export-csv",
        "bugfix/ABC-123-invoice-export-csv",
    ];
    for width in [16, 24, 32] {
        let shown = checkouts(&names, width);
        assert!(
            shown[0].starts_with("feat") && shown[1].starts_with("bug"),
            "{width} columns: {shown:?}"
        );
    }
}

/// Fails when two of `names` read the same at a width from 16 columns to
/// the longest name, or when a label is wider than its room.
fn assert_siblings_read_different(names: &[&str]) {
    let longest = names.iter().map(|name| visible_width(name)).max();
    for width in 16..=longest.unwrap_or(0) {
        let shown = checkouts(names, width);
        for (index, label) in shown.iter().enumerate() {
            assert!(visible_width(label) <= width, "{width} columns: {label}");
            assert!(
                !shown[..index].contains(label),
                "{width} columns: {names:?} read {shown:?}"
            );
        }
    }
}

#[test]
fn siblings_that_repeat_a_part_of_the_name_read_different() {
    assert_siblings_read_different(&[
        "feature/ABC-123-step-1-invoice-export",
        "feature/ABC-123-step-11-invoice-export",
    ]);
    assert_siblings_read_different(&[
        "feature/ABC-123-report-v2-export-csv",
        "feature/ABC-123-report-v2-v2-export-csv",
    ]);
}

#[test]
fn siblings_that_differ_in_a_wide_glyph_read_different() {
    assert_siblings_read_different(&[
        "feature/ABC-123-aa界monthly-export",
        "feature/ABC-123-aa表monthly-export",
    ]);
}

#[test]
fn siblings_never_read_the_same_from_sixteen_columns() {
    let mut names = Vec::new();
    for kind in ["feature", "bugfix"] {
        for area in ["invoice", "invoices", "billing"] {
            for verb in ["export", "import"] {
                for end in ["csv", "csv-v2", "pdf"] {
                    names.push(format!("{kind}/ABC-123-{area}-monthly-{verb}-for-{end}"));
                }
            }
        }
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    assert_siblings_read_different(&names);

    let mut random = Random(0x5eed);
    for _ in 0..100 {
        let family = random.family();
        let names: Vec<&str> = family.iter().map(String::as_str).collect();
        assert_siblings_read_different(&names);
    }
}

/// Fixed-seed source of sibling names.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % limit
    }

    fn word(&mut self) -> &'static str {
        const WORDS: [&str; 12] = [
            "step-", "1", "11-", "v2-", "v2-", "export-", "monthly-", "a", "aa", "界", "表", "界界",
        ];
        WORDS[self.below(WORDS.len())]
    }

    /// 2 to 6 different branch names: one name, and copies of it with one
    /// or two words repeated, replaced, added, or removed.
    fn family(&mut self) -> Vec<String> {
        let base: Vec<&str> = (0..4 + self.below(9)).map(|_| self.word()).collect();
        let size = 2 + self.below(5);
        let mut names: Vec<String> = Vec::new();
        while names.len() < size {
            let mut words = base.clone();
            for _ in 0..self.below(3) {
                let at = self.below(words.len());
                match self.below(4) {
                    0 => words.insert(at, words[at]),
                    1 => words[at] = self.word(),
                    2 => words.insert(at, self.word()),
                    _ => {
                        words.remove(at);
                    }
                }
            }
            let kind = ["feature/", "bugfix/", ""][self.below(3)];
            let name = format!("{kind}ABC-123-{}", words.concat());
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

#[test]
fn a_file_keeps_its_extension() {
    let label = [
        icon("f "),
        seg("invoice-export.component.ts", SegPart::FileName),
    ];
    assert_eq!(view(&label, 16), "f invoice…ent.ts");
    assert_eq!(view(&label, 8), "f in….ts");
}

#[test]
fn text_beside_a_name_gives_way_first() {
    let flat = [
        icon("f "),
        seg("old-name.rs → ", SegPart::Detail),
        seg("name.rs", SegPart::FileName),
        seg("  crates/app/src", SegPart::Detail),
    ];
    assert_eq!(view(&flat, 30), "f old-name.rs → name.rs  cr…c");
    assert_eq!(view(&flat, 16), "f old…→ name.rs");
    assert_eq!(view(&flat, 9), "f nam….rs");
}

#[test]
fn a_checkout_marks_the_hidden_text_beside_it() {
    let names = ["bugfix/ABC-123-export-csv", "bugfix/ABC-123-export-pdf"];
    for (name, whole) in checkout_names(&names).into_iter().zip(names) {
        let label = [
            seg(whole, SegPart::Checkout(name)),
            seg(" · app", SegPart::Detail),
        ];
        // The name alone fills these 18 columns.
        assert!(view(&label, 18).contains('…'), "{}", view(&label, 18));
    }
}

#[test]
fn a_repo_name_outlasts_its_branch() {
    let label = [
        seg("services/api", SegPart::Name),
        seg("  ", SegPart::Branch),
        seg("feature/ABC-123-invoice-export-csv", SegPart::Branch),
    ];
    assert_eq!(view(&label, 40), "services/api  ABC-123-invoice-export-csv");
    assert_eq!(view(&label, 30), "services/api  ABC-123-…ort-csv");
    // No room for the branch: the mark still shows that there is one.
    assert_eq!(view(&label, 14), "services/api…");
    assert_eq!(view(&label, 12), "servic…s/api");
    assert_eq!(view(&label, 8), "serv…api");
}

#[test]
fn a_panned_label_is_a_window_on_the_whole_name() {
    let label = [icon("& "), seg("feature/ABC-123-export", SegPart::Branch)];
    let window = |offset| text(&label_view(&label, offset, 12));
    assert_eq!(window(0), "& ABC-123…rt");
    assert_eq!(window(2), "feature/ABC…");
    assert_eq!(window(12), "C-123-export");
}

#[test]
fn a_cut_counts_display_columns_and_never_splits_a_wide_glyph() {
    let label = [seg("界界界界界界界界", SegPart::Name)];
    assert_eq!(view(&label, 16), "界界界界界界界界");
    assert_eq!(view(&label, 11), "界界…界界");
    assert_eq!(view(&label, 10), "界界…界界");
}

#[test]
fn a_cut_keeps_the_highlight_pieces_of_a_name() {
    let hit = TextSeg {
        role: SegRole::FocusMatch,
        ..seg("ABC-123", SegPart::Name)
    };
    let label = [
        seg("app-", SegPart::Name),
        hit,
        seg("-invoice-export", SegPart::Name),
    ];
    let shown = label_view(&label, 0, 18);
    assert_eq!(text(&shown), "app-ABC-123…export");
    assert_eq!(shown[1].text, "ABC-123");
    assert_eq!(shown[1].role, SegRole::FocusMatch);
}
