//! Branch/sync classification and string helpers.

use std::collections::BTreeMap;

use crate::snapshot::{CheckoutKind, RepoSnapshot, SyncStatus};

pub const DETACHED_HEAD_BRANCH: &str = "HEAD (detached)";
/// Porcelain-parse failure. Not a `refs/heads` name.
pub const UNKNOWN_HEAD_BRANCH: &str = "(unknown)";
/// Sync note of a checkout whose `git status` failed.
pub const STATUS_FAILED_NOTE: &str = "status failed";
/// Sync note of a branch whose upstream no longer exists ([`SyncStatus::Gone`]).
pub const UPSTREAM_GONE_NOTE: &str = "upstream gone";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchKind {
    Default,
    Feature,
    Bugfix,
    Chore,
    Release,
    Unknown,
}

/// Normalize a user-supplied repo filter to a workspace-relative path.
pub fn normalize_filter_repo(arg: &str) -> String {
    let mut s = arg.trim().replace('\\', "/");
    while s.starts_with("./") {
        s = s[2..].to_string();
    }
    while s.starts_with('/') {
        s = s[1..].to_string();
    }
    while s.ends_with('/') {
        s.pop();
    }
    s
}

/// True when workspace-relative `path` is `entry` or sits under it.
///
/// Both sides are normalized workspace-relative paths (`/` separators, no
/// leading `./`, no trailing `/`). The match is by whole path segments:
/// entry `tmp` matches `tmp` and `tmp/x/y`, never `tmpfoo`. An empty entry
/// matches nothing. Config `hiddenPaths` and `ignoredPaths` use this rule.
pub fn path_is_at_or_under(path: &str, entry: &str) -> bool {
    if entry.is_empty() {
        return false;
    }
    match path.strip_prefix(entry) {
        Some(rest) => rest.is_empty() || rest.starts_with('/'),
        None => false,
    }
}

/// True when `path` is at or under any of `entries`. See [`path_is_at_or_under`].
pub fn path_is_under_any<S: AsRef<str>>(path: &str, entries: &[S]) -> bool {
    entries
        .iter()
        .any(|entry| path_is_at_or_under(path, entry.as_ref()))
}

/// Branch names [`is_default_branch`] treats as the default with no
/// override, in the order a lookup of the default branch tries them.
pub const DEFAULT_BRANCH_NAMES: [&str; 3] = ["main", "master", "develop"];

pub fn is_default_branch(branch: &str, override_name: Option<&str>) -> bool {
    if let Some(name) = override_name {
        return branch == name;
    }
    DEFAULT_BRANCH_NAMES.contains(&branch)
}

/// Branch-name prefixes that pick a [`BranchKind`] with no config.
///
/// Config `branchPrefixes` adds to this list (see [`get_branch_kind`]).
pub const BUILTIN_BRANCH_PREFIXES: [(&str, BranchKind); 6] = [
    ("feature/", BranchKind::Feature),
    ("bugfix/", BranchKind::Bugfix),
    ("fix/", BranchKind::Bugfix),
    ("hotfix/", BranchKind::Bugfix),
    ("chore/", BranchKind::Chore),
    ("release/", BranchKind::Release),
];

/// `branch` with no branch-kind prefix ([`BUILTIN_BRANCH_PREFIXES`]). A
/// branch that is only the prefix, or has none, is unchanged.
pub fn branch_without_kind(branch: &str) -> &str {
    BUILTIN_BRANCH_PREFIXES
        .iter()
        .find_map(|(prefix, _)| branch.strip_prefix(prefix))
        .filter(|rest| !rest.is_empty())
        .unwrap_or(branch)
}

/// Config `branchPrefixes`: branch-name prefix → [`BranchKind`].
pub type BranchPrefixes = BTreeMap<String, BranchKind>;

/// Classify `branch` for the plain report.
///
/// The default-branch check ([`is_default_branch`]) comes first. Then the
/// longest prefix of `branch` among `prefixes` (config `branchPrefixes`) and
/// [`BUILTIN_BRANCH_PREFIXES`] picks the kind; on an equal prefix the
/// configured entry wins. The match is a case-sensitive `starts_with`. No
/// match is [`BranchKind::Unknown`].
pub fn get_branch_kind(
    branch: &str,
    override_name: Option<&str>,
    prefixes: &BranchPrefixes,
) -> BranchKind {
    if is_default_branch(branch, override_name) {
        return BranchKind::Default;
    }
    let configured = prefixes
        .iter()
        .map(|(prefix, kind)| (prefix.as_str(), *kind));
    configured
        .chain(BUILTIN_BRANCH_PREFIXES)
        .filter(|(prefix, _)| branch.starts_with(prefix))
        // `>=` keeps the earlier entry on a tie, and configured entries come first.
        .reduce(|best, next| {
            if best.0.len() >= next.0.len() {
                best
            } else {
                next
            }
        })
        .map_or(BranchKind::Unknown, |(_, kind)| kind)
}

