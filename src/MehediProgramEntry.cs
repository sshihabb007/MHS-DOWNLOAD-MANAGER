using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using System.Resources;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using ShihabMehediShared;

[assembly: AssemblyTitle("MHS Download Manager 1.3.0 (Mehedi Hasan Shihab)")]
[assembly: AssemblyDescription("MHS Download Manager 1.3.0 (Mehedi Hasan Shihab) — Multi-Segment Download Accelerator, BitTorrent P2P & Browser Video Suite")]
[assembly: AssemblyCompany("Mehedi Hasan Shihab (sshihabb007)")]
[assembly: AssemblyProduct("MHS Download Manager 1.3.0 (Mehedi Hasan Shihab)")]
[assembly: AssemblyCopyright("Copyright © Mehedi Hasan Shihab — https://sshihabb007.github.io/")]
[assembly: AssemblyVersion("1.3.0.0")]
[assembly: AssemblyFileVersion("1.3.0.0")]
[assembly: AssemblyInformationalVersion("1.3.0")]
[assembly: NeutralResourcesLanguage("en-US")]

namespace ShihabMehediIDM
{
    public static class MehediProgramEntry
    {
        [DllImport("user32.dll")]
        private static extern bool SetProcessDPIAware();

        [DllImport("user32.dll")]
        private static extern bool SetProcessDpiAwarenessContext(IntPtr dpiContext);

        private static readonly IntPtr DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = new IntPtr(-4);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool AttachConsole(uint dwProcessId);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern IntPtr GetStdHandle(int nStdHandle);
        private const uint ATTACH_PARENT_PROCESS = 0xFFFFFFFFu;
        private const int STD_OUTPUT_HANDLE = -11;

        private static void EnsureConsoleIfNotRedirected()
        {
            try
            {
                IntPtr stdOut = GetStdHandle(STD_OUTPUT_HANDLE);
                if (stdOut == IntPtr.Zero || stdOut == new IntPtr(-1))
                {
                    AttachConsole(ATTACH_PARENT_PROCESS);
                }
            }
            catch { }
        }

        private static Mutex TryCreateInstanceMutex(string mutexName, out bool createdNew)
        {
            createdNew = false;
            try
            {
                return new Mutex(true, mutexName, out createdNew);
            }
            catch (UnauthorizedAccessException)
            {
                // Owned by an instance in another integrity level — treat as already running
                createdNew = false;
                return null;
            }
        }

        [STAThread]
        public static int Main(string[] shihabRawArgs)
        {
            ShihabCliParsedArguments mehediCli = ShihabCliParsedArguments.ParseMehediArgs(shihabRawArgs);

            // 1. Out-of-process crash watchdog mode (runs prior to Mutex or WinForms initialization)
            if (mehediCli.ShihabRunCrashWatchdog)
            {
                return ShihabCrashMonitor.RunOutOfProcessWatchdog(
                    mehediCli.ShihabCrashWatchdogPid,
                    mehediCli.ShihabCrashWatchdogDir);
            }

            ShihabStateStore shihabStore = new ShihabStateStore(mehediCli.MehediCustomConfigDir);
            MehediAppConfiguration mehediConfig = shihabStore.LoadShihabConfig();

            // 2. Stdio Native Messaging Host (Chrome/Edge/Firefox) — never touch parent console
            if (mehediCli.ShihabRunAsNativeHost)
            {
                return MehediBrowserBridgeServer.RunShihabNativeMessagingStdioLoop(
                    mehediConfig.MehediLocalBridgePort,
                    mehediCli.MehediCustomConfigDir);
            }

            // 3. Stdio Model Context Protocol (MCP) JSON-RPC Server — never call AttachConsole so stdio pipes stay clean
            if (mehediCli.ShihabRunAsMcpServer)
            {
                return ShihabMcpAndCliHost.RunMcpStdioServer(shihabStore);
            }

            // 4. Forget Sign-Ins Vault Purge
            if (mehediCli.ShihabForgetSignIns)
            {
                EnsureConsoleIfNotRedirected();
                int purged = ShihabSecretsVault.ForgetAllSignIns(shihabStore);
                try { Console.WriteLine("Purged " + purged + " saved credentials and API tokens from vault."); } catch { }
                return 0;
            }

            // 5. Headless CLI subcommands
            if (mehediCli.ShihabRunAsHeadlessCli)
            {
                EnsureConsoleIfNotRedirected();
                return ShihabMcpAndCliHost.RunCliCommand(shihabStore, mehediCli.ShihabRawArgs);
            }

            // 6. Enable Per-Monitor V2 DPI Awareness on Windows 10/11 (with fallback to System DPI Aware)
            try
            {
                if (!SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2))
                {
                    SetProcessDPIAware();
                }
            }
            catch
            {
                try { SetProcessDPIAware(); } catch { }
            }

