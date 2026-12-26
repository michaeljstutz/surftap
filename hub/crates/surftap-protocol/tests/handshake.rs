use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::Deserialize;
use serde_json::json;
use surftap_protocol::{
    Capabilities, ErrorCode, ExtensionMessage, HubMessage, PROTOCOL_VERSION, RootRole, RootStorage,
    ToolErrorCode, ext_transcript, hub_id, hub_transcript, instance_id,
};

const VECTORS: &str = include_str!("../../../../protocol/fixtures/handshake-vectors.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Vectors {
    protocol_version: u32,
    rfc8032_test1: Rfc8032,
    hub: HubKey,
    extension: ExtensionKey,
    ext_nonce: String,
    hub_nonce: String,
    hub_transcript: String,
    hub_sig: String,
    ext_transcript: String,
    ext_sig: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rfc8032 {
    seed: String,
    public_key: String,
    message: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HubKey {
    seed: String,
    public_key: String,
    hub_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExtensionKey {
    seed: String,
    public_key: String,
    instance_id: String,
}

fn vectors() -> Vectors {
    serde_json::from_str(VECTORS).expect("handshake-vectors.json must deserialize")
}

fn hex<const N: usize>(s: &str) -> [u8; N] {
    HEXLOWER.decode(s.as_bytes()).unwrap().try_into().unwrap()
}

fn b64(s: &str) -> Vec<u8> {
    BASE64URL_NOPAD.decode(s.as_bytes()).unwrap()
}

fn key(seed: &str, public_key: &[u8]) -> SigningKey {
    let key = SigningKey::from_bytes(&hex(seed));
    assert_eq!(key.verifying_key().to_bytes().as_slice(), public_key);
    key
}

fn assert_signature(public_key: &[u8], message: &[u8], signature: &[u8]) {
    let verifying = VerifyingKey::from_bytes(public_key.try_into().unwrap()).unwrap();
    let signature = Signature::from_bytes(signature.try_into().unwrap());
    verifying.verify_strict(message, &signature).unwrap();
}

#[test]
fn protocol_version_matches() {
    assert_eq!(vectors().protocol_version, PROTOCOL_VERSION);
}

#[test]
fn rfc8032_vector_matches() {
    let v = vectors().rfc8032_test1;
    let public_key: [u8; 32] = hex(&v.public_key);
    let message = HEXLOWER.decode(v.message.as_bytes()).unwrap();
    let signature: [u8; 64] = hex(&v.signature);

    let signing = key(&v.seed, &public_key);
    assert_eq!(signing.sign(&message).to_bytes(), signature);
    assert_signature(&public_key, &message, &signature);
}

#[test]
fn ids_derive_from_public_keys() {
    let v = vectors();
    let hub_pk: [u8; 32] = b64(&v.hub.public_key).try_into().unwrap();
    let ext_pk: [u8; 32] = b64(&v.extension.public_key).try_into().unwrap();

    assert_eq!(hub_id(&hub_pk), v.hub.hub_id);
    assert_eq!(instance_id(&ext_pk), v.extension.instance_id);
    assert_eq!(v.extension.instance_id.len(), "tgt_".len() + 16);
}

#[test]
fn transcripts_and_signatures_match() {
    let v = vectors();
    let ext_nonce = b64(&v.ext_nonce);
    let hub_nonce = b64(&v.hub_nonce);
    let hub_pk = b64(&v.hub.public_key);
    let ext_pk = b64(&v.extension.public_key);

    let hub_t = hub_transcript(&ext_nonce, &hub_nonce, &v.extension.instance_id);
    let ext_t = ext_transcript(&ext_nonce, &hub_nonce, &v.hub.hub_id);
    assert_eq!(HEXLOWER.encode(&hub_t), v.hub_transcript);
    assert_eq!(HEXLOWER.encode(&ext_t), v.ext_transcript);

    let hub = key(&v.hub.seed, &hub_pk);
    let ext = key(&v.extension.seed, &ext_pk);
    assert_eq!(hub.sign(&hub_t).to_bytes().as_slice(), b64(&v.hub_sig));
    assert_eq!(ext.sign(&ext_t).to_bytes().as_slice(), b64(&v.ext_sig));
    assert_signature(&hub_pk, &hub_t, &b64(&v.hub_sig));
    assert_signature(&ext_pk, &ext_t, &b64(&v.ext_sig));
}

#[test]
fn transcripts_are_domain_separated() {
    let v = vectors();
    let ext_nonce = b64(&v.ext_nonce);
    let hub_nonce = b64(&v.hub_nonce);
    let id = "same";
    assert_ne!(
        hub_transcript(&ext_nonce, &hub_nonce, id),
        ext_transcript(&ext_nonce, &hub_nonce, id)
    );
}

#[test]
fn hello_round_trips() {
    let json = r#"{"type":"hello","protocolVersion":2,"instanceId":"tgt_x","extNonce":"AA","meta":{"extensionVersion":"0.0.0","browser":"brave","os":"linux"}}"#;
    let message: ExtensionMessage = serde_json::from_str(json).unwrap();
    let ExtensionMessage::Hello {
        protocol_version,
        meta,
        ..
    } = &message
    else {
        panic!("expected hello");
    };
    assert_eq!(*protocol_version, PROTOCOL_VERSION);
    assert_eq!(meta.browser, "brave");
    assert_eq!(meta.browser_version, None);
    assert_eq!(
        serde_json::to_value(&message).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );
}

#[test]
fn hub_tolerates_unknown_extension_fields() {
    let message: ExtensionMessage =
        serde_json::from_str(r#"{"type":"auth","extSig":"AA","futureField":true}"#).unwrap();
    assert_eq!(
        message,
        ExtensionMessage::Auth {
            ext_sig: "AA".into()
        }
    );
}

#[test]
fn hub_messages_reject_unknown_fields() {
    let err = serde_json::from_str::<HubMessage>(r#"{"type":"ready","targetKey":"k","extra":1}"#)
        .unwrap_err();
    assert!(err.to_string().contains("unknown field"), "{err}");
}

#[test]
fn hub_error_serializes_snake_case_code() {
    let message = HubMessage::Error {
        code: ErrorCode::RepairNeeded,
        message: "re-pair needed".into(),
    };
    assert_eq!(
        serde_json::to_string(&message).unwrap(),
        r#"{"type":"error","code":"repair_needed","message":"re-pair needed"}"#
    );
}

#[test]
fn tool_calls_serialize_with_camel_case_fields() {
    let call = HubMessage::Call {
        call_id: 7,
        tool: "surftap_get_capabilities".into(),
        caller: "agent".into(),
        caller_id: "tok_aaaaaaaaaaaaaaaa".into(),
        args: json!({}),
    };
    assert_eq!(
        serde_json::to_value(&call).unwrap(),
        json!({"type": "call", "callId": 7, "tool": "surftap_get_capabilities", "caller": "agent", "callerId": "tok_aaaaaaaaaaaaaaaa", "args": {}})
    );
    let result: ExtensionMessage =
        serde_json::from_value(json!({"type": "call_result", "callId": 7, "result": {"a": 1}}))
            .unwrap();
    assert_eq!(
        result,
        ExtensionMessage::CallResult {
            call_id: 7,
            result: json!({"a": 1})
        }
    );
    let error: ExtensionMessage = serde_json::from_value(
        json!({"type": "call_error", "callId": 7, "code": "unknown_tool", "message": "m"}),
    )
    .unwrap();
    assert_eq!(
        error,
        ExtensionMessage::CallError {
            call_id: 7,
            code: ToolErrorCode::UnknownTool,
            message: "m".into()
        }
    );
}

#[test]
fn capabilities_tolerate_unknown_fields() {
    let capabilities: Capabilities = serde_json::from_value(json!({
        "modules": ["bookmarks"],
        "roots": [{
            "id": "1", "title": "Bar", "path": "/bar.account", "role": "bar",
            "storage": "account", "readOnly": false, "folderType": "bookmarks-bar",
            "syncing": true, "later": 1
        }],
        "access": {"settings": {"read": "always", "write": "prompt", "delete": "not_offered", "later": "x"}},
        "added": true
    }))
    .unwrap();
    assert!(capabilities.warnings.is_empty());
    let root = &capabilities.roots[0];
    assert_eq!(root.role, Some(RootRole::Bar));
    assert_eq!(root.storage, Some(RootStorage::Account));
    assert_eq!(root.syncing, Some(true));
}
