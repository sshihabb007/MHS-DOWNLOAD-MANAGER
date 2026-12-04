//! Layer 3 wire-compatible :45779 Bridge, Native Messaging Host, :9666 CNL2, :8463 LAN Remote Web UI, 16-tool MCP and CLI executor.

pub mod bridge_http;
pub mod native_host;

pub use bridge_http::{
    BatchCaptureHook, BatchCapturePayload, BatchLinkEntryPayload, BridgeHooks, BridgeServerHandle,
    BridgeServerOptions, CaptureHook, CapturedLinkPayload, DEFAULT_BRIDGE_PORT,
    MAX_CONCURRENT_BRIDGE_CONNECTIONS, MAX_HTTP_HEADER_BYTES, MAX_JSON_BODY_BYTES,
    MAX_RELAY_BINARY_BODY_BYTES, NotifyHook, VideoInfoResolver, YouTubeResolvedStream,
    YouTubeStreamsReply, YtStreamsResolver, start_bridge_server, start_bridge_server_with_options,
};
pub use native_host::{
    INSTALLER_UPDATING_MESSAGE, MAX_NATIVE_MESSAGE_BYTES, NativeBoolProbeFn, NativeHostOptions,
    NativeInstanceProbeFn, NativeLauncherFn, NativeYtStreamsFn, handle_native_frame,
    run_native_messaging_loop, run_native_messaging_loop_with_io,
};
