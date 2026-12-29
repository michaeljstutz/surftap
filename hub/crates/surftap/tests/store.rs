mod common;

use std::fs;

use common::{extension_instance_id, private_tempdir, write_paired_state, write_private};
use surftap::{Hub, HubConfig};

fn load(dir: &std::path::Path) -> std::io::Result<Hub> {
    Hub::load(HubConfig {
        data_dir: dir.to_owned(),
        allowed_hosts: vec![],
        public_url: "ws://127.0.0.1:8277/ws".to_owned(),
    })
}

#[test]
fn first_start_creates_private_key_and_reload_keeps_identity() {
    let root = private_tempdir();
    let data_dir = root.path().join("nested/surftap");

    let first = load(&data_dir).unwrap();
    assert!(first.identity.hub_id.starts_with("hub_"));
    assert!(first.extensions().is_empty());
    assert_eq!(fs::read(data_dir.join("hub.key")).unwrap().len(), 32);
    assert_eq!(fs::read(data_dir.join("admin.key")).unwrap().len(), 32);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&data_dir.join("hub.key")), 0o600);
        assert_eq!(mode(&data_dir.join("admin.key")), 0o600);
        assert_eq!(mode(&data_dir), 0o700);
    }

    let second = load(&data_dir).unwrap();
    assert_eq!(second.identity.hub_id, first.identity.hub_id);
}

#[test]
fn rejects_a_truncated_hub_key() {
    let dir = private_tempdir();
    write_private(&dir.path().join("hub.key"), &[1u8; 31]);
    let err = load(dir.path()).err().expect("load must fail");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}

#[test]
fn loads_paired_extensions() {
    let dir = private_tempdir();
    write_paired_state(dir.path());
    let hub = load(dir.path()).unwrap();
    let extension = hub.extension(&extension_instance_id()).unwrap();
    assert_eq!(extension.slug(), "mac-mini/brave/main");
    assert_eq!(extension.display_name, "Mac Mini");
    assert_eq!(extension.aliases, ["mini"]);
}

#[test]
fn rejects_state_whose_instance_id_does_not_match_the_key() {
    let dir = private_tempdir();
    write_paired_state(dir.path());
    let path = dir.path().join("state.json");
    let state = fs::read_to_string(&path)
        .unwrap()
        .replace(&extension_instance_id(), "tgt_aaaaaaaaaaaaaaaa");
    fs::write(&path, state).unwrap();

    let err = load(dir.path()).err().expect("load must fail");
    assert!(err.to_string().contains("does not match"), "{err}");
}

#[test]
fn rejects_malformed_state() {
    for state in [
        "not json",
        r#"{"extensions":[],"surprise":true}"#,
        r#"{"extensions":[{"instanceId":"tgt_x","publicKey":"AA","machine":"m","browser":"b","profile":"p","displayName":"d"}]}"#,
    ] {
        let dir = private_tempdir();
        write_private(&dir.path().join("state.json"), state.as_bytes());
        let err = load(dir.path()).err().expect("load must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{state}");
    }
}

#[test]
fn rejects_duplicate_instances() {
    let dir = private_tempdir();
    write_paired_state(dir.path());
    let path = dir.path().join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let record = state["extensions"][0].clone();
    state["extensions"].as_array_mut().unwrap().push(record);
    fs::write(&path, state.to_string()).unwrap();

    let err = load(dir.path()).err().expect("load must fail");
    assert!(err.to_string().contains("duplicate"), "{err}");
}

#[test]
fn rejects_two_instances_with_one_target_key() {
    let dir = private_tempdir();
    write_paired_state(dir.path());
    let path = dir.path().join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]).verifying_key();
    let mut record = state["extensions"][0].clone();
    record["instanceId"] = surftap_protocol::instance_id(&key.to_bytes()).into();
    record["publicKey"] = data_encoding::BASE64URL_NOPAD
        .encode(&key.to_bytes())
        .into();
    state["extensions"].as_array_mut().unwrap().push(record);
    fs::write(&path, state.to_string()).unwrap();

    let err = load(dir.path()).err().expect("load must fail");
    assert!(
        err.to_string()
            .contains("duplicate target mac-mini/brave/main"),
        "{err}"
    );
}

