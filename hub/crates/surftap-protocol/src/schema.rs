use schemars::generate::SchemaSettings;
use schemars::transform::RecursiveTransform;
use schemars::{Schema, json_schema};

use crate::{
    BatchArgs, BatchResult, BookmarkNode, Capabilities, CreateArgs, DeleteArgs, ExportSnapshotArgs,
    ExtensionMessage, GetArgs, GetChildrenArgs, GetTreeArgs, HubMessage, MoveArgs, MutationResult,
    NodesResult, PolicyConfig, SearchArgs, SearchResult, SnapshotData, SnapshotResult,
    TargetIdentity, UnlockDuration, UpdateArgs,
};

/// JSON Schema for every wire type, committed as
/// `protocol/schema/protocol.schema.json`. The extension generates its types
/// and validators from that file.
pub fn protocol_schema() -> Schema {
    let mut generator = SchemaSettings::draft2020_12()
        .with_transform(RecursiveTransform(bound_uint32))
        .into_generator();
    generator.subschema_for::<ExtensionMessage>();
    generator.subschema_for::<HubMessage>();
    generator.subschema_for::<BookmarkNode>();
    generator.subschema_for::<Capabilities>();
    generator.subschema_for::<PolicyConfig>();
    generator.subschema_for::<GetTreeArgs>();
    generator.subschema_for::<GetChildrenArgs>();
    generator.subschema_for::<GetArgs>();
    generator.subschema_for::<SearchArgs>();
    generator.subschema_for::<NodesResult>();
    generator.subschema_for::<SearchResult>();
    generator.subschema_for::<ExportSnapshotArgs>();
    generator.subschema_for::<SnapshotData>();
    generator.subschema_for::<SnapshotResult>();
    generator.subschema_for::<CreateArgs>();
    generator.subschema_for::<UpdateArgs>();
    generator.subschema_for::<MoveArgs>();
    generator.subschema_for::<DeleteArgs>();
    generator.subschema_for::<MutationResult>();
    generator.subschema_for::<BatchArgs>();
    generator.subschema_for::<BatchResult>();
    generator.subschema_for::<TargetIdentity>();
    generator.subschema_for::<UnlockDuration>();
    let defs = generator.take_definitions(true);
    json_schema!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "SurfTapProtocol",
        "$defs": defs,
    })
}

/// schemars marks `u32` with an informational `format` only; add the upper
/// bound so schema validators reject what serde rejects, unless a tighter
/// `range` already set one.
fn bound_uint32(schema: &mut Schema) {
    if schema.get("format").and_then(|f| f.as_str()) == Some("uint32")
        && schema.get("maximum").is_none()
    {
        schema.insert("maximum".into(), u32::MAX.into());
    }
}
