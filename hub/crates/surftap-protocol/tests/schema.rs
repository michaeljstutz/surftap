use std::{env, fs, path::Path};

use surftap_protocol::protocol_schema;

const SCHEMA_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../protocol/schema/protocol.schema.json"
);

/// Fails when the committed schema drifts from the Rust types. Regenerate with
/// `mise run protocol:generate`.
#[test]
fn committed_schema_matches_types() {
    let generated = serde_json::to_string_pretty(&protocol_schema()).unwrap() + "\n";
    let path = Path::new(SCHEMA_PATH);

    if env::var("SURFTAP_UPDATE_SCHEMA").as_deref() == Ok("1") {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, &generated).unwrap();
        return;
    }

    let committed = fs::read_to_string(path).unwrap_or_default();
    assert!(
        committed == generated,
        "protocol/schema/protocol.schema.json is out of date; run `mise run protocol:generate`"
    );
}
