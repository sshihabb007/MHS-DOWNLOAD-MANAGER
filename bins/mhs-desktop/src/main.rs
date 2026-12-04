#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mhs_app::{
    AddDownloadRequest, AppKernel, LaunchMode, ParsedCliArgs, UiEvent,
    resolve_youtube_streams_blocking,
};
use mhs_core::error::MhsResult;
use mhs_servers::{
    BridgeHooks, BridgeServerOptions, Cnl2ServerOptions, DEFAULT_BRIDGE_PORT, DEFAULT_CNL2_PORT,
    DEFAULT_REMOTE_UI_PORT, MAIN_QUEUE_NAME, NativeHostOptions, RemoteUiServerOptions,
    forward_cli_to_running_instance, run_cli_subcommand, run_mcp_stdio_server,
    run_native_messaging_loop_with_options, start_bridge_server_with_options,
    start_cnl2_server_with_options, start_remote_ui_server_with_options,
};
use mhs_storage::{SecretsVault, StateStore};
use mhs_win32::{
    InstanceMutex, attach_parent_console_if_not_redirected, run_crash_watchdog, suspend_system,
};
use tokio::sync::Notify;

#[cfg(feature = "gui")]
#[allow(unused_imports)]
use mhs_ui as _;

fn main() -> ExitCode {
    match run_entry() {
        Ok(code) => ExitCode::from(u8::try_from(code.clamp(0, 255)).unwrap_or(1)),
        Err(err) => {
            eprintln!("mdm error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_entry() -> MhsResult<i32> {
    let parsed = ParsedCliArgs::parse_from_env();
    let custom_dir = parsed.custom_config_dir.as_deref();

    // 1. Out-of-process crash watchdog (runs strictly pre-Tokio, < 2.5 MB RAM).
    if let LaunchMode::CrashMonitor {
        parent_pid,
        ref data_dir,
    } = parsed.launch_mode
    {
        return Ok(run_crash_watchdog(parent_pid, data_dir));
    }

    // 2. Native Messaging Host (runs strictly pre-Tokio, < 10 ms; never attach parent console).
    if matches!(parsed.launch_mode, LaunchMode::NativeMessagingHost) {
        let port = resolve_configured_bridge_port(custom_dir).unwrap_or(DEFAULT_BRIDGE_PORT);
        let mut opts = NativeHostOptions::new(port, custom_dir.map(Path::to_path_buf));
        let cfg_dir_owned = parsed.custom_config_dir.clone();
        opts.yt_streams_fallback = Some(Arc::new(move |video_id, visitor_data| {
            let cfg = StateStore::new(cfg_dir_owned.as_deref())
                .and_then(|s| s.load_config())
                .unwrap_or_default();
            resolve_youtube_streams_blocking(&cfg, video_id, visitor_data).into()
        }));
        return run_native_messaging_loop_with_options(&opts);
    }

    // 3. MCP JSON-RPC 2.0 stdio server (runs strictly pre-Tokio; never attach parent console).
    if matches!(parsed.launch_mode, LaunchMode::McpStdio) {
        return run_mcp_stdio_server(custom_dir);
    }

    // 4. Vault purge (`--forget-sign-ins`, runs strictly pre-Tokio).
    if matches!(parsed.launch_mode, LaunchMode::ForgetSignIns) {
        attach_parent_console_if_not_redirected();
        let store = StateStore::new(custom_dir)?;
        let mut cfg = store.load_config()?;
        let mut items = store.load_downloads()?;
        SecretsVault::forget_all_sign_ins(&store, &mut cfg, &mut items)?;
        println!("Purged saved credentials and API tokens from vault.");
        return Ok(0);
    }

    // 5. Headless CLI subcommands (31 subcommands, pre-Tokio live bridge / offline fallback).
    if let LaunchMode::CliSubcommand(ref cmd) = parsed.launch_mode {
        attach_parent_console_if_not_redirected();
        return run_cli_subcommand(cmd, custom_dir);
    }

    // 6. Single-instance mutex check (`Local\ShihabMehediIDM_Instance_<port>`).
    let bridge_port = resolve_configured_bridge_port(custom_dir)?;
    let wait_ms = if parsed.updated_from_version.is_some() {
        20_000
    } else {
        0
    };
    let Some(_instance_guard) = InstanceMutex::try_acquire(bridge_port, wait_ms)
        .map_err(|e| mhs_core::error::MhsError::Io(std::io::Error::other(e.to_string())))?
    else {
        let _ = forward_cli_to_running_instance(&parsed, custom_dir, bridge_port);
        return Ok(0);
    };

    // 7. Headless Daemon Mode (`--headless`).
    if matches!(parsed.launch_mode, LaunchMode::HeadlessDaemon) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        return rt.block_on(run_headless_daemon(&parsed, bridge_port));
    }

    // 8. Default Desktop GUI Mode (Phase 6 wires `mhs-ui` Win32 + Direct2D window here).
    attach_parent_console_if_not_redirected();
    println!(
        "MHS Download Manager v{} GUI runtime will be wired in Phase 6; use --headless, --cli, or --mcp.",
        env!("CARGO_PKG_VERSION")
    );
    Ok(0)
}

fn resolve_configured_bridge_port(custom_dir: Option<&Path>) -> MhsResult<u16> {
    let store = StateStore::new(custom_dir)?;
    let cfg = store.load_config()?;
    Ok(u16::try_from(cfg.local_bridge_port)
        .ok()
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_BRIDGE_PORT))
}

async fn run_headless_daemon(parsed: &ParsedCliArgs, bridge_port: u16) -> MhsResult<i32> {
    let kernel = AppKernel::open(parsed.custom_config_dir.as_deref())?;
    let _ = kernel.store().load_or_create_bridge_token()?;
    let cfg = kernel.config_snapshot();

    let exit_notify = Arc::new(Notify::new());
    let exit_hook_notify = exit_notify.clone();

    let bridge_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), bridge_port);
    let bridge_handle = start_bridge_server_with_options(
        kernel.clone(),
        BridgeServerOptions {
            bind_addr: bridge_addr,
            hooks: BridgeHooks {
                on_exit: Some(Arc::new(move || {
                    exit_hook_notify.notify_waiters();
                })),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await?;

    let remote_handle = if cfg.remote_web_enabled {
        let remote_port = u16::try_from(cfg.remote_web_port)
            .ok()
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_REMOTE_UI_PORT);
        let remote_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), remote_port);
        Some(
            start_remote_ui_server_with_options(
                kernel.clone(),
                RemoteUiServerOptions {
                    bind_addr: remote_addr,
                    ..Default::default()
                },
            )
            .await?,
        )
    } else {
        None
    };

    let cnl2_handle = if cfg.enable_click_n_load {
        let cnl_port = u16::try_from(cfg.click_n_load_port)
            .ok()
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_CNL2_PORT);
        let cnl_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), cnl_port);
        Some(
            start_cnl2_server_with_options(
                kernel.clone(),
                Cnl2ServerOptions {
                    bind_addr: cnl_addr,
                    ..Default::default()
                },
            )
            .await?,
        )
    } else {
        None
    };

    for q in &cfg.queues {
        if q.start_on_startup {
            let _ = kernel.start_queue(&q.queue_name);
        }
    }

    if parsed.has_actionable_command {
        if !parsed.direct_url.trim().is_empty() {
            let _ = kernel.add_capture(AddDownloadRequest {
                url: parsed.direct_url.trim().to_string(),
                file_name: (!parsed.local_file_name.trim().is_empty())
                    .then(|| parsed.local_file_name.clone()),
                save_directory: (!parsed.local_save_path.trim().is_empty())
                    .then(|| parsed.local_save_path.clone()),
                silent_mode: parsed.silent_no_prompt,
                exit_when_done: parsed.exit_on_done,
                start_immediately: !parsed.add_to_queue_only,
                ..Default::default()
            });
        }
        if parsed.start_main_queue {
            let _ = kernel.start_queue(MAIN_QUEUE_NAME);
        }
    }

    let mut events_rx = kernel.subscribe_events();
    let mut scheduler_tick = tokio::time::interval(Duration::from_secs(5));
    scheduler_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut rss_tick_counter: u32 = 0;
    let rss_polling = Arc::new(AtomicBool::new(false));
    let mut update_tick_counter: u32 = if parsed.auto_close_ms == 0 { 4319 } else { 0 };
    let update_polling = Arc::new(AtomicBool::new(false));

    let auto_close_sleep = (parsed.auto_close_ms > 0)
        .then(|| tokio::time::sleep(Duration::from_millis(u64::from(parsed.auto_close_ms))));
    tokio::pin!(auto_close_sleep);

    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        tokio::select! {
            biased;
            _ = &mut ctrl_c => {
                break;
            }
            _ = exit_notify.notified() => {
                break;
            }
            _ = async {
                if let Some(s) = auto_close_sleep.as_mut().as_pin_mut() {
                    s.await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                break;
            }
            _ = scheduler_tick.tick() => {
                kernel.tick_scheduler();

                rss_tick_counter = rss_tick_counter.saturating_add(1);
                if rss_tick_counter >= 12
                    && !kernel.config_snapshot().rss_feeds.is_empty()
                    && rss_polling
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    rss_tick_counter = 0;
                    let k = kernel.clone();
                    let guard = rss_polling.clone();
                    tokio::spawn(async move {
                        let _ = k.poll_rss_feeds_once().await;
                        guard.store(false, Ordering::Release);
                    });
                }

                update_tick_counter = update_tick_counter.saturating_add(1);
                if update_tick_counter >= 4320
                    && kernel.config_snapshot().auto_check_updates
                    && update_polling
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    update_tick_counter = 0;
                    let k = kernel.clone();
                    let guard = update_polling.clone();
                    tokio::spawn(async move {
                        let _ = k.check_for_updates(false).await;
                        guard.store(false, Ordering::Release);
                    });
                }
            }
            ev = events_rx.recv() => {
                match ev {
                    Ok(UiEvent::ShutdownRequested) => break,
                    Ok(UiEvent::QueueCompleted(actions)) => {
                        let act = actions.system_power_action_when_done.trim();
                        if act.eq_ignore_ascii_case("Sleep") || act.eq_ignore_ascii_case("Standby") {
                            let _ = suspend_system(false);
                        } else if act.eq_ignore_ascii_case("Hibernate") {
                            let _ = suspend_system(true);
                        }
                        if actions.exit_app_when_done {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    _ => {}
                }
            }
        }
    }

    if let Some(cnl) = cnl2_handle {
        cnl.shutdown_wait().await;
    }
    if let Some(remote) = remote_handle {
        remote.shutdown_wait().await;
    }
    bridge_handle.shutdown_wait().await;
    let _ = kernel.shutdown_cleanly_async().await;
    Ok(0)
}
