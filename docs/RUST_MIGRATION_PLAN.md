# MHS Download Manager (`mdm.exe`) — C# (.NET 4.8) to Rust v2.0.0 Migration & Architecture Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` (recommended) or `superpowers:executing-plans` to implement this plan phase-by-phase and task-by-task after user sign-off on the 4 ADRs below. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rewrite the entire 61,352-line C# (`.NET Framework 4.8` WinForms/GDI+) desktop application, download engine, media muxer, BitTorrent client, local protocol servers, setup wizard, and uninstaller of **MHS Download Manager** into a hyper-optimized, native **Rust** workspace (`v2.0.0`) achieving **< 30 ms** cold start, **8–16 MB** idle RAM, **< 1 ms** 100k-row UI frame time, **< 25 MB** peak RAM for 4 GB 4K WebM muxing, **>= 2.5 GB/s** lock-free segmented throughput, and **100% seamless drop-in compatibility** with the unmodified 14,299-line MV3 browser extension and existing `v1.2.4` user data.

**Architecture:** Strictly acyclic 14-crate Cargo workspace (11 library crates + 3 native x64 binaries: `mdm.exe`, payload-free `Uninstall.exe`, and `.rsrc`-packaged `Setup.exe`). Asynchronous networking runs on Tokio IOCP (`reqwest` + `hyper` + `rustls` + `hickory-resolver` + `socket2`), download segments execute via lock-free cache-line-padded `AtomicU64` work-stealing over shared overlapped NTFS sparse files, media muxing uses zero-RAM-buffering offset indices, BitTorrent wraps `librqbit` with strict Windows VPN/SOCKS5/blocklist/WebSeed adapters, and the desktop UI renders directly through Win32 + Direct2D 1.1 + DirectWrite + `taffy` flexbox (with automatic WARP software fallback and zero WebView2/Electron/CLR bloat).

**Tech Stack (Verified 2026 Crate Versions via Context7 & crates.io):** Rust stable (`x86_64-pc-windows-msvc`), `tokio` `1.54`, `axum` `0.8`, `reqwest` `0.13`, `hyper` `1.x`, `rustls` + `rustls-platform-verifier`, `hickory-resolver` `0.26`, `socket2`, `windows` / `windows-sys` (Microsoft `windows-rs`), `taffy`, `librqbit` + `bendy`, `serde` / `serde_json`, `toml`, `zip` / `sevenz-rust2` / `tar` / `flate2` / `xz2`, `aes` / `cbc` / `hmac` / `sha1` / `sha2` / `md-5` / `crc32fast`, `zeroize`, `subtle`, `qrcode`, `quick-xml`, `arc-swap`, `mimalloc`.

