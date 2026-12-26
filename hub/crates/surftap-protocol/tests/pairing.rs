use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use serde::Deserialize;
use surftap_protocol::{
    ErrorCode, ExtensionMessage, HubMessage, PROTOCOL_VERSION, PairingSecret, PairingTranscript,
    encode_pairing_secret, hub_id, instance_id, pair_commit, pairing_string,
};

const VECTORS: &str = include_str!("../../../../protocol/fixtures/pairing-vectors.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Vectors {
    protocol_version: u32,
    secret: String,
    secret_encodings: Vec<SecretEncoding>,
    ws_url: String,
    pairing_string: String,
    // Parsing happens only in the extension; its tests use these.
    #[allow(dead_code)]
    parse_cases: Vec<serde_json::Value>,
    hub: Party,
    extension: Party,
    ext_nonce: String,
    ext_commit: String,
    hub_nonce: String,
    machine: String,
    browser: String,
    profile: String,
    alias: String,
    hub_mac_input: String,
    hub_mac: String,
    ext_mac_input: String,
    ext_mac: String,
    code_input: String,
    confirmation_code: String,
    without_alias: Derived,
    leading_zero_code: LeadingZeroCode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LeadingZeroCode {
    alias: String,
    confirmation_code: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecretEncoding {
    secret: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Party {
    public_key: String,
    #[serde(alias = "hubId", alias = "instanceId")]
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Derived {
    hub_mac: String,
    ext_mac: String,
    confirmation_code: String,
}

/// Decoded inputs, owned so a `PairingTranscript` can borrow them.
struct Inputs {
    secret: PairingSecret,
    hub_pk: [u8; 32],
    ext_pk: [u8; 32],
    ext_nonce: [u8; 32],
    ext_commit: [u8; 32],
    hub_nonce: [u8; 32],
}

fn vectors() -> Vectors {
    serde_json::from_str(VECTORS).expect("pairing-vectors.json must deserialize")
}

fn b64<const N: usize>(s: &str) -> [u8; N] {
    BASE64URL_NOPAD
        .decode(s.as_bytes())
        .unwrap()
        .try_into()
        .unwrap()
}

fn inputs(v: &Vectors) -> Inputs {
    Inputs {
        secret: HEXLOWER
            .decode(v.secret.as_bytes())
            .unwrap()
            .try_into()
            .unwrap(),
        hub_pk: b64(&v.hub.public_key),
        ext_pk: b64(&v.extension.public_key),
        ext_nonce: b64(&v.ext_nonce),
        ext_commit: b64(&v.ext_commit),
        hub_nonce: b64(&v.hub_nonce),
    }
}

fn transcript<'a>(v: &'a Vectors, i: &'a Inputs) -> PairingTranscript<'a> {
    PairingTranscript {
        hub_id: &v.hub.id,
        hub_public_key: &i.hub_pk,
        instance_id: &v.extension.id,
        ext_public_key: &i.ext_pk,
        ext_commit: &i.ext_commit,
        hub_nonce: &i.hub_nonce,
        machine: &v.machine,
        browser: &v.browser,
        profile: &v.profile,
        alias: Some(&v.alias),
    }
}

#[test]
fn protocol_version_matches() {
    assert_eq!(vectors().protocol_version, PROTOCOL_VERSION);
}

#[test]
fn secret_encodes_as_grouped_crockford_base32() {
    let v = vectors();
    for case in &v.secret_encodings {
        let secret: PairingSecret = HEXLOWER
            .decode(case.secret.as_bytes())
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(encode_pairing_secret(&secret), case.text);
    }
    let i = inputs(&v);
    assert_eq!(pairing_string(&v.ws_url, &i.secret), v.pairing_string);
}

#[test]
fn ids_match_the_public_keys() {
    let v = vectors();
    let i = inputs(&v);
    assert_eq!(hub_id(&i.hub_pk), v.hub.id);
    assert_eq!(instance_id(&i.ext_pk), v.extension.id);
}

#[test]
fn commitment_macs_and_code_match() {
    let v = vectors();
    let i = inputs(&v);
    assert_eq!(pair_commit(&i.ext_nonce), i.ext_commit);

    let t = transcript(&v, &i);
    assert_eq!(HEXLOWER.encode(&t.hub_mac_input()), v.hub_mac_input);
    assert_eq!(
        HEXLOWER.encode(&t.ext_mac_input(&i.ext_nonce)),
        v.ext_mac_input
    );
    assert_eq!(HEXLOWER.encode(&t.code_input(&i.ext_nonce)), v.code_input);
    assert_eq!(t.hub_mac(&i.secret), b64::<32>(&v.hub_mac));
    assert_eq!(t.ext_mac(&i.secret, &i.ext_nonce), b64::<32>(&v.ext_mac));
    assert_eq!(t.confirmation_code(&i.ext_nonce), v.confirmation_code);

    let t = PairingTranscript { alias: None, ..t };
    assert_eq!(t.hub_mac(&i.secret), b64::<32>(&v.without_alias.hub_mac));
    assert_eq!(
        t.ext_mac(&i.secret, &i.ext_nonce),
        b64::<32>(&v.without_alias.ext_mac)
    );
    assert_eq!(
        t.confirmation_code(&i.ext_nonce),
        v.without_alias.confirmation_code
    );
}

#[test]
fn confirmation_code_keeps_leading_zeros() {
    let v = vectors();
    let i = inputs(&v);
    let t = PairingTranscript {
        alias: Some(&v.leading_zero_code.alias),
        ..transcript(&v, &i)
    };
    assert_eq!(
        t.confirmation_code(&i.ext_nonce),
        v.leading_zero_code.confirmation_code
    );
}

#[test]
fn verify_ext_checks_commitment_and_mac() {
    let v = vectors();
    let i = inputs(&v);
    let t = transcript(&v, &i);
    let mac = b64::<32>(&v.ext_mac);
    assert!(t.verify_ext(&i.secret, &i.ext_nonce, &mac));

    let mut wrong_secret = i.secret;
    wrong_secret[0] ^= 1;
    assert!(!t.verify_ext(&wrong_secret, &i.ext_nonce, &mac));

    // A valid MAC over a nonce that does not open the commitment.
    let mut wrong_nonce = i.ext_nonce;
    wrong_nonce[0] ^= 1;
    let mac_for_wrong_nonce = t.ext_mac(&i.secret, &wrong_nonce);
    assert!(!t.verify_ext(&i.secret, &wrong_nonce, &mac_for_wrong_nonce));

    let mut wrong_mac = mac;
    wrong_mac[31] ^= 1;
    assert!(!t.verify_ext(&i.secret, &i.ext_nonce, &wrong_mac));
    assert!(!t.verify_ext(&i.secret, &i.ext_nonce, &mac[..16]));
}

#[test]
fn every_authenticated_field_changes_the_mac() {
    let v = vectors();
    let i = inputs(&v);
    let base = transcript(&v, &i);
    let other = [0xaau8; 32];
    let variants = [
        PairingTranscript {
            hub_id: "hub_other",
            ..base
        },
        PairingTranscript {
            hub_public_key: &other,
            ..base
        },
        PairingTranscript {
            instance_id: "tgt_other",
            ..base
        },
        PairingTranscript {
            ext_public_key: &other,
            ..base
        },
        PairingTranscript {
            ext_commit: &other,
            ..base
        },
        PairingTranscript {
            hub_nonce: &other,
            ..base
        },
        PairingTranscript {
            machine: "other",
            ..base
        },
        PairingTranscript {
            browser: "other",
            ..base
        },
        PairingTranscript {
            profile: "other",
            ..base
        },
        PairingTranscript {
            alias: Some("other"),
            ..base
        },
    ];
    for variant in variants {
        assert_ne!(
            variant.hub_mac(&i.secret),
            base.hub_mac(&i.secret),
            "{variant:?}"
        );
    }
}

#[test]
fn pair_hello_round_trips() {
    let json = r#"{"type":"pair_hello","protocolVersion":2,"extPublicKey":"AA","extCommit":"AA","machine":"mac-mini","profile":"main","alias":"mini","meta":{"extensionVersion":"0.0.0","browser":"brave"}}"#;
    let message: ExtensionMessage = serde_json::from_str(json).unwrap();
    let ExtensionMessage::PairHello { alias, meta, .. } = &message else {
        panic!("expected pair_hello");
    };
    assert_eq!(alias.as_deref(), Some("mini"));
    assert_eq!(meta.browser, "brave");
    assert_eq!(
        serde_json::to_value(&message).unwrap(),
        serde_json::from_str::<serde_json::Value>(json).unwrap()
    );

    let without_alias: ExtensionMessage = serde_json::from_str(
        r#"{"type":"pair_hello","protocolVersion":2,"extPublicKey":"AA","extCommit":"AA","machine":"m","profile":"p","meta":{"extensionVersion":"0.0.0","browser":"b"}}"#,
    )
    .unwrap();
    let ExtensionMessage::PairHello { alias, .. } = without_alias else {
        panic!("expected pair_hello");
    };
    assert_eq!(alias, None);
}

#[test]
fn hub_pairing_messages_serialize() {
    let ack = HubMessage::PairHelloAck {
        protocol_version: PROTOCOL_VERSION,
        hub_id: "hub_x".into(),
        hub_public_key: "AA".into(),
        hub_nonce: "AA".into(),
        hub_mac: "AA".into(),
    };
    assert_eq!(
        serde_json::to_string(&ack).unwrap(),
        r#"{"type":"pair_hello_ack","protocolVersion":2,"hubId":"hub_x","hubPublicKey":"AA","hubNonce":"AA","hubMac":"AA"}"#
    );
    assert_eq!(
        serde_json::to_string(&HubMessage::PairComplete {
            target_key: "mac-mini/brave/main".into()
        })
        .unwrap(),
        r#"{"type":"pair_complete","targetKey":"mac-mini/brave/main"}"#
    );
    assert_eq!(
        serde_json::to_string(&HubMessage::Pong).unwrap(),
        r#"{"type":"pong"}"#
    );
    assert_eq!(
        serde_json::from_str::<ExtensionMessage>(r#"{"type":"ping"}"#).unwrap(),
        ExtensionMessage::Ping
    );
    for (code, wire) in [
        (ErrorCode::PairingUnavailable, "pairing_unavailable"),
        (ErrorCode::PairingFailed, "pairing_failed"),
        (ErrorCode::PairingRejected, "pairing_rejected"),
    ] {
        assert_eq!(serde_json::to_value(code).unwrap(), wire);
    }
}
