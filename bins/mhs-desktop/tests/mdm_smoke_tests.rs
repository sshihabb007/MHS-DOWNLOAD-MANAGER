use std::io::Write as _;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempConfigDir {
    path: PathBuf,
}

impl TempConfigDir {
    fn new(tag: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mhs_desktop_smoke_{tag}_{}_{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp config dir");
        Self { path: dir }
    }
}

impl Drop for TempConfigDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn free_loopback_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("ephemeral addr").port()
}

#[test]
fn mdm_cli_mcp_forget_and_headless_smoke() {
    let mdm_exe = env!("CARGO_BIN_EXE_mdm");
    let cfg_dir = TempConfigDir::new("smoke");

    let bridge_port = free_loopback_port();
    let remote_port = free_loopback_port();
    let cnl2_port = free_loopback_port();
    std::fs::write(
        cfg_dir.path.join("shihab_config.json"),
        format!(
            "{{\"MehediLocalBridgePort\":{bridge_port},\"ShihabRemoteWebEnabled\":true,\"ShihabRemoteWebPort\":{remote_port},\"ShihabEnableClickNLoad\":true,\"ShihabClickNLoadPort\":{cnl2_port},\"ShihabAutomationApiEnabled\":false}}"
        ),
    )
    .expect("seed shihab_config.json");

    // 1. `--cli status --json`
    let cli_out = Command::new(mdm_exe)
        .args([
            "--shihab-config-dir",
            cfg_dir.path.to_str().unwrap(),
            "--cli",
            "status",
            "--json",
        ])
        .output()
        .expect("spawn mdm --cli status --json");
    assert!(
        cli_out.status.success(),
        "mdm --cli status --json failed: {}",
        String::from_utf8_lossy(&cli_out.stderr)
    );
    let cli_stdout = String::from_utf8(cli_out.stdout).expect("utf8 cli stdout");
    assert!(cli_stdout.trim().starts_with('['));

    // 2. `--mcp` (initialize + tools/list returning 16 tools)
    let mut mcp_child = Command::new(mdm_exe)
        .args([
            "--shihab-config-dir",
            cfg_dir.path.to_str().unwrap(),
            "--mcp",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mdm --mcp");
    {
        let stdin = mcp_child.stdin.as_mut().expect("mcp stdin");
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/list"}}"#).unwrap();
    }
    let mcp_out = mcp_child.wait_with_output().expect("wait mdm --mcp");
    assert!(mcp_out.status.success());
    let mcp_stdout = String::from_utf8(mcp_out.stdout).expect("utf8 mcp stdout");
    let lines: Vec<&str> = mcp_stdout.lines().collect();
    assert_eq!(lines.len(), 2, "expected 2 JSON-RPC response lines");
    assert!(lines[0].contains("\"protocolVersion\":\"2024-11-05\""));
    assert!(lines[0].contains("\"name\":\"mhs-download-manager-mcp\""));
    assert!(lines[1].contains("\"list_downloads\""));
    assert!(lines[1].contains("\"check_updates\""));

    // 3. `--forget-sign-ins`
    let forget_out = Command::new(mdm_exe)
        .args([
            "--shihab-config-dir",
            cfg_dir.path.to_str().unwrap(),
            "--forget-sign-ins",
        ])
        .output()
        .expect("spawn mdm --forget-sign-ins");
    assert!(
        forget_out.status.success(),
        "mdm --forget-sign-ins failed: {}",
        String::from_utf8_lossy(&forget_out.stderr)
    );
    assert!(String::from_utf8_lossy(&forget_out.stdout).contains("Purged saved credentials"));

    // 4. `--headless --shihab-auto-close-ms 250` starts Bridge + Remote UI + CNL2 and shuts down cleanly
    let headless_out = Command::new(mdm_exe)
        .args([
            "--shihab-config-dir",
            cfg_dir.path.to_str().unwrap(),
            "--headless",
            "--shihab-auto-close-ms",
            "250",
        ])
        .output()
        .expect("spawn mdm --headless");
    assert!(
        headless_out.status.success(),
        "mdm --headless failed: {}",
        String::from_utf8_lossy(&headless_out.stderr)
    );

    // 5. `--bench-first-paint` creates real MainWindow + D2D frame, prints QPC & working set metrics, exits 0
    let bench_out = Command::new(mdm_exe)
        .args([
            "--shihab-config-dir",
            cfg_dir.path.to_str().unwrap(),
            "--bench-first-paint",
        ])
        .output()
        .expect("spawn mdm --bench-first-paint");
    assert!(
        bench_out.status.success(),
        "mdm --bench-first-paint failed: {}",
        String::from_utf8_lossy(&bench_out.stderr)
    );
    let bench_stdout = String::from_utf8(bench_out.stdout).expect("utf8 bench stdout");
    let first_paint_ms: f64 = bench_stdout
        .lines()
        .find_map(|l| l.strip_prefix("FIRST_PAINT_MS="))
        .expect("FIRST_PAINT_MS line")
        .trim()
        .parse()
        .expect("FIRST_PAINT_MS float");
    let working_set_mib: f64 = bench_stdout
        .lines()
        .find_map(|l| l.strip_prefix("WORKING_SET_MIB="))
        .expect("WORKING_SET_MIB line")
        .trim()
        .parse()
        .expect("WORKING_SET_MIB float");
    assert!(first_paint_ms >= 0.0 && first_paint_ms.is_finite());
    assert!(working_set_mib > 0.1 && working_set_mib.is_finite());

    // 6. Full GUI mode (`--shihab-minimized --shihab-auto-close-ms 250`) runs STA message loop + servers cleanly
    let gui_out = Command::new(mdm_exe)
        .args([
            "--shihab-config-dir",
            cfg_dir.path.to_str().unwrap(),
            "--shihab-minimized",
            "--shihab-auto-close-ms",
            "250",
        ])
        .output()
        .expect("spawn mdm full GUI");
    assert!(
        gui_out.status.success(),
        "mdm full GUI failed: {}",
        String::from_utf8_lossy(&gui_out.stderr)
    );
}
