use std::path::Path;

use mhs_core::models::{DownloadStatus, SegmentChunk};
use mhs_storage::ThemeRegistry;
use mhs_ui::widgets::layout::any_hitboxes_overlap;
use mhs_ui::widgets::ribbon::{RibbonActionId, RibbonBar, RibbonHit};
use mhs_ui::widgets::segment_map::{PieceState, SegmentMapBar, TORRENT_BITMAP_BUCKETS};
use mhs_ui::widgets::sidebar::{SidebarFilterId, SidebarHit, TransfersSidebar};
use mhs_ui::widgets::sparkline::{SPARKLINE_SAMPLE_CAPACITY, SpeedSparkline, SpeedUnit};
use mhs_ui::widgets::tabs::{TabItem, TabNavKey, TabStrip};
use mhs_ui::widgets::text_input::{
    Button, ButtonVariant, Checkbox, Dropdown, MemoryClipboard, ModalDialogFrame, Slider,
    TextInput, TextInputKey,
};
use mhs_ui::widgets::uia::{
    UiaControlType, UiaNodeInfo, UiaNodeProvider, UiaToggleState, UiaTreeSnapshot,
};
use mhs_ui::widgets::virtual_grid::{
    DroppedTarget, GridColumnId, GridDropTarget, GridHitTarget, GridKeyModifiers, GridNavKey,
    VirtualGrid, build_cf_hdrop_payload, extract_dropped_targets_from_paths,
    extract_dropped_targets_from_text, parse_cf_hdrop_bytes,
};
use mhs_ui::widgets::{DrawCommand, DrawList, RectF, render_draw_list};
use mhs_ui::{
    BrushCache, ChromeWindow, ChromeWindowConfig, ColorToken, D2dDeviceManager, DownloadRowView,
    FontCache, QueueSummaryView, ThemePaletteRuntime, UiSnapshot,
};
use windows::Win32::System::Variant::{VT_ARRAY, VT_BOOL, VT_BSTR, VT_I4, VT_R8, VariantClear};
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, ToggleState_On, UIA_AutomationIdPropertyId,
    UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId,
    UIA_ControlTypePropertyId, UIA_IsEnabledPropertyId, UIA_NamePropertyId,
    UIA_ToggleToggleStatePropertyId, UIA_ValueValuePropertyId,
};

fn make_row(idx: usize) -> DownloadRowView {
    let status = match idx % 6 {
        0 => DownloadStatus::Downloading,
        1 => DownloadStatus::Completed,
        2 => DownloadStatus::Paused,
        3 => DownloadStatus::Queued,
        4 => DownloadStatus::Error,
        _ => DownloadStatus::Connecting,
    };
    let total_bytes = ((idx % 500) + 1) as i64 * 1_048_576;
    let percent = if status == DownloadStatus::Completed {
        100.0
    } else {
        ((idx * 17) % 99) as f64 + 0.5
    };
    let downloaded_bytes = ((total_bytes as f64) * (percent / 100.0)) as i64;
    let speed_bps = if status == DownloadStatus::Downloading {
        ((idx % 40) + 1) as f64 * 524_288.0
    } else {
        0.0
    };
    let eta_seconds = if speed_bps > 1.0 {
        ((total_bytes - downloaded_bytes) as f64 / speed_bps) as i64
    } else {
        -1
    };
    let cat = match idx % 5 {
        0 => "Video",
        1 => "Documents",
        2 => "Compressed",
        3 => "Music",
        _ => "Programs",
    };

    DownloadRowView {
        id: format!("dl-{idx:06}"),
        url: format!("https://cdn.example.invalid/files/archive-{idx:06}.zip"),
        file_name: format!("file_{:06}.zip", 100_000usize.saturating_sub(idx)),
        save_directory: "C:\\Users\\Test\\Downloads".to_string(),
        category_name: cat.to_string(),
        queue_name: if idx.is_multiple_of(3) {
            "Night Queue".to_string()
        } else {
            "Main Download Queue".to_string()
        },
        status,
        status_text: format!("{status:?}"),
        total_bytes,
        downloaded_bytes,
        percent,
        speed_bps,
        eta_seconds,
        date_added: format!("2026-{:02}-{:02} 10:00:00", (idx % 12) + 1, (idx % 28) + 1),
        last_try_date: "2026-12-04 10:00:00".to_string(),
        checksum_status: String::new(),
        expected_checksum: String::new(),
        computed_checksum: String::new(),
        sha256_hex: String::new(),
        is_active: status == DownloadStatus::Downloading || status == DownloadStatus::Connecting,
        is_private: false,
        is_hls: false,
        is_torrent: idx.is_multiple_of(11),
        is_ytdlp: false,
        is_gallery: false,
        resume_supported: true,
        max_connections: 8,
        use_item_speed_limit: false,
        item_speed_limit_kb: 0,
        server_ip: "198.51.100.10".to_string(),
        server_country_code: "US".to_string(),
        torrent_uploaded_bytes: 0,
        torrent_upload_speed_bps: 0.0,
        torrent_active_peers: 0,
        torrent_listen_port: 0,
        active_workers: if status == DownloadStatus::Downloading {
            4
        } else {
            0
        },
        segments: Vec::new(),
    }
}

