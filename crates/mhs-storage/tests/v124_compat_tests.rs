use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mhs_core::error::MhsError;
use mhs_core::models::{
    AppConfig, CategoryRule, DebridAccount, DownloadItem, DownloadStatus, QueueConfig,
};
use mhs_core::secret::{PlainSecret, SecretString};
use mhs_win32::acl::get_local_app_data_dir;
use serde::Deserialize;

use mhs_storage::ef2::{Ef2Entry, MAX_EF2_BYTES, export_ef2, parse_ef2};
use mhs_storage::state_store::StateStore;
use mhs_storage::themes::{
    MAX_THEME_TOML_BYTES, RgbColor, ThemePreset, ThemeRegistry, validate_wcag_contrast,
};
use mhs_storage::vault::{SecretsVault, VAULT_ENTROPY};

fn fixture_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("v1_2_4_compat")
        .join(rel)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultVectorFile {
    seed_user: String,
    seed_machine: String,
    seed_local_app_data: String,
    vault_entropy: String,
    vault_key_base64: String,
    vectors: Vec<VaultVectorEntry>,
}

#[derive(Debug, Deserialize)]
struct VaultVectorEntry {
    name: String,
    plain: String,
    aes3: String,
    aes2: String,
    dpapi1: String,
}

fn load_vault_vectors() -> VaultVectorFile {
    let raw = std::fs::read(fixture_path("vault/vault_deterministic_vectors.json"))
        .expect("read vault_deterministic_vectors.json");
    serde_json::from_slice(&raw).expect("parse vault_deterministic_vectors.json")
}

fn test_vault_from_vectors(tmp_dir: &Path) -> (VaultVectorFile, SecretsVault) {
    let vecs = load_vault_vectors();
    let key_path = tmp_dir.join("vault.key");
    let key_bytes = STANDARD
        .decode(&vecs.vault_key_base64)
        .expect("decode vaultKeyBase64");
    assert_eq!(key_bytes.len(), 32);
    std::fs::write(&key_path, &key_bytes).expect("write test vault.key");

    let vault = SecretsVault::with_test_identity(
        &vecs.seed_user,
        &vecs.seed_machine,
        &vecs.seed_local_app_data,
        &key_path,
    );
    (vecs, vault)
}

fn create_junction(link_path: &Path, target_path: &Path) {
    let output = Command::new("cmd.exe")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link_path)
        .arg(target_path)
        .output()
        .expect("spawn cmd.exe mklink /J");
    assert!(
        output.status.success(),
        "mklink /J failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn golden_suite_a_deterministic_vault_vectors_aes3_aes2_dpapi1() {
    let tmp = tempfile::tempdir().unwrap();
    let (vecs, vault) = test_vault_from_vectors(tmp.path());

    assert_eq!(VAULT_ENTROPY, vecs.vault_entropy.as_bytes());
    assert_eq!(VAULT_ENTROPY.len(), 41);

    for v in &vecs.vectors {
        let p3 = vault
            .unprotect(&v.aes3)
            .unwrap_or_else(|e| panic!("aes3 failed for {}: {e}", v.name));
        assert_eq!(p3.expose(), v.plain, "aes3 mismatch for {}", v.name);

        let p2 = vault
            .unprotect(&v.aes2)
            .unwrap_or_else(|e| panic!("aes2 failed for {}: {e}", v.name));
        assert_eq!(p2.expose(), v.plain, "aes2 mismatch for {}", v.name);

        let p1 = vault
            .unprotect(&v.dpapi1)
            .unwrap_or_else(|e| panic!("dpapi1 failed for {}: {e}", v.name));
        assert_eq!(p1.expose(), v.plain, "dpapi1 mismatch for {}", v.name);
    }

    // Empty and unprefixed plaintext behavior
    assert_eq!(vault.unprotect("").unwrap().expose(), "");
    assert_eq!(
        vault.unprotect("legacy-plain-secret").unwrap().expose(),
        "legacy-plain-secret"
    );
}