            ShihabThemePalette.EnableShihabProcessDarkScrollbars();
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);

            // Tidy up any old .old portable executable or stale update staging files
            ShihabAutoUpdater.TidyOldUpdateArtifacts(
                ShihabProcessAndPathSafety.CurrentExePath,
                shihabStore.MehediBaseDirectory);

            bool shihabCreatedNewMutex = false;
            string mehediMutexName = "Local\\ShihabMehediIDM_Instance_" + mehediConfig.MehediLocalBridgePort;
            Mutex shihabSingleMutex = TryCreateInstanceMutex(mehediMutexName, out shihabCreatedNewMutex);
            try
            {
                // When relaunching immediately after an Auto-Update, wait up to 20s for the previous process to release Mutex
                if (!shihabCreatedNewMutex && !string.IsNullOrWhiteSpace(mehediCli.ShihabUpdatedFromVersion))
                {
                    for (int retry = 0; retry < 40 && !shihabCreatedNewMutex; retry++)
                    {
                        if (shihabSingleMutex != null)
                        {
                            try { shihabSingleMutex.Dispose(); } catch { }
                            shihabSingleMutex = null;
                        }
                        Thread.Sleep(500);
                        shihabSingleMutex = TryCreateInstanceMutex(mehediMutexName, out shihabCreatedNewMutex);
                    }
                }

                if (!shihabCreatedNewMutex)
                {
                    if (mehediCli.ShihabHasActionableCommand)
                    {
                        MehediBrowserBridgeServer.ForwardCliToRunningShihabInstance(mehediCli, mehediConfig.MehediLocalBridgePort);
                    }
                    else
                    {
                        try { MehediBrowserBridgeServer.PostLocalShihabJson(mehediConfig.MehediLocalBridgePort, "/shihab/show", "{}", mehediCli.MehediCustomConfigDir); } catch { }
                    }
                    return 0;
                }

                ShihabCrashMonitor.InitializeInMainProcess(shihabStore.MehediBaseDirectory, mehediConfig.ShihabCrashMonitorEnabled);
                ShihabDnsAndNetworkManager.EnsureNetworkWatcherStarted();

                // Ensure bridge authentication token file exists before starting bridge and stays synchronized in memory
                mehediConfig.ShihabLocalBridgeToken = shihabStore.LoadOrCreateBridgeToken();

                List<ShihabDownloadItem> mehediExistingItems = shihabStore.LoadMehediDownloads();
                MehediDynamicSegmentEngine shihabEngine = new MehediDynamicSegmentEngine(shihabStore, mehediConfig, mehediExistingItems);

                // 7. Headless Daemon Mode (--headless): runs engine, local bridge, remote Web UI, scheduler & RSS poller without GUI window
                if (mehediCli.ShihabRunHeadlessDaemon)
                {
                    using (MehediBrowserBridgeServer mehediBridge = new MehediBrowserBridgeServer(shihabStore, mehediConfig, shihabEngine))
                    {
                        ApplicationContext headlessCtx = new ApplicationContext();
                        mehediBridge.OnShihabGracefulExitRequested += delegate { headlessCtx.ExitThread(); };
                        shihabEngine.OnQueueFinishedWithActions += delegate(MehediQueueConfig finishedQueue)
                        {
                            if (finishedQueue == null) return;
                            try
                            {
                                string powerAct = (finishedQueue.ShihabSystemPowerActionWhenDone ?? "None").Trim();
                                if (!string.Equals(powerAct, "None", StringComparison.OrdinalIgnoreCase) && !string.IsNullOrEmpty(powerAct))
                                {
                                    ShihabOsAndDiskSafety.ExecuteSystemPowerAction(powerAct);
                                }
                            }
                            catch { }
                            if (finishedQueue.MehediExitAppWhenQueueFinishes)
                            {
                                try { headlessCtx.ExitThread(); } catch { }
                            }
                        };
                        Action headlessNetRestored = delegate
                        {
                            if (mehediConfig.ShihabAutoResumeOnNetworkRestore)
                            {
                                shihabEngine.ResumeDownloadsAfterNetworkRestore();
                            }
                        };
                        ShihabDnsAndNetworkManager.OnNetworkRestored += headlessNetRestored;
                        mehediBridge.StartShihabBridge();
                        shihabEngine.StartStartupQueues();

                        using (ShihabRemoteControlServer remoteServer = new ShihabRemoteControlServer(
                            shihabStore,
                            mehediConfig,
                            shihabEngine))
                        using (ShihabClickNLoadServer cnlServer = new ShihabClickNLoadServer(
                            mehediConfig,
                            shihabEngine))
                        using (System.Windows.Forms.Timer tickTimer = new System.Windows.Forms.Timer())
                        {
                            if (mehediConfig.ShihabRemoteWebEnabled) remoteServer.Start();
                            if (mehediConfig.ShihabEnableClickNLoad) cnlServer.Start();

                            tickTimer.Interval = 5000;
                            int rssTickCounter = 0;
                            int rssPollingFlag = 0;
                            int updTickCounter = 4319;
                            int updPollingFlag = 0;
                            tickTimer.Tick += delegate
                            {
                                shihabEngine.TickMehediQueuesAndScheduler();
                                updTickCounter++;
                                if (mehediConfig.ShihabAutoCheckUpdates &&
                                    updTickCounter >= 4320 &&
                                    Interlocked.CompareExchange(ref updPollingFlag, 1, 0) == 0)
                                {
                                    updTickCounter = 0;
                                    Task.Run(delegate
                                    {
                                        try
                                        {
                                            ShihabUpdateCheckResult res = ShihabAutoUpdater.CheckForUpdates(mehediConfig, false);
                                            if (res != null && res.Ok)
                                            {
                                                shihabStore.SaveMehediConfig(mehediConfig);
                                                string remoteVer = !string.IsNullOrWhiteSpace(res.LatestVersion) ? res.LatestVersion : res.CurrentVersion;
                                                if (res.UpdateAvailable || ShihabAutoUpdater.CompareVersions(remoteVer, res.CurrentVersion) <= 0)
                                                {
                                                    ShihabVersionHistoryFile history = ShihabAutoUpdater.LoadVersionHistory(shihabStore.MehediBaseDirectory);
                                                    bool prevRolledBack = history.RolledBackMode;
                                                    string prevBaseline = history.RollbackBaselineVersion ?? "";
                                                    string prevRbNotified = history.RollbackNotifiedVersion ?? "";
                                                    string prevLastUtc = history.LastUpdateNotificationUtc ?? "";
                                                    string prevLastVer = history.LastNotifiedVersion ?? "";

                                                    ShihabUpdateNotificationDecision decision = ShihabAutoUpdater.EvaluateAutoUpdateNotification(
                                                        history,
                                                        res.CurrentVersion,
                                                        remoteVer,
                                                        DateTime.UtcNow,
                                                        false);

                                                    bool historyChanged =
                                                        history.RolledBackMode != prevRolledBack ||
                                                        !string.Equals(history.RollbackBaselineVersion ?? "", prevBaseline, StringComparison.Ordinal) ||
                                                        !string.Equals(history.RollbackNotifiedVersion ?? "", prevRbNotified, StringComparison.Ordinal) ||
                                                        !string.Equals(history.LastUpdateNotificationUtc ?? "", prevLastUtc, StringComparison.Ordinal) ||
                                                        !string.Equals(history.LastNotifiedVersion ?? "", prevLastVer, StringComparison.Ordinal);

                                                    if (historyChanged)
                                                    {
                                                        ShihabAutoUpdater.SaveVersionHistory(shihabStore.MehediBaseDirectory, history);
                                                    }
                                                    if (res.UpdateAvailable && decision != ShihabUpdateNotificationDecision.Notify)
                                                    {
                                                        ShihabAutoUpdater.SuppressLastCachedUpdateNotification();
                                                    }
                                                }
                                            }
                                        }
                                        catch { }
                                        finally
                                        {
                                            Interlocked.Exchange(ref updPollingFlag, 0);
                                        }
                                    });
                                }
                                rssTickCounter++;
                                if (rssTickCounter >= 12 && Interlocked.CompareExchange(ref rssPollingFlag, 1, 0) == 0)
                                {
                                    rssTickCounter = 0;
                                    Task.Run(delegate
                                    {
                                        try
                                        {
                                            bool dirty = ShihabRssFeedManager.PollDueFeedsInBackground(
                                                mehediConfig,
                                                delegate(ShihabRssFeedConfig sub, ShihabRssEntryItem entry)
                                                {
                                                    string fName = ShihabFormatHelpers.SanitizeShihabFileName(
                                                        string.IsNullOrWhiteSpace(entry.Title) ? ShihabFormatHelpers.ExtractMehediFileNameFromUrl(entry.DownloadUrl) : entry.Title);
                                                    ShihabCategoryRule cat = mehediConfig.ResolveMehediCategoryForFile(fName);
                                                    string saveDir = !string.IsNullOrWhiteSpace(sub.ShihabSaveDirectory) ? sub.ShihabSaveDirectory : cat.ShihabDefaultFolder;
                                                    if (string.IsNullOrWhiteSpace(saveDir))
                                                    {
                                                        saveDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads");
                                                    }
                                                    ShihabDownloadItem rssIt = new ShihabDownloadItem
                                                    {
                                                        MehediUrl = entry.DownloadUrl,
                                                        ShihabFileName = fName,
                                                        MehediSaveDirectory = saveDir,
                                                        ShihabCategoryName = !string.IsNullOrWhiteSpace(sub.MehediCategoryName) ? sub.MehediCategoryName : cat.ShihabName
                                                    };
                                                    if (entry.DownloadUrl.StartsWith("magnet:?", StringComparison.OrdinalIgnoreCase) ||
                                                        entry.DownloadUrl.EndsWith(".torrent", StringComparison.OrdinalIgnoreCase))
                                                    {
                                                        rssIt.ShihabIsTorrent = true;
                                                        rssIt.ShihabTorrentMagnetOrPath = entry.DownloadUrl;
                                                    }
                                                    shihabEngine.AddShihabDownloadItem(rssIt, true);
                                                });
                                            if (dirty) shihabStore.SaveMehediConfig(mehediConfig);
                                        }
                                        finally
                                        {
                                            Interlocked.Exchange(ref rssPollingFlag, 0);
                                        }
                                    });
                                }
                            };
                            tickTimer.Start();

                            Application.Run(headlessCtx);

                            tickTimer.Stop();
                            ShihabDnsAndNetworkManager.OnNetworkRestored -= headlessNetRestored;
                            shihabEngine.PersistShihabState();
                        }
                    }
                    return 0;
                }

                // 8. Standard Desktop GUI Mode
                using (MehediBrowserBridgeServer mehediBridge = new MehediBrowserBridgeServer(shihabStore, mehediConfig, shihabEngine))
                using (ShihabMainIdmWindow shihabWindow = new ShihabMainIdmWindow(
                    shihabStore,
                    mehediConfig,
                    shihabEngine,
                    mehediBridge,
                    mehediCli))
                {
                    Application.Run(shihabWindow);
                }
            }
            finally
            {
                if (shihabSingleMutex != null)
                {
                    try { if (shihabCreatedNewMutex) shihabSingleMutex.ReleaseMutex(); } catch { }
                    try { shihabSingleMutex.Dispose(); } catch { }
                }
            }
            return 0;
        }
    }
}