**Source Baseline Audited:** `D:\xampp\htdocs\REA\ShihabMehediIDM` (`main` @ `366818e`, `v1.2.4` — 99 files: 76 C# files / 61,352 LOC + MV3 browser extension / 14,299 LOC JS).

---

## Global Constraints

1. **Platform & Runtime:** Windows 10 / 11 x64 (`x86_64-pc-windows-msvc`), zero external runtime install required (no .NET CLR, no WebView2, no Electron, no external VC++ redistributable when linked with `+crt-static`).
2. **License:** Strict **MIT License** compatibility across all core dependencies (disqualifies GPLv3/commercial-dual GUI toolkits such as Slint).
3. **Unmodified Browser Extension Compatibility:** The existing 14,299-line Chromium & Firefox MV3 extension (`extension/`) MUST work with zero changes against Rust `mdm.exe` across `:45779` HTTP Bridge, Native Messaging (`com.shihab.mehedi.idm`), and `:8463` LAN Remote pairing.
4. **Zero-Loss In-Place Upgrade (`v1.2.4` -> `v2.0.0`):** Must read existing `%LOCALAPPDATA%\ShihabMehediIDM\` files (`shihab_config.json`, `mehedi_downloads.json`, `bridge.token`, `vault.key`, `themes\*.toml`, `<target>.mhs.part`, legacy `DwnlData\`, `.<16hex>.mhs.btstate`), decrypt all 4 vault schemes (`dpapi2:`, `aes3:`, legacy `aes2:`, legacy `dpapi:`), and preserve all 20 browser Native Messaging registry keys across 64-bit & 32-bit views.
5. **AV & SmartScreen PE Hygiene:** Maintain separate payload-free `Uninstall.exe` (`< 450 KB`), inject `Setup.exe` payload zip into non-executable `.rsrc` (`RT_RCDATA` `"MHS_INSTALL_PAYLOAD"`, LCID `1033`) post-link, stamp PE `CheckSum` via `imagehlp.dll!CheckSumMappedFile`, keep `asInvoker` + UAC `runas` worker separation, strip developer paths (`--remap-path-prefix`), zero `cmd.exe`/`powershell`/`WScript.Shell`/`CreateProcessWithTokenW` strings in Setup/Uninstall, and preserve Authenticode + GitHub SLSA Build Provenance Attestations.
6. **Fail-Closed Security & Responsible Use:** Never bypass DRM/EME (`Widevine`, `PlayReady`, `FairPlay`, `SAMPLE-AES`). Enforce SSRF blocking on all outbound URLs/redirects, fail-closed VPN NIC Kill-Switch, zero UDP/DNS leaks under SOCKS5, strict archive Zip-Slip/bomb bounds, NTFS Mark-of-the-Web (`:Zone.Identifier`), and constant-time secret/token verification.
7. **Stdio Purity:** `--shihab-native-messaging-host`, positional `chrome-extension://` / `idm@shihab.mehedi`, and `--mcp` modes MUST NEVER call `AttachConsole` or emit any non-protocol bytes to `stdout`.

---

## Key Architectural Decisions (Sign-Off Before Phase 1)

| ADR | Decision | Recommended Default | Alternatives Considered | Impact if Changed |
| :--- | :--- | :--- | :--- | :--- |
| **ADR-001** | Desktop UI Stack | **Win32 + Direct2D 1.1 + DirectWrite + `taffy` flexbox** | `iced` 0.14 (`wgpu`/`tiny-skia`), `egui` 0.37 (`eframe`), `gpui` | `iced`/`egui` reduce Phase 6 UI LOC by ~40% and add Linux/macOS UI portability, but increase idle RAM to 30–70 MB, cold start to 80–200 ms, binary size by +4–12 MB, and lose native Windows ClearType + complex Bengali/Arabic DirectWrite shaping |
| **ADR-002** | BitTorrent Engine | **`librqbit` (`default-features = false`) + MHS Windows Adapters** | Clean-room Tokio BitTorrent port (~4k LOC) | Clean-room port gives 100% direct control over sockets & ~2.5 MB smaller binary, but adds 4–6 weeks to build rarest-first, tit-for-tat, persistent DHT, and uTP |
| **ADR-003** | TLS & HTTP Stack | **`reqwest` 0.13 + `hyper` + `rustls` + `rustls-platform-verifier` + `hickory-resolver` 0.26** | `native-tls` (Windows SChannel) | SChannel shrinks binary by ~800 KB, but loses deterministic TLS 1.3 ALPN/HTTP2 tuning and future `http3` (`quinn`) opt-in |
| **ADR-004** | Binary Packaging | **Single multi-mode `mdm.exe` + separate tiny `Setup.exe` & `Uninstall.exe`** | Splitting CLI/NativeHost/Watchdog into separate `.exe` files | Separate helper binaries complicate portable distribution, require signing 5+ EXEs, and break existing `com.shihab.mehedi.idm.json` paths |

---

## Review Focus — Top 10 "Silent Killer" Migration Traps

Every trap below was discovered in `v1.2.4` source code and is pinned to a mandatory test in its owning Phase/Task:

1. **DCJS Explicit `null` & Non-Zero `[OnDeserializing]` Defaults (`Task 1.3`):** C# `DataContractJsonSerializer` writes `"ShihabCookies": null` / `"MehediSegments": null` and sets `ShihabWriteZoneIdentifier = true`, `ShihabVerifyResumeOverlap = true`, `ShihabTotalBytes = -1` via `[OnDeserializing]`. Standard `serde` `#[serde(default)]` fails on explicit JSON `null` and would silently wipe user config/downloads. **Fix:** Strip UTF-8 BOM + custom `deserialize_null_default` on every `String`/`Vec<T>` + explicit default fns.
2. **Legacy Vault `GetComputerNameW` NetBIOS Name & DPAPI `LocalFree` (`Task 1.2`):** Legacy `aes2:`/`dpapi:` keys hash C# `Environment.MachineName`, which is the **UPPERCASE 15-char NetBIOS name (`GetComputerNameW`)**, NOT mixed-case DNS `hostname::get()`. DPAPI `CryptUnprotectData` returns `LocalAlloc` memory that MUST be `zeroize`d before `LocalFree` via RAII `Drop`. Separate `PlainSecret` vs `SealedSecret` to fix C#'s prefix-collision bug.
3. **`SetThreadExecutionState` Thread-Affinity Bug Under Tokio (`Task 1.2`, `Task 3.3`):** `SetThreadExecutionState` is per-OS-thread; calling acquire/release on different Tokio work-stealing threads permanently leaks sleep locks or drops them mid-download. **Fix:** Use handle-scoped `PowerCreateRequest` / `PowerSetRequest` / `PowerClearRequest`.
4. **Inheritable Sockets & Job-Object Post-Start Race (`Task 1.2`, `Task 4.2`):** Listening sockets without `WSA_FLAG_NO_HANDLE_INHERIT` get inherited by `yt-dlp`/`ffmpeg`/`Setup.exe`, zombieing `:45779` after exit. Spawning child tools before `AssignProcessToJobObject` lets grandchildren escape. **Fix:** `WSA_FLAG_NO_HANDLE_INHERIT` + per-subprocess `JobObject` spawned via `CREATE_SUSPENDED` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`; detached `ShellExecuteExW` / `CREATE_BREAKAWAY_FROM_JOB` for Native Host `/fromhost`.
5. **`std::fs::canonicalize()` `\\?\` Prefix Breaks Chrome Extension ID + 8.3 Short-Name Bypass (`Task 1.1`, `Task 1.2`, `Task 7.2`):** `canonicalize()` prepends `\\?\`, which alters `ComputeChromiumUnpackedExtensionId` SHA-256 (breaking `:45779` CORS pinning with `403`!) and breaks `cmd.exe` wrappers. Also `C:\PROGRA~1` bypasses naive path blocklists, and Windows reserves `COM¹`–`COM³`/`LPT¹`–`LPT³` superscripts. **Fix:** `GetLongPathNameW`, strip non-UNC `\\?\`, reparse-safe `FILE_FLAG_OPEN_REPARSE_POINT`, atomic `SECURITY_ATTRIBUTES` DACL at `CreateFileW`.
6. **VPN Kill-Switch Weak-Host / IPv6 / SOCKS5 UDP Leaks (`Task 3.1`, `Task 5.1`):** Binding IPv4 alone does not stop IPv6 peers or Windows weak-host egress, pooled HTTP keep-alive connections survive NIC flaps, and `librqbit` defaults enable DHT/LSD/uTP/UPnP. **Fix:** Set `IP_UNICAST_IF` + fail-closed cross-family refusal + `NotifyIpInterfaceChange` pool eviction + hard-disable DHT/LSD/uTP/UPnP/UDP-trackers/direct-listen under SOCKS5.
7. **Local Server Keep-Alive, `429` TCP RST, CNL2 Zero-Padding & LAN Field Quirks (`Task 4.2`, `Task 4.3`):** `:9666` CNL2 uses AES-128-CBC with `IV = Key`, `NoPadding`, stripping trailing `0x00` *before* PKCS#7, and MUST drain up to 256 KiB before half-closing on `429` so browsers don't see TCP RST. `:8463` LAN Remote MUST accept both `"device"`/`"name"` on `/api/pair`, `"name"`/`"fileName"` + `"incognito"` on `/api/add`, and fail closed on empty/expired `ShihabRemotePairingExpiresUtc`.
8. **`7z.exe -p<pwd>` Argv Credential Exposure (`Task 2.3`, `Task 5.2`):** C# exposes archive passwords in `Win32_Process.CommandLine`. **Fix:** In-process Rust extraction (`zip`, `sevenz-rust2`, `tar`, `flate2`, `xz2`, `unrar` FFI) keeping passwords strictly in `Zeroizing` memory; zero-overwrite temp `yt-dlp` cookie confs on `Drop`.
9. **Rust Native PE SmartScreen/AV False Positives (`Task 7.1`, `Task 7.2`):** Never use `include_bytes!` for installer payloads (spikes `.rdata` entropy to ~7.9). Inject ZIP into `.rsrc` `RT_RCDATA` post-link, stamp PE `CheckSum` *after* resource embedding via `imagehlp!CheckSumMappedFile`, pass `--remap-path-prefix` + `/PDBALTPATH:%_PDB%` + `/GUARD:CF`, and verify zero forbidden strings/imports in CI.
10. **In-Place `v1.2.4` -> `v2.0.0` Upgrade Handoff (`Task 1.2`, `Task 4.1`, `Task 7.2`):** Medium-IL `OpenMutexW` against elevated `Local\ShihabMehediIDM_InstallerActive` returns `ERROR_ACCESS_DENIED (5)` — MUST treat as active. Accept legacy `/d /p /f /n /q /a /s /fromhost`, `--shihab-updated-from` (20 s mutex wait), positional `chrome-extension://`, write all 20 Native Messaging keys in BOTH 64-bit & `WOW6432Node` views, and gate `ShihabUpdateApiOverrideUrl` behind `#[cfg(debug_assertions)]`.

---

## 1. Codebase Baseline Audit & Proven Bottleneck Map

### 1.1 Current `v1.2.4` Codebase Footprint
- **Total Repository:** 99 files | **61,352 LOC C#** (`.NET Framework 4.8`, `csc.exe /langversion:5`, zero NuGet deps) + **14,299 LOC JS** (MV3 extension, **preserved untouched**).
- **Subsystem Breakdown:**
  - `src/UI/` (20 files) + `ShihabThemeManager.cs`: **~16,200 LOC** (WinForms/GDI+ main window, 20 dialogs, 11-tab Options + 7 sub-modals, custom DWM chrome, 10 themes + TOML).
  - `src/Subsystems/` (15 files): **~14,800 LOC** (BitTorrent/DHT/Bencode ~5,737 LOC, Media Helpers 1,627 LOC, Safe Archive Extractor 1,428 LOC, Remote Control 1,418 LOC, MCP/CLI 1,198 LOC, Debrid 1,129 LOC, Click'n'Load 735 LOC, DNS/Network 660 LOC, Crash/RSS/OS/Checksum/GeoIP).
  - `src/Engine/` (10 files): **~8,500 LOC** (Dynamic Segment Engine, HTTP Transport & Segment Transfer, 8-worker HLS, YouTube InnerTube, FTP, Queue Scheduler, Post-Processor, Rate Controller).
  - `src/Muxer/` (4 files): **~3,007 LOC** (ISO-BMFF MP4/fMP4 & EBML WebM/MKV muxers).
  - `src/Bridge/` (4 files) + `src/Network/` (1 file): **~4,086 LOC** (Bridge `:45779`, BrowserRelayHub, NativeMessagingHost, LocalNetworkRelay).
  - `src/installer/` + `src/Updater/`: **~4,658 LOC** (Setup Wizard, Uninstaller, GitHub Auto-Updater).
  - `src/Core/`, `Models/`, `Storage/`, `Security/`, `Shared/`, `Process/`, `Qr/`, Entrypoint: **~10,100 LOC**.

### 1.2 Proven .NET 4.8 Bottlenecks & Exact Rust Eliminations

| # | Observed C# Bottleneck (`file:line`) | Measured / Structural Cost | Exact Rust Replacement |
| :--- | :--- | :--- | :--- |
| **B1** | **EBML Muxer buffers entire file in RAM** (`EbmlWebmMkvMuxer.cs:589-619`) | 2 GB 4K WebM allocates **> 4 GB** Gen2/LOH `byte[]` -> GC freezes & OOM on 8 GB PCs | `Vec<EbmlFrameRef>` (`#[repr(C)] Copy`, 24 B/frame, **0 payload bytes in RAM**) + merge-sort + streaming 256 KiB copy ring (**< 25 MB RAM**) |
| **B2** | **ISO-BMFF per-sample heap objects & 2× `moov` rebuild** (`IsoBmffMuxer.cs:257-335, 664-833`) | 500k samples = 500k GC-traced objects + double LOH `MemoryStream.ToArray()` | Flat `Vec<IsoSampleRecord>` (`#[repr(C)] Copy`) + single `Vec<u8>` builder + in-place `co64` offset patch (**< 35 MB RAM**) |
| **B3** | **Hot-path mutex storms** (`MehediHttpSegmentTransfer.cs:425, 447`; `ShihabRateController.cs:83-121`) | 3× `shihabSegmentLock` per 64 KiB read (incl. O(N) active-worker loop!) + global `_mehediRateLock` (> 8,000 lock ops/s @ 1 Gbps) | Cache-line-padded `#[repr(align(64))]` `AtomicU64` slot cursors + single-CAS work-stealing bisection + lock-free GCRA `AtomicU64` TAT limiter (**0 locks on hot path**) |
| **B4** | **Thread-per-segment blocking I/O + 150 ms polls + Loopback TCP Relay** (`MehediDynamicSegmentEngine.cs:867, 1127`; `ShihabLocalNetworkRelay.cs:59`) | 1 MB stack/thread, ThreadPool starvation, HTTP/1.1-only, extra loopback socket hop + 48-conn semaphore, `Connection: close` port churn | Tokio IOCP async tasks (~3 KB/task), `reqwest`/`hyper` HTTP/2 + Keep-Alive, native `hickory-resolver` DoH/UDP + `socket2` `IP_UNICAST_IF` bind, `tokio::sync::Notify` (< 1 ms wakeup) |
| **B5** | **Non-virtualized `ListView` O(N) rebuilds & GDI+ handle leaks** (`ShihabMainIdmWindow.ListRefreshAndActions.cs:295-520`; `ShihabModernListView.cs:319-515`) | 80–450 ms UI freeze at 10k+ rows, per-frame GDI+ brush/pen/font churn, leaked `Font` handles, 60–120 MB CLR RAM, 350–800 ms cold start | Native Win32 + Direct2D 1.1 + DirectWrite + `taffy` O(visible) `VirtualGrid` (**< 1 ms/frame @ 100k rows**), cached D2D device resources + WARP fallback (**8–16 MB idle RAM, < 30 ms start**) |
| **B6** | **Full-DB rewrite re-seals all DPAPI secrets every 400 ms** (`ShihabStateStore.cs:409, 476`; `ShihabDownloadModels.cs:328`) | O(N) `CryptProtectData` syscalls + `DataContractJsonSerializer` reflection + full BOM copy on every save | `SecretString { plain: Zeroizing<String>, sealed_cache: Option<String> }` + zero-reflection `serde_json` streaming `BufWriter` (**< 3 ms** for 1k items + 50 secrets) |
| **B7** | **Second CLR process for `--crash-monitor` & cold CLR on Native Host** (`ShihabCrashMonitor.cs`; `NativeMessagingHost.cs:135`) | +40–70 MB permanent RAM for watchdog; 180–350 ms cold latency per `sendNativeMessage` | Pre-Tokio zero-overhead dispatch in `mdm.exe`: watchdog **< 2.5 MB RAM**, Native Host **< 10 ms / < 5 MB RAM** |
| **B8** | **Blocking TCP-only C# BitTorrent lacks rarest-first, tit-for-tat, uTP, persistent DHT** (`ShihabTorrentManager.cs:3144-3219`) | Sub-optimal swarm throughput, thread-per-peer memory overhead, stateless ephemeral DHT lookups | `librqbit` async Tokio P2P engine (rarest-first, tit-for-tat, persistent BEP-5 DHT, BEP-29 uTP, fastresume) + MHS Windows adapters |

---

## 2. Quantitative Performance & Resource Budget

Every target below is a **hard release gate** measured on Windows 10/11 x64 (`--release`):

| # | Metric | C# `v1.2.4` Baseline | Rust `v2.0.0` Target | Exact Measurement Command |
| :--- | :--- | :--- | :--- | :--- |
| **1** | **Cold Start to First Interactive Paint** | 350–800 ms | **< 30 ms** (p95 `< 45 ms`) | `mdm.exe --bench-first-paint` (20 cold launches measuring QPC `main()` -> first `IDXGISwapChain1::Present1`) |
| **2** | **Idle Working Set RAM (GUI + Tray, 500 items)** | 60–120 MB | **8–16 MB** (hard cap `< 18 MB`) | `(Get-Process mdm).WorkingSet64 / 1MB` & `PrivateMemorySize64 / 1MB` 10 s post-launch |
| **3** | **Crash Watchdog RAM (`--crash-monitor`)** | 40–70 MB | **< 2.5 MB** | `Start-Process mdm.exe "--crash-monitor $PID $env:TEMP" -PassThru; Start-Sleep 2; (Get-Process -Id $p.Id).PrivateMemorySize64 / 1MB` |
| **4** | **Native Host (`--fromhost`) Cold Spawn / Peak RAM** | 180–350 ms / 35–55 MB | **< 10 ms / < 5 MB** | `cargo test -p mhs-servers --release bench_native_host_roundtrip -- --nocapture` |
| **5** | **100,000-Row Virtual Grid Scroll & Filter** | 80–450 ms (stutter) | **< 1.0 ms/frame** (p99 `< 2.0 ms`) | `cargo bench -p mhs-ui -- virtual_grid_100k` |
| **6** | **4 GB 4K WebM/MKV Mux Peak RSS & Speed** | `> 4,200 MB` (OOM risk) | **< 25 MB RAM / >= 600 MB/s** | `cargo test -p mhs-muxer --release --ignored bench_ebml_4gb_streaming -- --nocapture` |
| **7** | **4 GB 4K ISO-BMFF MP4 Mux Peak RSS & Time** | 450–900 MB | **< 35 MB RAM / < 1.5 s** | `cargo test -p mhs-muxer --release --ignored bench_isobmff_4gb -- --nocapture` |
| **8** | **32-Segment Loopback Throughput** | 450–900 MB/s | **>= 2.5 GB/s** (0 hot locks) | `cargo test -p mhs-engine --release --ignored bench_32seg_loopback -- --nocapture` |
| **9** | **Browser Relay Wakeup Latency (`?wait=20000`)** | ~75 ms avg / 150 ms p99 | **< 1.5 ms p99** | `cargo bench -p mhs-servers -- relay_notify_wakeup` |
| **10** | **DB Save (1k Items + 50 DPAPI Secrets) & Binary Sizes** | 45–160 ms; `mdm.exe` 1.82 MB (+120 MB CLR) | **< 3.0 ms**; `mdm.exe` **4.5–7.5 MB** (0 CLR), `Uninstall.exe` **250–450 KB** | `cargo bench -p mhs-storage -- save_1k_items_50_secrets` & `Get-Item target\release\mdm.exe, target\release-small\Uninstall.exe` |

---

## 3. System Architecture, ADRs & Mermaid Diagrams

### 3.1 Layered Acyclic Crate Topology

```mermaid
flowchart TD
    subgraph EXT["External Clients & OS Boundaries"]
        MV3["MV3 Browser Extension (14.3k LOC JS, Unmodified)"]
        BrowserNM["Chrome/Edge/Firefox Native Host Stdio"]
        CNL["Click'n'Load 2 Clients (127.0.0.1:9666)"]
        LAN["LAN Mobile/Web Browser (0.0.0.0:8463)"]
        MCPClient["AI Agent MCP Client (stdio JSON-RPC 2.0)"]
        Disk["LocalAppData + NTFS Sparse .mhs.part"]
    end

    subgraph L4["Layer 4: Shipped Native Binaries (x86_64-pc-windows-msvc)"]
        MDM["mhs-desktop -> mdm.exe (GUI + CLI + MCP + Host + Watchdog)"]
        UNINST["mhs-uninstall -> Uninstall.exe (Payload-Free, ~300 KB)"]
        SETUP["mhs-setup -> Setup.exe (.rsrc RT_RCDATA Payload)"]
    end

    subgraph L3["Layer 3: UI, Protocol Adapters & Composition"]
        UI["mhs-ui (Win32 + Direct2D 1.1 + DirectWrite + taffy)"]
        SRV["mhs-servers (axum 0.8 Bridge/CNL/LAN + NativeHost + MCP)"]
        APP["mhs-app (AppKernel, Command Bus, 60Hz Snapshots, CLI)"]
    end

    subgraph L2["Layer 2: Async Engines & Network Substrate"]
        ENG["mhs-engine (Lock-Free Segments, GCRA, HLS, FTP, RelayHub)"]
        TOR["mhs-torrent (librqbit + btstate/WebSeed/NIC/Blocklist)"]
        MED["mhs-media (YouTube InnerTube, yt-dlp/ffmpeg, Debrid, RSS, Updater)"]
        NET["mhs-net (reqwest/hyper/rustls + hickory-resolver + socket2)"]
    end

    subgraph L1["Layer 1: Persistence, Vault & Streaming Codecs"]
        STR["mhs-storage (JSON/WAL Store, SecretString Vault, TOML Themes)"]
        MUX["mhs-muxer (Streaming EBML/WebM + Flat ISO-BMFF + SafeArchive)"]
    end

    subgraph L0["Layer 0: Pure Domain & Pure Win32 Primitives"]
        CORE["mhs-core (Domain Models, MhsError, GCRA, Checksums, PathSafety)"]
        WIN["mhs-win32 (DPAPI, Sparse/Overlapped I/O, JobObj, PowerReq, Registry)"]
    end

    MV3 -->|"HTTP/1.1 :45779"| SRV
    BrowserNM -->|"4-byte LE JSON stdio"| MDM
    CNL -->|"POST /flash/addcrypted2"| SRV
    LAN -->|"HTTP Bearer + QR"| SRV
    MCPClient -->|"stdio --mcp"| MDM

    MDM --> UI
    MDM --> SRV
    MDM --> APP
    UNINST --> WIN
    SETUP --> WIN

    UI --> APP
    UI --> STR
    UI --> WIN
    SRV --> APP
    SRV --> STR

    APP --> ENG
    APP --> TOR
    APP --> MED
    APP --> NET
    APP --> STR

    ENG --> NET
    ENG --> MUX
    ENG --> STR
    ENG --> WIN
    TOR --> NET
    TOR --> WIN
    MED --> NET
    MED --> MUX
    MED --> STR
    MED --> WIN

    NET --> CORE
    NET --> WIN
    STR --> CORE
    STR --> WIN
    MUX --> CORE
    MUX --> WIN
    ENG --> CORE
    TOR --> CORE
    MED --> CORE
    APP --> CORE
    SRV --> CORE
    UI --> CORE

    STR --> Disk
    ENG --> Disk
```

### 3.2 Lock-Free Dynamic Segment Download & Work-Stealing State Machine

```mermaid
stateDiagram-v2
    [*] --> Allocated : Init slot (cursor=start, end=limit, 4 KiB aligned)

    Allocated --> Connecting : Spawn Tokio task + Acquire NIC/DNS
    Connecting --> Streaming : HTTP 206 Partial Content / H2 Stream
    Connecting --> SingleStreamFallback : HTTP 200 (No Range) -> Cancel siblings
    Connecting --> Retrying : Transient TCP/TLS/5xx or 3s TTFB Preempt
    Connecting --> Failed : Fatal 401/403 / SSRF / Overlap Mismatch

    Streaming --> ThrottleWait : GCRA AtomicU64 TAT > now
    ThrottleWait --> Streaming : tokio sleep_until(TAT)

    Streaming --> Bisected : Idle worker CAS(victim.end old -> mid)
    Bisected --> Streaming : Victim reads shorter end (Acquire)

    Streaming --> Draining : cursor >= end OR Slow-Shed (<25% peak 4s)
    SingleStreamFallback --> Draining : EOF reached
    Streaming --> Retrying : Mid-stream RST / Read Timeout
    Streaming --> Paused : CancelToken triggered (0 lost bytes)

    Retrying --> Connecting : Backoff + Retry-After (adaptive host cap)
    Retrying --> Failed : Retries exhausted

    Draining --> WorkStealScan : Positioned OVERLAPPED WriteFile committed
    WorkStealScan --> Allocated : Steal half of largest slot >= 512 KiB
    WorkStealScan --> Completed : No splittable slot remains

    Paused --> Allocated : Resume + RFC 9110 ETag + 64B overlap check
    Failed --> Allocated : Manual retry
    Completed --> [*] : FlushFileBuffers + SHA-256 + MoveFileExW
```

### 3.3 Extension <-> Native Host <-> Bridge <-> Engine <-> Disk Hot Path

```mermaid
sequenceDiagram
    participant Ext as MV3 Extension (JS)
    participant Host as mdm.exe Native Host
    participant Bridge as mhs-servers (45779)
    participant App as mhs-app + mhs-engine
    participant Disk as mhs-win32 Sparse File
    participant UI as mhs-ui (Direct2D 60Hz)

    Note over Ext,Bridge: Path A - Cold-Start & Token Bootstrap (zero CLR boot, <10 ms)
    Ext->>Host: 4-byte LE JSON get-bridge-token
    Host-->>Ext: 4-byte LE JSON ok=true, port=45779, token
    alt Bridge Offline on capture/show
        Ext->>Host: 4-byte LE JSON capture payload
        Host->>App: ShellExecuteExW(mdm.exe /fromhost) detached
        Host->>Bridge: Poll GET /shihab/ping (ready <30 ms)
        Host->>Bridge: POST /shihab/capture (X-MHS-Bridge-Token)
    end

    Note over Ext,UI: Path B - Zero-Polling Relay Capture (<1.5 ms Wakeup)
    Ext->>Bridge: GET /shihab/relay-jobs?wait=20000 (X-MHS-Bridge-Token)
    Bridge->>App: Await RelayHub.job_notify.notified() + 20s timeout
    Ext->>Bridge: POST /shihab/capture (URL, headers, tabId)
    Bridge->>App: EngineCommand Enqueue -> RelayHub.push() + notify_waiters()
    App-->>Bridge: Instant wakeup (<1 ms)
    Bridge-->>Ext: 200 OK jobs=[MehediRelayJobDto]

    loop Streaming Chunks (up to 32 MiB/req, backpressured)
        Ext->>Bridge: POST /shihab/relay-chunk (jobId, offset, total)
        Bridge->>App: Stream axum Body frames -> bounded mpsc
        App->>Disk: OVERLAPPED WriteFile @ offset + AtomicU64 cursor
        App-->>UI: Coalesced 60Hz UiSnapshot (PostMessageW)
        UI->>UI: Direct2D paint O(visible) rows + segment map (<0.8 ms)
    end

    App->>Disk: FlushFileBuffers + MoveFileExW (.mhs.part -> final) + MotW
    App-->>UI: DownloadCompleted Event
```

### 3.4 Architecture Decision Records (ADRs)

#### ADR-001: Desktop UI — Native Win32 + Direct2D 1.1 + DirectWrite + `taffy`
- **Decision:** Build `mhs-ui` on `windows` (Win32 + Direct2D 1.1 + DirectWrite + DXGI + DWM + UIAutomation) paired with `taffy` for flexbox/grid layout and native OS dialogs (`IFileOpenDialog`, `Shell_NotifyIconW`, Win32 `Edit`/IME host where helpful).
- **Why other options lose against user goals:**
  - `slint`: Dual GPLv3 / commercial license conflicts with MHS's MIT License.
  - `iced` 0.14 (`wgpu`/`tiny-skia`): 25–60 MB idle RAM, +6–12 MB binary, no native Windows ClearType, `winit` multi-window/OLE drag-out friction.
  - `egui` 0.37: Non-native look/feel, bitmap font atlas lacks ClearType & complex Bengali/Arabic shaping.
  - `gpui`: 40–70 MB idle RAM, +12–20 MB binary, unstable external API.
- **Resilience:** Single `DeviceResources` owner handles `DXGI_ERROR_DEVICE_REMOVED` / RDP transitions by dropping cached brushes and transparently falling back to `D3D_DRIVER_TYPE_WARP` (zero crashes on VMs/headless GPUs). `mhs-ui` is a pure renderer over immutable 60 Hz `Arc<UiSnapshot>` (zero business logic in `WndProc`).

#### ADR-002: BitTorrent — `librqbit` (`default-features = false`) + MHS Windows Adapters
- **Decision:** Wrap `librqbit` inside feature-gated `mhs-torrent` to gain production-grade rarest-first, tit-for-tat choking, persistent BEP-5 DHT, BEP-9/10/11 PEX, BEP-15 UDP trackers, BEP-29 uTP, and fastresume.
- **Mandatory MHS Adapters:** (1) One-way `.<16hex>.mhs.btstate` importer triggering hash-check on upgrade, (2) Strict `socket2` NIC binding (`IP_UNICAST_IF`) & SOCKS5 zero-UDP-leak policy (disabling DHT/LSD/uTP/UPnP/UDP-trackers/direct-listen under SOCKS5 — verified in Phase 5 spike; carry minimal socket-factory patch if upstream lacks Windows NIC bind), (3) P2P/eMule/CIDR sorted interval blocklist filter, (4) `mhs-net` BEP-19 WebSeed companion, (5) BEP-53 `so=` parser -> `only_files`, (6) `bendy` `.torrent` creator, (7) Ratio/time seeding watcher + 512-bucket piece-map telemetry.

#### ADR-003: Networking — `reqwest` 0.13 + `hyper` + `rustls` + `rustls-platform-verifier` + `hickory-resolver` 0.26
- **Decision:** Eliminate `ShihabLocalNetworkRelay` for all internal transfers. Implement a custom `HickorySsrfResolver` (`reqwest::dns::Resolve`) running DoH (RFC 8484 + JSON fallback), DoT, or Plain UDP/53 via `hickory-resolver`, enforcing SSRF IP checks directly on resolved `SocketAddr`s (zero DNS-rebinding TOCTOU), and dialing via `socket2` with `IP_UNICAST_IF` + local bind + RFC 8305 Happy Eyeballs. Use `rustls-platform-verifier` so enterprise/OS Windows CA roots & revocation work natively. Only spawn a tiny ephemeral `hyper` loopback proxy when passing auth/DoH/SOCKS5/VPN binding into external child binaries (`yt-dlp`, `gallery-dl`). Gate HTTP/3 (`quinn`) behind `feature = "http3"`.

#### ADR-004: Lock-Free Engine + Shared Overlapped `Arc<File>` + Single-Binary Multi-Mode Dispatch
- **Decision:** (1) Fixed-slot `#[repr(align(64))]` atomic segment table + lock-free GCRA `AtomicU64` limiter + single `Arc<File>` opened with `FILE_FLAG_OVERLAPPED` + `FSCTL_SET_SPARSE` dispatching positioned `WriteFile` onto a bounded 4–8 thread I/O pool. (2) `mdm.exe` dispatches `--crash-monitor`, Native Messaging, `--mcp`, `--forget-sign-ins`, and headless CLI *before* booting Tokio or Direct2D. (3) Keep `Uninstall.exe` and `Setup.exe` as isolated `windows-sys` binaries (`profile.release-small`) to preserve AV/SmartScreen trust.

---

## 4. Cargo Workspace Layout & Build Profiles

### 4.1 14-Crate Workspace Inventory

| Layer | Crate Path | Artifact | Replaces (C# Source) | Direct Workspace Deps |
| :--- | :--- | :--- | :--- | :--- |
| **L0** | `crates/mhs-core` | `lib` | `Models/*`, `ShihabEngineModels`, `ShihabRateController`, `ShihabFormatHelpers`, `ShihabChecksumVerifier`, path/URL/SSRF rules | *(none)* |
| **L0** | `crates/mhs-win32` | `lib` | `ShihabOsAndDiskSafety`, `ShihabWindowsJobRunner`, `ShihabCrashMonitor`, Win32 parts of `ShihabProcessAndPathSafety` (DPAPI, ACLs, Sparse/Overlapped I/O, `PowerCreateRequest`, `IShellLinkW`, Registry, `GetExtendedTcpTable`, Mutex) | *(none)* |
| **L1** | `crates/mhs-storage` | `lib` | `ShihabSecretsVault`, `ShihabStateStore`, `ShihabJsonCodec`, `ShihabThemeManager` | `mhs-core`, `mhs-win32` |
| **L1** | `crates/mhs-muxer` | `lib` | `Muxer/*` (`IsoBmffMuxer`, `EbmlWebmMkvMuxer`, `MehediMediaMuxer`, `MuxerModelsAndBinaryIo`), `ShihabSafeArchiveExtractor` | `mhs-core`, `mhs-win32` |
| **L2** | `crates/mhs-net` | `lib` | `ShihabHttpTransport`, `ShihabDnsAndNetworkManager`, `ShihabLocalNetworkRelay` (subprocess-only), `ShihabGeoIpLookup` | `mhs-core`, `mhs-win32` |
| **L2** | `crates/mhs-engine` | `lib` | `MehediDynamicSegmentEngine`, `MehediHttpSegmentTransfer`, `MehediHlsDownloader`, `MehediFtpTransfer`, `MehediQueueScheduler`, `MehediDownloadPostProcessor`, `BrowserRelayHub` | `mhs-core`, `mhs-win32`, `mhs-storage`, `mhs-muxer`, `mhs-net` |
| **L2** | `crates/mhs-torrent` | `lib` | `ShihabTorrentManager`, `ShihabTorrentDhtAndSeeding`, `ShihabBencodeParser` | `mhs-core`, `mhs-win32`, `mhs-net` |
| **L2** | `crates/mhs-media` | `lib` | `MehediYouTubeInnerTubeResolver`, `ShihabMediaHelpersManager`, `ShihabDebridManager`, `ShihabRssFeedManager`, `Updater/ShihabAutoUpdater` | `mhs-core`, `mhs-win32`, `mhs-storage`, `mhs-net`, `mhs-muxer` |
| **L3** | `crates/mhs-app` | `lib` | `MehediProgramEntry` orchestration, command bus, 60 Hz UI snapshots, unified CLI parser | `mhs-core`, `mhs-win32`, `mhs-storage`, `mhs-net`, `mhs-engine`, `mhs-torrent` (opt), `mhs-media` |
| **L3** | `crates/mhs-servers` | `lib` | `BridgeHttpServer`, `BridgeContractsAndCli`, `NativeMessagingHost`, `ShihabClickNLoadServer`, `ShihabRemoteControlServer`, `ShihabMcpAndCliHost`, `ShihabQrCodeEncoder` | `mhs-core`, `mhs-win32`, `mhs-storage`, `mhs-app` |
| **L3** | `crates/mhs-ui` | `lib` | `UI/**/*` (all 20 forms/controls), `ShihabAutoUpdateDialog` | `mhs-core`, `mhs-win32`, `mhs-storage`, `mhs-app` |
| **L4** | `bins/mhs-desktop` | `mdm.exe` | Entrypoint (`#![windows_subsystem = "windows"]`, `mimalloc`, pre-Tokio dispatch) | `mhs-core`, `mhs-win32`, `mhs-storage`, `mhs-app`, `mhs-servers`, `mhs-ui` (opt) |
| **L4** | `bins/mhs-uninstall` | `Uninstall.exe` | Dedicated payload-free Uninstaller (`~250–450 KB`) | `mhs-win32` (`minimal-installer`) |
| **L4** | `bins/mhs-setup` | `Setup.exe` | Graphical + silent Setup Wizard (`~350–500 KB` + `.rsrc` `RT_RCDATA`) | `mhs-win32` (`installer-full`) |

### 4.2 Root `Cargo.toml` & `.cargo/config.toml` Profiles

```toml
# Cargo.toml (workspace root)
[workspace]
resolver = "2"
members = [
    "crates/mhs-core", "crates/mhs-win32", "crates/mhs-storage", "crates/mhs-muxer",
    "crates/mhs-net", "crates/mhs-engine", "crates/mhs-torrent", "crates/mhs-media",
    "crates/mhs-app", "crates/mhs-servers", "crates/mhs-ui",
    "bins/mhs-desktop", "bins/mhs-uninstall", "bins/mhs-setup",
]

[profile.release]
opt-level = 3
lto = "fat"
codegen-units = 1
panic = "abort"
strip = "symbols"
incremental = false

[profile.release-small]
inherits = "release"
opt-level = "z"
```

```toml
# .cargo/config.toml (applies safely to both binaries and `cargo test` harnesses)
[target.x86_64-pc-windows-msvc]
rustflags = [
    "-C", "target-feature=+crt-static",
    "-C", "control-flow-guard",
    "-C", "link-arg=/DYNAMICBASE",
    "-C", "link-arg=/NXCOMPAT",
    "-C", "link-arg=/HIGHENTROPYVA",
    "-C", "link-arg=/CETCOMPAT",
    "-C", "link-arg=/DEBUG:FULL",
    "-C", "link-arg=/PDBALTPATH:%_PDB%",
]
```
*(Emit `/SUBSYSTEM:WINDOWS,6.00` strictly per GUI/installer binary via `println!("cargo:rustc-link-arg-bins=/SUBSYSTEM:WINDOWS,6.00");` inside `bins/mhs-{desktop,setup,uninstall}/build.rs` alongside `#![windows_subsystem = "windows"]` so `cargo test` console test runners link cleanly! In CI release builds, also pass `--remap-path-prefix $env:USERPROFILE=C:\src --remap-path-prefix $env:CARGO_HOME=C:\cargo` so zero developer paths appear in shipped binaries. `mhs-desktop` runs `mimalloc`; `mhs-uninstall` and `mhs-setup` use the system allocator to stay minimal.)*

---

## 5. Wire-Protocol, Persistence & Security Parity Contracts

### 5.1 Persistence & Secret Vault Contract (`%LOCALAPPDATA%\ShihabMehediIDM\`)

- **Files:** `shihab_config.json` (124 PascalCase `[DataMember]` fields), `mehedi_downloads.json` (`{"ShihabItems":[...]}` — 70 fields/item + `MehediSegments`), `bridge.token` (64 lowercase hex, UTF-8 no BOM, restricted DACL), `vault.key` (**always** at default `%LOCALAPPDATA%\ShihabMehediIDM\vault.key`, 32 raw bytes, restricted DACL), `DwnlData\<id>\`, `tools\`, `crashes\`, `themes\*.toml`, `<target>.mhs.part`, `.<16hex>.mhs.btstate`.
- **Vault Schemes (Mandatory Read Support; Always Write `dpapi2:` or fallback `aes3:`):**
  1. `dpapi2:<b64>` — Win32 `CryptProtectData` / `CryptUnprotectData`, `CurrentUser`, `dwFlags = CRYPTPROTECT_UI_FORBIDDEN (0x1)`, `pOptionalEntropy = b"MHS.DownloadManager.ShihabSecretsVault.v2"` (41 bytes, no NUL).
  2. `aes3:<b64>` — `vault.key` (32B); `enc = HMAC-SHA256(key, b"enc")`, `mac = HMAC-SHA256(key, b"mac")`; envelope = `[32B HMAC-SHA256(mac, iv || ct)][16B IV][AES-256-CBC-PKCS7 ct]`. Constant-time MAC check *before* decrypt.
  3. `aes2:<b64>` (legacy read-only) — `master = SHA256("{GetUserNameW}|{GetComputerNameW_NetBIOS}|{FOLDERID_LocalAppData}|MHS_VAULT_V3")` used for both HMAC and AES-256-CBC.
  4. `dpapi:<b64>` (legacy read-only) — `key = SHA256("{User}|{NetBIOS}|{LocalAppData}|MHS_VAULT_KEY")`, static `iv = SHA256(entropy)[0..16]`, AES-256-CBC-PKCS7.
- **Sealed Fields:** Config (`MehediProxyPassword`, `ShihabLocalBridgeToken`, `ShihabSiteLogins[*].ShihabPassword`, `ShihabDebridAccounts[*].MehediEncryptedApiToken`, `ShihabSavedArchivePasswords[*]`) + DownloadItem (`MehediAuthPassword`, `ShihabCookies`, `ShihabArchivePassword`, `ShihabPostBody`; all 4 stripped on private/incognito items when `ShihabKeepPrivateDownloads == true`).
- **Restricted NTFS DACL:** `SE_DACL_PROTECTED` allowing **only** `CurrentUserSid` (`FullControl`) and `LocalSystemSid` (`S-1-5-18`, `FullControl`), passed via `SECURITY_ATTRIBUTES` at file creation time.

### 5.2 All 5 Local Wire Contracts (Zero Extension Breakage)

| Service | Bind / Transport | Auth & Security Guards | Exact Contract Surface |
| :--- | :--- | :--- | :--- |
| **Local Bridge** | `127.0.0.1:45779` (HTTP/1.1) | `X-MHS-Bridge-Token` or `Bearer` (64-hex constant-time); `GET /` & `/shihab/ping` unauthenticated; loopback `Host` guard; Chromium unpacked ID pinning + Firefox UUID CORS + `Access-Control-Allow-Private-Network: true`; 4 MiB JSON / 32 MiB chunk caps | 17 routes: `OPTIONS *`, `GET /`, `/shihab/ping` (22-field `MehediBridgeStatusReply`), `POST /shihab/capture`, `/shihab/capture-batch`, `/shihab/show`, `/shihab/open-updater`, `/shihab/exit`, `/shihab/toggle`, `/shihab/start-queue`, `GET /shihab/relay-jobs?wait=0..25000`, `POST /shihab/relay-chunk`, `/shihab/relay-done`, `GET /shihab/yt-streams`, `POST /shihab/video-info`, `GET /shihab/api/status`, `POST /shihab/api/add`, `/shihab/api/action` |
| **Native Messaging Host** | Binary stdio (4-byte LE `u32` + UTF-8 JSON, 16 MiB cap) | Host name `com.shihab.mehedi.idm`; Firefox ID `idm@shihab.mehedi`; 15 Chromium + 5 Gecko registry keys (HKLM 64+32-bit + HKCU); `InstallerActive` mutex check | 10 actions: `get-bridge-token` (no launch), `ping` (no launch), `yt-streams` (no launch), `capture`, `capture-batch`, `show`, `open-updater`, plus detached `/fromhost` auto-launch |
| **Click'n'Load 2** | `127.0.0.1:9666` (opt-in) | Loopback `Host`; dual 60 s sliding rate limits (10/min/origin, 20/min global, drain body on `429`); 256 KiB cap; 500-link cap; SSRF DNS fail-closed; zero JS eval | `OPTIONS *`, `GET /jdcheck.js`, `POST /flash/add`, `POST /flash/addcrypted2` (AES-128-CBC `IV=Key`, `NoPadding`, strip `0x00` then PKCS#7) |
| **LAN Remote Web UI** | `0.0.0.0:8463` (opt-in) | LAN `Host` allowlist; same-origin/extension `Origin`; `application/json` on `POST /api/*`; 8-digit 10-min fail-closed pairing (5 fails/min/IP); SHA-256 hashed Bearer tokens; per-request CSP nonce; hides private items | 9 routes: `GET /`, `POST /api/pair` (accept `device` or `name`), `GET /api/status` & `/api/list`, `POST /api/speedlimit`, `/api/add` (accept `name` or `fileName` + `incognito`), `/api/torrent` (2 MiB cap), `/api/action` & `/api/act`, `/api/queue`, `/api/forget` |
| **MCP & CLI Host** | Newline-delimited JSON-RPC 2.0 stdio (`--mcp`, 2M char cap) + CLI argv | `protocolVersion: "2024-11-05"`, `serverInfo: "mhs-download-manager-mcp"`, silent notifications; CLI calls `:45779` with offline JSON fallback | **16 MCP tools** (`list_downloads`, `add_download`, `pause_downloads`, `resume_downloads`, `remove_downloads`, `start_queue`, `stop_queue`, `probe_url`, `video_info`, `playlist_info`, `torrent_info`, `start_video`, `start_playlist`, `start_gallery`, `start_torrent`, `check_updates`) + **31 CLI subcommands** + legacy `/d /p /f /n /q /a /s /fromhost` |

### 5.3 Adversarial Security Gates (`SEC-01` .. `SEC-11`)

- **`SEC-01` Vault Tampering:** 1-bit MAC/IV/ciphertext mutation, `<64 B` envelope, non-16B-aligned ciphertext -> fail before AES decrypt; plaintext starting with `"dpapi2:raw"` re-seals into a fresh `dpapi2:` envelope.
- **`SEC-02` NTFS ACLs & Reparse LPE:** Pre-planted junction at `vault.key`/`updates\` fails closed; freshly created secret files have `SE_DACL_PROTECTED` with ONLY `CurrentUser` + `S-1-5-18`.
- **`SEC-03` Secret Zeroization:** Dropped `PlainSecret` & DPAPI `LocalFree` guard zero every plaintext byte before deallocation (including panic unwinds).
- **`SEC-04` Bridge CSRF/Rebinding:** Bad `Host`/`Origin` -> `403`; missing token on non-ping -> `401`; `delete`+`all` -> `400`; `C:\PROGRA~1`/`System32`/`<exeDir>`/UNC `saveDir` sanitized to default; `OPTIONS` returns `204` + PNA header.
- **`SEC-05` Native Host Framing & Update Mutex:** `>16 MiB` or `0` frame exits cleanly; active or `ERROR_ACCESS_DENIED` `InstallerActive` mutex refuses launch.
- **`SEC-06` CNL2 RCE/SSRF/429:** Malicious JS in `jk` never executes; RFC1918/link-local/CGNAT/IPv4-mapped/unresolvable URLs dropped; 11th origin & 21st global req return readable `429` without TCP RST.
- **`SEC-07` LAN Remote Security:** Bad Host/Origin -> `403`; non-JSON -> `415`; 6th bad pair -> `429`; empty/expired/reused code -> `403`; incognito hidden; per-request CSP nonce present.
- **`SEC-08` Archives & Reserved Names:** Zip-Slip `../`, ADS `:`, `COM¹`/`LPT³`, symlinks/hardlinks, depth 65, 100,001 entries, 250:1 bomb (>10 MiB), staging junction all fail closed; clean extract propagates `:Zone.Identifier` (`ZoneId=3`, creds stripped).
- **`SEC-09` VPN Kill-Switch & SOCKS5:** Down adapter aborts all transfers; IPv6 fails closed on IPv4-only NIC; under SOCKS5 **0** UDP sockets, **0** DHT/LSD/UPnP packets, **0** direct TCP listeners; NIC change evicts HTTP pool.
- **`SEC-10` Updater TOCTOU & Subprocess Isolation:** Downgrade, off-origin redirect, release `ShihabUpdateApiOverrideUrl`, bad SHA-256 refused; pinned handle blocks concurrent overwrite (`ERROR_SHARING_VIOLATION`); child inherits **0** listening sockets; grandchild dies with Job Object; **0** passwords/cookies in child `CommandLine`.
- **`SEC-11` PE/AV Hygiene Audit:** `.text` entropy `< 6.5`; Setup has `RT_RCDATA "MHS_INSTALL_PAYLOAD"` (LCID 1033); `Uninstall.exe` payload-free; valid PE `CheckSum`; `DYNAMICBASE|HIGHENTROPYVA|NXCOMPAT|GUARD_CF`; `asInvoker`; zero `C:\Users\`/`.cargo` paths; zero `cmd.exe`/`powershell`/`WScript.Shell`/`CreateProcessWithTokenW` strings in Setup/Uninstall.

---

## 6. Phased Implementation Plan (TDD, Bite-Sized Tasks & Verification Gates)

### Phase 0: Toolchain Setup, Workspace Scaffold & `v1.2.4` Golden Corpus Capture

> **Pre-condition observed on current machine:** `rustc`, `cargo`, `rustup`, and MSVC `cl`/`link` are not yet installed. Phase 0 installs the exact pinned toolchain and captures byte-exact golden fixtures from the existing compiled C# `v1.2.4` `bin\mdm.exe` **before** writing production Rust code.

#### Task 0.1: Install Rust Stable + MSVC Build Tools & Scaffold 14-Crate Workspace
**Files:**
- Create: `Cargo.toml`, `.cargo/config.toml`, `rust-toolchain.toml`
- Create: `crates/mhs-{core,win32,storage,muxer,net,engine,torrent,media,app,servers,ui}/Cargo.toml`
- Create: `bins/mhs-{desktop,uninstall,setup}/Cargo.toml`
- Create: `scripts/generate_v124_goldens.ps1`

**Interfaces:**
- Produces: Compiling empty 14-crate workspace + pinned `tests/fixtures/v1_2_4_compat/` corpus (`Suites A–E`).

- [ ] **Step 1: Install Visual Studio Build Tools (Desktop C++ / Windows 11 SDK) & Rustup (`x86_64-pc-windows-msvc`)**
  Run:
  ```powershell
  winget install --id Rustlang.Rustup -e
  winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
  rustup default stable-x86_64-pc-windows-msvc
  rustup component add clippy rustfmt
  ```
  Expected: `rustc --version`, `cargo --version`, and `where.exe link.exe` succeed in a new terminal.
- [ ] **Step 2: Create `rust-toolchain.toml`, workspace `Cargo.toml`, `.cargo/config.toml`, and all 14 crate manifests with strict acyclic dependencies from Section 4.1**
- [ ] **Step 3: Verify empty workspace compiles and passes `cargo clippy --workspace --all-targets`**
  Run: `cargo check --workspace`
  Expected: Exit code `0`, zero dependency cycle errors.
- [ ] **Step 4: Capture `v1.2.4` C# Golden Compatibility Corpus (`tests/fixtures/v1_2_4_compat/`)**
  Run `scripts/generate_v124_goldens.ps1` using compiled C# `bin\mdm.exe` (and reflection over `ShihabSecretsVault`/`ShihabStateStore`/`ShihabProcessAndPathSafety`) to emit:
  - `vault/vault_deterministic_vectors.json` (`aes3:`, `aes2:`, `dpapi:` for ASCII, 16B boundary, Bengali/emoji UTF-8)
  - `config/shihab_config_full_v124.json`, `shihab_config_bom_v124.json`, `shihab_config_minimal_v110.json`
  - `downloads/mehedi_downloads_full_v124.json`, `sample.bin.mhs.part`, `export_sample.ef2`
  - `wire/extension_id_goldens.json`, `bridge_ping_golden.json`, `cnl2_vectors.json`
- [ ] **Step 5: Commit scaffold & golden fixtures**
  Run: `git commit -m "chore(rust): scaffold 14-crate workspace and capture v1.2.4 golden fixtures"`

---

### Phase 1: Core Domain, Win32 Primitives & Vault/State Parity (`mhs-core`, `mhs-win32`, `mhs-storage`)

#### Task 1.1: `mhs-core` — Error Algebra, Models, Lock-Free GCRA, Path/SSRF Safety & Checksums
**Files:**
- Create: `crates/mhs-core/src/{lib.rs, error.rs, models.rs, rate_limit.rs, path_safety.rs, ssrf.rs, checksum.rs, format.rs}`
- Test: `crates/mhs-core/tests/core_parity_tests.rs`

**Interfaces:**
- Produces: `MhsError` (tagged enum), `AppConfig`, `DownloadItem`, `SegmentChunk`, `DownloadStatus`, `GcraLimiter::new(bps: u64) -> Self`, `GcraLimiter::acquire(&self, bytes: u64) -> Duration`, `sanitize_file_name(&str) -> String`, `is_windows_reserved_device_name(&str) -> bool`, `resolve_path_strictly_under_root(&Path, &str) -> Result<PathBuf, MhsError>`, `is_disallowed_internal_ip(IpAddr) -> bool`, `compute_chromium_unpacked_ext_id(&str) -> String`, `ChecksumAlgo` (`Crc32`, `Md5`, `Sha1`, `Sha256`, `Sha512`) & `parse_expected_checksum(&str)`.

- [ ] **Step 1: Write failing parity & Review-Focus tests (`SEC-04`, `SEC-08`, Trap 5)**
  Assert: `COM¹.txt`, `LPT³.tar.gz`, `con .bin`, `CLOCK$` detected as reserved; 160-char truncation preserves <=24-char extension; `\\?\C:\...` stripped before `compute_chromium_unpacked_ext_id` matches `wire/extension_id_goldens.json`; `169.254.169.254`, `100.64.0.1`, `[::ffff:127.0.0.1]`, `0.0.0.0` rejected by `is_disallowed_internal_ip`; `GcraLimiter` bounds 100 concurrent threads within ±3% without mutexes; `parse_expected_checksum` parses BSD, `algo:hex`, `Repr-Digest`, and bare 8/32/40/64/128-hex lengths.
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-core` -> FAIL.
- [ ] **Step 3: Implement all `mhs-core` modules**
  Use `AtomicU64` CAS TAT loop in `GcraLimiter`; `crc32fast`, `md-5`, `sha1`, `sha2` for streaming checksums.
- [ ] **Step 4: Verify pass** — `cargo test -p mhs-core` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-core): add domain models, lock-free GCRA, path/SSRF safety and checksums`.

#### Task 1.2: `mhs-win32` — DPAPI, Protected DACLs, Sparse/Overlapped I/O, Job Objects, Power Requests & Watchdog
**Files:**
- Create: `crates/mhs-win32/src/{lib.rs, dpapi.rs, acl.rs, fs_sparse.rs, job_object.rs, power.rs, mutex.rs, process.rs, registry.rs, shell_link.rs, watchdog.rs}`
- Test: `crates/mhs-win32/tests/win32_safety_tests.rs`

**Interfaces:**
- Consumes: `mhs_core::MhsError`
- Produces: `dpapi_protect(&[u8], &[u8]) -> Result<Vec<u8>>`, `dpapi_unprotect(&[u8], &[u8]) -> Result<Zeroizing<Vec<u8>>>`, `create_restricted_file(&Path) -> Result<File>`, `open_sparse_overlapped(&Path) -> Result<SparsePartFile>`, `write_zone_identifier(&Path, &str, &str) -> Result<()>`, `ScopedJobObject::spawn_suspended_bound(...)`, `PowerAwakeGuard::acquire(reason: &str) -> Result<Self>`, `InstanceMutex::try_acquire(port: u16, wait_ms: u64)`, `is_installer_mutex_active() -> bool`, `get_netbios_computer_name() -> Result<String>`, `get_long_path_no_verbatim(&Path) -> Result<PathBuf>`, `move_file_atomic(&Path, &Path) -> Result<()>`, `run_crash_watchdog(parent_pid: u32, data_dir: &Path)`.

- [ ] **Step 1: Write failing Win32 security tests (`SEC-02`, `SEC-03`, `SEC-10`, Traps 2/3/4/5/10)**
  Assert: `dpapi_unprotect` RAII guard zeroes `pbData` before `LocalFree`; `create_restricted_file` sets `SE_DACL_PROTECTED` with ONLY `CurrentUser` + `S-1-5-18` atomically at creation; pre-planted NTFS junction fails closed; `PowerAwakeGuard` succeeds across two different OS threads (`std::thread::spawn`); `ScopedJobObject` kills spawned child AND grandchild instantaneously on drop and leaks **0** inheritable handles (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`); `is_installer_mutex_active` returns `true` on `ERROR_ACCESS_DENIED`; `get_netbios_computer_name` returns uppercase <=15-char name.
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-win32` -> FAIL.
- [ ] **Step 3: Implement RAII Win32 wrappers via `windows-sys` / `windows`**
  Feature-gate `minimal-installer` (only mutex/registry/fs/shell) vs full (`dpapi`, `job_object`, `power`, `watchdog`) so `Uninstall.exe` compiles with minimal imports.
- [ ] **Step 4: Verify pass** — `cargo test -p mhs-win32` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-win32): add DPAPI, protected ACLs, sparse overlapped I/O, JobObjects and PowerRequests`.

#### Task 1.3: `mhs-storage` — Vault (`dpapi2:`/`aes3:`/`aes2:`/`dpapi:`), Atomic State Store, `SecretString` Cache & TOML Themes
**Files:**
- Create: `crates/mhs-storage/src/{lib.rs, vault.rs, serde_compat.rs, state_store.rs, ef2.rs, themes.rs}`
- Test: `crates/mhs-storage/tests/v124_compat_tests.rs`
- Bench: `crates/mhs-storage/benches/save_bench.rs`

**Interfaces:**
- Consumes: `mhs_core::{AppConfig, DownloadItem, MhsError}`, `mhs_win32::{dpapi_*, create_restricted_file, get_netbios_computer_name, move_file_atomic}`
- Produces: `SecretString { plain: Zeroizing<String>, sealed_cache: Option<String> }`, `SecretsVault` (`protect`, `unprotect`, `forget_all_sign_ins`), `StateStore` (`load_config`, `save_config`, `load_downloads`, `save_downloads_debounced`, `load_or_create_bridge_token`), `ThemeRegistry` (10 built-in presets + `<AppData>\themes\*.toml` with WCAG 4.5:1 / 3.0:1 guards), `parse_ef2` / `export_ef2`.

- [ ] **Step 1: Write failing Golden Suites A, B, C & `SEC-01` tests (Traps 1 & 2)**
  Load `shihab_config_full_v124.json`, `shihab_config_bom_v124.json`, `shihab_config_minimal_v110.json`, `mehedi_downloads_full_v124.json`, `vault_deterministic_vectors.json`, and `export_sample.ef2`. Assert: explicit JSON `null` deserializes without corrupt-backup reset; `[OnDeserializing]` defaults match (`ShihabWriteZoneIdentifier == true`, `ShihabTotalBytes == -1`, `MehediLocalBridgePort == 45779`); all 4 vault schemes decrypt byte-identically; tampered MAC fails before decrypt; `"dpapi2:raw"` re-seals; private items obey `ShihabKeepPrivateDownloads`; `{1,2,4}` statuses normalize to `3 (Paused)`; `vault.key` stays pinned to default LocalAppData even with `--shihab-config-dir`.
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-storage` -> FAIL.
- [ ] **Step 3: Implement `mhs-storage` with `deserialize_null_default`, cached `SecretString`, atomic temp+`MoveFileExW` saves, and 10 themes + TOML parser**
- [ ] **Step 4: Run tests + bidirectional live DPAPI test + save benchmark (`< 3.0 ms` for 1k items + 50 secrets)**
  Run: `cargo test -p mhs-storage` and `cargo bench -p mhs-storage -- save_1k_items_50_secrets`
  Expected: All PASS; median save `< 3.0 ms`.
- [ ] **Step 5: Commit** — `feat(mhs-storage): add v1.2.4-compatible vault, atomic JSON state store and themes`.

---

### Phase 2: Streaming Zero-Copy Media Muxers & In-Process Safe Archive Extractor (`mhs-muxer`)

#### Task 2.1: Streaming EBML / WebM / MKV Muxer (Zero Payload RAM Buffering)
**Files:**
- Create: `crates/mhs-muxer/src/{lib.rs, detect.rs, ebml.rs}`
- Test: `crates/mhs-muxer/tests/ebml_mux_tests.rs`

**Interfaces:**
- Consumes: `mhs_core::MhsError`
- Produces: `inspect_media_file(&Path) -> Result<MediaInspection>` (detects `mp4`, `webm`, and DRM `pssh`/`encv`/`enca`), `EbmlFrameRef` (`#[repr(C)] Copy`, 24B: `file_offset: u64, size: u32, ts_ms: i64, track: u8, keyframe: bool`), `mux_webm_video_and_audio(&Path, &Path, &Path) -> Result<()>`, `mux_webm_video_and_mp4_aac_to_mkv(&Path, &Path, &Path) -> Result<()>`.

- [ ] **Step 1: Write failing unit tests + `bench_ebml_4gb_streaming` (`PeakWorkingSet < 25 MiB`)**
  Assert: WebM+WebM -> `.webm` (docType `"webm"`), WebM+MP4-AAC -> `.mkv` (docType `"matroska"`), DRM file rejected, `MaxEbmlRecursionDepth = 32` & `MaxEbmlBlockBytes = 32 MiB` enforced, 4 GB synthetic test uses `< 25 MB` RAM.
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-muxer ebml` -> FAIL.
- [ ] **Step 3: Implement two-pass index-only EBML parser + 256 KiB streaming `BufWriter` muxer**
- [ ] **Step 4: Run tests & `ffprobe` validation** — `cargo test -p mhs-muxer ebml` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-muxer): add zero-buffering streaming EBML WebM/MKV muxer`.

#### Task 2.2: Flat-Vec FastStart ISO-BMFF (MP4 / fMP4 / M4A + WebM Opus) Muxer
**Files:**
- Create: `crates/mhs-muxer/src/isobmff.rs`
- Test: `crates/mhs-muxer/tests/isobmff_mux_tests.rs`

**Interfaces:**
- Produces: `IsoSampleRecord` (`#[repr(C)] Copy`), `mux_isobmff_to_faststart_mp4(&Path, &Path, &Path) -> Result<()>`, `mux_mp4_video_with_webm_opus_to_mp4(&Path, &Path, &Path) -> Result<()>`.

- [ ] **Step 1: Write failing tests for progressive `moov`/`stbl`, fragmented `moof`/`traf`/`trun`, WebM Opus `dOps` synthesis, DRM `pssh`/`encv` rejection, and `bench_isobmff_4gb` (`< 35 MB` RAM)**
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-muxer isobmff` -> FAIL.
- [ ] **Step 3: Implement flat `Vec<IsoSampleRecord>` + single `Vec<u8>` writer with in-place `co64` offset patch and atomic `.mux.tmp` rename**
- [ ] **Step 4: Run tests** — `cargo test -p mhs-muxer isobmff` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-muxer): add flat-Vec FastStart ISO-BMFF muxer with in-place co64 patching`.

#### Task 2.3: In-Process Safe Archive Extractor (Eliminating `7z.exe -p<pwd>` Argv Leak)
**Files:**
- Create: `crates/mhs-muxer/src/archive.rs`
- Test: `crates/mhs-muxer/tests/archive_security_tests.rs`

**Interfaces:**
- Consumes: `mhs_core::path_safety`, `mhs_win32::{write_zone_identifier, move_file_atomic}`
- Produces: `SafeArchiveExtractor::extract(req: ExtractRequest) -> Result<ExtractResult>` supporting `.zip` (ZipCrypto + WinZip AES), `.tar`, `.tar.gz`/`.tgz`, `.gz`, `.tar.xz`/`.txz`, `.7z`, split-volume coordination (`.partN.rar`, `.7z.001`/`.zip.001`), MRU saved password auto-try, `Smart`/`Always`/`Never` subfolder modes, Recycle Bin delete via `trash`, optional HatchZip in-place mode.

- [ ] **Step 1: Write failing `SEC-08` adversarial tests (Trap 8)**
  Test Zip-Slip (`../../evil.dll`), ADS (`foo:bar`), `COM¹.txt`, Unix symlink `0xA000`, Windows reparse `0x0400`, hardlinks, depth 65, 100,001 entries, 250:1 zip-bomb (>10 MiB), 20 GiB cap, staging junction rejection, MotW propagation, and encrypted ZIP/7z password extraction with zero child process spawns.
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-muxer archive` -> FAIL.
- [ ] **Step 3: Implement in-process streaming extractor (`zip`, `sevenz-rust2`, `tar`, `flate2`, `xz2`, plus optional `unrar` FFI for RAR5) with atomic `.mdm-extract-<8hex>` staging**
- [ ] **Step 4: Verify pass** — `cargo test -p mhs-muxer archive` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-muxer): add in-process safe archive extractor with zip-bomb/symlink guards`.

---

### Phase 3: Direct Async Networking & Lock-Free Download Engine (`mhs-net`, `mhs-engine`)

#### Task 3.1: `mhs-net` — DoH/PlainDNS + SSRF Resolver, VPN NIC Binding (`IP_UNICAST_IF`) & Direct HTTP/SOCKS5/PAC Client
**Files:**
- Create: `crates/mhs-net/src/{lib.rs, dns.rs, nic_watcher.rs, client.rs, pac.rs, subprocess_proxy.rs, geoip.rs}`
- Test: `crates/mhs-net/tests/net_security_tests.rs`

**Interfaces:**
- Consumes: `mhs_core::{AppConfig, is_disallowed_internal_ip}`, `mhs_win32`
- Produces: `HickorySsrfResolver` (implements `reqwest::dns::Resolve` for `System`, `PlainDNS`, `Encrypted` DoH Cloudflare/Google/Quad9/AdGuard/NextDNS/Custom), `NetworkPolicyManager` (`NotifyIpInterfaceChange` watcher, `build_client()`, `on_vpn_kill_switch_tripped`, `on_network_restored`), `SubprocessLoopbackProxy` (ephemeral authenticated `hyper` proxy ONLY for `yt-dlp`/`gallery-dl`), `lookup_geoip_code(IpAddr) -> &'static str`.

- [ ] **Step 1: Write failing `SEC-09` tests (Trap 6)**
  Assert: SSRF private/metadata IPs blocked post-DNS; missing/down bound NIC fails closed immediately; IPv6 fails closed on IPv4-only bound NIC; NIC flap event evicts HTTP keep-alive pool; cross-origin redirects strip `Authorization`/`Cookie`/`Referer`/`Origin`/`POST` body while preserving trusted `archive.org` subdomain cookies; PAC regex subset (`isPlainHostName`, `dnsDomainIs`, `shExpMatch`) matches v1.2.4.
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-net` -> FAIL.
- [ ] **Step 3: Implement `mhs-net` using `hickory-resolver` 0.26, `reqwest` 0.13 + `rustls` + `rustls-platform-verifier`, `socket2` (`IP_UNICAST_IF` + `bind`), and `NotifyIpInterfaceChange`**
- [ ] **Step 4: Verify pass** — `cargo test -p mhs-net` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-net): add hickory DoH/SSRF resolver, VPN IP_UNICAST_IF binding and HTTP/2 client`.

#### Task 3.2: Lock-Free Dynamic Segment Coordinator, Overlapped Sparse Disk Pool & HTTP/Range Transfer
**Files:**
- Create: `crates/mhs-engine/src/{lib.rs, segment_table.rs, disk_pool.rs, http_transfer.rs, relay_hub.rs}`
- Test: `crates/mhs-engine/tests/engine_transfer_tests.rs`

**Interfaces:**
- Consumes: `mhs_core::{GcraLimiter, DownloadItem}`, `mhs_win32::SparsePartFile`, `mhs_net::NetworkPolicyManager`, `mhs_storage::StateStore`
- Produces: `DynamicSegmentEngine`, `SegmentSlot` (`#[repr(align(64))]` atomic `cursor`/`end`/`state`), `BrowserRelayHub` (`enqueue_job`, `wait_for_jobs(timeout)` via `tokio::sync::Notify`, `push_chunk_stream`, `complete_job`).

- [ ] **Step 1: Write failing tests + `bench_32seg_loopback` (`>= 2.5 GB/s`) + Golden C `.mhs.part` resume**
  Assert: 4 KiB page-aligned initial split (>= 256 KiB); CAS bisection work-stealing (>= 512 KiB donor, >= 128 KiB floor, max 64/256 segments); 3 s TTFB preemption & 4 s slow-connection shedding (<25% peak); RFC 9110 strong `ETag` + `If-Range` + 64-byte resume overlap verification auto-restarting on mismatch; adaptive 429/503 host concurrency halving; GoogleVideo 4 MiB/1 MiB burst slicing & own-UA 403/412 fallback; HTML-instead-of-file guard (<=512 KiB); resumes golden C# `sample.bin.mhs.part` bit-identically; `BrowserRelayHub` wakes parked waiters in `< 1.5 ms`.
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-engine` -> FAIL.
- [ ] **Step 3: Implement lock-free segment engine, 4–8 thread overlapped `WriteFile` disk writer pool, and `Notify`-driven `BrowserRelayHub`**
- [ ] **Step 4: Verify tests & 32-segment loopback benchmark (`>= 2.5 GB/s`)** — PASS.
- [ ] **Step 5: Commit** — `feat(mhs-engine): add lock-free dynamic segment engine, overlapped disk pool and Notify RelayHub`.

#### Task 3.3: 8-Worker Parallel HLS, Multi-Segment FTP/FTPS, Queue Scheduler & Post-Processor
**Files:**
- Create: `crates/mhs-engine/src/{hls.rs, ftp.rs, scheduler.rs, post_processor.rs}`
- Test: `crates/mhs-engine/tests/hls_ftp_scheduler_tests.rs`

**Interfaces:**
- Consumes: `mhs_muxer::{inspect_media_file, mux_*, SafeArchiveExtractor}`, `mhs_win32::{PowerAwakeGuard, write_zone_identifier}`
- Produces: `HlsDownloader` (16 MiB playlist cap, rejects encrypted `#EXT-X-KEY`, max 8 parallel workers, separate audio playlist + fMP4 muxing), `FtpDownloader` (`suppaftp` async TLS/passive, up to 8 segments >= 512 KiB), `QueueScheduler` (Main/Sync queues, `HH:mm` + `Sun..Sat` + one-shot `yyyy-MM-dd`, `CreateWaitableTimerW`, periodic sync, rolling hourly quota), `PostProcessor` (DRM check, deferred rename, companion audio + mux, SHA-256 + expected checksum, MotW, server timestamps, safe auto-extract, AV CLI scan).

- [ ] **Step 1: Write failing tests for encrypted HLS rejection, 8-worker HLS fMP4+audio mux, Queue active-days & rolling quota pause, `PowerAwakeGuard` lifecycle, and PostProcessor pipeline**
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-engine hls_ftp_scheduler` -> FAIL.
- [ ] **Step 3: Implement `hls.rs`, `ftp.rs`, `scheduler.rs`, `post_processor.rs`**
- [ ] **Step 4: Verify pass** — `cargo test -p mhs-engine` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-engine): add parallel HLS, multi-segment FTP/FTPS, queue scheduler and post-processor`.

---

### Phase 4: Wire-Compatible Servers, Native Host, CLI, MCP & Headless Daemon (`mhs-app`, `mhs-servers`, headless `mhs-desktop`)

> **Milestone Gate:** At the end of Phase 4, Rust `mdm.exe --headless` + `--cli` + `--mcp` + Native Messaging Host is a **fully working drop-in replacement** testable live with the unmodified Chrome/Brave/Edge/Opera/Firefox MV3 extension!

#### Task 4.1: `mhs-app` — `AppKernel`, 60 Hz Snapshot Bus & Legacy + Modern CLI Parser
**Files:**
- Create: `crates/mhs-app/src/{lib.rs, kernel.rs, snapshot.rs, cli_args.rs}`
- Test: `crates/mhs-app/tests/cli_and_kernel_tests.rs`

**Interfaces:**
- Produces: `AppKernel` (`dispatch(EngineCommand)`, `snapshot() -> Arc<UiSnapshot>`, `subscribe_ui_wakeup`), `ParsedCliArgs::parse(argv)` handling ALL legacy IDM flags (`/d /p /f /n /q /a /s /fromhost`), `--shihab-*` flags, positional `chrome-extension://` / `idm@shihab.mehedi`, `--mcp`, `--headless`, `--crash-monitor`, `--forget-sign-ins`, and all 31 `--cli` subcommands.

- [ ] **Step 1: Write failing Golden Suite E.3 CLI argv matrix tests (Trap 10)**
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-app` -> FAIL.
- [ ] **Step 3: Implement `AppKernel`, `ArcSwap<UiSnapshot>`, and exact CLI parser**
- [ ] **Step 4: Verify pass** — `cargo test -p mhs-app` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-app): add AppKernel, ArcSwap UI snapshots and full legacy/modern CLI parser`.

#### Task 4.2: `mhs-servers` — Bridge HTTP `:45779` & Native Messaging Host (`com.shihab.mehedi.idm`)
**Files:**
- Create: `crates/mhs-servers/src/{lib.rs, bridge_http.rs, native_host.rs}`
- Test: `crates/mhs-servers/tests/bridge_and_native_tests.rs`
- Bench: `crates/mhs-servers/benches/relay_bench.rs`

**Interfaces:**
- Consumes: `mhs_app::AppKernel`, `mhs_storage::StateStore`, `mhs_win32::{is_installer_mutex_active}`
- Produces: `start_bridge_server(addr, kernel)` (`axum` 0.8 + `WSA_FLAG_NO_HANDLE_INHERIT`, all 17 routes & 22-key `MehediBridgeStatusReply`), `run_native_messaging_loop(port, custom_dir)` (4-byte LE framing, 10 actions, detached `ShellExecuteExW` `/fromhost`).

- [ ] **Step 1: Write failing Golden Suite D.1–D.3 & `SEC-04`/`SEC-05` tests (Traps 4, 5, 7, 10)**
  Verify all 17 routes, exact 22-key `/shihab/ping` JSON, `401 -> get-bridge-token -> retry 200`, Chromium extension ID pinning, `Access-Control-Allow-Private-Network: true`, `Notify` wakeup `< 1.5 ms`, non-inheritable listening socket, `InstallerActive` mutex refusal, and `bench_native_host_roundtrip` (`< 10 ms / < 5 MB`).
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-servers bridge_and_native` -> FAIL.
- [ ] **Step 3: Implement `bridge_http.rs` and `native_host.rs`**
- [ ] **Step 4: Verify pass + benchmark** — `cargo test -p mhs-servers` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-servers): add wire-compatible :45779 Bridge and Native Messaging Host`.

#### Task 4.3: `mhs-servers` — Click'n'Load 2 (`:9666`), LAN Remote Web UI (`:8463`), 16-Tool MCP & Headless CLI/Daemon
**Files:**
- Create: `crates/mhs-servers/src/{cnl2.rs, remote_ui.rs, mcp_stdio.rs, cli_exec.rs}`
- Create: `bins/mhs-desktop/src/main.rs` (headless + CLI + MCP + Native Host + Crash Watchdog modes)
- Test: `crates/mhs-servers/tests/cnl2_remote_mcp_tests.rs`

**Interfaces:**
- Produces: `start_cnl2_server`, `start_remote_ui_server` (using `qrcode` crate + embedded CSP-nonce SPA + `"device"`/`"name"` & `"name"`/`"fileName"`/`"incognito"` compatibility + fail-closed expiry), `run_mcp_stdio_server` (all 16 tools verbatim), `run_cli_subcommand` (all 31 subcommands with live bridge + offline fallback), pre-Tokio `mhs-desktop` dispatcher.

- [ ] **Step 1: Write failing Golden Suite D.4–D.5 & `SEC-06`/`SEC-07` tests (Trap 7)**
  Verify CNL2 zero-padded + PKCS#7 AES-128-CBC (`IV=Key`), 429 body drain (zero TCP RST), SSRF filtering, LAN Remote pairing rate limit & fail-closed expiry & pre-existing v1.2.4 SHA-256 token auth & incognito hiding, all 16 MCP tool schemas (`tools/list` + `tools/call`), and watchdog RAM `< 2.5 MB`.
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-servers cnl2_remote_mcp` -> FAIL.
- [ ] **Step 3: Implement `cnl2.rs`, `remote_ui.rs`, `mcp_stdio.rs`, `cli_exec.rs`, and pre-Tokio `bins/mhs-desktop/src/main.rs`**
- [ ] **Step 4: Live E2E check against unmodified MV3 extension in Chrome/Edge (`mdm.exe --headless`)** — verify toolbar shows `Connected`, video sniff + capture + relay chunk upload succeed end-to-end.
- [ ] **Step 5: Commit** — `feat(mhs-servers): add CNL2, LAN Remote UI, 16-tool MCP and headless mdm.exe`.

---

### Phase 5: BitTorrent (`librqbit` + Adapters) & Media/Debrid/RSS/Updater (`mhs-torrent`, `mhs-media`)

#### Task 5.1: `mhs-torrent` — `librqbit` Session + Windows VPN/SOCKS5/Blocklist/WebSeed/Creator Adapters
**Files:**
- Create: `crates/mhs-torrent/src/{lib.rs, session.rs, legacy_btstate.rs, blocklist.rs, webseed.rs, creator.rs, telemetry.rs}`
- Test: `crates/mhs-torrent/tests/torrent_parity_tests.rs`

**Interfaces:**
- Consumes: `mhs_net::NetworkPolicyManager`, `mhs_win32`
- Produces: `TorrentService` (`inspect_target`, `add_torrent`, `pause`/`resume`/`force_recheck`, `create_torrent_file`, `live_telemetry() -> TorrentTelemetrySnapshot` with 512-bucket piece map).

- [ ] **Step 1: Spike & verify `librqbit` Windows `IP_UNICAST_IF` NIC bind + strict SOCKS5 zero-UDP-leak (`SEC-09`, Trap 6)**
  Confirm `librqbit` disables DHT, LSD, uTP, UPnP/NAT-PMP, UDP trackers, and TCP listen sockets when SOCKS5 is active, and routes peer/tracker binds strictly through bound VPN NIC IPv4 (carry minimal pinned socket-factory patch if upstream lacks Windows NIC bind).
- [ ] **Step 2: Write failing tests for local swarm transfer, magnet `so=` BEP-53 selection, BEP-27 private torrent isolation, P2P/eMule/CIDR blocklist, BEP-19 WebSeed fallback, `bendy` `.torrent` creation, ratio/time seeding cap, and `.mhs.btstate` legacy resume**
- [ ] **Step 3: Implement `mhs-torrent` modules**
- [ ] **Step 4: Verify pass** — `cargo test -p mhs-torrent` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-torrent): add librqbit engine with VPN/SOCKS5, blocklist, WebSeed and btstate parity`.

#### Task 5.2: `mhs-media` — YouTube InnerTube, Managed Helpers (`yt-dlp`/`ffmpeg`/`deno`/`gallery-dl`), 5 Debrid Providers, RSS & Auto-Updater
**Files:**
- Create: `crates/mhs-media/src/{lib.rs, innertube.rs, helpers.rs, debrid.rs, gdrive.rs, rss.rs, updater.rs}`
- Test: `crates/mhs-media/tests/media_and_updater_tests.rs`

**Interfaces:**
- Consumes: `mhs_net::{NetworkPolicyManager, SubprocessLoopbackProxy}`, `mhs_win32::ScopedJobObject`, `mhs_storage::SecretsVault`, `mhs_muxer::SafeArchiveExtractor`
- Produces: `YouTubeInnerTubeResolver` (`VISIONOS -> ANDROID -> IOS` cascade + 15-min stream cache), `MediaHelpersManager` (fail-closed SHA-256 install of `yt-dlp`/`ffmpeg`/`deno`/`gallery-dl`, restricted-DACL temp cookie conf zero-wiped on `Drop`, Live Stop & Save MP4), `DebridManager` (Real-Debrid, AllDebrid, Premiumize, TorBox, Mega-Debrid + Google Drive/Docs resolver), `RssFeedManager` (XXE-proof `quick-xml`, Torznab/Newznab, `S##E###` dedup), `AutoUpdater` (GitHub REST + Web fallback, `SHA256SUMS.txt` fail-closed, anti-downgrade, non-inheritable pinned `FileShare::Read` handle TOCTOU guard, `#[cfg(debug_assertions)]` override gate).

- [ ] **Step 1: Write failing tests including `SEC-10` updater TOCTOU/downgrade/origin/override-in-release tests, restricted cookie conf ACL + zero-wipe, all 5 Debrid mock endpoints, XXE-proof RSS, and InnerTube format ranking**
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-media` -> FAIL.
- [ ] **Step 3: Implement `mhs-media` modules and wire into `mhs-app` + `mhs-servers` (`/shihab/yt-streams`, `/shihab/video-info`, CLI/MCP media/update commands)**
- [ ] **Step 4: Verify pass** — `cargo test -p mhs-media` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-media): add InnerTube, managed helpers, 5 Debrid providers, RSS and TOCTOU-safe updater`.

---

### Phase 6: Native Win32 + Direct2D 1.1 + DirectWrite + `taffy` Desktop UI (`mhs-ui`)

#### Task 6.1: Direct2D 1.1 / DirectWrite / WARP Device Layer, DWM Borderless Chrome & Theme Engine
**Files:**
- Create: `crates/mhs-ui/src/{lib.rs, d2d_device.rs, chrome_window.rs, theme_runtime.rs, font_cache.rs}`
- Test: `crates/mhs-ui/tests/ui_device_tests.rs`

**Interfaces:**
- Consumes: `mhs_storage::ThemeRegistry`, `mhs_win32`
- Produces: `D2dDeviceManager` (`ID2D1Factory1` + `ID3D11Device` + `IDXGISwapChain1` + automatic `D3D_DRIVER_TYPE_WARP` recovery on `DXGI_ERROR_DEVICE_REMOVED`), `ChromeWindow` (DWM attrs 19/20/33/34/35/36, `WM_NCCALCSIZE`, 6 px `WM_NCHITTEST`, 4-slot caption bar incl. Background Minimize `Ctrl+Shift+B`, live `WM_DPICHANGED` reflow), `ThemePaletteRuntime` (zero hardcoded theme RGBs; propagates all 10 presets + custom TOML + 90–200% scale uniformly).

- [ ] **Step 1: Write failing tests for simulated `DXGI_ERROR_DEVICE_REMOVED` -> WARP recovery, WCAG TOML contrast enforcement, and Bengali/Arabic RTL DirectWrite text layout**
- [ ] **Step 2: Run test to verify failure** — `cargo test -p mhs-ui ui_device` -> FAIL.
- [ ] **Step 3: Implement D2D/DirectWrite device owner and reusable `ChromeWindow`**
- [ ] **Step 4: Verify pass** — `cargo test -p mhs-ui` -> PASS.
- [ ] **Step 5: Commit** — `feat(mhs-ui): add Direct2D 1.1/DirectWrite/WARP renderer and DWM borderless chrome`.

#### Task 6.2: 9-Primitive `taffy` Widget Kit, 100k-Row `VirtualGrid` & 60fps `SegmentMapBar` / `SpeedSparkline`
**Files:**
- Create: `crates/mhs-ui/src/widgets/{mod.rs, layout.rs, virtual_grid.rs, ribbon.rs, sidebar.rs, segment_map.rs, sparkline.rs, tabs.rs, text_input.rs, uia.rs}`
- Bench: `crates/mhs-ui/benches/virtual_grid_bench.rs`

**Interfaces:**
- Produces: Retained `VirtualGrid` (8 columns matching v1.2.4, O(visible) rendering, column sort/resize, multi-select, inline progress bars, OLE `DoDragDrop` `CF_HDROP` drag-out + `IDropTarget` drag-in, `IRawElementProviderSimple` UIA), `RibbonBar` (11 vector buttons + split queue dropdowns), `TransfersSidebar` (11 pills + `LocalStorageCard`), `SegmentMapBar` (1–128 HTTP segments + 512-bucket Torrent bitmap), `SpeedSparkline` (new 60fps live ring-buffer speed graph!), `TabStrip` (zero multiline click-bounce bug).

- [ ] **Step 1: Write `virtual_grid_100k` Criterion benchmark asserting `< 1.0 ms/frame` layout + draw-list generation over 100,000 rows**
- [ ] **Step 2: Implement all 9 widget primitives with cached D2D brushes/geometries (zero per-frame heap/GDI leaks)**
- [ ] **Step 3: Run tests + benchmark** — `cargo bench -p mhs-ui -- virtual_grid_100k` -> `< 1.0 ms/frame`.
- [ ] **Step 4: Commit** — `feat(mhs-ui): add taffy widget kit, 100k-row VirtualGrid and 60fps segment/sparkline visuals`.

#### Task 6.3: Main Window, Tray Icon, Floating Drop Target & All Dialog Families
**Files:**
- Create: `crates/mhs-ui/src/windows/{main_window.rs, tray.rs, drop_target.rs, add_download.rs, progress_dialog.rs, properties_about.rs, options_dialog.rs, scheduler_dialog.rs, batch_grabber.rs, torrent_media.rs, rss_pairing_utils.rs, updater_dialog.rs}`
- Modify: `bins/mhs-desktop/src/main.rs` (enable `gui` feature + `--bench-first-paint` QPC probe)

**Interfaces:**
- Consumes: `mhs_app::{AppKernel, UiSnapshot, EngineCommand}`
- Produces: Complete functional parity with all 20 C# forms + 7 Options sub-modals (11 Options tabs with full Cancel deep-copy rollback, 3+3 Progress tabs with `MBps <-> Mbps` switcher + live sparkline, `AddClipboardFormatListener`, `RegisterHotKey`, 600 ms coalesced completion popup + snooze, 88×88 floating drop target, 3-tab Torrent Inspector, 3-tab Media/Gallery/Helpers dialog, QR LAN Pairing, Auto-Update dialog).

- [ ] **Step 1: Build Main Window (`main_window.rs`, `tray.rs`, `drop_target.rs`) wired to 60 Hz `UiSnapshot` + zero idle timers when paused/minimized**
- [ ] **Step 2: Build Core Dialogs (`add_download`, `progress_dialog`, `properties_about`, `updater_dialog`)**
- [ ] **Step 3: Build 11-Tab `options_dialog` + 7 Sub-Modals + Tool Dialogs (`scheduler`, `batch_grabber`, `torrent_media`, `rss_pairing_utils`)**
- [ ] **Step 4: Verify Performance Budgets #1, #2, #5 + 24h GDI/USER handle soak (`GetGuiResources`)**
  Run: `mdm.exe --bench-first-paint` -> `< 30 ms`; idle working set -> `8–16 MB`; handle count delta = `0`.
- [ ] **Step 5: Commit** — `feat(mhs-ui): complete native Win32/Direct2D main window and all 20 dialog families`.

---

### Phase 7: Native Rust Setup Wizard, Payload-Free Uninstaller, PE/AV Hygiene & Cutover (`mhs-setup`, `mhs-uninstall`, CI)

#### Task 7.1: Dedicated Payload-Free `Uninstall.exe` (`bins/mhs-uninstall`)
**Files:**
- Create: `bins/mhs-uninstall/src/main.rs`, `bins/mhs-uninstall/build.rs`, `bins/mhs-uninstall/uninstall.manifest`

**Interfaces:**
- Consumes: `mhs_win32` (`minimal-installer` feature ONLY — zero Tokio/TLS/Direct2D/serde!)
- Produces: `Uninstall.exe` (`250–450 KB`), `asInvoker` + `runas` worker, graceful `:45779/shihab/exit` via `GetExtendedTcpTable` + `QueryFullProcessImageNameW`, removes all 20 Native Messaging registry keys (HKLM 64+32-bit & HKCU), removes `magnet:`/`.torrent` associations, Uninstall entry, startup key, Desktop/Start Menu shortcuts, flushes shell cache via `SHChangeNotify`, self-removes via `MoveFileExW(path, NULL, MOVEFILE_DELAY_UNTIL_REBOOT)` (zero `cmd.exe`/`bat` scripts).

- [ ] **Step 1: Write Golden Suite E uninstall & `SEC-11` static PE checks**
- [ ] **Step 2: Implement `bins/mhs-uninstall` using `profile.release-small`**
- [ ] **Step 3: Verify size `< 450 KB` and zero forbidden imports/strings**
- [ ] **Step 4: Commit** — `feat(mhs-uninstall): add payload-free native Rust Uninstall.exe`.

#### Task 7.2: Native Rust Graphical & Silent `Setup.exe` (`bins/mhs-setup`) + `.rsrc` Packaging Tool
**Files:**
- Create: `bins/mhs-setup/src/{main.rs, wizard_ui.rs, install_ops.rs}`, `bins/mhs-setup/build.rs`, `bins/mhs-setup/setup.manifest`
- Modify: `build.ps1`, `.github/workflows/build.yml`
- Create: `scripts/audit_pe_hygiene.ps1`

**Interfaces:**
- Produces: `MHS-Download-Manager-Setup-2.0.0-x64.exe` supporting ALL v1.2.4 flags (`--shihab-silent`, `/S`, `--shihab-no-registry`, `--shihab-install-dir`, `--shihab-auto-install`, `--shihab-update-mode`, `--shihab-wait-pid`, `--shihab-relaunch`, `--shihab-updated-from`, `--shihab-elevated-worker`, `--mehedi-no-*`). Reads ZIP from `.rsrc` `RT_RCDATA` `"MHS_INSTALL_PAYLOAD"` (LCID 1033), preserves existing `allowed_origins`, migrates legacy AppData installs, stamps PE CheckSum via `imagehlp!CheckSumMappedFile` post-embedding, signs `mdm.exe` + `Uninstall.exe` before zipping and `Setup.exe` after embedding, generates GitHub SLSA provenance.

- [ ] **Step 1: Write Golden Suite E.1–E.2 simulated `v1.2.4` -> `v2.0.0` in-place Setup & Portable upgrade tests (Trap 10)**
- [ ] **Step 2: Implement `bins/mhs-setup` + update `build.ps1` & `.github/workflows/build.yml` + `scripts/audit_pe_hygiene.ps1` (`SEC-11`)**
- [ ] **Step 3: Run full CI parity pipeline locally**
  Run:
  ```powershell
  powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
  powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\audit_pe_hygiene.ps1
  cargo test --workspace --release
  ```
  Expected: All 3 EXEs built, `SEC-01`..`SEC-11` pass, Golden Suites A–E pass, silent install -> `mdm.exe --cli status` -> silent uninstall passes.
- [ ] **Step 4: Live Windows 10 & Windows 11 VM Cutover Verification**
  Install real C# `v1.2.4` -> populate config, DPAPI/AES vault secrets, paused `.mhs.part` download, paired LAN remote, and Chrome/Firefox MV3 extensions -> run Rust `v2.0.0` Setup in-place upgrade -> verify 100% seamless continuation & all 10 Section 2 performance budgets green!
- [ ] **Step 5: Commit** — `feat(release): complete Rust v2.0.0 Setup/Uninstaller, PE hygiene CI and cutover`.

---

## 7. Complete C# -> Rust 1:1 File Mapping Appendix

Every single one of the 76 C# source files in `v1.2.4` is explicitly accounted for:

| C# `v1.2.4` Files | Target Rust Crate & Module(s) |
| :--- | :--- |
| `src/MehediProgramEntry.cs` | `bins/mhs-desktop/src/main.rs`, `crates/mhs-app/src/kernel.rs` |
| `src/Core/ShihabJsonCodec.cs` | Replaced by `serde` + `serde_json` (`crates/mhs-storage/src/serde_compat.rs`) |
| `src/Models/{MehediAppConfiguration,ShihabConfigurationModels,ShihabDownloadModels}.cs` | `crates/mhs-core/src/models.rs` |
| `src/Storage/{ShihabStateStore,ShihabFormatHelpers}.cs` | `crates/mhs-storage/src/{state_store.rs,ef2.rs}`, `crates/mhs-core/src/format.rs` |
| `src/Security/ShihabSecretsVault.cs` | `crates/mhs-storage/src/vault.rs`, `crates/mhs-win32/src/{dpapi.rs,acl.rs}` |
| `src/Shared/ShihabProcessAndPathSafety.cs` | `crates/mhs-core/src/{path_safety.rs,ssrf.rs}`, `crates/mhs-win32/src/{process.rs,shell_link.rs}` |
| `src/Process/ShihabWindowsJobRunner.cs` | `crates/mhs-win32/src/job_object.rs` |
| `src/Engine/{MehediDynamicSegmentEngine,MehediHttpSegmentTransfer,ShihabEngineModels,ShihabRateController}.cs` | `crates/mhs-engine/src/{segment_table.rs,disk_pool.rs,http_transfer.rs}`, `crates/mhs-core/src/rate_limit.rs` |
| `src/Engine/{ShihabHttpTransport}.cs`, `src/Network/ShihabLocalNetworkRelay.cs`, `src/Subsystems/{ShihabDnsAndNetworkManager,ShihabGeoIpLookup}.cs` | `crates/mhs-net/src/{dns.rs,nic_watcher.rs,client.rs,pac.rs,subprocess_proxy.rs,geoip.rs}` |
| `src/Engine/{MehediHlsDownloader,MehediFtpTransfer,MehediQueueScheduler,MehediDownloadPostProcessor}.cs` | `crates/mhs-engine/src/{hls.rs,ftp.rs,scheduler.rs,post_processor.rs}` |
| `src/Engine/MehediYouTubeInnerTubeResolver.cs` | `crates/mhs-media/src/innertube.rs` |
| `src/Muxer/{MehediMediaMuxer,IsoBmffMuxer,EbmlWebmMkvMuxer,MuxerModelsAndBinaryIo}.cs` | `crates/mhs-muxer/src/{detect.rs,isobmff.rs,ebml.rs}` |
| `src/Bridge/{BridgeContractsAndCli,BridgeHttpServer,BrowserRelayHub,NativeMessagingHost}.cs` | `crates/mhs-app/src/cli_args.rs`, `crates/mhs-engine/src/relay_hub.rs`, `crates/mhs-servers/src/{bridge_http.rs,native_host.rs}` |
| `src/Subsystems/{ShihabBencodeParser,ShihabTorrentManager,ShihabTorrentDhtAndSeeding}.cs` | `crates/mhs-torrent/src/{session.rs,legacy_btstate.rs,blocklist.rs,webseed.rs,creator.rs,telemetry.rs}` |
| `src/Subsystems/{ShihabClickNLoadServer,ShihabRemoteControlServer,ShihabMcpAndCliHost}.cs`, `src/Qr/ShihabQrCodeEncoder.cs` | `crates/mhs-servers/src/{cnl2.rs,remote_ui.rs,mcp_stdio.rs,cli_exec.rs}` |
| `src/Subsystems/{ShihabDebridManager,ShihabMediaHelpersManager,ShihabRssFeedManager}.cs`, `src/Updater/{ShihabAutoUpdater,ShihabUpdateModels}.cs` | `crates/mhs-media/src/{debrid.rs,gdrive.rs,helpers.rs,rss.rs,updater.rs}` |
| `src/Subsystems/{ShihabSafeArchiveExtractor,ShihabChecksumVerifier,ShihabCrashMonitor,ShihabOsAndDiskSafety,ShihabThemeManager}.cs` | `crates/mhs-muxer/src/archive.rs`, `crates/mhs-core/src/checksum.rs`, `crates/mhs-win32/src/{watchdog.rs,power.rs,fs_sparse.rs}`, `crates/mhs-storage/src/themes.rs` |
| `src/UI/**/*` (19 active files; `MehediModernTreeView.cs` confirmed dead code — drop!) + `src/Updater/ShihabAutoUpdateDialog.cs` | `crates/mhs-ui/src/{d2d_device.rs,chrome_window.rs,theme_runtime.rs,widgets/*,windows/*}` |
| `src/installer/{ShihabSetupWizard.cs,setup.manifest}` | `bins/mhs-setup/`, `bins/mhs-uninstall/` |
| `extension/*` (14,299 LOC MV3 JS/HTML/CSS) | **Kept unchanged & 100% wire-compatible** |
