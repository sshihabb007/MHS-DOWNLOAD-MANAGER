use criterion::{Criterion, black_box, criterion_group, criterion_main};
use mhs_core::models::{DownloadItem, DownloadStatus, SegmentChunk};
use mhs_core::secret::SecretString;
use mhs_storage::state_store::StateStore;

fn build_1k_items_with_50_dpapi_secrets(store: &StateStore) -> Vec<DownloadItem> {
    let mut items = Vec::with_capacity(1000);
    for idx in 0..1000usize {
        let is_active = idx < 50;
        let mut item = DownloadItem {
            id: format!("{idx:032x}"),
            url: format!("https://cdn.example.com/releases/archive_{idx:04}.bin"),
            file_name: format!("archive_{idx:04}.bin"),
            save_directory: r"C:\Users\TestUser\Downloads".to_string(),
            total_bytes: 262_144,
            downloaded_bytes: if is_active { 131_072 } else { 262_144 },
            resume_supported: true,
            status_code: if is_active {
                DownloadStatus::Paused.code()
            } else {
                DownloadStatus::Completed.code()
            },
            status_text: if is_active {
                "Paused".to_string()
            } else {
                "Completed".to_string()
            },
            etag: format!("\"etag-{idx:04}\""),
            etag_host: "cdn.example.com".to_string(),
            part_file_path: if is_active {
                format!("archive_{idx:04}.bin.mhs.part")
            } else {
                String::new()
            },
            segments: if is_active {
                (0..4)
                    .map(|s| SegmentChunk {
                        segment_index: s,
                        start_byte: i64::from(s) * 65_536,
                        end_byte: (i64::from(s) + 1) * 65_536 - 1,
                        downloaded_bytes: 32_768,
                        segment_state: "Paused".to_string(),
                        part_file_path: String::new(),
                        ..Default::default()
                    })
                    .collect()
            } else {
                Vec::new()
            },
            ..Default::default()
        };

        if idx < 50 {
            item.cookies =
                SecretString::new_plain(format!("session=tok_{idx:04}; auth=abcdef0123456789"));
            store
                .vault()
                .seal_download_in_place(&mut item)
                .expect("pre-seal DPAPI secret for cached save benchmark");
        }
        items.push(item);
    }
    items
}

fn bench_save_1k_items_50_secrets(c: &mut Criterion) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let store = StateStore::new(Some(tmp.path())).expect("StateStore::new");
    let items = build_1k_items_with_50_dpapi_secrets(&store);

    // Warmup initial file creation so iterations measure steady-state atomic replacement.
    store
        .save_downloads(&items, false)
        .expect("warmup save_downloads");

    c.bench_function("save_1k_items_50_secrets", |b| {
        b.iter(|| {
            store
                .save_downloads(black_box(&items), false)
                .expect("save_downloads");
        });
    });
}

criterion_group!(benches, bench_save_1k_items_50_secrets);
criterion_main!(benches);
