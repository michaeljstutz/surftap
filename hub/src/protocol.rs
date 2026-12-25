use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RootRole {
    Bar,
    Other,
    Menu,
    Mobile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BookmarkKind {
    Bookmark,
    Folder,
    Separator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub index: u32,
    pub kind: BookmarkKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<RootRole>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_added: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<BookmarkNode>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccessMode {
    Off,
    Manual,
    PreAccept,
    AutoAccept,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnlockDuration {
    #[serde(rename = "1m")]
    OneMinute,
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "10m")]
    TenMinutes,
    #[serde(rename = "30m")]
    ThirtyMinutes,
    #[serde(rename = "1h")]
    OneHour,
}

impl UnlockDuration {
    pub const fn as_secs(self) -> u64 {
        match self {
            Self::OneMinute => 60,
            Self::FiveMinutes => 300,
            Self::TenMinutes => 600,
            Self::ThirtyMinutes => 1_800,
            Self::OneHour => 3_600,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetIdentity {
    pub instance_id: String,
    pub machine: String,
    pub browser: String,
    pub profile: String,
    pub slug: String,
    pub display_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub access_mode: AccessMode,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// Folds case, whitespace, hyphens, and underscores so natural labels like
/// "Mac Mini", "mac-mini", and "macmini" resolve to the same lookup key.
pub fn normalize_target_key(input: &str) -> String {
    input
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct RoutingFixture {
        normalization_cases: Vec<NormCase>,
        sample_target: TargetIdentity,
        unlock_durations: Vec<UnlockDuration>,
    }

    #[derive(Deserialize)]
    struct NormCase {
        input: String,
        expected: String,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct BookmarkFixture {
        root_bar: BookmarkNode,
    }

    #[test]
    fn target_routing_fixture_matches_rust_types() {
        let raw = include_str!("../../protocol/fixtures/target-routing.json");
        let fixture: RoutingFixture =
            serde_json::from_str(raw).expect("target-routing.json must deserialize");

        for case in fixture.normalization_cases {
            assert_eq!(normalize_target_key(&case.input), case.expected);
        }

        assert_eq!(fixture.sample_target.slug, "mac-mini/brave/main");
        assert_eq!(fixture.sample_target.access_mode, AccessMode::Manual);
        assert_eq!(fixture.unlock_durations.len(), 5);
        assert_eq!(fixture.unlock_durations[0].as_secs(), 60);
        assert_eq!(fixture.unlock_durations[4].as_secs(), 3_600);
    }

    #[test]
    fn bookmark_node_fixture_matches_rust_types() {
        let raw = include_str!("../../protocol/fixtures/bookmark-node.json");
        let fixture: BookmarkFixture =
            serde_json::from_str(raw).expect("bookmark-node.json must deserialize");

        assert_eq!(fixture.root_bar.role, Some(RootRole::Bar));
        assert_eq!(fixture.root_bar.kind, BookmarkKind::Folder);
        let daily = &fixture.root_bar.children.as_ref().unwrap()[0];
        assert_eq!(daily.path, "/bar/Daily");
        let leaf = &daily.children.as_ref().unwrap()[0];
        assert_eq!(leaf.kind, BookmarkKind::Bookmark);
        assert_eq!(leaf.url.as_deref(), Some("https://example.com/"));
    }
}