#[test]
fn rejects_malformed_or_duplicate_tokens() {
    let hash = "A".repeat(43);
    for tokens in [
        r#"{"tokens":[{"name":"a","hash":"short","createdAt":0}]}"#.to_owned(),
        format!(
            r#"{{"tokens":[{{"name":"a","hash":"{hash}","createdAt":0}},{{"name":"a","hash":"{hash}","createdAt":0}}]}}"#
        ),
        r#"{"tokens":[],"extra":1}"#.to_owned(),
        format!(r#"{{"tokens":[{{"name":"a","hash":"{hash}","createdAt":0,"targets":null}}]}}"#),
    ] {
        let dir = private_tempdir();
        write_private(&dir.path().join("tokens.json"), tokens.as_bytes());
        let err = load(dir.path()).err().expect("load must fail");
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::InvalidData,
            "{tokens}: {err}"
        );
    }
}

#[test]
fn tokens_saved_without_access_keep_full_access() {
    let dir = private_tempdir();
    let hash = "A".repeat(43);
    let tokens = format!(r#"{{"tokens":[{{"name":"a","hash":"{hash}","createdAt":0}}]}}"#);
    write_private(&dir.path().join("tokens.json"), tokens.as_bytes());
    let hub = load(dir.path()).unwrap();
    assert_eq!(hub.tokens()[0].access.to_string(), "read,write,delete");
    assert_eq!(hub.tokens()[0].targets.to_string(), "all");
}

#[test]
fn an_empty_browser_list_allows_none_and_only_limits_are_saved() {
    let dir = private_tempdir();
    let path = dir.path().join("tokens.json");
    let hash = "A".repeat(43);
    let tokens = format!(
        r#"{{"tokens":[{{"name":"a","hash":"{hash}","createdAt":0,"targets":[]}},{{"name":"b","hash":"{hash}","createdAt":0}}]}}"#
    );
    write_private(&path, tokens.as_bytes());
    let hub = load(dir.path()).unwrap();
    assert!(!hub.tokens()[0].targets.allows("tgt_a"));
    assert!(hub.tokens()[1].targets.allows("tgt_a"));

    let read = Some("read".parse().unwrap());
    hub.update_token("b", read, None).unwrap();
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["tokens"][0]["targets"], serde_json::json!([]));
    assert!(saved["tokens"][1].get("targets").is_none(), "{saved}");
}

#[cfg(unix)]
mod permissions {
    use std::fs;
    use std::io::ErrorKind;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::Path;

    use super::load;
    use crate::common::{private_tempdir, write_paired_state, write_private};

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn assert_denied(dir: &Path) {
        let err = load(dir).err().expect("load must fail");
        assert_eq!(err.kind(), ErrorKind::PermissionDenied, "{err}");
    }

    #[test]
    fn rejects_tokens_other_users_can_read() {
        let dir = private_tempdir();
        let path = dir.path().join("tokens.json");
        write_private(&path, br#"{"tokens":[]}"#);
        chmod(&path, 0o640);
        assert_denied(dir.path());
    }

    #[test]
    fn rejects_a_data_dir_other_users_can_write() {
        let dir = private_tempdir();
        chmod(dir.path(), 0o777);
        assert_denied(dir.path());
    }

    #[test]
    fn rejects_a_hub_key_other_users_can_read() {
        let dir = private_tempdir();
        load(dir.path()).unwrap();
        chmod(&dir.path().join("hub.key"), 0o640);
        assert_denied(dir.path());
    }

    #[test]
    fn rejects_a_symlinked_hub_key() {
        let dir = private_tempdir();
        let elsewhere = private_tempdir();
        let target = elsewhere.path().join("key");
        write_private(&target, &[1u8; 32]);
        symlink(&target, dir.path().join("hub.key")).unwrap();
        assert_denied(dir.path());
    }

    #[test]
    fn rejects_state_other_users_can_write() {
        let dir = private_tempdir();
        write_paired_state(dir.path());
        chmod(&dir.path().join("state.json"), 0o666);
        assert_denied(dir.path());
    }

    #[test]
    fn accepts_a_symlinked_data_dir() {
        let root = private_tempdir();
        let real = root.path().join("real");
        fs::create_dir(&real).unwrap();
        chmod(&real, 0o700);
        let link = root.path().join("link");
        symlink(&real, &link).unwrap();
        load(&link).unwrap();
        assert!(real.join("hub.key").exists());
    }
}