#[test]
fn sec_01_vault_tampering_bounds_and_prefix_collision() {
    let tmp = tempfile::tempdir().unwrap();
    let (vecs, vault) = test_vault_from_vectors(tmp.path());

    for (scheme, raw) in [
        ("aes3:", &vecs.vectors[0].aes3),
        ("aes2:", &vecs.vectors[0].aes2),
    ] {
        let b64 = raw.strip_prefix(scheme).unwrap();
        let bytes = STANDARD.decode(b64).unwrap();
        assert!(bytes.len() >= 64);

        // 1-bit flip in MAC (bytes 0..32)
        let mut bad_mac = bytes.clone();
        bad_mac[0] ^= 0x01;
        let err = vault
            .unprotect(&format!("{scheme}{}", STANDARD.encode(&bad_mac)))
            .unwrap_err();
        assert!(matches!(err, MhsError::VaultError(_)), "got {err:?}");

        // 1-bit flip in IV (bytes 32..48)
        let mut bad_iv = bytes.clone();
        bad_iv[32] ^= 0x80;
        let err = vault
            .unprotect(&format!("{scheme}{}", STANDARD.encode(&bad_iv)))
            .unwrap_err();
        assert!(matches!(err, MhsError::VaultError(_)), "got {err:?}");

        // 1-bit flip in ciphertext (bytes 48..)
        let mut bad_ct = bytes.clone();
        bad_ct[48] ^= 0x40;
        let err = vault
            .unprotect(&format!("{scheme}{}", STANDARD.encode(&bad_ct)))
            .unwrap_err();
        assert!(matches!(err, MhsError::VaultError(_)), "got {err:?}");

        // < 64 B envelope (48 B and 63 B) MUST fail before AES decrypt
        for short_len in [0usize, 16, 48, 63] {
            let short_blob = format!("{scheme}{}", STANDARD.encode(&bytes[..short_len]));
            let err = vault.unprotect(&short_blob).unwrap_err();
            assert!(
                matches!(err, MhsError::VaultError(_)),
                "short_len={short_len} got {err:?}"
            );
        }

        // Non-16B-aligned ciphertext (e.g. 65 B) MUST fail before AES decrypt
        let mut unaligned = bytes.clone();
        unaligned.push(0xAA);
        let err = vault
            .unprotect(&format!("{scheme}{}", STANDARD.encode(&unaligned)))
            .unwrap_err();
        assert!(matches!(err, MhsError::VaultError(_)), "got {err:?}");

        // Invalid base64 MUST fail closed
        assert!(matches!(
            vault.unprotect(&format!("{scheme}***not_base64***")),
            Err(MhsError::VaultError(_))
        ));
    }

    // Prefix-collision regression: plaintext starting with "dpapi2:raw" or "aes3:raw" MUST seal!
    let aes3_vault = vault.clone().with_dpapi_disabled();
    for tricky in [
        "dpapi2:raw",
        "dpapi2:raw_user_password",
        "aes3:raw",
        "aes2:raw",
        "dpapi:raw",
    ] {
        let sealed = aes3_vault
            .protect(&PlainSecret::new(tricky))
            .expect("protect aes3 tricky");
        assert!(sealed.as_str().starts_with("aes3:"));
        assert_ne!(sealed.as_str(), tricky);
        let recovered = aes3_vault
            .unprotect(sealed.as_str())
            .expect("unprotect aes3 tricky");
        assert_eq!(recovered.expose(), tricky);
    }

    // Empty PlainSecret seals to empty string
    let empty_sealed = aes3_vault.protect(&PlainSecret::new("")).unwrap();
    assert_eq!(empty_sealed.as_str(), "");

    // Strict unseal_config and unseal_download MUST fail closed on tampered secret fields
    let mut bad_cfg = AppConfig::default();
    bad_cfg.debrid_accounts.push(DebridAccount {
        provider: "Real-Debrid".into(),
        encrypted_api_token: SecretString::from_persisted("aes3:AAAA".into()),
        ..Default::default()
    });
    assert!(matches!(
        aes3_vault.unseal_config(&mut bad_cfg),
        Err(MhsError::VaultError(_))
    ));
    let mut bad_item = DownloadItem {
        archive_password: SecretString::from_persisted("aes2:AAAA".into()),
        ..Default::default()
    };
    assert!(matches!(
        aes3_vault.unseal_download(&mut bad_item),
        Err(MhsError::VaultError(_))
    ));
}

#[test]
fn live_windows_dpapi2_roundtrip_and_vault_key_pinning() {
    let live_vault = SecretsVault::new().expect("SecretsVault::new");

    // vault.key path MUST always be pinned to %LOCALAPPDATA%\ShihabMehediIDM\vault.key
    let expected_pinned = get_local_app_data_dir()
        .unwrap()
        .join("ShihabMehediIDM")
        .join("vault.key");
    assert_eq!(live_vault.vault_key_path(), expected_pinned);

    // Custom --shihab-config-dir MUST NOT redirect vault.key!
    let custom_dir = tempfile::tempdir().unwrap();
    let store = StateStore::new(Some(custom_dir.path())).expect("StateStore::new");
    assert_eq!(store.vault().vault_key_path(), expected_pinned);
    assert!(!custom_dir.path().join("vault.key").exists());

    // Live Windows DPAPI roundtrip incl. prefix trick and Bengali/emoji UTF-8
    for sample in [
        "live-dpapi-ascii-secret!",
        "A",
        "0123456789abcdef",
        "Shihab-বাংলা-মুহাম্মদ-🔐",
        "dpapi2:raw",
        "dpapi2:raw_user_password",
    ] {
        let sealed = live_vault
            .protect(&PlainSecret::new(sample))
            .expect("live dpapi_protect");
        assert!(
            sealed.as_str().starts_with("dpapi2:"),
            "expected dpapi2: prefix, got {}",
            sealed.as_str()
        );
        assert_ne!(sealed.as_str(), sample);

        let recovered = live_vault
            .unprotect(sealed.as_str())
            .expect("live dpapi_unprotect");
        assert_eq!(recovered.expose(), sample);
    }

    // Tampered dpapi2: blob MUST fail closed
    let mut raw = STANDARD
        .decode(
            live_vault
                .protect(&PlainSecret::new("tamper-me"))
                .unwrap()
                .as_str()
                .strip_prefix("dpapi2:")
                .unwrap(),
        )
        .unwrap();
    let mid = raw.len() / 2;
    raw[mid] ^= 0x55;
    assert!(matches!(
        live_vault.unprotect(&format!("dpapi2:{}", STANDARD.encode(&raw))),
        Err(MhsError::VaultError(_))
    ));
}

