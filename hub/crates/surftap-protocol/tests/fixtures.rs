use serde::Deserialize;
use serde_json::Value;
use surftap_protocol::{
    BatchArgs, BatchOp, BatchResult, BookmarkKind, BookmarkNode, Capabilities, ExtensionMessage,
    HubMessage, MutationResult, RootRole, SnapshotData, TargetIdentity, UnlockDuration,
    normalize_target_key,
};

const TARGET_ROUTING: &str = include_str!("../../../../protocol/fixtures/target-routing.json");
const BOOKMARK_NODE: &str = include_str!("../../../../protocol/fixtures/bookmark-node.json");
const TOOL_CALLS: &str = include_str!("../../../../protocol/fixtures/tool-calls.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RoutingFixture {
    normalization_cases: Vec<NormCase>,
    sample_target: TargetIdentity,
    unlock_durations: Vec<UnlockDuration>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NormCase {
    input: String,
    expected: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BookmarkFixture {
    root_bar: BookmarkNode,
    root_other: BookmarkNode,
}

#[test]
fn normalization_cases_match() {
    let fixture: RoutingFixture =
        serde_json::from_str(TARGET_ROUTING).expect("target-routing.json must deserialize");

    for case in fixture.normalization_cases {
        assert_eq!(
            normalize_target_key(&case.input),
            case.expected,
            "input {:?}",
            case.input
        );
    }
}

#[test]
fn sample_target_round_trips() {
    let raw: Value = serde_json::from_str(TARGET_ROUTING).unwrap();
    let fixture: RoutingFixture = serde_json::from_str(TARGET_ROUTING).unwrap();

    assert_eq!(fixture.sample_target.slug, "mac-mini/brave/main");
    assert_eq!(
        serde_json::to_value(&fixture.sample_target).unwrap(),
        raw["sampleTarget"]
    );
}

#[test]
fn unlock_durations_match() {
    let raw: Value = serde_json::from_str(TARGET_ROUTING).unwrap();
    let fixture: RoutingFixture = serde_json::from_str(TARGET_ROUTING).unwrap();

    let secs: Vec<u64> = fixture
        .unlock_durations
        .iter()
        .map(|d| d.as_secs())
        .collect();
    assert_eq!(secs, [60, 300, 600, 1_800, 3_600]);
    assert_eq!(
        serde_json::to_value(&fixture.unlock_durations).unwrap(),
        raw["unlockDurations"]
    );
}

#[test]
fn bookmark_nodes_round_trip() {
    let raw: Value = serde_json::from_str(BOOKMARK_NODE).unwrap();
    let fixture: BookmarkFixture =
        serde_json::from_str(BOOKMARK_NODE).expect("bookmark-node.json must deserialize");

    assert_eq!(fixture.root_bar.role, Some(RootRole::Bar));
    assert_eq!(fixture.root_other.role, Some(RootRole::Other));
    let leaf = &fixture.root_bar.children.as_ref().unwrap()[0]
        .children
        .as_ref()
        .unwrap()[0];
    assert_eq!(leaf.kind, BookmarkKind::Bookmark);
    assert_eq!(leaf.path, "/bar/Daily/Example");

    assert_eq!(
        serde_json::to_value(&fixture.root_bar).unwrap(),
        raw["rootBar"]
    );
    assert_eq!(
        serde_json::to_value(&fixture.root_other).unwrap(),
        raw["rootOther"]
    );
}

#[test]
fn unknown_fields_are_tolerated() {
    let node = serde_json::from_str::<BookmarkNode>(
        r#"{"id":"1","parentId":null,"index":0,"kind":"folder","title":"x","path":"/x","later":1}"#,
    )
    .unwrap();
    assert_eq!(node.path, "/x");
}

#[test]
fn tool_call_messages_round_trip() {
    let raw: Value = serde_json::from_str(TOOL_CALLS).unwrap();

    let call: HubMessage = serde_json::from_value(raw["call"].clone()).unwrap();
    assert!(matches!(call, HubMessage::Call { call_id: 7, .. }));
    assert_eq!(serde_json::to_value(&call).unwrap(), raw["call"]);

    for key in [
        "callResult",
        "callError",
        "callPending",
        "status",
        "snapshotPart",
        "snapshotPartLast",
        "mutationResult",
        "notEmpty",
        "batchResult",
    ] {
        let message: ExtensionMessage = serde_json::from_value(raw[key].clone()).unwrap();
        assert_eq!(serde_json::to_value(&message).unwrap(), raw[key], "{key}");
    }

    for key in ["snapshotSaved", "snapshotFailed"] {
        let message: HubMessage = serde_json::from_value(raw[key].clone()).unwrap();
        assert_eq!(serde_json::to_value(&message).unwrap(), raw[key], "{key}");
    }

    let mutation = &raw["mutationResult"]["result"];
    let changed: MutationResult = serde_json::from_value(mutation.clone()).unwrap();
    assert_eq!(changed.node.path, "/bar/Example docs");
    assert_eq!(&serde_json::to_value(&changed).unwrap(), mutation);

    let batch: BatchArgs = serde_json::from_value(raw["batchArgs"].clone()).unwrap();
    assert!(
        matches!(&batch.operations[0], BatchOp::Create { reference: Some(r), .. } if r == "$daily")
    );
    assert_eq!(serde_json::to_value(&batch).unwrap(), raw["batchArgs"]);
    let outcome = &raw["batchResult"]["result"];
    let done: BatchResult = serde_json::from_value(outcome.clone()).unwrap();
    assert!(!done.complete);
    assert_eq!(&serde_json::to_value(&done).unwrap(), outcome);

    let data: SnapshotData = serde_json::from_value(raw["snapshotData"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&data).unwrap(), raw["snapshotData"]);
    let joined = [&raw["snapshotPart"], &raw["snapshotPartLast"]]
        .map(|part| part["data"].as_str().unwrap())
        .concat();
    assert_eq!(serde_json::from_str::<SnapshotData>(&joined).unwrap(), data);

    let result = &raw["callResult"]["result"];
    let capabilities: Capabilities = serde_json::from_value(result.clone()).unwrap();
    assert_eq!(capabilities.roots[1].role, Some(RootRole::Managed));
    assert_eq!(&serde_json::to_value(&capabilities).unwrap(), result);
}
