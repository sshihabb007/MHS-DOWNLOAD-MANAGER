use std::ffi::OsString;
use std::io::{Cursor, Write};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;

use mhs_setup::install_ops::{
    SetupOptions, compute_chromium_unpacked_ext_id, extract_payload_zip_safely,
    install_from_payload_zip_reader, is_safe_install_dir, parse_setup_args,
    write_native_host_manifests,
};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

static JUNCTION_GATE: Mutex<()> = Mutex::new(());

fn create_junction(link_path: &Path, target_path: &Path) {
    let output = {
        let _gate = JUNCTION_GATE.lock().unwrap_or_else(|e| e.into_inner());
        Command::new("cmd.exe")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link_path)
            .arg(target_path)
            .output()
            .expect("spawn cmd.exe mklink /J")
    };
    assert!(
        output.status.success(),
        "mklink /J failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn build_zip_bytes<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a [u8], Option<u32>, bool)>,
) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        for (name, data, ext_attrs, is_symlink) in entries {
            let mut opts =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            if let Some(attrs) = ext_attrs {
                opts = opts.unix_permissions(attrs >> 16);
            }
            if is_symlink {
                writer
                    .add_symlink(name, "C:\\Windows\\System32\\evil.dll", opts)
                    .expect("add_symlink");
            } else if name.ends_with('/') {
                writer.add_directory(name, opts).expect("add_directory");
            } else {
                writer.start_file(name, opts).expect("start_file");
                writer.write_all(data).expect("write_all");
            }
        }
        writer.finish().expect("finish zip");
    }
    cursor.into_inner()
}

fn build_zip_with_raw_win_attrs(name: &str, data: &[u8], win_attrs: u32) -> Vec<u8> {
    // Build a valid minimal ZIP archive and patch central-directory external file attributes
    // to set Windows FILE_ATTRIBUTE_REPARSE_POINT (0x0400) with Unix mode = 0.
    let mut raw = build_zip_bytes([(name, data, None, false)]);
    // Patch version_made_by byte 1 to 0 (MS-DOS/Windows) and external_file_attributes in CDH.
    // Find central directory signature PK\x01\x02
    let pos = raw
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("CDH signature");
    // version made by upper byte (OS): offset +5 = 0 (FAT/Windows)
    raw[pos + 5] = 0;
    // external file attributes: offset +38..+42 (4 bytes LE)
    raw[pos + 38..pos + 42].copy_from_slice(&win_attrs.to_le_bytes());
    raw
}