#[test]
fn aes3_vault_key_creation_acl_and_junction_rejection() {
    let tmp = tempfile::tempdir().unwrap();
    let key_path = tmp.path().join("sub").join("vault.key");

    let vault =
        SecretsVault::with_test_identity("TestUser", "WIN11-TESTHOST1", tmp.path(), &key_path)
            .with_dpapi_disabled();

    let sealed = vault
        .protect(&PlainSecret::new("fresh-aes3-secret"))
        .expect("protect creates vault.key");
    assert!(sealed.as_str().starts_with("aes3:"));
    assert!(key_path.exists());
    assert_eq!(std::fs::read(&key_path).unwrap().len(), 32);
    assert_eq!(
        vault.unprotect(sealed.as_str()).unwrap().expose(),
        "fresh-aes3-secret"
    );

    // Verify vault.key has protected non-inherited DACL (exactly 2 ACEs, zero `(I)` inherited ACEs)
    assert_restricted_dacl(&key_path);

    // Pre-planted junction at vault.key parent MUST fail closed (SEC-02)
    let junc_target = tmp.path().join("real_target");
    let junc_link = tmp.path().join("evil_junction");
    std::fs::create_dir_all(&junc_target).unwrap();
    create_junction(&junc_link, &junc_target);

    let junc_key_path = junc_link.join("vault.key");
    let junc_vault =
        SecretsVault::with_test_identity("TestUser", "WIN11-TESTHOST1", tmp.path(), &junc_key_path)
            .with_dpapi_disabled();

    let err = junc_vault
        .protect(&PlainSecret::new("must-not-write"))
        .unwrap_err();
    assert!(matches!(err, MhsError::PathUnsafe(_)), "got {err:?}");
    assert!(!junc_target.join("vault.key").exists());
}

fn assert_restricted_dacl(path: &Path) {
    let out = Command::new("icacls")
        .arg(path)
        .output()
        .expect("run icacls");
    assert!(out.status.success(), "icacls failed");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let ace_lines: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.contains(":("))
        .collect();
    assert_eq!(
        ace_lines.len(),
        2,
        "expected exactly 2 ACEs (CurrentUser + LocalSystem), got: {stdout}"
    );
    for line in &ace_lines {
        assert!(
            !line.contains("(I)"),
            "DACL must be protected (no inherited ACEs): {line}"
        );
        assert!(line.contains("(F)"), "ACE must grant FullControl: {line}");
    }
}