#[test]
fn virtual_grid_100k_slicing_sort_selection_and_resize() {
    let rows: Vec<DownloadRowView> = (0..100_000).map(make_row).collect();
    let palette =
        ThemePaletteRuntime::from_registry(&ThemeRegistry::default(), "Obsidian Dark", 100);
    let viewport = RectF::new(0.0, 0.0, 1280.0, 720.0);

    let mut grid = VirtualGrid::new();
    assert_eq!(grid.columns().len(), 8);
    let expected_titles = [
        "File Name",
        "Size",
        "Status",
        "Progress",
        "Speed",
        "Time Left",
        "Queue / Category",
        "Added",
    ];
    for (col, title) in grid.columns().iter().zip(expected_titles.iter()) {
        assert_eq!(col.title, *title);
    }

    grid.sync_rows(&rows);
    let mut draw_list = DrawList::new();

    // Frame 1 at top (scroll = 0)
    grid.build_draw_list(&rows, viewport, &palette, &mut draw_list);
    let visible_top = grid.last_rendered_range();
    assert!(
        visible_top.len() <= 24,
        "1280x720 grid must slice to ~20-23 rows (+2 overscan), got {}",
        visible_top.len()
    );
    assert_eq!(visible_top.start, 0);
    assert!(draw_list.contains_text(&rows[0].file_name));
    assert!(!draw_list.contains_text(&rows[50_000].file_name));

    // Scroll to middle (row 50,000) and verify steady-state DrawList zero heap churn after warm-up
    grid.set_scroll_offset_y(50_000.0 * grid.row_height(), rows.len(), viewport);
    draw_list.clear();
    grid.build_draw_list(&rows, viewport, &palette, &mut draw_list);
    let visible_mid = grid.last_rendered_range();
    assert_eq!(visible_mid.start, 50_000);
    assert!(visible_mid.len() <= 24);
    assert!(draw_list.contains_text(&rows[50_000].file_name));
    assert!(!draw_list.contains_text(&rows[0].file_name));

    // Warm-up another frame and ensure capacities stop growing when scrolling
    let cap_cmds = draw_list.commands_capacity();
    let cap_text = draw_list.text_capacity();
    let cap_pts = draw_list.points_capacity();
    grid.set_scroll_offset_y(60_000.0 * grid.row_height(), rows.len(), viewport);
    draw_list.clear();
    grid.build_draw_list(&rows, viewport, &palette, &mut draw_list);
    assert_eq!(draw_list.commands_capacity(), cap_cmds);
    assert_eq!(draw_list.text_capacity(), cap_text);
    assert_eq!(draw_list.points_capacity(), cap_pts);

    // Column sorting ascending & descending across all 8 columns
    for col_id in GridColumnId::ALL {
        grid.sort_by(&rows, col_id, true);
        assert_eq!(grid.sort_column(), Some(col_id));
        assert!(grid.sort_ascending());
        assert_eq!(grid.sort_order().len(), rows.len());

        let first_asc = grid.visual_to_data_index(0).expect("row 0");
        let last_asc = grid.visual_to_data_index(rows.len() - 1).expect("last row");

        grid.toggle_sort(&rows, col_id);
        assert!(!grid.sort_ascending());
        let first_desc = grid.visual_to_data_index(0).expect("row 0 desc");
        let last_desc = grid
            .visual_to_data_index(rows.len() - 1)
            .expect("last row desc");

        match col_id {
            GridColumnId::FileName => {
                assert!(
                    rows[first_asc].file_name.to_ascii_lowercase()
                        <= rows[last_asc].file_name.to_ascii_lowercase()
                );
                assert!(
                    rows[first_desc].file_name.to_ascii_lowercase()
                        >= rows[last_desc].file_name.to_ascii_lowercase()
                );
            }
            GridColumnId::Size => {
                assert!(rows[first_asc].total_bytes <= rows[last_asc].total_bytes);
                assert!(rows[first_desc].total_bytes >= rows[last_desc].total_bytes);
            }
            GridColumnId::Status => {
                assert!(rows[first_asc].status.code() <= rows[last_asc].status.code());
                assert!(rows[first_desc].status.code() >= rows[last_desc].status.code());
            }
            GridColumnId::Progress => {
                assert!(rows[first_asc].percent <= rows[last_asc].percent);
                assert!(rows[first_desc].percent >= rows[last_desc].percent);
            }
            GridColumnId::Speed => {
                assert!(rows[first_asc].speed_bps <= rows[last_asc].speed_bps);
                assert!(rows[first_desc].speed_bps >= rows[last_desc].speed_bps);
            }
            GridColumnId::TimeLeft => {
                assert!(rows[first_asc].eta_seconds <= rows[last_asc].eta_seconds);
                assert!(rows[first_desc].eta_seconds >= rows[last_desc].eta_seconds);
            }
            GridColumnId::QueueCategory => {
                assert!(rows[first_asc].queue_name <= rows[last_asc].queue_name);
                assert!(rows[first_desc].queue_name >= rows[last_desc].queue_name);
            }
            GridColumnId::Added => {
                assert!(rows[first_asc].date_added <= rows[last_asc].date_added);
                assert!(rows[first_desc].date_added >= rows[last_desc].date_added);
            }
        }
    }

    // Multi-select: Click, Ctrl+Click, Shift+Click, Ctrl+A, Keyboard Nav
    grid.sort_by(&rows, GridColumnId::FileName, true);
    grid.click_row(
        10,
        GridKeyModifiers {
            ctrl: false,
            shift: false,
        },
        rows.len(),
    );
    assert_eq!(grid.selected_count(), 1);
    assert_eq!(grid.focused_visual_row(), Some(10));

    grid.click_row(
        15,
        GridKeyModifiers {
            ctrl: true,
            shift: false,
        },
        rows.len(),
    );
    assert_eq!(grid.selected_count(), 2);

    grid.click_row(
        12,
        GridKeyModifiers {
            ctrl: false,
            shift: true,
        },
        rows.len(),
    );
    // Shift from anchor=15 to 12 selects rows 12..=15 -> 4 rows
    assert_eq!(grid.selected_count(), 4);

    grid.select_all(rows.len());
    assert_eq!(grid.selected_count(), rows.len());

    // Keyboard navigation clears range and follows focus
    assert!(grid.handle_key(
        GridNavKey::Home,
        GridKeyModifiers {
            ctrl: false,
            shift: false
        },
        rows.len(),
        viewport
    ));
    assert_eq!(grid.focused_visual_row(), Some(0));
    assert_eq!(grid.selected_count(), 1);
    assert!(grid.handle_key(
        GridNavKey::Down,
        GridKeyModifiers {
            ctrl: false,
            shift: true
        },
        rows.len(),
        viewport
    ));
    assert_eq!(grid.focused_visual_row(), Some(1));
    assert_eq!(grid.selected_count(), 2);

    // Column width resize clamping
    let col0_min = grid.columns()[0].min_width;
    let col0_max = grid.columns()[0].max_width;
    assert_eq!(grid.set_column_width(0, 5.0), col0_min);
    assert_eq!(grid.set_column_width(0, 10_000.0), col0_max);

    // Hit testing header vs body row
    assert!(matches!(
        grid.hit_test(40.0, 10.0, viewport, rows.len()),
        Some(GridHitTarget::Header(GridColumnId::FileName))
    ));
    assert!(matches!(
        grid.hit_test(40.0, grid.header_height() + 10.0, viewport, rows.len()),
        Some(GridHitTarget::Row(_))
    ));

    // CF_HDROP payload round-trip + dropped target validation
    let p1 = Path::new("C:\\Downloads\\installer.exe");
    let p2 = Path::new("D:\\Media\\sample.mp4");
    let hdrop_bytes = build_cf_hdrop_payload(&[p1, p2]).expect("build CF_HDROP payload");
    let parsed_paths = parse_cf_hdrop_bytes(&hdrop_bytes).expect("parse CF_HDROP payload");
    assert_eq!(
        parsed_paths,
        vec![
            "C:\\Downloads\\installer.exe".to_string(),
            "D:\\Media\\sample.mp4".to_string()
        ]
    );

    let extracted = extract_dropped_targets_from_text(
        "https://example.com/archive.zip\njavascript:alert(1)\nmagnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567\nC:\\Temp\\foo.torrent\n",
    );
    assert_eq!(
        extracted,
        vec![
            DroppedTarget::Url("https://example.com/archive.zip".to_string()),
            DroppedTarget::Url(
                "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".to_string()
            ),
            DroppedTarget::FilePath("C:\\Temp\\foo.torrent".into()),
        ]
    );
    let safe_paths = extract_dropped_targets_from_paths(&[
        "C:\\Users\\Test\\sample.torrent".to_string(),
        "\\\\evil\\share\\payload.exe".to_string(),
        "C:\\bad\npath.txt".to_string(),
    ]);
    assert_eq!(
        safe_paths,
        vec![DroppedTarget::FilePath(
            "C:\\Users\\Test\\sample.torrent".into()
        )]
    );
    let _drop_target: windows::Win32::System::Ole::IDropTarget =
        GridDropTarget::new(std::sync::Arc::new(|_| {})).into();
}