#[test]
fn cli_flags_parse_with_v124_parity_and_reject_invalid_values() {
    let full_args: Vec<OsString> = vec![
        "Setup.exe",
        "--shihab-silent",
        "--shihab-no-registry",
        "--shihab-install-dir",
        r"D:\Apps\MHS Download Manager",
        "--shihab-auto-install",
        "--shihab-update-mode",
        "--shihab-wait-pid",
        "4242",
        "--shihab-relaunch",
        "--shihab-updated-from",
        "1.2.4",
        "--shihab-elevated-worker",
        "--shihab-uninstall",
        "--mehedi-no-desktop-shortcut",
        "--mehedi-no-start-menu",
        "--mehedi-no-startup",
        "--mehedi-no-browser-host",
        "--mehedi-no-torrent-assoc",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();

    let parsed = parse_setup_args(&full_args).expect("parse full v1.2.4+v2.0.0 flag set");
    assert_ne!(parsed, SetupOptions::default());
    assert!(parsed.silent);
    assert!(parsed.no_registry);
    assert_eq!(
        parsed.install_dir.as_deref(),
        Some(Path::new(r"D:\Apps\MHS Download Manager"))
    );
    assert!(parsed.auto_install);
    assert!(parsed.update_mode);
    assert_eq!(parsed.wait_pid, Some(4242));
    assert!(parsed.relaunch);
    assert_eq!(parsed.updated_from.as_deref(), Some("1.2.4"));
    assert!(parsed.elevated_worker);
    assert!(parsed.uninstall_mode);
    assert!(!parsed.desktop_shortcut);
    assert!(!parsed.start_menu);
    assert!(!parsed.startup);
    assert!(!parsed.browser_host);
    assert!(!parsed.torrent_assoc);

    // Case-insensitive `/S`, `/D`, and legacy v1.2.4 `--mehedi-no-*` aliases
    let legacy_args: Vec<OsString> = vec![
        "Setup.exe",
        "/s",
        "/d",
        r"C:\Tools\MDM",
        "--mehedi-no-desktop",
        "--mehedi-no-startmenu",
        "--mehedi-no-nativehost",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    let parsed_legacy = parse_setup_args(&legacy_args).expect("parse /s /d and v1.2.4 aliases");
    assert!(parsed_legacy.silent);
    assert_eq!(
        parsed_legacy.install_dir.as_deref(),
        Some(Path::new(r"C:\Tools\MDM"))
    );
    assert!(!parsed_legacy.desktop_shortcut);
    assert!(!parsed_legacy.start_menu);
    assert!(parsed_legacy.startup);
    assert!(!parsed_legacy.browser_host);
    assert!(parsed_legacy.torrent_assoc);

    // Missing/invalid option values must fail cleanly
    for bad in [
        vec!["Setup.exe", "--shihab-install-dir"],
        vec!["Setup.exe", "/D", "   "],
        vec!["Setup.exe", "--shihab-wait-pid"],
        vec!["Setup.exe", "--shihab-wait-pid", "0"],
        vec!["Setup.exe", "--shihab-wait-pid", "notapid"],
        vec!["Setup.exe", "--shihab-updated-from"],
    ] {
        let os_bad: Vec<OsString> = bad.into_iter().map(OsString::from).collect();
        assert!(parse_setup_args(&os_bad).is_err(), "expected error");
    }
}

#[test]
fn native_messaging_manifests_preserve_allowed_origins_and_merge_unpacked_id() {
    // 1. Verify exact v1.2.4 golden Chromium extension ID computation
    assert_eq!(
        compute_chromium_unpacked_ext_id(Path::new(
            r"C:\Program Files (x86)\MHS Download Manager\extension"
        )),
        "ocdoljgldlhgnpabnbpbahhojeolaenp"
    );
    assert_eq!(
        compute_chromium_unpacked_ext_id(Path::new(r"c:\users\alice\mdm\extension\")),
        "dcjkehgmjadjnlganbdlbiblnimeinle"
    );
    assert_eq!(
        compute_chromium_unpacked_ext_id(Path::new(
            r"\\?\C:\Program Files (x86)\MHS Download Manager\extension"
        )),
        "ocdoljgldlhgnpabnbpbahhojeolaenp"
    );

    let tmp = tempfile::tempdir().unwrap();
    let install_dir = tmp.path().join("MHS Download Manager");
    let ext_dir = install_dir.join("extension");
    let manifest_dir = tmp.path().join("manifests");
    let legacy_dir = tmp.path().join("legacy_appdata");
    std::fs::create_dir_all(&ext_dir).unwrap();
    std::fs::create_dir_all(&manifest_dir).unwrap();
    std::fs::create_dir_all(&legacy_dir).unwrap();

    // Seed pre-existing v1.2.4 Chromium & Firefox manifests with user-pinned origins/extensions
    let pinned_chrome_1 = "chrome-extension://abcdefghijklmnopabcdefghijklmnop/";
    let pinned_chrome_2 = "chrome-extension://ponmlkjihgfedcbaponmlkjihgfedcba/";
    let pre_chrome = format!(
        "{{\r\n  \"name\": \"com.shihab.mehedi.idm\",\r\n  \"path\": \"C:\\\\old\\\\launcher.cmd\",\r\n  \"type\": \"stdio\",\r\n  \"allowed_origins\": [\r\n    \"{pinned_chrome_1}\"\r\n  ]\r\n}}\r\n"
    );
    std::fs::write(manifest_dir.join("com.shihab.mehedi.idm.json"), pre_chrome).unwrap();

    let legacy_chrome = format!("{{\r\n  \"allowed_origins\": [\"{pinned_chrome_2}\"]\r\n}}");
    std::fs::write(legacy_dir.join("com.shihab.mehedi.idm.json"), legacy_chrome).unwrap();

    let pre_firefox = "{\r\n  \"name\": \"com.shihab.mehedi.idm\",\r\n  \"allowed_extensions\": [\r\n    \"idm@shihab.mehedi\",\r\n    \"custom-pin@shihab.mehedi\"\r\n  ],\r\n  \"allowed_origins\": [\r\n    \"chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/\"\r\n  ]\r\n}\r\n";
    std::fs::write(
        manifest_dir.join("com.shihab.mehedi.idm.firefox.json"),
        pre_firefox,
    )
    .unwrap();

    let exe_path = install_dir.join("mdm.exe");
    write_native_host_manifests(&manifest_dir, Some(&legacy_dir), &exe_path, &ext_dir)
        .expect("write_native_host_manifests");

    let expected_ext_id = compute_chromium_unpacked_ext_id(&ext_dir);
    let expected_new_origin = format!("chrome-extension://{expected_ext_id}/");

    let updated_chrome =
        std::fs::read_to_string(manifest_dir.join("com.shihab.mehedi.idm.json")).unwrap();
    assert!(
        updated_chrome.contains(&expected_new_origin),
        "new unpacked extension ID must be added: {updated_chrome}"
    );
    assert!(
        updated_chrome.contains(pinned_chrome_1),
        "existing manifest allowed_origins must be preserved: {updated_chrome}"
    );
    assert!(
        updated_chrome.contains(pinned_chrome_2),
        "legacy AppData allowed_origins must be merged: {updated_chrome}"
    );
    assert!(
        updated_chrome.contains("shihab_native_host_launcher.cmd"),
        "manifest path must point to launcher cmd: {updated_chrome}"
    );

    let launcher_cmd =
        std::fs::read_to_string(manifest_dir.join("shihab_native_host_launcher.cmd")).unwrap();
    assert!(launcher_cmd.contains("--shihab-native-messaging-host"));

    let updated_firefox =
        std::fs::read_to_string(manifest_dir.join("com.shihab.mehedi.idm.firefox.json")).unwrap();
    assert!(updated_firefox.contains("idm@shihab.mehedi"));
    assert!(
        updated_firefox.contains("custom-pin@shihab.mehedi"),
        "existing Firefox allowed_extensions must be preserved: {updated_firefox}"
    );
    assert!(
        updated_firefox.contains("chrome-extension://bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/"),
        "existing allowed_origins in Firefox manifest must be preserved if present: {updated_firefox}"
    );
}

#[test]
fn simulated_v124_to_v200_upgrade_preserves_user_data_and_part_files() {
    let tmp = tempfile::tempdir().unwrap();
    let install_dir = tmp.path().join("MHS Download Manager");
    let ext_dir = install_dir.join("extension");
    let data_dir = tmp.path().join("LocalAppData").join("ShihabMehediIDM");
    let downloads_dir = tmp.path().join("Downloads");
    std::fs::create_dir_all(&ext_dir).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&downloads_dir).unwrap();

    // Seed v1.2.4 installed files
    std::fs::write(install_dir.join("mdm.exe"), b"OLD-V124-MDM").unwrap();
    std::fs::write(install_dir.join("Uninstall.exe"), b"OLD-V124-UNINSTALL").unwrap();
    std::fs::write(ext_dir.join("manifest.json"), b"{\"version\":\"1.2.4\"}").unwrap();

    // Seed v1.2.4 user state & active download partial file
    let cfg_bytes = br#"{"MehediLocalBridgePort":45779,"ShihabLaunchOnStartup":true}"#.to_vec();
    let dl_bytes = br#"{"ShihabItems":[{"ShihabId":"dl-1","ShihabTotalBytes":1048576}]}"#.to_vec();
    let token_bytes = b"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_vec();
    let vault_key_bytes = vec![0xA5u8; 32];
    let part_bytes = vec![0x5Au8; 65536];

    std::fs::write(data_dir.join("shihab_config.json"), &cfg_bytes).unwrap();
    std::fs::write(data_dir.join("mehedi_downloads.json"), &dl_bytes).unwrap();
    std::fs::write(data_dir.join("bridge.token"), &token_bytes).unwrap();
    std::fs::write(data_dir.join("vault.key"), &vault_key_bytes).unwrap();
    std::fs::write(downloads_dir.join("ubuntu.iso.mhs.part"), &part_bytes).unwrap();

    // Build v2.0.0 payload ZIP
    let v2_mdm = b"MZ-RUST-V200-MDM-BINARY";
    let v2_uninst = b"MZ-RUST-V200-UNINSTALL";
    let v2_manifest = br#"{"manifest_version":3,"version":"1.2.4"}"#;
    let v2_content = b"// content";
    let v2_hook = b"// hook";
    let v2_bg = b"// bg";
    let v2_popup = b"<html></html>";
    let v2_readme = b"# MHS Download Manager 2.0.0";
    let v2_license = b"MIT License";

    let zip_bytes = build_zip_bytes([
        ("mdm.exe", v2_mdm.as_slice(), None, false),
        ("Uninstall.exe", v2_uninst.as_slice(), None, false),
        (
            "extension/manifest.json",
            v2_manifest.as_slice(),
            None,
            false,
        ),
        (
            "extension/mehedi_content.js",
            v2_content.as_slice(),
            None,
            false,
        ),
        (
            "extension/mehedi_page_hook.js",
            v2_hook.as_slice(),
            None,
            false,
        ),
        (
            "extension/shihab_background.js",
            v2_bg.as_slice(),
            None,
            false,
        ),
        (
            "extension/shihab_popup.html",
            v2_popup.as_slice(),
            None,
            false,
        ),
        ("README.md", v2_readme.as_slice(), None, false),
        ("LICENSE", v2_license.as_slice(), None, false),
    ]);

    let opts = SetupOptions {
        silent: true,
        no_registry: true,
        install_dir: Some(install_dir.clone()),
        update_mode: true,
        updated_from: Some("1.2.4".to_string()),
        ..SetupOptions::default()
    };

    let outcome = install_from_payload_zip_reader(
        Cursor::new(zip_bytes),
        &install_dir,
        &opts,
        &mut |_, _| {},
    )
    .expect("v1.2.4 -> v2.0.0 in-place upgrade");
    assert!(outcome.extracted_bytes > 0);

    // Verify upgraded payload files
    assert_eq!(std::fs::read(install_dir.join("mdm.exe")).unwrap(), v2_mdm);
    assert_eq!(
        std::fs::read(install_dir.join("Uninstall.exe")).unwrap(),
        v2_uninst
    );
    assert_eq!(
        std::fs::read(ext_dir.join("manifest.json")).unwrap(),
        v2_manifest
    );
    assert_eq!(
        std::fs::read(install_dir.join("README.md")).unwrap(),
        v2_readme
    );
    assert_eq!(
        std::fs::read(install_dir.join("LICENSE")).unwrap(),
        v2_license
    );

    // Verify ALL user data & .mhs.part files remain 100% untouched byte-for-byte
    assert_eq!(
        std::fs::read(data_dir.join("shihab_config.json")).unwrap(),
        cfg_bytes
    );
    assert_eq!(
        std::fs::read(data_dir.join("mehedi_downloads.json")).unwrap(),
        dl_bytes
    );
    assert_eq!(
        std::fs::read(data_dir.join("bridge.token")).unwrap(),
        token_bytes
    );
    assert_eq!(
        std::fs::read(data_dir.join("vault.key")).unwrap(),
        vault_key_bytes
    );
    assert_eq!(
        std::fs::read(downloads_dir.join("ubuntu.iso.mhs.part")).unwrap(),
        part_bytes
    );
}

#[test]
fn rejects_zip_slip_ads_reserved_names_symlinks_reparse_and_junctions_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Zip-Slip (with an earlier benign entry that must NOT be committed if later entry is evil)
    let dest_slip = tmp.path().join("dest_slip");
    let slip_zip = build_zip_bytes([
        ("good.txt", b"should-not-persist".as_slice(), None, false),
        ("../../evil.dll", b"pwned".as_slice(), None, false),
    ]);
    assert!(
        extract_payload_zip_safely(Cursor::new(slip_zip), &dest_slip, &mut |_, _, _| {}).is_err(),
        "Zip-Slip must fail closed"
    );
    assert!(!tmp.path().join("evil.dll").exists());
    assert!(!dest_slip.join("good.txt").exists());

    // 2. Alternate Data Stream (`:`)
    let dest_ads = tmp.path().join("dest_ads");
    let ads_zip = build_zip_bytes([("foo:bar", b"ads".as_slice(), None, false)]);
    assert!(
        extract_payload_zip_safely(Cursor::new(ads_zip), &dest_ads, &mut |_, _, _| {}).is_err(),
        "NTFS ADS entry must fail closed"
    );

    // 3. Windows reserved device name (`COM¹.txt`)
    let dest_res = tmp.path().join("dest_reserved");
    let res_zip = build_zip_bytes([("COM\u{00B9}.txt", b"device".as_slice(), None, false)]);
    assert!(
        extract_payload_zip_safely(Cursor::new(res_zip), &dest_res, &mut |_, _, _| {}).is_err(),
        "COM¹.txt reserved device name must fail closed"
    );

    // 4. Unix symlink (`0xA000`)
    let dest_sym = tmp.path().join("dest_symlink");
    let sym_zip = build_zip_bytes([("extension/link", b"".as_slice(), None, true)]);
    assert!(
        extract_payload_zip_safely(Cursor::new(sym_zip), &dest_sym, &mut |_, _, _| {}).is_err(),
        "Unix symlink 0xA000 must fail closed"
    );

    // 5. Windows reparse point (`0x0400`)
    let dest_rep = tmp.path().join("dest_win_reparse");
    let rep_zip = build_zip_with_raw_win_attrs("extension/reparse.txt", b"rep", 0x0400);
    assert!(
        extract_payload_zip_safely(Cursor::new(rep_zip), &dest_rep, &mut |_, _, _| {}).is_err(),
        "Windows reparse point 0x0400 must fail closed"
    );

    // 6. Rooted/drive path
    let dest_root = tmp.path().join("dest_rooted");
    let root_zip =
        build_zip_bytes([("/Windows/System32/evil.dll", b"bad".as_slice(), None, false)]);
    assert!(
        extract_payload_zip_safely(Cursor::new(root_zip), &dest_root, &mut |_, _, _| {}).is_err(),
        "Rooted path must fail closed"
    );

    // 7. Zip-bomb (> 200:1 ratio above 10 MiB)
    let dest_bomb = tmp.path().join("dest_bomb");
    let zeros = vec![0u8; 12 * 1024 * 1024];
    let bomb_zip = build_zip_bytes([("bomb.bin", zeros.as_slice(), None, false)]);
    assert!(
        extract_payload_zip_safely(Cursor::new(bomb_zip), &dest_bomb, &mut |_, _, _| {}).is_err(),
        "Zip-bomb (> 200:1 above 10 MiB) must fail closed"
    );
    assert!(!dest_bomb.join("bomb.bin").exists());

    // 8. NTFS junction destination must be refused
    let real_target = tmp.path().join("real_target");
    std::fs::create_dir_all(&real_target).unwrap();
    let junc_dest = tmp.path().join("junction_install_dir");
    create_junction(&junc_dest, &real_target);
    assert!(!is_safe_install_dir(&junc_dest));
    let ok_zip = build_zip_bytes([("mdm.exe", b"MZ".as_slice(), None, false)]);
    assert!(
        extract_payload_zip_safely(Cursor::new(ok_zip), &junc_dest, &mut |_, _, _| {}).is_err(),
        "NTFS junction destination must fail closed"
    );
    assert!(!real_target.join("mdm.exe").exists());
}