#[test]
fn golden_suite_b_config_full_bom_minimal_and_corrupt_preserves_bridge_token() {
    // 1. Full v1.2.4 config with test vault
    let tmp_full = tempfile::tempdir().unwrap();
    let (_vecs, vault) = test_vault_from_vectors(tmp_full.path());
    let store =
        StateStore::with_vault(Some(tmp_full.path()), vault).expect("StateStore::with_vault");
    std::fs::copy(
        fixture_path("config/shihab_config_full_v124.json"),
        store.config_path(),
    )
    .unwrap();

    let cfg = store.load_config().expect("load full v124 config");
    assert!(cfg.extra.is_empty(), "unexpected extra: {:?}", cfg.extra);
    assert_eq!(cfg.proxy_password.expose(), "my-secret-token-12345");
    assert!(
        cfg.proxy_password
            .sealed_cache()
            .is_some_and(|s| s.starts_with("aes3:")),
        "aes3: sealed_cache should stay cached for zero-syscall re-saves"
    );
    assert_eq!(cfg.local_bridge_token.expose(), "0123456789abcdef");
    assert_eq!(
        cfg.local_bridge_token.sealed_cache(),
        None,
        "legacy aes2: token should clear sealed_cache to upgrade on save"
    );
    assert_eq!(cfg.site_logins.len(), 1);
    assert_eq!(cfg.site_logins[0].password.expose(), "Shihab-বাংলা-Pass!");
    assert_eq!(
        cfg.site_logins[0].password.sealed_cache(),
        None,
        "legacy dpapi: password should clear sealed_cache to upgrade on save"
    );
    assert!(cfg.custom_browser_paths.is_empty());
    assert!(cfg.saved_archive_passwords.is_empty());

    // Roundtrip all 5 config secret fields (incl. debrid API token and saved archive passwords)
    let mut cfg = cfg;
    cfg.debrid_accounts[0].enabled = true;
    cfg.debrid_accounts[0]
        .encrypted_api_token
        .set_plain("rd-api-secret-xyz".into());
    cfg.saved_archive_passwords
        .push(SecretString::new_plain("archive-pass-1".into()));
    cfg.saved_archive_passwords
        .push(SecretString::new_plain("dpapi2:literal-pass-2".into()));
    assert_ne!(
        cfg.remote_pairing_code, "48291037",
        "legacy hardcoded pairing code MUST be rotated on load"
    );
    assert_eq!(cfg.remote_pairing_code.len(), 8);
    assert!(cfg.remote_pairing_code.chars().all(|c| c.is_ascii_digit()));
    assert!(!cfg.remote_pairing_expires_utc.is_empty());

    // Save config -> re-read raw JSON -> verify upgraded to dpapi2:/aes3: and bridge.token persisted
    store.save_config(&cfg).expect("save_config");
    let raw_saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(store.config_path()).unwrap()).unwrap();
    let saved_bridge = raw_saved["ShihabLocalBridgeToken"].as_str().unwrap();
    assert!(
        saved_bridge.starts_with("dpapi2:") || saved_bridge.starts_with("aes3:"),
        "expected upgraded token scheme, got {saved_bridge}"
    );
    let saved_site_pwd = raw_saved["ShihabSiteLogins"][0]["ShihabPassword"]
        .as_str()
        .unwrap();
    assert!(
        saved_site_pwd.starts_with("dpapi2:") || saved_site_pwd.starts_with("aes3:"),
        "expected upgraded site pwd scheme, got {saved_site_pwd}"
    );
    assert_eq!(
        std::fs::read_to_string(store.bridge_token_path()).unwrap(),
        "0123456789abcdef"
    );
    let reloaded_all = store.load_config().unwrap();
    assert_eq!(
        reloaded_all.debrid_accounts[0].encrypted_api_token.expose(),
        "rd-api-secret-xyz"
    );
    assert_eq!(reloaded_all.saved_archive_passwords.len(), 2);
    assert_eq!(
        reloaded_all.saved_archive_passwords[0].expose(),
        "archive-pass-1"
    );
    assert_eq!(
        reloaded_all.saved_archive_passwords[1].expose(),
        "dpapi2:literal-pass-2"
    );

    // 2. BOM v1.2.4 config
    let tmp_bom = tempfile::tempdir().unwrap();
    let (_vecs2, vault2) = test_vault_from_vectors(tmp_bom.path());
    let store_bom = StateStore::with_vault(Some(tmp_bom.path()), vault2).unwrap();
    std::fs::copy(
        fixture_path("config/shihab_config_bom_v124.json"),
        store_bom.config_path(),
    )
    .unwrap();
    let bom_cfg = store_bom.load_config().expect("load BOM config");
    assert_eq!(bom_cfg.proxy_password.expose(), "my-secret-token-12345");
    assert_eq!(bom_cfg.site_logins[0].password.expose(), "Shihab-বাংলা-Pass!");

    // 3. Minimal v1.1.0 `{}` -> [OnDeserializing] defaults + v1.2.4 backfills
    let tmp_min = tempfile::tempdir().unwrap();
    let store_min = StateStore::new(Some(tmp_min.path())).unwrap();
    std::fs::copy(
        fixture_path("config/shihab_config_minimal_v110.json"),
        store_min.config_path(),
    )
    .unwrap();
    let min_cfg = store_min.load_config().expect("load minimal v110 config");
    assert!(min_cfg.write_zone_identifier);
    assert!(min_cfg.verify_resume_overlap);
    assert_eq!(min_cfg.local_bridge_port, 45779);
    assert_eq!(min_cfg.default_max_connections, 8);
    assert_eq!(min_cfg.categories.len(), 7);
    assert!(
        min_cfg
            .categories
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case("Torrents"))
    );
    assert_eq!(min_cfg.queues.len(), 2);
    assert_eq!(min_cfg.queues[0].queue_name, "Main Download Queue");
    assert_eq!(min_cfg.queues[0].max_concurrent_files, 4);
    assert_eq!(min_cfg.queues[1].queue_name, "Synchronization Queue");
    assert_eq!(min_cfg.queues[1].max_concurrent_files, 2);
    assert!(min_cfg.queues[1].enable_periodic_sync);
    assert_eq!(min_cfg.queues[1].periodic_sync_minutes, 120);
    assert_eq!(min_cfg.debrid_accounts.len(), 5);
    for expected_provider in [
        "Real-Debrid",
        "AllDebrid",
        "Premiumize",
        "TorBox",
        "Mega-Debrid",
    ] {
        assert!(
            min_cfg
                .debrid_accounts
                .iter()
                .any(|d| d.provider == expected_provider),
            "missing debrid provider {expected_provider}"
        );
    }

    // Partial backfill when user already has 1 category, 1 custom queue, 1 debrid
    let tmp_partial = tempfile::tempdir().unwrap();
    let store_partial = StateStore::new(Some(tmp_partial.path())).unwrap();
    let partial_cfg = AppConfig {
        categories: vec![CategoryRule {
            name: "Custom".into(),
            extensions_space_separated: "iso".into(),
            ..Default::default()
        }],
        queues: vec![QueueConfig {
            queue_name: "Custom Queue".into(),
            max_concurrent_files: 3,
            periodic_sync_minutes: 0,
            ..Default::default()
        }],
        debrid_accounts: vec![DebridAccount {
            provider: "Real-Debrid".into(),
            enabled: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    std::fs::write(
        store_partial.config_path(),
        serde_json::to_vec(&partial_cfg).unwrap(),
    )
    .unwrap();
    let loaded_partial = store_partial.load_config().unwrap();
    assert!(loaded_partial.categories.iter().any(|c| c.name == "Custom"));
    assert!(
        loaded_partial
            .categories
            .iter()
            .any(|c| c.name == "Torrents")
    );
    assert!(
        loaded_partial
            .queues
            .iter()
            .any(|q| q.queue_name == "Main Download Queue" && q.max_concurrent_files == 4)
    );
    assert!(
        loaded_partial
            .queues
            .iter()
            .any(|q| q.queue_name == "Synchronization Queue"
                && q.max_concurrent_files == 2
                && q.periodic_sync_minutes == 120)
    );
    assert_eq!(
        loaded_partial
            .queues
            .iter()
            .find(|q| q.queue_name == "Custom Queue")
            .unwrap()
            .periodic_sync_minutes,
        120
    );
    assert_eq!(loaded_partial.debrid_accounts.len(), 5);
    assert!(
        loaded_partial
            .debrid_accounts
            .iter()
            .find(|d| d.provider == "Real-Debrid")
            .unwrap()
            .enabled
    );

    // 4. Corrupt JSON -> backup to *.corrupt.<timestamp>.bak AND preserve existing bridge.token!
    let tmp_corrupt = tempfile::tempdir().unwrap();
    let store_corrupt = StateStore::new(Some(tmp_corrupt.path())).unwrap();
    let existing_token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    std::fs::write(store_corrupt.bridge_token_path(), existing_token).unwrap();
    std::fs::copy(
        fixture_path("config/shihab_config_corrupt.json"),
        store_corrupt.config_path(),
    )
    .unwrap();

    let recovered_cfg = store_corrupt
        .load_config()
        .expect("corrupt config recovers cleanly");
    assert_eq!(recovered_cfg.local_bridge_token.expose(), existing_token);
    assert_eq!(
        store_corrupt.load_or_create_bridge_token().unwrap(),
        existing_token
    );
    assert_eq!(
        std::fs::read_to_string(store_corrupt.bridge_token_path()).unwrap(),
        existing_token
    );

    let backups: Vec<_> = std::fs::read_dir(tmp_corrupt.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("shihab_config.json.corrupt.") && n.ends_with(".bak")
        })
        .collect();
    assert_eq!(backups.len(), 1, "expected exactly 1 corrupt backup file");
}

#[test]
fn bridge_token_creation_is_64_lowercase_hex_no_bom_and_forget_sign_ins_rotates() {
    let tmp = tempfile::tempdir().unwrap();
    let store = StateStore::new(Some(tmp.path())).unwrap();

    let token = store.load_or_create_bridge_token().unwrap();
    assert_eq!(token.len(), 64);
    assert!(
        token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    );
    let raw_bytes = std::fs::read(store.bridge_token_path()).unwrap();
    assert!(
        !raw_bytes.starts_with(b"\xEF\xBB\xBF"),
        "bridge.token must have no BOM"
    );
    assert_eq!(raw_bytes, token.as_bytes());
    // Calling again returns the identical token
    assert_eq!(store.load_or_create_bridge_token().unwrap(), token);

    // Populate secrets and verify forget_all_sign_ins purges everything and rotates bridge.token
    let mut cfg = store.load_config().unwrap();
    cfg.proxy_user = "proxy-user".into();
    cfg.proxy_password.set_plain("proxy-pass".into());
    cfg.site_logins.push(mhs_core::models::SiteLoginCredential {
        server_pattern: "https://example.com/*".into(),
        user_name: "u".into(),
        password: SecretString::new_plain("p".into()),
        ..Default::default()
    });
    cfg.debrid_accounts[0].enabled = true;
    cfg.debrid_accounts[0]
        .encrypted_api_token
        .set_plain("debrid-secret".into());
    cfg.debrid_accounts[0].account_status = "Premium".into();
    cfg.paired_remote_devices
        .push(mhs_core::models::PairedRemoteDevice::default());
    cfg.saved_archive_passwords
        .push(SecretString::new_plain("zip-pwd".into()));

    let mut items = vec![DownloadItem {
        url: "https://example.com/a.zip".into(),
        auth_user: "dl-user".into(),
        auth_password: SecretString::new_plain("dl-pass".into()),
        cookies: SecretString::new_plain("sid=123".into()),
        archive_password: SecretString::new_plain("rar-pass".into()),
        post_body: SecretString::new_plain("token=xyz".into()),
        ..Default::default()
    }];

    SecretsVault::forget_all_sign_ins(&store, &mut cfg, &mut items).expect("forget_all_sign_ins");

    assert!(cfg.proxy_user.is_empty());
    assert!(cfg.proxy_password.is_empty());
    assert!(cfg.site_logins.is_empty());
    assert!(cfg.paired_remote_devices.is_empty());
    assert!(cfg.saved_archive_passwords.is_empty());
    assert!(!cfg.debrid_accounts[0].enabled);
    assert!(cfg.debrid_accounts[0].encrypted_api_token.is_empty());
    assert_eq!(cfg.debrid_accounts[0].account_status, "Not signed in");
    assert_ne!(cfg.local_bridge_token.expose(), token);
    assert_eq!(cfg.local_bridge_token.expose().len(), 64);

    assert!(items[0].auth_user.is_empty());
    assert!(items[0].auth_password.is_empty());
    assert!(items[0].cookies.is_empty());
    assert!(items[0].archive_password.is_empty());
    assert!(items[0].post_body.is_empty());

    let rotated = store.load_or_create_bridge_token().unwrap();
    assert_eq!(rotated, cfg.local_bridge_token.expose());
    assert_ne!(rotated, token);

    let reloaded_items = store.load_downloads().unwrap();
    assert_eq!(reloaded_items.len(), 1);
    assert!(reloaded_items[0].auth_user.is_empty());
    assert!(reloaded_items[0].auth_password.is_empty());
    assert!(reloaded_items[0].cookies.is_empty());
    assert!(reloaded_items[0].archive_password.is_empty());
    assert!(reloaded_items[0].post_body.is_empty());
}

#[test]
fn golden_suite_c_downloads_normalization_private_stripping_and_secret_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let (_vecs, vault) = test_vault_from_vectors(tmp.path());
    let store = StateStore::with_vault(Some(tmp.path()), vault).unwrap();
    std::fs::copy(
        fixture_path("downloads/mehedi_downloads_full_v124.json"),
        store.downloads_path(),
    )
    .unwrap();

    let items = store.load_downloads().expect("load golden downloads");
    assert_eq!(items.len(), 4);

    // Status normalization: {Connecting(1), Downloading(2), Rebuilding(4)} -> Paused(3)
    assert_eq!(items[0].status(), DownloadStatus::Paused);
    assert_eq!(items[0].status_text, "Paused");
    assert_eq!(items[1].status(), DownloadStatus::Paused);
    assert_eq!(items[1].status_text, "Paused");
    assert_eq!(items[2].status(), DownloadStatus::Completed);
    assert_eq!(items[3].status(), DownloadStatus::Paused);
    assert_eq!(items[3].status_text, "Paused");

    // Explicit null segments/torrent_files became empty vecs
    assert!(items[1].segments.is_empty());
    assert!(items[1].selected_torrent_files.is_empty());

    // All 4 secrets on item 0 unsealed accurately
    assert_eq!(items[0].auth_password.expose(), "my-secret-token-12345");
    assert_eq!(items[0].cookies.expose(), "A");
    assert_eq!(items[0].archive_password.expose(), "0123456789abcdef");
    assert_eq!(items[0].post_body.expose(), "Shihab-বাংলা-Pass!");

    // Save with keep_private = false -> private item 1 MUST be omitted
    store.save_downloads(&items, false).unwrap();
    let reloaded_no_priv = store.load_downloads().unwrap();
    assert_eq!(reloaded_no_priv.len(), 3);
    assert!(
        !reloaded_no_priv
            .iter()
            .any(|i| i.id == "22222222222222222222222222222222")
    );
    assert_eq!(
        reloaded_no_priv[0].auth_password.expose(),
        "my-secret-token-12345"
    );
    assert_eq!(reloaded_no_priv[0].cookies.expose(), "A");
    assert_eq!(
        reloaded_no_priv[0].archive_password.expose(),
        "0123456789abcdef"
    );
    assert_eq!(reloaded_no_priv[0].post_body.expose(), "Shihab-বাংলা-Pass!");

    // Save with keep_private = true -> private item 1 persisted with 4 private fields stripped
    store.save_downloads(&items, true).unwrap();
    let reloaded_priv = store.load_downloads().unwrap();
    assert_eq!(reloaded_priv.len(), 4);
    let priv_item = reloaded_priv
        .iter()
        .find(|i| i.id == "22222222222222222222222222222222")
        .expect("private item retained when keep_private = true");
    assert!(priv_item.is_private_incognito);
    assert!(priv_item.cookies.is_empty());
    assert!(priv_item.auth_password.is_empty());
    assert!(priv_item.auth_user.is_empty());
    assert!(priv_item.post_body.is_empty());

    // Fail-closed SecretString serialization check vs seal_download_clone
    let fresh_unsealed = DownloadItem {
        url: "https://example.com/file.bin".into(),
        cookies: SecretString::new_plain("dpapi2:raw_cookie".into()),
        ..Default::default()
    };
    assert!(serde_json::to_string(&fresh_unsealed).is_err());
    let sealed_clone = store.vault().seal_download_clone(&fresh_unsealed).unwrap();
    let json_bytes = serde_json::to_vec(&sealed_clone).unwrap();
    let mut rt: DownloadItem = serde_json::from_slice(&json_bytes).unwrap();
    store.vault().unseal_download(&mut rt).unwrap();
    assert_eq!(rt.cookies.expose(), "dpapi2:raw_cookie");

    // Corrupt downloads JSON backs up and returns empty Vec
    let tmp_bad = tempfile::tempdir().unwrap();
    let store_bad = StateStore::new(Some(tmp_bad.path())).unwrap();
    std::fs::write(store_bad.downloads_path(), b"{bad json").unwrap();
    let empty = store_bad.load_downloads().unwrap();
    assert!(empty.is_empty());
    let dl_backups: Vec<_> = std::fs::read_dir(tmp_bad.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("mehedi_downloads.json.corrupt.") && n.ends_with(".bak")
        })
        .collect();
    assert_eq!(dl_backups.len(), 1);
}