#[test]
fn segment_map_128_http_and_512_torrent_bounds_and_non_overlap() {
    let bounds = RectF::new(16.0, 20.0, 640.0, 24.0);
    let bar = SegmentMapBar::new();
    let palette =
        ThemePaletteRuntime::from_registry(&ThemeRegistry::default(), "Obsidian Dark", 100);

    // 1..=128 HTTP segments
    for seg_count in [1usize, 8, 128] {
        let total = 128 * 1024 * 1024_i64;
        let step = total / seg_count as i64;
        let segments: Vec<SegmentChunk> = (0..seg_count)
            .map(|i| {
                let start = i as i64 * step;
                let end = if i + 1 == seg_count {
                    total - 1
                } else {
                    (i as i64 + 1) * step - 1
                };
                let span = end - start + 1;
                let downloaded = match i % 3 {
                    0 => span,
                    1 => span / 2,
                    _ => 0,
                };
                SegmentChunk {
                    segment_index: i as i32,
                    start_byte: start,
                    end_byte: end,
                    downloaded_bytes: downloaded,
                    segment_state: if downloaded == span {
                        "Completed".to_string()
                    } else if downloaded > 0 {
                        "Active".to_string()
                    } else {
                        "Idle".to_string()
                    },
                    ..Default::default()
                }
            })
            .collect();

        let rects = bar.compute_http_segment_rects(bounds, total, &segments);
        assert_eq!(rects.len(), seg_count);
        for (i, sr) in rects.iter().enumerate() {
            assert!(
                sr.rect.x >= bounds.x
                    && sr.rect.right() <= bounds.right() + 0.01
                    && sr.rect.y >= bounds.y
                    && sr.rect.bottom() <= bounds.bottom() + 0.01,
                "segment {i} out of bounds: {:?} vs {:?}",
                sr.rect,
                bounds
            );
            if i > 0 {
                assert!(
                    sr.rect.x >= rects[i - 1].rect.right() - 0.01,
                    "segment {i} overlapped previous: prev={:?} cur={:?}",
                    rects[i - 1].rect,
                    sr.rect
                );
            }
        }

        let mut draw_list = DrawList::new();
        bar.build_http_draw_list(bounds, total, &segments, &palette, &mut draw_list);
        assert!(!draw_list.commands().is_empty());
    }

    // 512-bucket BitTorrent piece bitmap (across <512, ==512, and >512 pieces)
    for piece_count in [64usize, 512, 2048] {
        let pieces: Vec<PieceState> = (0..piece_count)
            .map(|i| match i % 4 {
                0 => PieceState::Completed,
                1 => PieceState::Active,
                2 => PieceState::Available,
                _ => PieceState::Missing,
            })
            .collect();
        let downsampled = SegmentMapBar::downsample_pieces_to_512(&pieces);
        assert_eq!(downsampled.len(), TORRENT_BITMAP_BUCKETS);

        let bucket_rects = bar.compute_torrent_bucket_rects(bounds, &pieces);
        assert!(!bucket_rects.is_empty());
        assert!(bucket_rects.len() <= TORRENT_BITMAP_BUCKETS);
        for (i, br) in bucket_rects.iter().enumerate() {
            assert!(
                br.rect.x >= bounds.x
                    && br.rect.right() <= bounds.right() + 0.01
                    && br.rect.y >= bounds.y
                    && br.rect.bottom() <= bounds.bottom() + 0.01,
                "torrent bucket {i} out of bounds: {:?}",
                br.rect
            );
            if i > 0 {
                assert!(
                    br.rect.x >= bucket_rects[i - 1].rect.right() - 0.01,
                    "torrent bucket {i} overlapped previous: prev={:?} cur={:?}",
                    bucket_rects[i - 1].rect,
                    br.rect
                );
            }
        }

        let mut draw_list = DrawList::new();
        bar.build_torrent_draw_list(bounds, &pieces, &palette, &mut draw_list);
        assert!(!draw_list.commands().is_empty());
    }
}