pub fn get_branch_priority(branch: &str) -> i32 {
    match branch {
        "main" => 1,
        "master" => 2,
        "develop" => 3,
        _ => 4,
    }
}

pub fn get_sync_priority(status: SyncStatus) -> i32 {
    match status {
        SyncStatus::UpToDate => 0,
        SyncStatus::NoUpstream => 1,
        SyncStatus::Gone => 2,
        SyncStatus::Behind => 3,
        SyncStatus::Ahead => 4,
        SyncStatus::Diverged => 5,
    }
}

/// Verbose-table badge of `branch`; `prefixes` is config `branchPrefixes`
/// (see [`get_branch_kind`]).
pub fn get_branch_emoji(branch: &str, prefixes: &BranchPrefixes) -> &'static str {
    if branch == "main" || branch == "master" {
        return "🔥";
    }
    match get_branch_kind(branch, None, prefixes) {
        BranchKind::Feature => "🚧",
        BranchKind::Bugfix => "🐛",
        BranchKind::Chore => "🔧",
        BranchKind::Release => "🚀",
        _ => "🌿",
    }
}

pub fn is_attention_sync_note(note: &str) -> bool {
    note == "no commits yet" || note == STATUS_FAILED_NOTE
}

pub fn is_detached_head_branch(branch: &str) -> bool {
    branch.is_empty()
        || branch == DETACHED_HEAD_BRANCH
        || branch == "HEAD"
        || branch == "(detached)"
}

/// True when `name` is a real local branch, not detached / `(unknown)`.
pub fn is_counted_local_branch(name: &str) -> bool {
    !is_detached_head_branch(name) && name != UNKNOWN_HEAD_BRANCH
}

pub fn extract_ticket_id(branch: &str) -> Option<&str> {
    let bytes = branch.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_uppercase() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_uppercase() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'-' {
                let digits_start = i + 1;
                i += 1;
                let mut digits = 0;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    digits += 1;
                    i += 1;
                }
                if digits > 0 {
                    return Some(&branch[start..i]);
                }
                i = digits_start;
                continue;
            }
            continue;
        }
        i += 1;
    }
    None
}

/// Plain-report merge mark after a non-default branch name.
///
/// `Some(true)` is merged (strict ancestor of the default tip). `Some(false)`
/// is still open, including HEAD equal to that tip (just-created).
pub fn format_merge_mark(merged: Option<bool>) -> &'static str {
    match merged {
        Some(true) => " ✅",
        Some(false) => " 🌱",
        None => "",
    }
}

pub fn format_checkout_repo_label(snapshot: &RepoSnapshot) -> String {
    if snapshot.checkout_kind == CheckoutKind::Linked {
        format!("🔗 {}", snapshot.repo)
    } else {
        snapshot.repo.clone()
    }
}

pub fn format_branch_with_merge(label: &str, merged: Option<bool>) -> String {
    format!("{label}{}", format_merge_mark(merged))
}

pub fn sorted_unique(repos: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = repos.into_iter().filter(|s| !s.is_empty()).collect();
    out.sort();
    out.dedup();
    out
}

pub fn compare_repo_paths_for_display(a: &RepoSnapshot, b: &RepoSnapshot) -> std::cmp::Ordering {
    let a_primary = a.primary_repo.as_deref().unwrap_or(&a.repo);
    let b_primary = b.primary_repo.as_deref().unwrap_or(&b.repo);
    a_primary
        .cmp(b_primary)
        .then_with(|| {
            let a_linked = i32::from(a.checkout_kind == CheckoutKind::Linked);
            let b_linked = i32::from(b.checkout_kind == CheckoutKind::Linked);
            a_linked.cmp(&b_linked)
        })
        .then_with(|| a.repo.cmp(&b.repo))
}

/// Terminal display width.
///
/// The PR state marks `✓` (U+2713) and `✕` (U+2715) are one column: they
/// have no emoji form, so every terminal draws them narrow, as
/// `unicode-width` and ratatui count them. The rest of that dingbat block
/// counts as two, including `✔` and `✖`, which have emoji forms.
pub fn visible_width(value: &str) -> usize {
    let mut width = 0;
    for ch in value.chars() {
        let code = ch as u32;
        if code == 0xfe0f || code == 0x200d {
            continue;
        }
        let text_mark = matches!(code, 0x2713 | 0x2715);
        let wide = !text_mark
            && ((0x1100..=0x115f).contains(&code)
                || code == 0x2329
                || code == 0x232a
                || (0x2190..=0x21ff).contains(&code)
                || (0x2300..=0x23ff).contains(&code)
                || (0x2600..=0x27bf).contains(&code)
                || (0x2b00..=0x2bff).contains(&code)
                || (0x2e80..=0xa4cf).contains(&code)
                || (0xac00..=0xd7a3).contains(&code)
                || (0xf900..=0xfaff).contains(&code)
                || (0xfe10..=0xfe19).contains(&code)
                || (0xfe30..=0xfe6f).contains(&code)
                || (0xff00..=0xff60).contains(&code)
                || (0xffe0..=0xffe6).contains(&code)
                || (0x1f000..=0x1faff).contains(&code));
        width += if wide { 2 } else { 1 };
    }
    width
}