#[test]
fn golden_suite_c_ef2_parse_blocks_forbidden_schemes_and_roundtrips() {
    let raw = std::fs::read(fixture_path("downloads/export_sample.ef2")).unwrap();
    let entries = parse_ef2(&raw).expect("parse export_sample.ef2");
    assert_eq!(
        entries.len(),
        2,
        "file:// and javascript: must be rejected, got {entries:?}"
    );

    assert_eq!(entries[0].url, "https://cdn.example.com/archive.zip");
    assert_eq!(entries[0].referer, "https://example.com/downloads");
    assert_eq!(entries[0].cookie, "session=abc123");
    assert_eq!(entries[0].user_agent, "MHS-Test/1.2.4");

    assert_eq!(
        entries[1].url,
        "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Test"
    );

    // Export and re-parse roundtrip (also verify forbidden schemes are excluded on export)
    let mut with_bad = entries.clone();
    with_bad.push(Ef2Entry {
        url: "file:///C:/Windows/win.ini".into(),
        ..Default::default()
    });
    with_bad.push(Ef2Entry {
        url: "javascript:alert(1)".into(),
        ..Default::default()
    });
    let exported = export_ef2(&with_bad);
    let reparsed = parse_ef2(exported.as_bytes()).unwrap();
    assert_eq!(reparsed, entries);

    // Explicitly verify ftp:// and ftps:// are accepted while mailto:/data:/file:/javascript: are rejected
    let mixed = b"<\nftp://mirror.example.com/a.iso\n>\n<\nftps://mirror.example.com/b.iso\n>\n<\nmailto:a@b.com\n>\n<\ndata:text/plain,hi\n>\n";
    let parsed_mixed = parse_ef2(mixed).unwrap();
    assert_eq!(parsed_mixed.len(), 2);
    assert_eq!(parsed_mixed[0].url, "ftp://mirror.example.com/a.iso");
    assert_eq!(parsed_mixed[1].url, "ftps://mirror.example.com/b.iso");

    // Embedded plain URLs outside `< ... >` (and blocking disallowed schemes / control chars)
    let bare = b"Download https://cdn.example.com/x.zip?a=1&amp;b=2, ignore file:///C:/a.exe and javascript:alert(1)\n";
    let parsed_bare = parse_ef2(bare).unwrap();
    assert_eq!(parsed_bare.len(), 1);
    assert_eq!(parsed_bare[0].url, "https://cdn.example.com/x.zip?a=1&b=2");

    // > 16 MiB cap enforced
    let oversized = vec![b'a'; MAX_EF2_BYTES + 1];
    assert!(parse_ef2(&oversized).is_err());
}