#[test]
fn sparkline_120_ring_buffer_peak_scaling_and_units() {
    let mut spark = SpeedSparkline::new(SpeedUnit::MegaBytesPerSec);
    assert_eq!(spark.capacity(), SPARKLINE_SAMPLE_CAPACITY);
    assert_eq!(spark.len(), 0);

    // Push 150 samples; oldest 30 must be evicted, latest 120 retained
    for i in 1..=150 {
        let bps = (i as f64) * 100_000.0;
        spark.push_sample(bps);
    }
    assert_eq!(spark.len(), 120);
    let samples = spark.samples_chronological();
    assert_eq!(samples.len(), 120);
    assert!((samples[0] - 31.0 * 100_000.0).abs() < 1e-6);
    assert!((samples[119] - 150.0 * 100_000.0).abs() < 1e-6);
    assert!((spark.peak_bps() - 15_000_000.0).abs() < 1e-6);

    let mbps_label = spark.format_peak_label();
    assert!(
        mbps_label.contains("MB/s"),
        "expected MB/s peak label, got {mbps_label}"
    );

    assert_eq!(spark.toggle_unit(), SpeedUnit::MegaBitsPerSec);
    let bits_label = spark.format_peak_label();
    assert!(
        bits_label.contains("Mbps"),
        "expected Mbps peak label, got {bits_label}"
    );

    let palette =
        ThemePaletteRuntime::from_registry(&ThemeRegistry::default(), "Obsidian Dark", 100);
    let bounds = RectF::new(10.0, 10.0, 420.0, 140.0);
    let mut draw_list = DrawList::new();
    spark.build_draw_list(bounds, &palette, &mut draw_list);

    let has_polyline = draw_list
        .commands()
        .iter()
        .any(|c| matches!(c, DrawCommand::DrawPolyline { .. }));
    let has_polygon = draw_list
        .commands()
        .iter()
        .any(|c| matches!(c, DrawCommand::FillPolygon { .. }));
    assert!(has_polyline);
    assert!(has_polygon);
    assert!(draw_list.contains_text(&bits_label));
}

