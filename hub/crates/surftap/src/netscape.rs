//! Snapshots as Netscape bookmark files, the HTML format every major
//! browser imports and exports.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use surftap_protocol::{BookmarkKind, BookmarkNode, RootRole};

const HEADER: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>
<!-- This is an automatically generated file.
     It will be read and overwritten.
     DO NOT EDIT! -->
<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">
<META HTTP-EQUIV=\"Content-Security-Policy\" CONTENT=\"default-src 'none'\">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
";

/// Indentation stops growing past this depth, so a deep tree cannot make
/// every line long.
const MAX_INDENT: usize = 16;

/// The top-level folders and everything in them, in order. Managed
/// bookmarks are left out: the administrator's policy brings them back.
/// So are protected folders' stand-ins, which hold nothing.
/// Every node is written at most once, even in a malformed snapshot.
pub fn to_html(nodes: &[BookmarkNode]) -> String {
    let mut children: HashMap<&str, Vec<&BookmarkNode>> = HashMap::new();
    for node in nodes {
        if let Some(parent) = node.parent_id.as_deref() {
            children.entry(parent).or_default().push(node);
        }
    }
    for list in children.values_mut() {
        list.sort_by_key(|node| node.index);
    }
    // The top-level folders are those whose parent (the browser's own root)
    // is not in the snapshot, including ones the extension does not
    // recognize.
    let ids: HashSet<&str> = nodes.iter().map(|node| node.id.as_str()).collect();
    let roots = nodes.iter().filter(|node| {
        node.role != Some(RootRole::Managed)
            && node
                .parent_id
                .as_deref()
                .is_none_or(|parent| !ids.contains(parent))
    });
    let mut written: HashSet<*const BookmarkNode> = HashSet::new();

    let mut html = String::from(HEADER);
    html.push_str("<DL><p>\n");
    // Iterative, so a deep tree cannot overflow the stack. `None` closes the
    // folder opened before it.
    let mut stack: Vec<(Option<&BookmarkNode>, usize)> =
        roots.rev().map(|node| (Some(node), 1)).collect();
    while let Some((node, depth)) = stack.pop() {
        let indent = "    ".repeat(depth.min(MAX_INDENT));
        let Some(node) = node else {
            let _ = writeln!(html, "{indent}</DL><p>");
            continue;
        };
        if !written.insert(std::ptr::from_ref(node)) || node.protected {
            continue;
        }
        match node.kind {
            BookmarkKind::Folder => {
                let flag = match node.role {
                    Some(RootRole::Bar) => " PERSONAL_TOOLBAR_FOLDER=\"true\"",
                    Some(RootRole::Other) => " UNFILED_BOOKMARKS_FOLDER=\"true\"",
                    _ => "",
                };
                let _ = writeln!(
                    html,
                    "{indent}<DT><H3{}{flag}>{}</H3>",
                    add_date(node),
                    escape(&node.title)
                );
                let _ = writeln!(html, "{indent}<DL><p>");
                stack.push((None, depth));
                // Taken, not borrowed: folders sharing an ID queue it once.
                let inside = children.remove(node.id.as_str()).unwrap_or_default();
                stack.extend(
                    inside
                        .into_iter()
                        .rev()
                        .map(|child| (Some(child), depth + 1)),
                );
            }
            BookmarkKind::Bookmark => {
                let _ = writeln!(
                    html,
                    "{indent}<DT><A HREF=\"{}\"{}>{}</A>",
                    escape(node.url.as_deref().unwrap_or_default()),
                    add_date(node),
                    escape(&node.title)
                );
            }
            BookmarkKind::Separator => {
                let _ = writeln!(html, "{indent}<HR>");
            }
        }
    }
    html.push_str("</DL><p>\n");
    html
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn add_date(node: &BookmarkNode) -> String {
    node.date_added
        .as_deref()
        .and_then(unix_seconds)
        .map(|secs| format!(" ADD_DATE=\"{secs}\""))
        .unwrap_or_default()
}

/// Seconds since 1970 for an ISO 8601 UTC time as the extension writes it,
/// such as `2026-12-26T12:00:00.000Z`.
fn unix_seconds(iso: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| iso.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || year < 1970 {
        return None;
    }
    // Days-from-civil (Howard Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::tests::node;
    use BookmarkKind::{Bookmark, Folder, Separator};

    #[test]
    fn writes_folders_bookmarks_and_separators_in_order() {
        let mut bar = node("1", "0", Folder, "Bookmarks bar", "/bar");
        bar.role = Some(RootRole::Bar);
        let mut managed = node("3", "0", Folder, "Managed", "/managed");
        managed.role = Some(RootRole::Managed);
        let mut rust = node("5", "1", Bookmark, "Rust <& \"docs\">", "/bar/Rust");
        rust.index = 1;
        rust.date_added = Some("2026-12-26T12:00:00.000Z".into());
        rust.url = Some("https://example.com/?a=1&b=\"2\"".into());
        let mut dev = node("6", "1", Folder, "Dev", "/bar/Dev");
        dev.index = 0;
        let mut sep = node("8", "1", Separator, "", "/bar/");
        sep.index = 2;
        let nodes = vec![
            bar,
            rust,
            dev,
            sep,
            node("7", "6", Bookmark, "Docs", "/bar/Dev/Docs"),
            managed,
            node("9", "3", Bookmark, "Intranet", "/managed/Intranet"),
        ];
        let html = to_html(&nodes);
        assert!(html.starts_with("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n"));
        let body = html.split_once("<H1>Bookmarks</H1>\n").unwrap().1;
        assert_eq!(
            body,
            "<DL><p>
    <DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Bookmarks bar</H3>
    <DL><p>
        <DT><H3>Dev</H3>
        <DL><p>
            <DT><A HREF=\"https://7.example/\">Docs</A>
        </DL><p>
        <DT><A HREF=\"https://example.com/?a=1&amp;b=&quot;2&quot;\" ADD_DATE=\"1798286400\">Rust &lt;&amp; &quot;docs&quot;&gt;</A>
        <HR>
    </DL><p>
</DL><p>
"
        );
    }

    #[test]
    fn leaves_out_protected_folders() {
        let mut bar = node("1", "0", Folder, "Bookmarks bar", "/bar");
        bar.role = Some(RootRole::Bar);
        let mut hidden = node("6", "1", Folder, "", "/bar/\"\"");
        hidden.protected = true;
        let mut docs = node("7", "1", Bookmark, "Docs", "/bar/Docs");
        docs.index = 1;
        let html = to_html(&[bar, hidden, docs]);
        assert!(!html.contains("<H3></H3>"), "{html}");
        assert!(html.contains(">Docs</A>"), "{html}");
    }

    #[test]
    fn keeps_unrecognized_roots_and_survives_malformed_trees() {
        let unknown = node("4", "0", Folder, "Imported", "/x-4");
        let inside = node("40", "4", Bookmark, "Kept", "/x-4/Kept");
        // A duplicate ID whose parent is itself would loop forever.
        let first = node("41", "4", Folder, "Loop", "/x-4/Loop");
        let again = node("41", "41", Folder, "Loop", "/x-4/Loop/Loop");
        let html = to_html(&[unknown, inside, first, again]);
        assert!(html.contains("<DT><H3>Imported</H3>"), "{html}");
        assert!(html.contains("<DT><A HREF=\"https://40.example/\">Kept</A>"));
        assert_eq!(
            html.matches("<H3>Loop</H3>").count(),
            2,
            "each node once: {html}"
        );

        // A long chain of folders keeps lines short.
        let mut chain = vec![node("c0", "0", Folder, "C", "/c")];
        for i in 1..200 {
            chain.push(node(
                &format!("c{i}"),
                &format!("c{}", i - 1),
                Folder,
                "C",
                "/c",
            ));
        }
        let html = to_html(&chain);
        assert_eq!(html.matches("<H3>C</H3>").count(), 200);
        assert!(html.lines().all(|line| line.len() < 100));
    }

    #[test]
    fn forbids_scripts_when_the_file_is_opened() {
        let mut bookmarklet = node("5", "1", Bookmark, "Run", "/bar/Run");
        bookmarklet.url = Some("javascript:alert(1)".into());
        let mut bar = node("1", "0", Folder, "Bar", "/bar");
        bar.role = Some(RootRole::Bar);
        let html = to_html(&[bar, bookmarklet]);
        // Kept for import, but the page's policy blocks running it.
        let policy = html
            .find("<META HTTP-EQUIV=\"Content-Security-Policy\" CONTENT=\"default-src 'none'\">")
            .unwrap();
        assert!(policy < html.find("javascript:alert(1)").unwrap());
    }

    #[test]
    fn reads_the_extension_time_format() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(unix_seconds("2000-02-29T00:00:00Z"), Some(951_782_400));
        assert_eq!(
            unix_seconds("2026-12-26T00:01:00.000Z"),
            Some(1_798_243_260)
        );
        assert_eq!(unix_seconds("yesterday"), None);
        assert_eq!(unix_seconds("2026-13-01T00:00:00Z"), None);
    }
}