pub fn sanitize_path(p: &str) -> String {
    p.chars()
        .filter(|c| {
            let code = *c as u32;
            code >= 0x20 && code != 0x7f
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_state_marks_are_one_column_and_emoji_capable_dingbats_stay_wide() {
        assert_eq!(visible_width("✓"), 1);
        assert_eq!(visible_width("✕ #318"), 6);
        // Emoji forms keep their two columns, with or without U+FE0F.
        for wide in ["✔", "✖", "✔\u{fe0f}", "✖\u{fe0f}", "☔"] {
            assert_eq!(visible_width(wide), 2, "{wide:?}");
        }
    }

    #[test]
    fn normalize_strips_dot_slash_and_trailing_slash() {
        assert_eq!(normalize_filter_repo("./app/"), "app");
        assert_eq!(normalize_filter_repo("notes"), "notes");
    }

    #[test]
    fn path_match_is_by_whole_segments() {
        assert!(path_is_at_or_under("tmp", "tmp"));
        assert!(path_is_at_or_under("tmp/x/y", "tmp"));
        assert!(path_is_at_or_under("vendor/lib", "vendor/lib"));
        assert!(!path_is_at_or_under("tmpfoo", "tmp"));
        assert!(!path_is_at_or_under("tmpfoo/x", "tmp"));
        assert!(!path_is_at_or_under("app/tmp", "tmp"), "never a bare name");
        assert!(!path_is_at_or_under("tmp", "tmp/x"));
        assert!(!path_is_at_or_under("tmp", ""));
        assert!(path_is_under_any("tmp/x", &["notes", "tmp"]));
        assert!(!path_is_under_any::<&str>("tmp/x", &[]));
    }

    #[test]
    fn ticket_id_from_branch() {
        assert_eq!(
            extract_ticket_id("feature/ABCD-1234-rust-cli"),
            Some("ABCD-1234")
        );
        assert_eq!(extract_ticket_id("main"), None);
    }

    #[test]
    fn default_branch_override_wins() {
        assert!(!is_default_branch("main", Some("develop")));
        assert!(is_default_branch("develop", Some("develop")));
    }

    fn prefixes(entries: &[(&str, BranchKind)]) -> BranchPrefixes {
        entries
            .iter()
            .map(|(prefix, kind)| (prefix.to_string(), *kind))
            .collect()
    }

    #[test]
    fn built_in_prefixes_classify_with_no_config() {
        let none = BranchPrefixes::new();
        let cases = [
            ("feature/x", BranchKind::Feature, "🚧"),
            ("bugfix/x", BranchKind::Bugfix, "🐛"),
            ("fix/x", BranchKind::Bugfix, "🐛"),
            ("hotfix/x", BranchKind::Bugfix, "🐛"),
            ("chore/x", BranchKind::Chore, "🔧"),
            ("release/x", BranchKind::Release, "🚀"),
            ("spike/x", BranchKind::Unknown, "🌿"),
            ("Fix/x", BranchKind::Unknown, "🌿"),
            ("main", BranchKind::Default, "🔥"),
        ];
        for (branch, kind, emoji) in cases {
            assert_eq!(get_branch_kind(branch, None, &none), kind, "{branch}");
            assert_eq!(get_branch_emoji(branch, &none), emoji, "{branch}");
        }
    }

    #[test]
    fn configured_prefix_adds_a_kind() {
        let config = prefixes(&[("spike/", BranchKind::Feature)]);
        assert_eq!(
            get_branch_kind("spike/x", None, &config),
            BranchKind::Feature
        );
        assert_eq!(get_branch_emoji("spike/x", &config), "🚧");
        assert_eq!(
            get_branch_kind("fix/x", None, &config),
            BranchKind::Bugfix,
            "built-ins keep working beside config"
        );
    }

    #[test]
    fn longest_prefix_wins_and_config_wins_a_tie() {
        let config = prefixes(&[
            ("feature/docs/", BranchKind::Chore),
            ("hotfix/", BranchKind::Release),
        ]);
        assert_eq!(
            get_branch_kind("feature/docs/readme", None, &config),
            BranchKind::Chore,
            "longer configured prefix beats built-in feature/"
        );
        assert_eq!(
            get_branch_kind("feature/login", None, &config),
            BranchKind::Feature
        );
        assert_eq!(
            get_branch_kind("hotfix/x", None, &config),
            BranchKind::Release,
            "equal configured prefix remaps a built-in"
        );
        assert_eq!(
            get_branch_kind("main", None, &config),
            BranchKind::Default,
            "default check comes first"
        );
    }
}