#[test]
fn themes_all_10_builtin_presets_custom_toml_and_wcag_contrast_rejection() {
    let presets = ThemeRegistry::built_in_presets();
    assert_eq!(presets.len(), 10);
    assert_eq!(
        ThemeRegistry::built_in_names(),
        &[
            "Obsidian Dark",
            "Midnight Nord",
            "Emerald Matrix",
            "Solarized Dark",
            "Classic Light",
            "Luna XP",
            "Aero Glass",
            "Adwaita",
            "Breeze",
            "High Contrast",
        ]
    );

    // Exact RGB verification against ShihabThemeManager.cs
    let by_name = |name: &str| -> &ThemePreset { presets.iter().find(|p| p.name == name).unwrap() };
    assert_eq!(
        by_name("Obsidian Dark").background_main,
        RgbColor::new(14, 18, 28)
    );
    assert_eq!(
        by_name("Obsidian Dark").accent_primary,
        RgbColor::new(14, 165, 233)
    );
    assert_eq!(
        by_name("Midnight Nord").background_main,
        RgbColor::new(46, 52, 64)
    );
    assert_eq!(
        by_name("Emerald Matrix").accent_primary,
        RgbColor::new(16, 185, 129)
    );
    assert_eq!(
        by_name("Solarized Dark").background_main,
        RgbColor::new(0, 43, 54)
    );
    assert_eq!(
        by_name("Classic Light").background_main,
        RgbColor::new(241, 245, 249)
    );
    assert_eq!(
        by_name("Luna XP").background_main,
        RgbColor::new(236, 233, 216)
    );
    assert_eq!(
        by_name("Aero Glass").background_main,
        RgbColor::new(228, 238, 248)
    );
    assert_eq!(
        by_name("Adwaita").background_main,
        RgbColor::new(36, 36, 36)
    );
    assert_eq!(by_name("Breeze").background_main, RgbColor::new(35, 38, 41));
    assert_eq!(
        by_name("High Contrast").accent_primary,
        RgbColor::new(255, 234, 0)
    );

    // All 10 built-in presets MUST satisfy WCAG 4.5:1 primary and 3.0:1 secondary
    for preset in &presets {
        validate_wcag_contrast(preset)
            .unwrap_or_else(|e| panic!("built-in theme {} failed WCAG: {e}", preset.name));
    }
    assert!(by_name("Obsidian Dark").is_dark());
    assert!(!by_name("Classic Light").is_dark());

    // Custom TOML loading & WCAG contrast rejection
    let tmp = tempfile::tempdir().unwrap();
    let themes_dir = tmp.path().join("themes");
    std::fs::create_dir_all(&themes_dir).unwrap();

    std::fs::write(
        themes_dir.join("cyber.toml"),
        r##"
name = "Cyber Neon"
bg_main = "#0B0E14"
bg_card = "#151A24"
bg_sidebar = "#090C10"
accent = "#00F5D4"
text_primary = "#F8FAFC"
text_secondary = "#94A3B8"
grid_alt = "#1B2230"
"##,
    )
    .unwrap();

    // Low-contrast primary text (< 4.5:1)
    std::fs::write(
        themes_dir.join("low_primary.toml"),
        r##"
name = "Low Primary"
bg_main = "#101010"
bg_card = "#202020"
text_primary = "#222222"
text_secondary = "#CCCCCC"
"##,
    )
    .unwrap();

    // Low-contrast secondary text (< 3.0:1)
    std::fs::write(
        themes_dir.join("low_secondary.toml"),
        r##"
name = "Low Secondary"
bg_main = "#101010"
bg_card = "#202020"
text_primary = "#FFFFFF"
text_secondary = "#2B2B2B"
"##,
    )
    .unwrap();

    // Oversized (> 256 KiB) TOML
    std::fs::write(
        themes_dir.join("huge.toml"),
        format!("# {}\n", "a".repeat(MAX_THEME_TOML_BYTES + 1)),
    )
    .unwrap();

    let reg = ThemeRegistry::new(Some(tmp.path()));
    let names = reg.list_available_theme_names();
    assert!(names.iter().any(|n| n == "cyber"));

    let cyber = reg.load_custom_theme("cyber").expect("valid custom TOML");
    assert_eq!(cyber.name, "Cyber Neon");
    assert_eq!(cyber.background_main, RgbColor::new(11, 14, 20));
    assert_eq!(cyber.accent_primary, RgbColor::new(0, 245, 212));
    assert_eq!(reg.resolve("cyber"), cyber);

    // WCAG rejections
    assert!(reg.load_custom_theme("low_primary").is_err());
    assert!(reg.load_custom_theme("low_secondary").is_err());
    let resolved_bad = reg.resolve("low_primary");
    validate_wcag_contrast(&resolved_bad).expect("resolve must never return low-contrast palette");

    // 256 KiB cap & path traversal & reserved name & junction rejection
    assert!(reg.load_custom_theme("huge").is_err());
    assert!(reg.load_custom_theme("../cyber").is_err());
    assert!(reg.load_custom_theme("sub/cyber").is_err());
    assert!(reg.load_custom_theme("sub\\cyber").is_err());
    assert!(reg.load_custom_theme("CON").is_err());

    let junc_real = tmp.path().join("real_themes");
    std::fs::create_dir_all(&junc_real).unwrap();
    std::fs::write(
        junc_real.join("junc.toml"),
        "bg_main = \"#000000\"\ntext_primary = \"#FFFFFF\"\n",
    )
    .unwrap();
    let junc_base = tmp.path().join("junc_base");
    std::fs::create_dir_all(&junc_base).unwrap();
    create_junction(&junc_base.join("themes"), &junc_real);
    let junc_reg = ThemeRegistry::new(Some(&junc_base));
    assert!(matches!(
        junc_reg.load_custom_theme("junc"),
        Err(MhsError::PathUnsafe(_))
    ));
}