#[test]
fn tab_strip_single_row_no_click_bounce_and_keyboard_nav() {
    let items = vec![
        TabItem::new("status", "Download status"),
        TabItem::new("limiter", "Speed Limiter"),
        TabItem::new("completion", "Options on completion"),
        TabItem::new("files", "Files"),
        TabItem::new("peers", "Peers"),
        TabItem::new("trackers", "Trackers"),
    ];
    let mut strip = TabStrip::new(items);
    let wide_bounds = RectF::new(0.0, 0.0, 760.0, 34.0);
    strip.layout(wide_bounds, 1.0).expect("layout tab strip");
    assert!(!strip.is_overflowing());

    let initial_rects = strip.tab_rects().to_vec();
    let initial_ids: Vec<String> = strip.tabs().iter().map(|t| t.id.clone()).collect();
    // Single-row invariant: every tab has identical y and height
    for r in &initial_rects {
        assert!((r.y - initial_rects[0].y).abs() < 0.01);
        assert!((r.height - initial_rects[0].height).abs() < 0.01);
    }

    // Click tabs in reverse order: order and rects must NEVER swap/bounce
    for idx in [5usize, 2, 4, 0, 3, 1] {
        let target_rect = initial_rects[idx];
        let hit = strip.click(
            target_rect.x + target_rect.width * 0.5,
            target_rect.y + target_rect.height * 0.5,
            wide_bounds,
        );
        assert_eq!(hit, Some(idx));
        assert_eq!(strip.selected_index(), idx);
        let cur_ids: Vec<String> = strip.tabs().iter().map(|t| t.id.clone()).collect();
        assert_eq!(cur_ids, initial_ids);
        assert_eq!(strip.tab_rects(), initial_rects.as_slice());
    }

    // Keyboard navigation: Home, Right, Left, End
    assert!(strip.handle_key(TabNavKey::Home, wide_bounds));
    assert_eq!(strip.selected_index(), 0);
    assert!(strip.handle_key(TabNavKey::Right, wide_bounds));
    assert_eq!(strip.selected_index(), 1);
    assert!(strip.handle_key(TabNavKey::End, wide_bounds));
    assert_eq!(strip.selected_index(), 5);
    assert!(strip.handle_key(TabNavKey::Left, wide_bounds));
    assert_eq!(strip.selected_index(), 4);

    // Narrow bounds trigger single-row horizontal overflow with scroll arrows
    let narrow_bounds = RectF::new(0.0, 0.0, 260.0, 34.0);
    strip
        .layout(narrow_bounds, 1.0)
        .expect("layout narrow strip");
    assert!(strip.is_overflowing());
    assert!(strip.handle_key(TabNavKey::End, narrow_bounds));
    assert!(strip.scroll_offset_x() > 0.0);
}

#[test]
fn ribbon_and_sidebar_taffy_layout_non_overlapping_hitboxes() {
    let palette =
        ThemePaletteRuntime::from_registry(&ThemeRegistry::default(), "Obsidian Dark", 100);

    // RibbonBar: 11 toolbar buttons + split dropdown on Queues
    let mut ribbon = RibbonBar::new();
    assert_eq!(RibbonActionId::ALL.len(), 11);
    ribbon.set_queues(&[
        QueueSummaryView {
            queue_name: "Main Download Queue".to_string(),
            is_running: true,
            max_concurrent_files: 4,
            total_items: 10,
            active_items: 2,
            queued_items: 5,
            paused_items: 1,
            completed_items: 2,
            error_items: 0,
            enable_scheduled_start: false,
            start_time_hhmm: "00:00".to_string(),
            enable_scheduled_stop: false,
            stop_time_hhmm: "06:00".to_string(),
            enable_periodic_sync: false,
        },
        QueueSummaryView {
            queue_name: "Night Queue".to_string(),
            is_running: false,
            max_concurrent_files: 2,
            total_items: 3,
            active_items: 0,
            queued_items: 3,
            paused_items: 0,
            completed_items: 0,
            error_items: 0,
            enable_scheduled_start: true,
            start_time_hhmm: "01:00".to_string(),
            enable_scheduled_stop: true,
            stop_time_hhmm: "06:00".to_string(),
            enable_periodic_sync: false,
        },
    ]);
    let ribbon_bounds = RectF::new(0.0, 0.0, 1280.0, 72.0);
    ribbon.layout(ribbon_bounds, 1.0).expect("ribbon layout");
    assert!(!any_hitboxes_overlap(ribbon.hitboxes()));

    // Verify all 11 primary actions + Queues split dropdown exist and hit-test cleanly
    for action in RibbonActionId::ALL {
        let primary_box = ribbon
            .hitboxes()
            .iter()
            .find(|h| h.tag == RibbonHit::Primary(action))
            .expect("missing primary ribbon hitbox");
        assert_eq!(
            ribbon.hit_test(
                primary_box.rect.x + primary_box.rect.width * 0.5,
                primary_box.rect.y + primary_box.rect.height * 0.5,
            ),
            Some(RibbonHit::Primary(action))
        );
    }
    let split_box = ribbon
        .hitboxes()
        .iter()
        .find(|h| h.tag == RibbonHit::SplitDropdown(RibbonActionId::Queues))
        .expect("missing Queues split dropdown hitbox");
    assert_eq!(
        ribbon.hit_test(
            split_box.rect.x + split_box.rect.width * 0.5,
            split_box.rect.y + split_box.rect.height * 0.5,
        ),
        Some(RibbonHit::SplitDropdown(RibbonActionId::Queues))
    );

    let mut draw_list = DrawList::new();
    ribbon
        .build_draw_list(ribbon_bounds, &palette, &mut draw_list)
        .expect("ribbon draw list");
    assert!(draw_list.contains_text("Add URL"));
    assert!(draw_list.contains_text("Media / YouTube"));
    assert!(draw_list.contains_text("Remote / LAN"));

    // TransfersSidebar: 11 category/filter pills + LocalStorageCard
    let mut sidebar = TransfersSidebar::new();
    assert_eq!(SidebarFilterId::ALL.len(), 11);
    let snap = UiSnapshot {
        items: (0..22).map(make_row).collect(),
        total_count: 22,
        active_count: 8,
        queued_count: 3,
        paused_count: 4,
        completed_count: 4,
        error_count: 3,
        free_disk_bytes: 120 * 1024 * 1024 * 1024,
        ..Default::default()
    };
    sidebar.update_from_snapshot(&snap);
    sidebar.set_storage_stats(
        380 * 1024 * 1024 * 1024,
        500 * 1024 * 1024 * 1024,
        120 * 1024 * 1024 * 1024,
        "Speed: Unlimited",
    );

    let sidebar_bounds = RectF::new(0.0, 72.0, 224.0, 600.0);
    sidebar.layout(sidebar_bounds, 1.0).expect("sidebar layout");
    assert!(!any_hitboxes_overlap(sidebar.hitboxes()));
    assert_eq!(sidebar.count(SidebarFilterId::AllDownloads), 22);
    assert!(sidebar.storage_card().card_rect.bottom() <= sidebar_bounds.bottom() + 0.01);

    for filter in SidebarFilterId::ALL {
        let pill = sidebar
            .hitboxes()
            .iter()
            .find(|h| h.tag == SidebarHit::Filter(filter))
            .expect("missing sidebar pill hitbox");
        assert_eq!(
            sidebar.hit_test(
                pill.rect.x + pill.rect.width * 0.5,
                pill.rect.y + pill.rect.height * 0.5,
            ),
            Some(SidebarHit::Filter(filter))
        );
    }

    draw_list.clear();
    sidebar
        .build_draw_list(sidebar_bounds, &palette, &mut draw_list)
        .expect("sidebar draw list");
    assert!(draw_list.contains_text("All Downloads"));
    assert!(draw_list.contains_text("Programs / Torrents"));
    assert!(draw_list.contains_text("Local Storage"));
}

#[test]
fn text_input_and_form_primitives_utf8_selection_clipboard_password() {
    let mut clip = MemoryClipboard::default();
    let mut input = TextInput::new("url_input").with_placeholder("Enter URL...");
    input.set_focused(true);

    // Insert UTF-8 multi-byte text (ASCII + Bengali + emoji)
    input.insert_str("https://বাংলা.example/🚀");
    assert_eq!(input.text(), "https://বাংলা.example/🚀");
    assert!(input.text().is_char_boundary(input.cursor()));

    // Move left across emoji & Bengali boundaries without panicking
    input.move_left(true); // selects 🚀
    assert_eq!(input.selected_text(), "🚀");
    input.backspace();
    assert_eq!(input.text(), "https://বাংলা.example/");

    // Copy/Cut/Paste/SelectAll round-trip
    input.select_all();
    assert!(input.handle_key(TextInputKey::Copy, false, &mut clip));
    assert_eq!(clip.text(), "https://বাংলা.example/");

    input.move_home(false);
    input.move_right(true); // 'h'
    input.delete();
    assert_eq!(input.text(), "ttps://বাংলা.example/");

    input.select_all();
    assert!(input.handle_key(TextInputKey::Paste, false, &mut clip));
    assert_eq!(input.text(), "https://বাংলা.example/");

    // Password masking (•) and clipboard refusal on masked field
    let mut pw = TextInput::new("pw_input").with_password_mode(true);
    pw.insert_str("s3cr3tবাংলা");
    let masked: String = pw.display_text().into_owned();
    assert_eq!(masked.chars().count(), "s3cr3tবাংলা".chars().count());
    assert!(masked.chars().all(|c| c == '•'));
    pw.select_all();
    assert!(pw.copy_selection().is_none());
    assert!(pw.cut_selection().is_none());

    // Core form primitives: Button, Checkbox, Dropdown, Slider, ModalDialogFrame
    let palette =
        ThemePaletteRuntime::from_registry(&ThemeRegistry::default(), "Obsidian Dark", 100);
    let mut draw_list = DrawList::new();
    let btn = Button::new("ok_btn", "Start Download", ButtonVariant::Primary);
    btn.build_draw_list(
        RectF::new(10.0, 10.0, 140.0, 32.0),
        &palette,
        &mut draw_list,
    );

    let mut chk = Checkbox::new("chk_auto", "Auto-start", false);
    chk.toggle();
    assert!(chk.checked);
    chk.build_draw_list(
        RectF::new(10.0, 50.0, 160.0, 24.0),
        &palette,
        &mut draw_list,
    );

    let mut dd = Dropdown::new(
        "queue_dd",
        vec!["Main Download Queue".into(), "Night Queue".into()],
    );
    dd.select(Some(1));
    assert_eq!(dd.selected_text(), Some("Night Queue"));
    dd.build_draw_list(
        RectF::new(10.0, 82.0, 200.0, 28.0),
        &palette,
        &mut draw_list,
    );

    let mut slider = Slider::new("conn_slider", 1.0, 32.0, 1.0, 8.0);
    slider.set_value(100.0);
    assert_eq!(slider.value(), 32.0);
    slider.build_draw_list(
        RectF::new(10.0, 120.0, 200.0, 24.0),
        &palette,
        &mut draw_list,
    );

    let modal = ModalDialogFrame::new(
        "Add New Download",
        vec![
            Button::new("cancel", "Cancel", ButtonVariant::Secondary),
            btn,
        ],
    );
    modal
        .build_draw_list(
            RectF::new(40.0, 40.0, 520.0, 340.0),
            &palette,
            &mut draw_list,
        )
        .expect("modal dialog layout & draw");
    assert!(draw_list.contains_text("Add New Download"));
}

#[test]
fn render_draw_list_live_d2d_warp_and_uia_provider() {
    let warp_mgr = D2dDeviceManager::new(true).expect("WARP D2D device manager");
    let palette =
        ThemePaletteRuntime::from_registry(&ThemeRegistry::default(), "Obsidian Dark", 100);
    let win = ChromeWindow::new(
        ChromeWindowConfig {
            title: "Widget Render Smoke Test".to_string(),
            width_dip: 1280.0,
            height_dip: 720.0,
            visible: false,
            ..Default::default()
        },
        palette.clone(),
    )
    .expect("hidden ChromeWindow");
    let target = warp_mgr
        .create_hwnd_target(win.hwnd(), 1280, 720, 96.0)
        .expect("HwndRenderTarget");

    let mut brushes = BrushCache::new();
    let mut fonts = FontCache::from_device(&warp_mgr);
    let mut draw_list = DrawList::new();

    let mut ribbon = RibbonBar::new();
    ribbon
        .build_draw_list(
            RectF::new(0.0, 32.0, 1280.0, 72.0),
            &palette,
            &mut draw_list,
        )
        .expect("ribbon draw list");

    let mut sidebar = TransfersSidebar::new();
    sidebar
        .build_draw_list(
            RectF::new(0.0, 104.0, 224.0, 616.0),
            &palette,
            &mut draw_list,
        )
        .expect("sidebar draw list");

    let rows: Vec<DownloadRowView> = (0..50).map(make_row).collect();
    let mut grid = VirtualGrid::new();
    grid.sync_rows(&rows);
    grid.build_draw_list(
        &rows,
        RectF::new(224.0, 104.0, 1056.0, 450.0),
        &palette,
        &mut draw_list,
    );

    let mut spark = SpeedSparkline::new(SpeedUnit::MegaBytesPerSec);
    for i in 1..=30 {
        spark.push_sample(i as f64 * 250_000.0);
    }
    spark.build_draw_list(
        RectF::new(224.0, 560.0, 500.0, 140.0),
        &palette,
        &mut draw_list,
    );

    let seg_bar = SegmentMapBar::new();
    let segs = vec![
        SegmentChunk {
            segment_index: 0,
            start_byte: 0,
            end_byte: 499_999,
            downloaded_bytes: 500_000,
            segment_state: "Completed".to_string(),
            ..Default::default()
        },
        SegmentChunk {
            segment_index: 1,
            start_byte: 500_000,
            end_byte: 999_999,
            downloaded_bytes: 250_000,
            segment_state: "Active".to_string(),
            ..Default::default()
        },
    ];
    seg_bar.build_http_draw_list(
        RectF::new(736.0, 560.0, 520.0, 24.0),
        1_000_000,
        &segs,
        &palette,
        &mut draw_list,
    );

    let mut tabs = TabStrip::new(vec![
        TabItem::new("status", "Download status"),
        TabItem::new("peers", "Peers"),
    ]);
    tabs.build_draw_list(
        RectF::new(736.0, 600.0, 520.0, 32.0),
        &palette,
        &mut draw_list,
    )
    .expect("tabs draw list");

    let mut input = TextInput::new("search").with_placeholder("Search...");
    input.insert_str("ubuntu.iso");
    input.build_draw_list(
        RectF::new(736.0, 644.0, 300.0, 30.0),
        &palette,
        &mut draw_list,
    );

    target.begin_draw();
    target.clear(palette.color(ColorToken::BackgroundMain));
    render_draw_list(
        &draw_list,
        warp_mgr.device_context(),
        &mut brushes,
        &mut fonts,
        &palette,
    )
    .expect("render_draw_list on WARP must succeed");
    let hr = target
        .end_draw_and_present(0)
        .expect("end_draw_and_present");
    assert!(hr.is_ok(), "WARP present failed: 0x{:08X}", hr.0 as u32);

    // UIA Tree + Live COM IRawElementProviderSimple verification
    let mut tree = UiaTreeSnapshot::new();
    tree.push_node(UiaNodeInfo {
        automation_id: "ribbon_add_url".to_string(),
        name: "Add URL".to_string(),
        control_type: UiaControlType::Button,
        bounds: RectF::new(10.0, 36.0, 72.0, 60.0),
        is_enabled: true,
        is_keyboard_focusable: true,
        has_keyboard_focus: false,
        value: Some("https://example.com".to_string()),
        toggle_state: None,
        is_selected: None,
        children: Vec::new(),
    });
    tree.push_node(UiaNodeInfo {
        automation_id: "chk_auto".to_string(),
        name: "Auto-start".to_string(),
        control_type: UiaControlType::CheckBox,
        bounds: RectF::new(10.0, 110.0, 120.0, 24.0),
        is_enabled: true,
        is_keyboard_focusable: true,
        has_keyboard_focus: false,
        value: None,
        toggle_state: Some(UiaToggleState::On),
        is_selected: None,
        children: Vec::new(),
    });

    assert_eq!(
        tree.find_by_automation_id("ribbon_add_url")
            .map(|n| n.name.as_str()),
        Some("Add URL")
    );
    assert_eq!(
        tree.hit_test(20.0, 120.0).map(|n| n.automation_id.as_str()),
        Some("chk_auto")
    );

    let btn_provider: IRawElementProviderSimple = UiaNodeProvider::new(
        tree.find_by_automation_id("ribbon_add_url")
            .expect("node")
            .clone(),
        win.hwnd(),
    )
    .into();

    unsafe {
        let mut ct_var = btn_provider
            .GetPropertyValue(UIA_ControlTypePropertyId)
            .expect("ControlType");
        assert_eq!(ct_var.Anonymous.Anonymous.vt, VT_I4);
        assert_eq!(
            ct_var.Anonymous.Anonymous.Anonymous.lVal,
            UIA_ButtonControlTypeId.0
        );
        let _ = VariantClear(&mut ct_var);

        let mut name_var = btn_provider
            .GetPropertyValue(UIA_NamePropertyId)
            .expect("Name");
        assert_eq!(name_var.Anonymous.Anonymous.vt, VT_BSTR);
        assert_eq!(
            name_var.Anonymous.Anonymous.Anonymous.bstrVal.to_string(),
            "Add URL"
        );
        let _ = VariantClear(&mut name_var);

        let mut aid_var = btn_provider
            .GetPropertyValue(UIA_AutomationIdPropertyId)
            .expect("AutomationId");
        assert_eq!(aid_var.Anonymous.Anonymous.vt, VT_BSTR);
        assert_eq!(
            aid_var.Anonymous.Anonymous.Anonymous.bstrVal.to_string(),
            "ribbon_add_url"
        );
        let _ = VariantClear(&mut aid_var);

        let mut en_var = btn_provider
            .GetPropertyValue(UIA_IsEnabledPropertyId)
            .expect("IsEnabled");
        assert_eq!(en_var.Anonymous.Anonymous.vt, VT_BOOL);
        assert!(en_var.Anonymous.Anonymous.Anonymous.boolVal.as_bool());
        let _ = VariantClear(&mut en_var);

        let mut val_var = btn_provider
            .GetPropertyValue(UIA_ValueValuePropertyId)
            .expect("Value");
        assert_eq!(val_var.Anonymous.Anonymous.vt, VT_BSTR);
        assert_eq!(
            val_var.Anonymous.Anonymous.Anonymous.bstrVal.to_string(),
            "https://example.com"
        );
        let _ = VariantClear(&mut val_var);

        let mut rect_var = btn_provider
            .GetPropertyValue(UIA_BoundingRectanglePropertyId)
            .expect("BoundingRectangle");
        assert_eq!(rect_var.Anonymous.Anonymous.vt.0, VT_ARRAY.0 | VT_R8.0);
        let _ = VariantClear(&mut rect_var);
    }

    let chk_provider: IRawElementProviderSimple = UiaNodeProvider::new(
        tree.find_by_automation_id("chk_auto")
            .expect("chk node")
            .clone(),
        win.hwnd(),
    )
    .into();
    unsafe {
        let mut ct_var = chk_provider
            .GetPropertyValue(UIA_ControlTypePropertyId)
            .expect("CheckBox ControlType");
        assert_eq!(
            ct_var.Anonymous.Anonymous.Anonymous.lVal,
            UIA_CheckBoxControlTypeId.0
        );
        let _ = VariantClear(&mut ct_var);

        let mut tog_var = chk_provider
            .GetPropertyValue(UIA_ToggleToggleStatePropertyId)
            .expect("ToggleState");
        assert_eq!(tog_var.Anonymous.Anonymous.vt, VT_I4);
        assert_eq!(tog_var.Anonymous.Anonymous.Anonymous.lVal, ToggleState_On.0);
        let _ = VariantClear(&mut tog_var);
    }
}
