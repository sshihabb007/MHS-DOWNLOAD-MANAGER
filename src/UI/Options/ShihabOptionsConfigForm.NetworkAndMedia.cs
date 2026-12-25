using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using ShihabMehediShared;

namespace ShihabMehediIDM
{
    public partial class ShihabOptionsConfigForm : Form
    {
        // Tab 5: Connection
        private ComboBox _mehediConnTypeCombo;
        private NumericUpDown _mehediMaxConnNum;
        private CheckBox _shihabUnlock128Chk;
        private CheckBox _shihabShedSlowChk;
        private CheckBox _shihabOverlapChk;
        private CheckBox _shihabSparseChk;
        private NumericUpDown _shihabRetrySecNum;
        private NumericUpDown _shihabMaxRetNum;
        private CheckBox _shihabGlobalLimChk;
        private NumericUpDown _shihabGlobSpdNum;
        private TextBox _shihabUaBox;
        private CheckBox _shihabQuotaChk;
        private NumericUpDown _shihabQuotaMbNum;
        private NumericUpDown _shihabQuotaHrsNum;

        // Tab 6: Proxy / Socks / DNS
        private CheckBox _shihabUseProxyChk;
        private TextBox _shihabPrxHostBox;
        private NumericUpDown _shihabPrxPortNum;
        private TextBox _shihabPrxUserBox;
        private TextBox _shihabPrxPassBox;
        private CheckBox _mehediUseSocksChk;
        private TextBox _mehediSocksHostBox;
        private NumericUpDown _mehediSocksPortNum;
        private TextBox _shihabPacUrlBox;
        private ComboBox _shihabDnsModeCombo;
        private ComboBox _shihabDohProvCombo;
        private TextBox _shihabCustomDohBox;
        private TextBox _shihabPlainDnsBox;
        private TextBox _shihabNextDnsBox;

        // Tab 7 & 10 refresh hook
        private Action _refreshShihabLoginsCallback;

        // Tab 8: Dial Up / VPN
        private TextBox _shihabDialConnBox;
        private CheckBox _mehediRedialChk;
        private CheckBox _shihabHangUpChk;
        private ComboBox _shihabBindAdapterCombo;
        private CheckBox _shihabNetwatchChk;

        // Tab 9: Sounds
        private CheckBox _mehediSndCompChk;
        private TextBox _shihabSndCompBox;
        private CheckBox _shihabSndErrChk;
        private TextBox _mehediSndErrBox;

        // Tab 11: Updates & P2P
        private CheckBox _shihabAutoUpdChk;
        private CheckBox _shihabPreRelChk;
        private Label _shihabCurVerLbl;
        private Label _shihabUpdFeedbackLbl;
        private Button _shihabCheckUpdNowBtn;
        private Button _shihabRefreshVersionsBtn;
        private Button _shihabCleanStagingBtn;
        private Button _shihabResetSkipBtn;
        private Label _shihabCatalogStatusLbl;
        private ShihabModernListView _shihabVersionsListView;
        private Label _shihabSelTitleLbl;
        private Label _shihabSelShaLbl;
        private Label _shihabSelNotesLbl;
        private Button _shihabOpenGhNotesBtn;
        private Button _shihabSwitchVersionBtn;
        private Button _shihabQuickRollbackBtn;
        private bool _shihabUpdatesTabDark;
        private bool _shihabCatalogAutoLoaded;
        private bool _shihabCatalogLoading;
        private int _shihabCatalogLoadGen;
        private CancellationTokenSource _shihabCatalogCts;
        private List<ShihabReleaseCatalogEntry> _shihabCatalogReleases;
        private string _shihabQuickRollbackTargetVer;
        private string _shihabPendingQuickRollbackVer;
        private CheckBox _shihabTorSeqDefChk;
        private CheckBox _shihabTorSeedDefChk;
        private TextBox _shihabBlkUrlBox;
        private CheckBox _shihabCrashMonChk;

        private void BuildConnectionTab(TabPage mehediConnTab, bool shihabDark)
        {
            AddShihabSectionBanner(mehediConnTab, "Connection type and Dynamic Segmentation (1..128)", shihabDark);

            Label shihabConnTypeLbl = new Label { Text = "Connection Type / Speed:", Location = new Point(18, 42), AutoSize = true };
            _mehediConnTypeCombo = new ComboBox
            {
                Location = new Point(185, 39),
                Width = 420,
                DropDownStyle = ComboBoxStyle.DropDownList,
                BackColor = _surfColor,
                ForeColor = ForeColor
            };
            _mehediConnTypeCombo.Items.Add("High speed: Direct connection (Ethernet/Cable) / Wi-Fi / Mobile 4G/5G");
            _mehediConnTypeCombo.Items.Add("Medium speed: DSL / Cable 2M / Mobile 3G");
            _mehediConnTypeCombo.Items.Add("Low speed / Metered connection");
            int shihabConnProfIdx = _mehediConnTypeCombo.FindStringExact(_shihabConfig.MehediConnectionProfile ?? "");
            _mehediConnTypeCombo.SelectedIndex = shihabConnProfIdx >= 0 ? shihabConnProfIdx : 0;

            Label shihabMaxConnLbl = new Label { Text = "Default max. conn. number (Dynamic Segmentation 1..128):", Location = new Point(18, 76), AutoSize = true };
            _mehediMaxConnNum = new NumericUpDown { Location = new Point(495, 73), Width = 95, Minimum = 1, Maximum = 128, Value = Math.Max(1, Math.Min(128, _shihabConfig.ShihabDefaultMaxConnections)) };

            _shihabUnlock128Chk = new CheckBox { Text = "Unlock >32 connections per file (up to 128)", Location = new Point(18, 104), AutoSize = true, Checked = _shihabConfig.ShihabAllowMoreThan32Connections };
            _shihabShedSlowChk = new CheckBox { Text = "Shed slow connections (< 1/4 peak)", Location = new Point(310, 104), AutoSize = true, Checked = _shihabConfig.ShihabShedSlowConnections };
            _shihabOverlapChk = new CheckBox { Text = "Verify 64-byte resume overlap", Location = new Point(18, 130), AutoSize = true, Checked = _shihabConfig.ShihabVerifyResumeOverlap };
            _shihabSparseChk = new CheckBox { Text = "Use NTFS Sparse files", Location = new Point(310, 130), AutoSize = true, Checked = _shihabConfig.ShihabEnableSparseFiles };

            Label mehediRetrySecLbl = new Label { Text = "Pause between auto-retry attempts (seconds):", Location = new Point(18, 160), AutoSize = true };
            _shihabRetrySecNum = new NumericUpDown { Location = new Point(335, 157), Width = 80, Minimum = 1, Maximum = 3600, Value = Math.Max(1, Math.Min(3600, _shihabConfig.ShihabAutoRetryIntervalSec > 0 ? _shihabConfig.ShihabAutoRetryIntervalSec : 10)) };
            Label mehediMaxRetLbl = new Label { Text = "Max retries:", Location = new Point(430, 160), AutoSize = true };
            _shihabMaxRetNum = new NumericUpDown { Location = new Point(510, 157), Width = 80, Minimum = 0, Maximum = 999, Value = Math.Max(0, Math.Min(999, _shihabConfig.MehediMaxRetryAttempts > 0 ? _shihabConfig.MehediMaxRetryAttempts : 99)) };

            _shihabGlobalLimChk = new CheckBox { Text = "Enable Global Speed Limiter across all active downloads", Location = new Point(18, 194), AutoSize = true, Checked = _shihabConfig.MehediGlobalSpeedLimiterEnabled };
            Label mehediGlobSpdLbl = new Label { Text = "Maximum global download transfer rate (KBytes/sec):", Location = new Point(18, 222), AutoSize = true };
            _shihabGlobSpdNum = new NumericUpDown { Location = new Point(365, 219), Width = 115, Minimum = 16, Maximum = 2000000, Value = Math.Max(16, _shihabConfig.ShihabGlobalSpeedLimitKb) };

            Label mehediUaLbl = new Label { Text = "User-Agent for manually added downloads:", Location = new Point(18, 254), AutoSize = true };
            _shihabUaBox = new TextBox { Location = new Point(18, 276), Width = 585, Text = _shihabConfig.ShihabDefaultUserAgent, BackColor = _surfColor, ForeColor = ForeColor };

            GroupBox shihabQuotaGrp = new GroupBox
            {
                Text = "Rolling Download Quota & Per-Host Connection Limits",
                Location = new Point(18, 310),
                Size = new Size(585, 86),
                ForeColor = ForeColor
            };
            _shihabQuotaChk = new CheckBox { Text = "Enable Rolling Quota (MB):", Location = new Point(14, 24), AutoSize = true, Checked = _shihabConfig.ShihabQuotaEnabled };
            _shihabQuotaMbNum = new NumericUpDown { Location = new Point(205, 21), Width = 95, Minimum = 10, Maximum = 10000000, Value = Math.Max(10, _shihabConfig.ShihabQuotaLimitMegabytes) };
            Label shihabQuotaWinLbl = new Label { Text = "Window (hours):", Location = new Point(312, 24), AutoSize = true };
            _shihabQuotaHrsNum = new NumericUpDown { Location = new Point(415, 21), Width = 65, Minimum = 1, Maximum = 720, Value = Math.Max(1, Math.Min(720, _shihabConfig.ShihabQuotaWindowHours)) };
            Label shihabQuotaUsedLbl = new Label
            {
                Text = "Used in window: " + ShihabFormatHelpers.FormatMehediBytes(_shihabConfig.GetCurrentQuotaWindowBytes()),
                Location = new Point(14, 54),
                AutoSize = true,
                ForeColor = _mutedColor
            };
            Button shihabHostLimBtn = ShihabThemePalette.CreateMehediStyledButton("Per-Host Limits...", _surfColor, ForeColor, 145);
            shihabHostLimBtn.Height = 25;
            shihabHostLimBtn.Location = new Point(425, 50);
            shihabHostLimBtn.Click += delegate { ShowShihabHostLimitsModal(shihabDark); };
            shihabQuotaGrp.Controls.AddRange(new Control[] { _shihabQuotaChk, _shihabQuotaMbNum, shihabQuotaWinLbl, _shihabQuotaHrsNum, shihabQuotaUsedLbl, shihabHostLimBtn });

            mehediConnTab.Controls.AddRange(new Control[]
            {
                shihabConnTypeLbl, _mehediConnTypeCombo, shihabMaxConnLbl, _mehediMaxConnNum,
                _shihabUnlock128Chk, _shihabShedSlowChk, _shihabOverlapChk, _shihabSparseChk,
                mehediRetrySecLbl, _shihabRetrySecNum, mehediMaxRetLbl, _shihabMaxRetNum,
                _shihabGlobalLimChk, mehediGlobSpdLbl, _shihabGlobSpdNum, mehediUaLbl, _shihabUaBox,
                shihabQuotaGrp
            });
        }

        private void BuildProxyTab(TabPage shihabProxyTab, bool shihabDark)
        {
            AddShihabSectionBanner(shihabProxyTab, "Proxy and SOCKS configuration", shihabDark);

            GroupBox mehediHttpPrxGrp = new GroupBox
            {
                Text = "HTTP / HTTPS / FTP Proxy",
                Location = new Point(16, 42),
                Size = new Size(592, 138),
                ForeColor = ForeColor
            };
            _shihabUseProxyChk = new CheckBox { Text = "Use HTTP / HTTPS Proxy server", Location = new Point(14, 24), AutoSize = true, Checked = _shihabConfig.MehediUseHttpProxy };
            Label mehediPrxHostLbl = new Label { Text = "Proxy server address:", Location = new Point(14, 60), AutoSize = true };
            _shihabPrxHostBox = new TextBox { Location = new Point(155, 57), Width = 265, Text = _shihabConfig.ShihabProxyAddress ?? "", BackColor = _surfColor, ForeColor = ForeColor };
            Label mehediPrxPortLbl = new Label { Text = "Port:", Location = new Point(435, 60), AutoSize = true };
            _shihabPrxPortNum = new NumericUpDown { Location = new Point(478, 57), Width = 95, Minimum = 1, Maximum = 65535, Value = Math.Max(1, Math.Min(65535, _shihabConfig.MehediProxyPort > 0 ? _shihabConfig.MehediProxyPort : 8080)) };
            Label mehediPrxUserLbl = new Label { Text = "User name:", Location = new Point(14, 98), AutoSize = true };
            _shihabPrxUserBox = new TextBox { Location = new Point(155, 95), Width = 175, Text = _shihabConfig.ShihabProxyUser ?? "", BackColor = _surfColor, ForeColor = ForeColor };
            Label mehediPrxPassLbl = new Label { Text = "Password:", Location = new Point(345, 98), AutoSize = true };
            _shihabPrxPassBox = new TextBox { Location = new Point(418, 95), Width = 155, UseSystemPasswordChar = true, Text = _shihabConfig.MehediProxyPassword ?? "", BackColor = _surfColor, ForeColor = ForeColor };
            mehediHttpPrxGrp.Controls.AddRange(new Control[] { _shihabUseProxyChk, mehediPrxHostLbl, _shihabPrxHostBox, mehediPrxPortLbl, _shihabPrxPortNum, mehediPrxUserLbl, _shihabPrxUserBox, mehediPrxPassLbl, _shihabPrxPassBox });

            GroupBox shihabSocksGrp = new GroupBox
            {
                Text = "SOCKS Proxy",
                Location = new Point(16, 194),
                Size = new Size(592, 105),
                ForeColor = ForeColor
            };
            _mehediUseSocksChk = new CheckBox { Text = "Use SOCKS4 / SOCKS5 proxy server", Location = new Point(14, 24), AutoSize = true, Checked = _shihabConfig.ShihabUseSocksProxy };
            Label shihabSocksHostLbl = new Label { Text = "SOCKS server address:", Location = new Point(14, 62), AutoSize = true };
            _mehediSocksHostBox = new TextBox { Location = new Point(155, 59), Width = 265, Text = _shihabConfig.MehediSocksHost ?? "", BackColor = _surfColor, ForeColor = ForeColor };
            Label shihabSocksPortLbl = new Label { Text = "Port:", Location = new Point(435, 62), AutoSize = true };
            _mehediSocksPortNum = new NumericUpDown { Location = new Point(478, 59), Width = 95, Minimum = 1, Maximum = 65535, Value = Math.Max(1, Math.Min(65535, _shihabConfig.ShihabSocksPort > 0 ? _shihabConfig.ShihabSocksPort : 1080)) };
            shihabSocksGrp.Controls.AddRange(new Control[] { _mehediUseSocksChk, shihabSocksHostLbl, _mehediSocksHostBox, shihabSocksPortLbl, _mehediSocksPortNum });

            GroupBox shihabPacDnsGrp = new GroupBox
            {
                Text = "PAC Auto-Config Script & DNS Mode (System / Plain UDP / Encrypted DoH)",
                Location = new Point(16, 302),
                Size = new Size(592, 112),
                ForeColor = ForeColor
            };
            Label shihabPacUrlLbl = new Label { Text = "PAC Script URL (.pac):", Location = new Point(14, 22), AutoSize = true };
            _shihabPacUrlBox = new TextBox { Location = new Point(155, 19), Width = 418, Text = _shihabConfig.ShihabPacScriptUrl ?? "", BackColor = _surfColor, ForeColor = ForeColor };

            Label shihabDnsModeLbl = new Label { Text = "DNS Mode:", Location = new Point(14, 52), AutoSize = true };
            _shihabDnsModeCombo = new ComboBox
            {
                Location = new Point(92, 49),
                Width = 122,
                DropDownStyle = ComboBoxStyle.DropDownList,
                BackColor = _surfColor,
                ForeColor = ForeColor
            };
            _shihabDnsModeCombo.Items.AddRange(new object[] { "System", "PlainDNS", "EncryptedDoH" });
            int dnsModeIdx = _shihabDnsModeCombo.FindStringExact(_shihabConfig.ShihabDnsMode ?? "System");
            _shihabDnsModeCombo.SelectedIndex = dnsModeIdx >= 0 ? dnsModeIdx : 0;

            _shihabDohProvCombo = new ComboBox
            {
                Location = new Point(222, 49),
                Width = 115,
                DropDownStyle = ComboBoxStyle.DropDownList,
                BackColor = _surfColor,
                ForeColor = ForeColor
            };
            _shihabDohProvCombo.Items.AddRange(new object[] { "Cloudflare", "Google", "Quad9", "AdGuard", "NextDNS", "Custom" });
            int dohIdx = _shihabDohProvCombo.FindStringExact(_shihabConfig.ShihabDnsProvider ?? "Cloudflare");
            _shihabDohProvCombo.SelectedIndex = dohIdx >= 0 ? dohIdx : 0;
            _shihabCustomDohBox = new TextBox { Location = new Point(345, 49), Width = 228, Text = _shihabConfig.ShihabCustomDohUrl ?? "", BackColor = _surfColor, ForeColor = ForeColor };

            Label shihabPlainDnsLbl = new Label { Text = "Plain DNS IP:", Location = new Point(14, 82), AutoSize = true };
            _shihabPlainDnsBox = new TextBox { Location = new Point(98, 79), Width = 145, Text = _shihabConfig.ShihabPlainDnsServer ?? "1.1.1.1", BackColor = _surfColor, ForeColor = ForeColor };
            Label shihabNextDnsLbl = new Label { Text = "NextDNS ID:", Location = new Point(256, 82), AutoSize = true };
            _shihabNextDnsBox = new TextBox { Location = new Point(335, 79), Width = 120, Text = _shihabConfig.ShihabNextDnsConfigId ?? "", BackColor = _surfColor, ForeColor = ForeColor };

            shihabPacDnsGrp.Controls.AddRange(new Control[]
            {
                shihabPacUrlLbl, _shihabPacUrlBox, shihabDnsModeLbl, _shihabDnsModeCombo,
                _shihabDohProvCombo, _shihabCustomDohBox, shihabPlainDnsLbl, _shihabPlainDnsBox,
                shihabNextDnsLbl, _shihabNextDnsBox
            });

            shihabProxyTab.Controls.AddRange(new Control[] { mehediHttpPrxGrp, shihabSocksGrp, shihabPacDnsGrp });
        }

        private void BuildLoginsTab(TabPage mehediLoginsTab, bool shihabDark)
        {
            AddShihabSectionBanner(mehediLoginsTab, "Passwords for authenticated HTTP/HTTPS/FTP servers", shihabDark);

            ShihabModernListView mehediLoginsList = new ShihabModernListView
            {
                Location = new Point(18, 44),
                Size = new Size(588, 285),
                BorderStyle = BorderStyle.FixedSingle,
                MehediDarkMode = shihabDark,
                ShihabShowFileTypeBadges = false,
                BackColor = _surfColor,
                ForeColor = ForeColor
            };
            mehediLoginsList.Columns.Add("Server / Path", 280);
            mehediLoginsList.Columns.Add("User", 180);
            mehediLoginsList.Columns.Add("Password", 105);

            _refreshShihabLoginsCallback = delegate
            {
                mehediLoginsList.BeginUpdate();
                mehediLoginsList.Items.Clear();
                for (int shihabI = 0; shihabI < _shihabConfig.ShihabSiteLogins.Count; shihabI++)
                {
                    ShihabSiteLoginCredential mehediC = _shihabConfig.ShihabSiteLogins[shihabI];
                    mehediLoginsList.Items.Add(new ListViewItem(new string[] { mehediC.ShihabServerPattern, mehediC.MehediUserName, "******" }));
                }
                mehediLoginsList.EndUpdate();
            };
            _refreshShihabLoginsCallback();

            TextBox shihabNewSrv = new TextBox { Location = new Point(18, 344), Width = 212, Text = "example.com/members", BackColor = _surfColor, ForeColor = ForeColor };
            TextBox mehediNewUsr = new TextBox { Location = new Point(238, 344), Width = 125, Text = "shihab", BackColor = _surfColor, ForeColor = ForeColor };
            TextBox shihabNewPwd = new TextBox { Location = new Point(370, 344), Width = 110, UseSystemPasswordChar = true, BackColor = _surfColor, ForeColor = ForeColor };
            Button mehediAddLoginBtn = ShihabThemePalette.CreateMehediStyledButton("New", ShihabThemePalette.GetShihabAccentBlue(), Color.White, 56);
            mehediAddLoginBtn.Location = new Point(488, 340);
            mehediAddLoginBtn.Click += delegate
            {
                if (!string.IsNullOrWhiteSpace(shihabNewSrv.Text) && !string.IsNullOrWhiteSpace(mehediNewUsr.Text))
                {
                    _shihabConfig.ShihabSiteLogins.Add(new ShihabSiteLoginCredential
                    {
                        ShihabServerPattern = shihabNewSrv.Text.Trim(),
                        MehediUserName = mehediNewUsr.Text.Trim(),
                        ShihabPassword = shihabNewPwd.Text
                    });
                    _refreshShihabLoginsCallback();
                }
            };
            Button shihabDelLoginBtn = ShihabThemePalette.CreateMehediStyledButton("Del", ShihabThemePalette.GetMehediAccentRed(), Color.White, 56);
            shihabDelLoginBtn.Location = new Point(550, 340);
            shihabDelLoginBtn.Click += delegate
            {
                if (mehediLoginsList.SelectedIndices.Count > 0)
                {
                    _shihabConfig.ShihabSiteLogins.RemoveAt(mehediLoginsList.SelectedIndices[0]);
                    _refreshShihabLoginsCallback();
                }
            };
            mehediLoginsTab.Controls.AddRange(new Control[] { mehediLoginsList, shihabNewSrv, mehediNewUsr, shihabNewPwd, mehediAddLoginBtn, shihabDelLoginBtn });
        }

        private void BuildDialUpVpnTab(TabPage shihabDialTab, bool shihabDark)
        {
            AddShihabSectionBanner(shihabDialTab, "Dial-Up Networking and VPN connection monitor", shihabDark);

            Label mehediDialConnLbl = new Label { Text = "Connection / VPN adapter profile:", Location = new Point(18, 52), AutoSize = true };
            _shihabDialConnBox = new TextBox
            {
                Location = new Point(235, 49),
                Width = 365,
                Text = string.IsNullOrWhiteSpace(_shihabConfig.MehediDialUpConnectionName) ? "Default System Connection" : _shihabConfig.MehediDialUpConnectionName,
                BackColor = _surfColor,
                ForeColor = ForeColor
            };
            _mehediRedialChk = new CheckBox
            {
                Text = "Automatically resume/reconnect queued transfers when network is restored",
                Location = new Point(18, 96),
                AutoSize = true,
                Checked = _shihabConfig.ShihabRedialIfDisconnected
            };
            _shihabHangUpChk = new CheckBox
            {
                Text = "Disconnect Dial-Up / VPN connection when scheduled queue finishes",
                Location = new Point(18, 128),
                AutoSize = true,
                Checked = _shihabConfig.MehediHangUpWhenDone
            };
            Label mehediDialNote = new Label
            {
                Text = "Note: Per-queue start/stop times and exit-on-complete actions can also be configured in the Scheduler window.",
                Location = new Point(18, 164),
                Size = new Size(580, 38),
                ForeColor = _mutedColor
            };

            GroupBox shihabVpnBindGrp = new GroupBox
            {
                Text = "VPN Kill-Switch (Bind Transfers to Specific Network Adapter / Interface)",
                Location = new Point(18, 210),
                Size = new Size(584, 118),
                ForeColor = ForeColor
            };
            Label shihabBindLbl = new Label { Text = "Bind outbound sockets to adapter (fail-closed if adapter drops):", Location = new Point(14, 26), AutoSize = true };
            _shihabBindAdapterCombo = new ComboBox
            {
                Location = new Point(14, 52),
                Width = 550,
                DropDownStyle = ComboBoxStyle.DropDownList,
                BackColor = _surfColor,
                ForeColor = ForeColor
            };
            _shihabBindAdapterCombo.Items.Add("(Any / System Default Routing)");
            if (!string.IsNullOrWhiteSpace(_shihabConfig.ShihabBoundNetworkAdapter))
            {
                _shihabBindAdapterCombo.Items.Add(_shihabConfig.ShihabBoundNetworkAdapter);
                _shihabBindAdapterCombo.SelectedIndex = 1;
            }
            else
            {
                _shihabBindAdapterCombo.SelectedIndex = 0;
            }

            Task.Run(delegate
            {
                List<ShihabNetworkAdapterChoice> liveAdapters = ShihabDnsAndNetworkManager.GetAvailableNetworkAdapters();
                if (IsDisposed || !IsHandleCreated) return;
                try
                {
                    BeginInvoke((Action)delegate
                    {
                        if (IsDisposed || _shihabBindAdapterCombo.IsDisposed) return;
                        _shihabBindAdapterCombo.BeginUpdate();
                        _shihabBindAdapterCombo.Items.Clear();
                        _shihabBindAdapterCombo.Items.Add("(Any / System Default Routing)");
                        int selAdapterIdx = 0;
                        for (int ai = 0; ai < liveAdapters.Count; ai++)
                        {
                            if (string.IsNullOrEmpty(liveAdapters[ai].AdapterId)) continue;
                            string label = liveAdapters[ai].ToString();
                            _shihabBindAdapterCombo.Items.Add(label);
                            if (!string.IsNullOrWhiteSpace(_shihabConfig.ShihabBoundNetworkAdapter) &&
                                label.StartsWith(_shihabConfig.ShihabBoundNetworkAdapter, StringComparison.OrdinalIgnoreCase))
                            {
                                selAdapterIdx = _shihabBindAdapterCombo.Items.Count - 1;
                            }
                        }
                        if (selAdapterIdx == 0 && !string.IsNullOrWhiteSpace(_shihabConfig.ShihabBoundNetworkAdapter))
                        {
                            _shihabBindAdapterCombo.Items.Add(_shihabConfig.ShihabBoundNetworkAdapter + " (Offline)");
                            selAdapterIdx = _shihabBindAdapterCombo.Items.Count - 1;
                        }
                        _shihabBindAdapterCombo.SelectedIndex = selAdapterIdx;
                        _shihabBindAdapterCombo.EndUpdate();
                    });
                }
                catch { }
            });

            _shihabNetwatchChk = new CheckBox
            {
                Text = "Auto-resume stalled downloads when network connectivity returns (netwatch)",
                Location = new Point(14, 86),
                AutoSize = true,
                Checked = _shihabConfig.ShihabAutoResumeOnNetworkRestore
            };
            shihabVpnBindGrp.Controls.AddRange(new Control[] { shihabBindLbl, _shihabBindAdapterCombo, _shihabNetwatchChk });

            shihabDialTab.Controls.AddRange(new Control[] { mehediDialConnLbl, _shihabDialConnBox, _mehediRedialChk, _shihabHangUpChk, mehediDialNote, shihabVpnBindGrp });
        }

        private void BuildSoundsTab(TabPage mehediSoundsTab, bool shihabDark)
        {
            AddShihabSectionBanner(mehediSoundsTab, "Audio notifications for download events", shihabDark);

            GroupBox shihabSndCompGrp = new GroupBox
            {
                Text = "Download complete",
                Location = new Point(16, 46),
                Size = new Size(592, 96),
                ForeColor = ForeColor
            };
            _mehediSndCompChk = new CheckBox { Text = "Play sound when a download finishes (leave blank for default system chime):", Location = new Point(14, 24), AutoSize = true, Checked = _shihabConfig.MehediPlaySoundComplete };
            _shihabSndCompBox = new TextBox { Location = new Point(14, 54), Width = 385, Text = _shihabConfig.ShihabSoundCompleteWav ?? "", BackColor = _surfColor, ForeColor = ForeColor };
            Button mehediSndCompBrowse = ShihabThemePalette.CreateMehediStyledButton("Browse", _surfColor, ForeColor, 88);
            mehediSndCompBrowse.Height = 25;
            mehediSndCompBrowse.Location = new Point(408, 52);
            mehediSndCompBrowse.Click += delegate
            {
                using (OpenFileDialog shihabOfd = new OpenFileDialog { Filter = "Wave Audio (*.wav)|*.wav" })
                {
                    if (shihabOfd.ShowDialog(this) == DialogResult.OK) _shihabSndCompBox.Text = shihabOfd.FileName;
                }
            };
            Button shihabSndCompPlay = ShihabThemePalette.CreateMehediStyledButton("Play ▶", ShihabThemePalette.GetShihabAccentBlue(), Color.White, 74);
            shihabSndCompPlay.Height = 25;
            shihabSndCompPlay.Location = new Point(504, 52);
            shihabSndCompPlay.Click += delegate { PreviewShihabSoundFile(_shihabSndCompBox.Text, false); };
            shihabSndCompGrp.Controls.AddRange(new Control[] { _mehediSndCompChk, _shihabSndCompBox, mehediSndCompBrowse, shihabSndCompPlay });

            GroupBox mehediSndErrGrp = new GroupBox
            {
                Text = "Download failed / error",
                Location = new Point(16, 158),
                Size = new Size(592, 96),
                ForeColor = ForeColor
            };
            _shihabSndErrChk = new CheckBox { Text = "Play sound when a download encounters an error:", Location = new Point(14, 24), AutoSize = true, Checked = _shihabConfig.MehediPlaySoundError };
            _mehediSndErrBox = new TextBox { Location = new Point(14, 54), Width = 385, Text = _shihabConfig.ShihabSoundErrorWav ?? "", BackColor = _surfColor, ForeColor = ForeColor };
            Button shihabSndErrBrowse = ShihabThemePalette.CreateMehediStyledButton("Browse", _surfColor, ForeColor, 88);
            shihabSndErrBrowse.Height = 25;
            shihabSndErrBrowse.Location = new Point(408, 52);
            shihabSndErrBrowse.Click += delegate
            {
                using (OpenFileDialog mehediOfd = new OpenFileDialog { Filter = "Wave Audio (*.wav)|*.wav" })
                {
                    if (mehediOfd.ShowDialog(this) == DialogResult.OK) _mehediSndErrBox.Text = mehediOfd.FileName;
                }
            };
            Button mehediSndErrPlay = ShihabThemePalette.CreateMehediStyledButton("Play ▶", ShihabThemePalette.GetShihabAccentBlue(), Color.White, 74);
            mehediSndErrPlay.Height = 25;
            mehediSndErrPlay.Location = new Point(504, 52);
            mehediSndErrPlay.Click += delegate { PreviewShihabSoundFile(_mehediSndErrBox.Text, true); };
            mehediSndErrGrp.Controls.AddRange(new Control[] { _shihabSndErrChk, _mehediSndErrBox, shihabSndErrBrowse, mehediSndErrPlay });

            mehediSoundsTab.Controls.AddRange(new Control[] { shihabSndCompGrp, mehediSndErrGrp });
        }

        private void BuildDebridVaultTab(TabPage shihabDebridTab, bool shihabDark)
        {
            AddShihabSectionBanner(shihabDebridTab, "Multi-Host Debrid Accounts & DPAPI Encrypted Secret Vault", shihabDark);

            ShihabModernListView shihabDebridView = new ShihabModernListView
            {
                Location = new Point(16, 44),
                Size = new Size(592, 165),
                BorderStyle = BorderStyle.FixedSingle,
                MehediDarkMode = shihabDark,
                ShihabShowFileTypeBadges = false,
                BackColor = _surfColor,
                ForeColor = ForeColor
            };
            shihabDebridView.Columns.Add("Provider", 130);
            shihabDebridView.Columns.Add("Enabled", 75);
            shihabDebridView.Columns.Add("API Token", 150);
            shihabDebridView.Columns.Add("Account Status", 220);

            Action refreshDebridList = delegate
            {
                shihabDebridView.BeginUpdate();
                shihabDebridView.Items.Clear();
                if (_shihabConfig.ShihabDebridAccounts != null)
                {
                    for (int di = 0; di < _shihabConfig.ShihabDebridAccounts.Count; di++)
                    {
                        ShihabDebridAccount acc = _shihabConfig.ShihabDebridAccounts[di];
                        string rawTok = ShihabSecretsVault.UnsealSecret(acc.ShihabApiToken);
                        string masked = string.IsNullOrEmpty(rawTok) ? "(not set)" : ("dpapi:****" + (rawTok.Length > 4 ? rawTok.Substring(rawTok.Length - 4) : ""));
                        ListViewItem row = new ListViewItem(new string[]
                        {
                            acc.ShihabProviderName,
                            acc.ShihabEnabled ? "Yes" : "No",
                            masked,
                            acc.ShihabAccountStatus ?? "Not configured"
                        });
                        row.Tag = acc;
                        shihabDebridView.Items.Add(row);
                    }
                }
                shihabDebridView.EndUpdate();
            };
            refreshDebridList();

            Label shihabDebProvLbl = new Label { Text = "Provider:", Location = new Point(16, 222), AutoSize = true };
            ComboBox shihabDebProvCombo = new ComboBox { Location = new Point(80, 219), Width = 135, DropDownStyle = ComboBoxStyle.DropDownList, BackColor = _surfColor, ForeColor = ForeColor };
            shihabDebProvCombo.Items.AddRange(new object[] { "Real-Debrid", "AllDebrid", "Premiumize", "TorBox", "Mega-Debrid" });
            shihabDebProvCombo.SelectedIndex = 0;

            Label shihabDebTokLbl = new Label { Text = "API Token:", Location = new Point(225, 222), AutoSize = true };
            TextBox shihabDebTokBox = new TextBox { Location = new Point(295, 219), Width = 195, UseSystemPasswordChar = true, BackColor = _surfColor, ForeColor = ForeColor };

            Button shihabDebSaveBtn = ShihabThemePalette.CreateMehediStyledButton("Save & Test", ShihabThemePalette.GetShihabAccentBlue(), Color.White, 108);
            shihabDebSaveBtn.Height = 26;
            shihabDebSaveBtn.Location = new Point(500, 217);
            shihabDebSaveBtn.Click += delegate
            {
                string prov = shihabDebProvCombo.SelectedItem.ToString();
                string tok = shihabDebTokBox.Text.Trim();
                if (_shihabConfig.ShihabDebridAccounts == null) _shihabConfig.ShihabDebridAccounts = new List<ShihabDebridAccount>();
                ShihabDebridAccount target = null;
                for (int di = 0; di < _shihabConfig.ShihabDebridAccounts.Count; di++)
                {
                    if (string.Equals(_shihabConfig.ShihabDebridAccounts[di].ShihabProviderName, prov, StringComparison.OrdinalIgnoreCase))
                    {
                        target = _shihabConfig.ShihabDebridAccounts[di];
                        break;
                    }
                }
                if (target == null)
                {
                    target = new ShihabDebridAccount { ShihabProviderName = prov };
                    _shihabConfig.ShihabDebridAccounts.Add(target);
                }
                target.ShihabApiToken = ShihabSecretsVault.SealSecret(tok);
                target.ShihabEnabled = !string.IsNullOrEmpty(tok);
                if (string.IsNullOrEmpty(tok))
                {
                    target.ShihabAccountStatus = "Disabled";
                    refreshDebridList();
                    return;
                }
                target.ShihabAccountStatus = "Checking...";
                refreshDebridList();
                shihabDebSaveBtn.Enabled = false;
                shihabDebSaveBtn.Text = "Testing...";
                Task.Run(delegate
                {
                    string statusText;
                    try
                    {
                        statusText = ShihabDebridManager.CheckAccountStatus(prov, tok);
                    }
                    catch (Exception ex)
                    {
                        statusText = "Error: " + ex.Message;
                    }
                    if (IsDisposed || !IsHandleCreated) return;
                    try
                    {
                        BeginInvoke((Action)delegate
                        {
                            if (IsDisposed) return;
                            target.ShihabAccountStatus = statusText;
                            shihabDebSaveBtn.Enabled = true;
                            shihabDebSaveBtn.Text = "Save & Test";
                            refreshDebridList();
                        });
                    }
                    catch { }
                });
            };

            GroupBox shihabVaultGrp = new GroupBox
            {
                Text = "Windows DPAPI Secret Vault & Security Controls",
                Location = new Point(16, 260),
                Size = new Size(592, 130),
                ForeColor = ForeColor
            };
            Label shihabVaultDesc = new Label
            {
                Text = "All site login passwords, proxy credentials, and Debrid API tokens are encrypted at rest using Windows Data Protection API (DPAPI CurrentUser scope) with 'dpapi:' envelopes.\r\nClick 'Forget All Sign-Ins' to immediately purge all saved passwords, tokens, and remote sessions.",
                Location = new Point(14, 24),
                Size = new Size(560, 54),
                ForeColor = _mutedColor
            };
            Button shihabForgetAllBtn = ShihabThemePalette.CreateMehediStyledButton("Forget All Sign-Ins (Purge Vault)", ShihabThemePalette.GetMehediAccentRed(), Color.White, 245);
            shihabForgetAllBtn.Location = new Point(14, 84);
            shihabForgetAllBtn.Click += delegate
            {
                if (MessageBox.Show(this, "Purge all saved site logins, proxy passwords, Debrid API tokens, saved archive passwords, and paired remote devices?", "Forget All Sign-Ins", MessageBoxButtons.YesNo, MessageBoxIcon.Warning) == DialogResult.Yes)
                {
                    int count = ShihabSecretsVault.ForgetAllSignIns(_mehediStore);
                    if (_shihabConfig.ShihabSiteLogins != null) _shihabConfig.ShihabSiteLogins.Clear();
                    if (_shihabConfig.ShihabPairedRemoteDevices != null) _shihabConfig.ShihabPairedRemoteDevices.Clear();
                    if (_shihabConfig.ShihabSavedArchivePasswords != null) _shihabConfig.ShihabSavedArchivePasswords.Clear();
                    if (_shihabConfig.ShihabDebridAccounts != null)
                    {
                        for (int di = 0; di < _shihabConfig.ShihabDebridAccounts.Count; di++)
                        {
                            _shihabConfig.ShihabDebridAccounts[di].MehediEnabled = false;
                            _shihabConfig.ShihabDebridAccounts[di].MehediEncryptedApiToken = "";
                            _shihabConfig.ShihabDebridAccounts[di].ShihabAccountStatus = "Not signed in";
                        }
                    }
                    _shihabConfig.ShihabProxyUser = "";
                    _shihabConfig.MehediProxyPassword = "";
                    if (_shihabPrxUserBox != null) _shihabPrxUserBox.Text = "";
                    if (_shihabPrxPassBox != null) _shihabPrxPassBox.Text = "";
                    shihabDebTokBox.Text = "";
                    _vaultWasPurged = true;
                    _snapSiteLogins.Clear();
                    _snapDebridAccounts.Clear();
                    if (_refreshShihabLoginsCallback != null) _refreshShihabLoginsCallback();
                    refreshDebridList();
                    MessageBox.Show(this, "Purged " + count + " credentials and tokens from the DPAPI vault.", "Vault Purged", MessageBoxButtons.OK, MessageBoxIcon.Information);
                }
            };
            shihabVaultGrp.Controls.AddRange(new Control[] { shihabVaultDesc, shihabForgetAllBtn });

            shihabDebridTab.Controls.AddRange(new Control[]
            {
                shihabDebridView, shihabDebProvLbl, shihabDebProvCombo, shihabDebTokLbl, shihabDebTokBox, shihabDebSaveBtn, shihabVaultGrp
            });
        }

        private void BuildUpdatesP2pTab(TabPage shihabUpdatesP2pTab, bool shihabDark)
        {
            _shihabUpdatesTabDark = shihabDark;
            _shihabCatalogReleases = new List<ShihabReleaseCatalogEntry>();
            _shihabQuickRollbackTargetVer = "";
            _shihabPendingQuickRollbackVer = "";

            shihabUpdatesP2pTab.AutoScrollMargin = new Size(0, 14);
            AddShihabSectionBanner(shihabUpdatesP2pTab, "GitHub Releases Auto-Updater, Version Manager & P2P", shihabDark);

            string repoSlug = string.IsNullOrWhiteSpace(_shihabConfig.ShihabUpdateRepoSlug)
                ? ShihabAutoUpdater.DefaultRepoSlug
                : _shihabConfig.ShihabUpdateRepoSlug.Trim();

            GroupBox shihabUpdGrp = new GroupBox
            {
                Text = "GitHub Releases Auto-Updater (" + repoSlug + ")",
                Location = new Point(14, 42),
                Size = new Size(586, 184),
                ForeColor = ForeColor
            };
            _shihabAutoUpdChk = new CheckBox
            {
                Text = "Automatically check GitHub Releases for updates (notify every 4 days; 1x per new release when rolled back)",
                Location = new Point(12, 22),
                Size = new Size(560, 34),
                AutoSize = false,
                CheckAlign = ContentAlignment.TopLeft,
                TextAlign = ContentAlignment.TopLeft,
                Checked = _shihabConfig.ShihabAutoCheckUpdates
            };
            _shihabPreRelChk = new CheckBox
            {
                Text = "Include pre-release / beta builds when checking for updates",
                Location = new Point(12, 58),
                AutoSize = true,
                Checked = _shihabConfig.ShihabUpdateIncludePrereleases
            };
            _shihabPreRelChk.CheckedChanged += delegate
            {
                if (_shihabCatalogAutoLoaded)
                {
                    BeginLoadReleaseCatalogAsync(false);
                }
            };
            _shihabCurVerLbl = new Label
            {
                Location = new Point(12, 82),
                Size = new Size(562, 34),
                ForeColor = _mutedColor
            };
            _shihabUpdFeedbackLbl = new Label
            {
                Location = new Point(12, 118),
                Size = new Size(562, 18),
                AutoEllipsis = true,
                ForeColor = _mutedColor,
                Text = "Last Check: " + (string.IsNullOrWhiteSpace(_shihabConfig.ShihabLastUpdateCheckUtc) ? "Never" : _shihabConfig.ShihabLastUpdateCheckUtc)
            };

            _shihabCheckUpdNowBtn = ShihabThemePalette.CreateMehediStyledButton("Check for Updates Now...", ShihabThemePalette.GetShihabAccentBlue(), Color.White, 168);
            _shihabCheckUpdNowBtn.Height = 28;
            _shihabCheckUpdNowBtn.Location = new Point(12, 144);
            _shihabCheckUpdNowBtn.Click += delegate { RunManualUpdateCheckFromOptions(); };

            _shihabRefreshVersionsBtn = ShihabThemePalette.CreateMehediStyledButton("Refresh Versions", _surfColor, ForeColor, 118);
            _shihabRefreshVersionsBtn.Height = 28;
            _shihabRefreshVersionsBtn.Location = new Point(186, 144);
            _shihabRefreshVersionsBtn.Click += delegate { BeginLoadReleaseCatalogAsync(true); };

            _shihabCleanStagingBtn = ShihabThemePalette.CreateMehediStyledButton("Clean Staging", _surfColor, ForeColor, 106);
            _shihabCleanStagingBtn.Height = 28;
            _shihabCleanStagingBtn.Location = new Point(310, 144);
            _shihabCleanStagingBtn.Click += delegate { RunCleanStagingFromOptions(); };

            _shihabResetSkipBtn = ShihabThemePalette.CreateMehediStyledButton("Reset Skipped Version", _surfColor, ForeColor, 150);
            _shihabResetSkipBtn.Height = 28;
            _shihabResetSkipBtn.Location = new Point(422, 144);
            _shihabResetSkipBtn.Click += delegate { RunResetSkippedVersionFromOptions(); };

            shihabUpdGrp.Controls.AddRange(new Control[]
            {
                _shihabAutoUpdChk, _shihabPreRelChk, _shihabCurVerLbl, _shihabUpdFeedbackLbl,
                _shihabCheckUpdNowBtn, _shihabRefreshVersionsBtn, _shihabCleanStagingBtn, _shihabResetSkipBtn
            });

            GroupBox shihabVerMgrGrp = new GroupBox
            {
                Text = "Version Manager & Rollback",
                Location = new Point(14, 234),
                Size = new Size(586, 306),
                ForeColor = ForeColor
            };
            _shihabCatalogStatusLbl = new Label
            {
                Text = "Click Refresh Versions or switch to this tab to load GitHub Releases...",
                Location = new Point(12, 20),
                Size = new Size(562, 18),
                AutoEllipsis = true,
                ForeColor = _mutedColor
            };
            _shihabVersionsListView = new ShihabModernListView
            {
                Location = new Point(12, 42),
                Size = new Size(562, 134),
                BorderStyle = BorderStyle.FixedSingle,
                MehediDarkMode = shihabDark,
                ShihabShowFileTypeBadges = false,
                MultiSelect = false,
                FullRowSelect = true,
                HideSelection = false,
                BackColor = _surfColor,
                ForeColor = ForeColor
            };
            _shihabVersionsListView.Columns.Add("Version", 110);
            _shihabVersionsListView.Columns.Add("Status", 132);
            _shihabVersionsListView.Columns.Add("Published", 104);
            _shihabVersionsListView.Columns.Add("Package", 190);
            _shihabVersionsListView.SelectedIndexChanged += delegate { UpdateSelectedReleaseDetailStrip(); };
            _shihabVersionsListView.DoubleClick += delegate
            {
                ShihabReleaseCatalogEntry sel = GetSelectedCatalogEntry();
                if (sel != null && sel.PrimaryAsset != null && sel.HasVerifiedChecksumSource())
                {
                    HandleSwitchSelectedVersionClick();
                }
            };

            Panel shihabDetailPanel = new Panel
            {
                Location = new Point(12, 182),
                Size = new Size(562, 74),
                BackColor = _surfColor,
                BorderStyle = BorderStyle.FixedSingle
            };
            _shihabSelTitleLbl = new Label
            {
                Text = "Select a release above to inspect release notes and SHA-256 verification status.",
                Location = new Point(8, 6),
                Size = new Size(340, 18),
                AutoEllipsis = true,
                Font = ShihabThemePalette.UiSemibold9Font,
                ForeColor = ForeColor
            };
            _shihabSelShaLbl = new Label
            {
                Text = "",
                Location = new Point(352, 6),
                Size = new Size(104, 18),
                TextAlign = ContentAlignment.MiddleRight,
                Font = ShihabThemePalette.UiBold78Font,
                ForeColor = _mutedColor
            };
            _shihabOpenGhNotesBtn = ShihabThemePalette.CreateMehediStyledButton("GitHub Notes", ShihabThemePalette.GetMehediWindowBg(shihabDark), ForeColor, 94);
            _shihabOpenGhNotesBtn.Height = 23;
            _shihabOpenGhNotesBtn.Font = ShihabThemePalette.UiSemibold85Font;
            _shihabOpenGhNotesBtn.Location = new Point(460, 4);
            _shihabOpenGhNotesBtn.Enabled = false;
            _shihabOpenGhNotesBtn.Click += delegate { OpenSelectedReleaseGitHubNotes(); };

            _shihabSelNotesLbl = new Label
            {
                Text = "Choose any official GitHub release to upgrade, rollback, or reinstall safely with zero leftover files.",
                Location = new Point(8, 29),
                Size = new Size(544, 38),
                AutoEllipsis = true,
                ForeColor = _mutedColor
            };
            shihabDetailPanel.Controls.AddRange(new Control[]
            {
                _shihabSelTitleLbl, _shihabSelShaLbl, _shihabOpenGhNotesBtn, _shihabSelNotesLbl
            });

            _shihabSwitchVersionBtn = ShihabThemePalette.CreateMehediStyledButton("Select a Version", _surfColor, ForeColor, 266);
            _shihabSwitchVersionBtn.Height = 30;
            _shihabSwitchVersionBtn.Location = new Point(12, 264);
            _shihabSwitchVersionBtn.Enabled = false;
            _shihabSwitchVersionBtn.Click += delegate { HandleSwitchSelectedVersionClick(); };

            _shihabQuickRollbackBtn = ShihabThemePalette.CreateMehediStyledButton("Quick Rollback (No History)", _surfColor, ForeColor, 286);
            _shihabQuickRollbackBtn.Height = 30;
            _shihabQuickRollbackBtn.Location = new Point(288, 264);
            _shihabQuickRollbackBtn.Enabled = false;
            _shihabQuickRollbackBtn.Click += delegate { HandleQuickRollbackClick(); };

            shihabVerMgrGrp.Controls.AddRange(new Control[]
            {
                _shihabCatalogStatusLbl, _shihabVersionsListView, shihabDetailPanel,
                _shihabSwitchVersionBtn, _shihabQuickRollbackBtn
            });

            GroupBox shihabP2pGrp = new GroupBox
            {
                Text = "BitTorrent P2P Defaults, IP Blocklist & Crash Watchdog",
                Location = new Point(14, 548),
                Size = new Size(586, 182),
                ForeColor = ForeColor
            };
            _shihabTorSeqDefChk = new CheckBox
            {
                Text = "Default to sequential piece download (stream media while downloading)",
                Location = new Point(14, 24),
                AutoSize = true,
                Checked = _shihabConfig.ShihabTorrentSequentialDefault
            };
            _shihabTorSeedDefChk = new CheckBox
            {
                Text = "Keep seeding completed torrents by default",
                Location = new Point(14, 50),
                AutoSize = true,
                Checked = _shihabConfig.ShihabTorrentKeepSeedingDefault
            };
            Label shihabBlkUrlLbl = new Label { Text = "P2P IP Blocklist URL / Path (P2P / CIDR):", Location = new Point(14, 82), AutoSize = true };
            _shihabBlkUrlBox = new TextBox
            {
                Location = new Point(14, 104),
                Width = 556,
                Text = _shihabConfig.ShihabTorrentBlocklistUrl ?? "",
                BackColor = _surfColor,
                ForeColor = ForeColor
            };
            _shihabCrashMonChk = new CheckBox
            {
                Text = "Enable out-of-process Crash Monitor & automatic interrupted-transfer recovery prompt",
                Location = new Point(14, 140),
                AutoSize = true,
                Checked = _shihabConfig.ShihabCrashMonitorEnabled
            };
            shihabP2pGrp.Controls.AddRange(new Control[] { _shihabTorSeqDefChk, _shihabTorSeedDefChk, shihabBlkUrlLbl, _shihabBlkUrlBox, _shihabCrashMonChk });

            shihabUpdatesP2pTab.Controls.AddRange(new Control[] { shihabUpdGrp, shihabVerMgrGrp, shihabP2pGrp });

            RefreshUpdatesStatusBannerUi();
        }

        private string ResolveUpdatesDataDirectory()
        {
            return _mehediStore != null && !string.IsNullOrWhiteSpace(_mehediStore.MehediBaseDirectory)
                ? _mehediStore.MehediBaseDirectory
                : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ShihabMehediIDM");
        }

        private MehediAppConfiguration BuildUpdaterQueryConfigCopy()
        {
            bool includePre = _shihabPreRelChk != null ? _shihabPreRelChk.Checked : _shihabConfig.ShihabUpdateIncludePrereleases;
            return new MehediAppConfiguration
            {
                ShihabUpdateRepoSlug = _shihabConfig.ShihabUpdateRepoSlug,
                ShihabUpdateApiOverrideUrl = _shihabConfig.ShihabUpdateApiOverrideUrl,
                ShihabUpdateIncludePrereleases = includePre,
                ShihabSkippedUpdateVersion = _shihabConfig.ShihabSkippedUpdateVersion,
                ShihabProxyMode = _shihabConfig.ShihabProxyMode,
                MehediUseHttpProxy = _shihabConfig.MehediUseHttpProxy,
                ShihabProxyAddress = _shihabConfig.ShihabProxyAddress,
                MehediProxyPort = _shihabConfig.MehediProxyPort,
                ShihabProxyUser = _shihabConfig.ShihabProxyUser,
                MehediProxyPassword = _shihabConfig.MehediProxyPassword,
                ShihabUseSocksProxy = _shihabConfig.ShihabUseSocksProxy,
                MehediSocksHost = _shihabConfig.MehediSocksHost,
                ShihabSocksPort = _shihabConfig.ShihabSocksPort,
                ShihabPacScriptUrl = _shihabConfig.ShihabPacScriptUrl,
                ShihabDnsMode = _shihabConfig.ShihabDnsMode,
                ShihabDnsProvider = _shihabConfig.ShihabDnsProvider,
                ShihabCustomDohUrl = _shihabConfig.ShihabCustomDohUrl,
                ShihabPlainDnsServer = _shihabConfig.ShihabPlainDnsServer,
                ShihabDnsFallbackToSystem = _shihabConfig.ShihabDnsFallbackToSystem,
                ShihabBoundNetworkAdapter = _shihabConfig.ShihabBoundNetworkAdapter
            };
        }

        private void OnUpdatesP2pTabEntered()
        {
            RefreshUpdatesStatusBannerUi();
            if (!IsHandleCreated) return;
            if (!_shihabCatalogAutoLoaded)
            {
                _shihabCatalogAutoLoaded = true;
                BeginLoadReleaseCatalogAsync(false);
            }
        }

        private void DisposeUpdatesTabResources()
        {
            if (_shihabCatalogCts != null)
            {
                try { _shihabCatalogCts.Cancel(); } catch { }
                try { _shihabCatalogCts.Dispose(); } catch { }
                _shihabCatalogCts = null;
            }
        }

        private void RefreshUpdatesStatusBannerUi()
        {
            if (_shihabCurVerLbl == null || _shihabCurVerLbl.IsDisposed) return;

            string dataDir = ResolveUpdatesDataDirectory();
            string curVer = ShihabAutoUpdater.GetCurrentAppVersion();
            ShihabAppInstallMode mode = ShihabAutoUpdater.DetectCurrentInstallMode();
            string modeLabel = mode == ShihabAppInstallMode.InstalledSetup ? "Setup" : "Portable";
            long stagingBytes = ShihabAutoUpdater.MeasureUpdateStagingBytes(ShihabProcessAndPathSafety.CurrentExePath, dataDir);
            ShihabVersionHistoryFile history = ShihabAutoUpdater.LoadVersionHistory(dataDir);

            string statusLine = string.Format("Installed: v{0} ({1})  |  Update Staging: {2}",
                curVer,
                modeLabel,
                ShihabFormatHelpers.FormatMehediBytes(stagingBytes));
            if (history != null && history.RolledBackMode)
            {
                statusLine += "  |  Rolled Back";
                if (!string.IsNullOrWhiteSpace(history.RollbackBaselineVersion))
                {
                    statusLine += " (from v" + history.RollbackBaselineVersion + ")";
                }
            }
            if (!string.IsNullOrWhiteSpace(_shihabConfig.ShihabSkippedUpdateVersion))
            {
                statusLine += "  |  Skipped: v" + _shihabConfig.ShihabSkippedUpdateVersion;
            }
            _shihabCurVerLbl.Text = statusLine;

            string prevVer = ShihabAutoUpdater.PreviousSwitchVersion(history, curVer);
            _shihabQuickRollbackTargetVer = prevVer ?? "";
            if (_shihabQuickRollbackBtn != null && !_shihabQuickRollbackBtn.IsDisposed)
            {
                if (!string.IsNullOrWhiteSpace(_shihabQuickRollbackTargetVer))
                {
                    _shihabQuickRollbackBtn.Text = "Quick Rollback to v" + _shihabQuickRollbackTargetVer;
                    _shihabQuickRollbackBtn.Enabled = true;
                    ApplyStyledButtonColors(_shihabQuickRollbackBtn, Color.FromArgb(186, 112, 0), Color.White);
                }
                else
                {
                    _shihabQuickRollbackBtn.Text = "Quick Rollback (No History)";
                    _shihabQuickRollbackBtn.Enabled = false;
                    ApplyStyledButtonColors(_shihabQuickRollbackBtn, _surfColor, _mutedColor);
                }
            }
        }

        private static void ApplyStyledButtonColors(Button btn, Color bg, Color fg)
        {
            if (btn == null || btn.IsDisposed) return;
            btn.BackColor = bg;
            btn.ForeColor = fg;
            btn.FlatAppearance.MouseOverBackColor = Color.FromArgb(
                Math.Min(255, bg.R + 14),
                Math.Min(255, bg.G + 14),
                Math.Min(255, bg.B + 18));
            btn.FlatAppearance.MouseDownBackColor = Color.FromArgb(
                Math.Max(0, bg.R - 10),
                Math.Max(0, bg.G - 10),
                Math.Max(0, bg.B - 10));
        }

        private void RunManualUpdateCheckFromOptions()
        {
            if (_shihabCheckUpdNowBtn == null || !_shihabCheckUpdNowBtn.Enabled) return;
            _shihabCheckUpdNowBtn.Enabled = false;
            _shihabCheckUpdNowBtn.Text = "Checking GitHub...";
            _shihabUpdFeedbackLbl.ForeColor = _mutedColor;
            _shihabUpdFeedbackLbl.Text = "Checking GitHub Releases for updates...";

            MehediAppConfiguration checkCfg = BuildUpdaterQueryConfigCopy();
            Task.Run(delegate
            {
                ShihabUpdateCheckResult updRes = ShihabAutoUpdater.CheckForUpdates(checkCfg, true);
                string utcStamp = DateTime.UtcNow.ToString("u");
                if (IsDisposed || !IsHandleCreated) return;
                try
                {
                    BeginInvoke((Action)delegate
                    {
                        if (IsDisposed) return;
                        _shihabConfig.ShihabLastUpdateCheckUtc = utcStamp;
                        if (_mehediStore != null)
                        {
                            _mehediStore.SaveMehediConfig(_shihabConfig);
                        }
                        _shihabCheckUpdNowBtn.Enabled = true;
                        _shihabCheckUpdNowBtn.Text = "Check for Updates Now...";
                        RefreshUpdatesStatusBannerUi();

                        if (updRes == null || !updRes.Ok)
                        {
                            string errMsg = (updRes != null && !string.IsNullOrWhiteSpace(updRes.ErrorMessage))
                                ? updRes.ErrorMessage
                                : "Unable to contact GitHub Releases.";
                            _shihabUpdFeedbackLbl.ForeColor = ShihabThemePalette.GetMehediAccentRed();
                            _shihabUpdFeedbackLbl.Text = "Check failed: " + errMsg;
                            MessageBox.Show(this, "Could not check GitHub Releases:\r\n" + errMsg, "Update Check", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                        }
                        else if (updRes.UpdateAvailable)
                        {
                            _shihabUpdFeedbackLbl.ForeColor = ShihabThemePalette.GetMehediAccentGreen();
                            _shihabUpdFeedbackLbl.Text = string.Format("Update available: v{0} (Last Check: {1})", updRes.LatestVersion, utcStamp);
                            using (ShihabAutoUpdateDialog dlg = new ShihabAutoUpdateDialog(
                                updRes,
                                _shihabConfig,
                                _mehediStore,
                                _shihabCleanExitCallback,
                                _shihabPrepareForSwitchCallback))
                            {
                                dlg.ShowDialog(this);
                                if (dlg.SwitchAppliedAndRestarting)
                                {
                                    DialogResult = DialogResult.Cancel;
                                    Close();
                                    return;
                                }
                            }
                            RefreshUpdatesStatusBannerUi();
                        }
                        else
                        {
                            string curVer = ShihabAutoUpdater.GetCurrentAppVersion();
                            _shihabUpdFeedbackLbl.ForeColor = ShihabThemePalette.GetMehediAccentGreen();
                            _shihabUpdFeedbackLbl.Text = string.Format("Up to date (v{0})  |  Last Check: {1}", curVer, utcStamp);
                            MessageBox.Show(this, "You are running the latest version of MHS Download Manager (v" + curVer + ").", "Up to Date", MessageBoxButtons.OK, MessageBoxIcon.Information);
                        }
                    });
                }
                catch { }
            });
        }

        private void RunCleanStagingFromOptions()
        {
            string dataDir = ResolveUpdatesDataDirectory();
            ShihabUpdateCleanupReport report = ShihabAutoUpdater.TidyOldUpdateArtifacts(ShihabProcessAndPathSafety.CurrentExePath, dataDir);
            long remaining = ShihabAutoUpdater.MeasureUpdateStagingBytes(ShihabProcessAndPathSafety.CurrentExePath, dataDir);
            RefreshUpdatesStatusBannerUi();

            int removedFiles = report != null ? report.FilesRemoved : 0;
            int removedDirs = report != null ? report.DirsRemoved : 0;
            long reclaimed = report != null ? report.BytesReclaimed : 0L;
            if (removedFiles > 0 || removedDirs > 0 || reclaimed > 0L)
            {
                _shihabUpdFeedbackLbl.ForeColor = ShihabThemePalette.GetMehediAccentGreen();
                _shihabUpdFeedbackLbl.Text = string.Format("Cleaned {0} file(s), {1} folder(s) ({2} reclaimed). Remaining staging: {3}.",
                    removedFiles,
                    removedDirs,
                    ShihabFormatHelpers.FormatMehediBytes(reclaimed),
                    ShihabFormatHelpers.FormatMehediBytes(remaining));
            }
            else
            {
                _shihabUpdFeedbackLbl.ForeColor = _mutedColor;
                _shihabUpdFeedbackLbl.Text = string.Format("Update staging is already clean (0 B reclaimed). Staging: {0}.",
                    ShihabFormatHelpers.FormatMehediBytes(remaining));
            }
        }

        private void RunResetSkippedVersionFromOptions()
        {
            string dataDir = ResolveUpdatesDataDirectory();
            _shihabConfig.ShihabSkippedUpdateVersion = "";
            if (_mehediStore != null)
            {
                _mehediStore.SaveMehediConfig(_shihabConfig);
            }
            ShihabAutoUpdater.ResetNotificationCooldown(dataDir);
            RefreshUpdatesStatusBannerUi();
            _shihabUpdFeedbackLbl.ForeColor = ShihabThemePalette.GetMehediAccentGreen();
            _shihabUpdFeedbackLbl.Text = "Skipped version and update notification cooldown reset cleanly.";
        }

        private void BeginLoadReleaseCatalogAsync(bool userInitiated)
        {
            if (_shihabVersionsListView == null || _shihabVersionsListView.IsDisposed || !IsHandleCreated) return;

            if (_shihabCatalogCts != null)
            {
                try { _shihabCatalogCts.Cancel(); } catch { }
                try { _shihabCatalogCts.Dispose(); } catch { }
                _shihabCatalogCts = null;
            }
            _shihabCatalogCts = new CancellationTokenSource();
            CancellationToken ct = _shihabCatalogCts.Token;
            int gen = ++_shihabCatalogLoadGen;
            _shihabCatalogLoading = true;

            if (_shihabRefreshVersionsBtn != null)
            {
                _shihabRefreshVersionsBtn.Enabled = false;
                _shihabRefreshVersionsBtn.Text = "Refreshing...";
            }
            _shihabCatalogStatusLbl.ForeColor = _mutedColor;
            _shihabCatalogStatusLbl.Text = "Loading GitHub Releases catalog...";

            MehediAppConfiguration queryCfg = BuildUpdaterQueryConfigCopy();
            bool includePre = queryCfg.ShihabUpdateIncludePrereleases;

            ShihabAutoUpdater.ListReleasesAsync(queryCfg, includePre, ct).ContinueWith(delegate(Task<ShihabReleaseCatalogResult> t)
            {
                ShihabReleaseCatalogResult catRes = null;
                string faultErr = "";
                if (t.IsCanceled)
                {
                    return;
                }
                if (t.IsFaulted)
                {
                    faultErr = t.Exception != null && t.Exception.InnerException != null
                        ? t.Exception.InnerException.Message
                        : "Failed to query GitHub Releases.";
                }
                else
                {
                    catRes = t.Result;
                }

                if (IsDisposed || !IsHandleCreated) return;
                try
                {
                    BeginInvoke((Action)delegate
                    {
                        if (IsDisposed || gen != _shihabCatalogLoadGen) return;
                        _shihabCatalogLoading = false;
                        if (_shihabRefreshVersionsBtn != null)
                        {
                            _shihabRefreshVersionsBtn.Enabled = true;
                            _shihabRefreshVersionsBtn.Text = "Refresh Versions";
                        }

                        if (!string.IsNullOrEmpty(faultErr) || catRes == null || !catRes.Ok)
                        {
                            string errText = !string.IsNullOrEmpty(faultErr)
                                ? faultErr
                                : (catRes != null && !string.IsNullOrWhiteSpace(catRes.ErrorMessage) ? catRes.ErrorMessage : "Unable to load GitHub Releases.");
                            _shihabCatalogStatusLbl.ForeColor = ShihabThemePalette.GetMehediAccentRed();
                            _shihabCatalogStatusLbl.Text = "Error loading releases: " + errText;
                            if (userInitiated && _shihabUpdFeedbackLbl != null)
                            {
                                _shihabUpdFeedbackLbl.ForeColor = ShihabThemePalette.GetMehediAccentRed();
                                _shihabUpdFeedbackLbl.Text = "Catalog refresh failed: " + errText;
                            }
                            _shihabPendingQuickRollbackVer = "";
                            return;
                        }

                        PopulateReleaseCatalogListView(catRes);
                        RefreshUpdatesStatusBannerUi();

                        if (!string.IsNullOrWhiteSpace(_shihabPendingQuickRollbackVer))
                        {
                            string pendingVer = _shihabPendingQuickRollbackVer;
                            _shihabPendingQuickRollbackVer = "";
                            TryLaunchQuickRollbackForVersion(pendingVer);
                        }
                    });
                }
                catch { }
            });
        }

        private void PopulateReleaseCatalogListView(ShihabReleaseCatalogResult catRes)
        {
            _shihabCatalogReleases = catRes != null && catRes.Releases != null
                ? new List<ShihabReleaseCatalogEntry>(catRes.Releases)
                : new List<ShihabReleaseCatalogEntry>();

            _shihabVersionsListView.BeginUpdate();
            _shihabVersionsListView.Items.Clear();

            for (int i = 0; i < _shihabCatalogReleases.Count; i++)
            {
                ShihabReleaseCatalogEntry entry = _shihabCatalogReleases[i];
                if (entry == null) continue;

                string verCol = !string.IsNullOrWhiteSpace(entry.TagName) ? entry.TagName : ("v" + entry.Version);
                string statusCol = FormatReleaseStatusBadge(entry);
                string pubCol = FormatPublishedDateShort(entry.PublishedAt);
                string pkgCol = FormatReleasePackageSummary(entry);

                ListViewItem row = new ListViewItem(new string[] { verCol, statusCol, pubCol, pkgCol });
                row.Tag = entry;
                _shihabVersionsListView.Items.Add(row);
            }
            _shihabVersionsListView.EndUpdate();

            if (_shihabCatalogReleases.Count == 0)
            {
                _shihabCatalogStatusLbl.ForeColor = _mutedColor;
                _shihabCatalogStatusLbl.Text = !string.IsNullOrWhiteSpace(catRes.ErrorMessage)
                    ? catRes.ErrorMessage
                    : "No published GitHub releases available.";
            }
            else
            {
                string modeName = catRes.InstallMode == ShihabAppInstallMode.InstalledSetup ? "Installed Setup" : "Portable x64";
                _shihabCatalogStatusLbl.ForeColor = _mutedColor;
                _shihabCatalogStatusLbl.Text = string.Format("Loaded {0} release(s) for {1}. Select a release below to upgrade, rollback, or reinstall.",
                    _shihabCatalogReleases.Count,
                    modeName);
                if (_shihabVersionsListView.Items.Count > 0)
                {
                    _shihabVersionsListView.Items[0].Selected = true;
                }
            }
            UpdateSelectedReleaseDetailStrip();
        }

        private static string FormatReleaseStatusBadge(ShihabReleaseCatalogEntry entry)
        {
            if (entry == null) return "";
            List<string> tags = new List<string>();
            if (entry.IsCurrent) tags.Add("Current");
            if (entry.IsLatest) tags.Add("Latest");
            if (entry.IsPrerelease) tags.Add("Pre-release");
            if (tags.Count == 0)
            {
                if (entry.Direction == ShihabVersionSwitchDirection.Upgrade) tags.Add("Upgrade");
                else if (entry.Direction == ShihabVersionSwitchDirection.Rollback) tags.Add("Rollback");
                else tags.Add("Release");
            }
            return string.Join(" \u2022 ", tags.ToArray());
        }

        private static string FormatPublishedDateShort(string publishedIso)
        {
            if (string.IsNullOrWhiteSpace(publishedIso)) return "\u2014";
            DateTime parsed;
            if (DateTime.TryParse(publishedIso.Trim(), CultureInfo.InvariantCulture, DateTimeStyles.RoundtripKind, out parsed))
            {
                return parsed.ToLocalTime().ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);
            }
            string raw = publishedIso.Trim();
            return raw.Length >= 10 ? raw.Substring(0, 10) : raw;
        }

        private static string FormatReleasePackageSummary(ShihabReleaseCatalogEntry entry)
        {
            if (entry == null) return "Unavailable";
            string modeLabel = entry.InstallMode == ShihabAppInstallMode.InstalledSetup ? "Setup" : "Portable";
            if (entry.PrimaryAsset == null)
            {
                return "No " + modeLabel + " asset";
            }
            string sizeStr = entry.PrimaryAsset.Size > 0
                ? (" (" + ShihabFormatHelpers.FormatMehediBytes(entry.PrimaryAsset.Size) + ")")
                : "";
            string shaTag = entry.HasVerifiedChecksumSource() ? " \u2713 SHA-256" : " (No SHA-256)";
            return modeLabel + sizeStr + shaTag;
        }

        private static string FormatNotesSnippet(string rawNotes)
        {
            if (string.IsNullOrWhiteSpace(rawNotes))
            {
                return "No release notes provided for this version.";
            }
            string cleaned = rawNotes.Replace("\r\n", "\n").Replace("\r", "\n");
            string[] lines = cleaned.Split(new char[] { '\n' }, StringSplitOptions.RemoveEmptyEntries);
            List<string> compact = new List<string>();
            for (int i = 0; i < lines.Length && compact.Count < 3; i++)
            {
                string ln = lines[i].Trim().TrimStart('#', '*', '-', ' ', '\t');
                if (string.IsNullOrWhiteSpace(ln)) continue;
                compact.Add(ln);
            }
            string joined = string.Join("  \u2022  ", compact.ToArray());
            if (joined.Length > 220)
            {
                joined = joined.Substring(0, 217).TrimEnd() + "...";
            }
            return string.IsNullOrWhiteSpace(joined) ? "No release notes provided for this version." : joined;
        }

        private ShihabReleaseCatalogEntry GetSelectedCatalogEntry()
        {
            if (_shihabVersionsListView == null || _shihabVersionsListView.SelectedItems.Count == 0)
            {
                return null;
            }
            return _shihabVersionsListView.SelectedItems[0].Tag as ShihabReleaseCatalogEntry;
        }

        private string ResolveLatestCatalogVersion()
        {
            if (_shihabCatalogReleases == null || _shihabCatalogReleases.Count == 0)
            {
                return "";
            }
            string best = "";
            for (int i = 0; i < _shihabCatalogReleases.Count; i++)
            {
                ShihabReleaseCatalogEntry e = _shihabCatalogReleases[i];
                if (e == null || string.IsNullOrWhiteSpace(e.Version)) continue;
                if (e.IsLatest) return e.Version;
                if (string.IsNullOrEmpty(best) || ShihabAutoUpdater.CompareSemVer(e.Version, best) > 0)
                {
                    best = e.Version;
                }
            }
            return best;
        }

        private void UpdateSelectedReleaseDetailStrip()
        {
            ShihabReleaseCatalogEntry entry = GetSelectedCatalogEntry();
            if (entry == null)
            {
                _shihabSelTitleLbl.Text = "Select a release above to inspect details.";
                _shihabSelShaLbl.Text = "";
                _shihabSelShaLbl.ForeColor = _mutedColor;
                _shihabSelNotesLbl.Text = "Choose any official GitHub release to upgrade, rollback, or reinstall safely.";
                _shihabOpenGhNotesBtn.Enabled = false;
                _shihabSwitchVersionBtn.Text = "Select a Version";
                _shihabSwitchVersionBtn.Enabled = false;
                ApplyStyledButtonColors(_shihabSwitchVersionBtn, _surfColor, _mutedColor);
                return;
            }

            string title = !string.IsNullOrWhiteSpace(entry.ReleaseTitle)
                ? entry.ReleaseTitle
                : ("MHS Download Manager " + (!string.IsNullOrWhiteSpace(entry.TagName) ? entry.TagName : ("v" + entry.Version)));
            _shihabSelTitleLbl.Text = title;
            _shihabSelNotesLbl.Text = FormatNotesSnippet(entry.ReleaseNotes);

            bool hasAsset = entry.PrimaryAsset != null && !string.IsNullOrWhiteSpace(entry.PrimaryAsset.BrowserDownloadUrl);
            bool hasSha = entry.HasVerifiedChecksumSource();
            if (hasSha)
            {
                _shihabSelShaLbl.Text = "SHA-256 Verified";
                _shihabSelShaLbl.ForeColor = ShihabThemePalette.GetMehediAccentGreen();
            }
            else
            {
                _shihabSelShaLbl.Text = "Missing SHA-256";
                _shihabSelShaLbl.ForeColor = ShihabThemePalette.GetMehediAccentRed();
            }

            Uri validGhUri;
            _shihabOpenGhNotesBtn.Enabled = ShihabAutoUpdateDialog.TryValidateOfficialReleaseNotesUrl(entry.HtmlUrl, out validGhUri);

            string actionText;
            if (entry.Direction == ShihabVersionSwitchDirection.Rollback)
            {
                actionText = "Rollback to v" + entry.Version;
            }
            else if (entry.Direction == ShihabVersionSwitchDirection.Reinstall)
            {
                actionText = "Reinstall v" + entry.Version;
            }
            else
            {
                actionText = "Upgrade to v" + entry.Version;
            }

            if (hasAsset && hasSha)
            {
                _shihabSwitchVersionBtn.Text = actionText;
                _shihabSwitchVersionBtn.Enabled = true;
                ApplyStyledButtonColors(_shihabSwitchVersionBtn, ShihabAutoUpdateDialog.GetDirectionButtonBackColor(entry.Direction), Color.White);
            }
            else
            {
                string modeLabel = entry.InstallMode == ShihabAppInstallMode.InstalledSetup ? "Setup" : "Portable";
                _shihabSwitchVersionBtn.Text = !hasAsset
                    ? ("No " + modeLabel + " Asset for v" + entry.Version)
                    : ("Blocked (Missing SHA-256)");
                _shihabSwitchVersionBtn.Enabled = false;
                ApplyStyledButtonColors(_shihabSwitchVersionBtn, _surfColor, _mutedColor);
            }
        }

        private void OpenSelectedReleaseGitHubNotes()
        {
            ShihabReleaseCatalogEntry entry = GetSelectedCatalogEntry();
            if (entry == null) return;
            Uri safeUri;
            if (!ShihabAutoUpdateDialog.TryValidateOfficialReleaseNotesUrl(entry.HtmlUrl, out safeUri))
            {
                MessageBox.Show(
                    this,
                    "Refused to open untrusted release URL. Only official https://github.com/sshihabb007/MHS-DOWNLOAD-MANAGER/releases links are permitted.",
                    "Release Notes",
                    MessageBoxButtons.OK,
                    MessageBoxIcon.Warning);
                return;
            }
            try
            {
                using (Process p = Process.Start(new ProcessStartInfo(safeUri.AbsoluteUri) { UseShellExecute = true }))
                {
                }
            }
            catch (Exception ex)
            {
                MessageBox.Show(this, "Could not open browser: " + ex.Message, "Release Notes", MessageBoxButtons.OK, MessageBoxIcon.Warning);
            }
        }

        private void HandleSwitchSelectedVersionClick()
        {
            ShihabReleaseCatalogEntry entry = GetSelectedCatalogEntry();
            if (entry == null) return;
            ConfirmAndLaunchVersionSwitch(entry, entry.Direction);
        }

        private void HandleQuickRollbackClick()
        {
            if (string.IsNullOrWhiteSpace(_shihabQuickRollbackTargetVer)) return;
            if (_shihabCatalogLoading)
            {
                _shihabPendingQuickRollbackVer = _shihabQuickRollbackTargetVer;
                _shihabCatalogStatusLbl.Text = "Waiting for GitHub Releases catalog to finish loading...";
                return;
            }
            if (_shihabCatalogReleases == null || _shihabCatalogReleases.Count == 0)
            {
                _shihabPendingQuickRollbackVer = _shihabQuickRollbackTargetVer;
                BeginLoadReleaseCatalogAsync(true);
                return;
            }
            TryLaunchQuickRollbackForVersion(_shihabQuickRollbackTargetVer);
        }

        private void TryLaunchQuickRollbackForVersion(string targetVersion)
        {
            string normTarget = ShihabAutoUpdater.NormalizeVersionString(targetVersion);
            ShihabReleaseCatalogEntry match = null;
            if (_shihabCatalogReleases != null)
            {
                for (int i = 0; i < _shihabCatalogReleases.Count; i++)
                {
                    ShihabReleaseCatalogEntry cand = _shihabCatalogReleases[i];
                    if (cand != null && ShihabAutoUpdater.CompareSemVer(cand.Version, normTarget) == 0)
                    {
                        match = cand;
                        break;
                    }
                }
            }

            if (match == null)
            {
                MessageBox.Show(
                    this,
                    string.Format("Previous version v{0} was not found in the loaded GitHub Releases catalog.\r\nTry enabling pre-releases or clicking 'Refresh Versions'.", normTarget),
                    "Quick Rollback",
                    MessageBoxButtons.OK,
                    MessageBoxIcon.Information);
                return;
            }

            string curVer = ShihabAutoUpdater.GetCurrentAppVersion();
            int cmp = ShihabAutoUpdater.CompareSemVer(match.Version, curVer);
            ShihabVersionSwitchDirection dir = cmp < 0
                ? ShihabVersionSwitchDirection.Rollback
                : (cmp > 0 ? ShihabVersionSwitchDirection.Upgrade : ShihabVersionSwitchDirection.Reinstall);

            ConfirmAndLaunchVersionSwitch(match, dir);
        }

        private void ConfirmAndLaunchVersionSwitch(ShihabReleaseCatalogEntry entry, ShihabVersionSwitchDirection direction)
        {
            if (entry == null) return;
            if (entry.PrimaryAsset == null || !entry.HasVerifiedChecksumSource())
            {
                string modeName = entry.InstallMode == ShihabAppInstallMode.InstalledSetup ? "Installed Setup" : "Portable x64";
                MessageBox.Show(
                    this,
                    string.Format("Cannot switch to v{0}: release does not have a verified {1} package with SHA-256 checksum.", entry.Version, modeName),
                    "Version Switch Blocked",
                    MessageBoxButtons.OK,
                    MessageBoxIcon.Warning);
                return;
            }

            if (!ShowVersionSwitchConfirmationDialog(entry, direction, _shihabUpdatesTabDark))
            {
                return;
            }

            string latestKnown = ResolveLatestCatalogVersion();
            using (ShihabAutoUpdateDialog dlg = new ShihabAutoUpdateDialog(
                entry,
                direction,
                _shihabConfig,
                _mehediStore,
                _shihabCleanExitCallback,
                _shihabPrepareForSwitchCallback,
                latestKnown))
            {
                dlg.ShowDialog(this);
                if (dlg.SwitchAppliedAndRestarting)
                {
                    DialogResult = DialogResult.Cancel;
                    Close();
                    return;
                }
            }
            RefreshUpdatesStatusBannerUi();
        }

        private bool ShowVersionSwitchConfirmationDialog(
            ShihabReleaseCatalogEntry entry,
            ShihabVersionSwitchDirection direction,
            bool shihabDark)
        {
            string currentVer = ShihabAutoUpdater.GetCurrentAppVersion();
            string targetVer = entry.Version;
            string badgeText = ShihabAutoUpdateDialog.GetDirectionBadgeText(direction);
            Color badgeBg = ShihabAutoUpdateDialog.GetDirectionButtonBackColor(direction);
            string modeLabel = entry.InstallMode == ShihabAppInstallMode.InstalledSetup ? "Installed Setup" : "Portable x64";
            string assetSize = (entry.PrimaryAsset != null && entry.PrimaryAsset.Size > 0)
                ? (" (" + ShihabFormatHelpers.FormatMehediBytes(entry.PrimaryAsset.Size) + ")")
                : "";
            bool isLegacyTarget = ShihabAutoUpdater.CompareSemVer(targetVer, "1.3.0") < 0;

            using (Form dlg = CreateMehediSubModal(
                string.Format("Confirm Version {0} \u2014 MHS Download Manager", badgeText),
                new Size(536, 408),
                shihabDark))
            {
                dlg.ClientSize = new Size(520, 368);
                Color surf = ShihabThemePalette.GetShihabSurfaceBg(shihabDark);
                Color muted = ShihabThemePalette.GetMehediMutedText(shihabDark);

                Panel hdr = new Panel
                {
                    Dock = DockStyle.Top,
                    Height = 64,
                    BackColor = ShihabThemePalette.GetShihabSidebarBg(shihabDark)
                };
                Label badgeLbl = new Label
                {
                    Text = badgeText,
                    Location = new Point(16, 18),
                    Size = new Size(92, 26),
                    TextAlign = ContentAlignment.MiddleCenter,
                    BackColor = badgeBg,
                    ForeColor = Color.White,
                    Font = ShihabThemePalette.UiBold88Font
                };
                Label transitionLbl = new Label
                {
                    Text = string.Format("v{0}   \u2192   v{1}", currentVer, targetVer),
                    Location = new Point(120, 12),
                    Size = new Size(390, 22),
                    AutoEllipsis = true,
                    Font = ShihabThemePalette.UiBold94Font,
                    ForeColor = dlg.ForeColor
                };
                Label modeSubLbl = new Label
                {
                    Text = string.Format("Mode: {0}  \u2022  Package: {1}{2}",
                        modeLabel,
                        entry.PrimaryAsset != null ? entry.PrimaryAsset.Name : "Official Binary",
                        assetSize),
                    Location = new Point(120, 36),
                    Size = new Size(390, 18),
                    AutoEllipsis = true,
                    ForeColor = muted
                };
                hdr.Controls.AddRange(new Control[] { badgeLbl, transitionLbl, modeSubLbl });

                Panel infoCard = new Panel
                {
                    Location = new Point(16, 78),
                    Size = new Size(488, 228),
                    BackColor = surf,
                    BorderStyle = BorderStyle.FixedSingle
                };

                Label secGuaranteeLbl = new Label
                {
                    Text = "\u2022 SHA-256 & Origin Security: Package is downloaded exclusively over HTTPS from GitHub Releases and verified against SHA256SUMS.txt over a read-locked handle before applying.",
                    Location = new Point(12, 12),
                    Size = new Size(462, 46),
                    ForeColor = dlg.ForeColor
                };
                Label zeroBloatLbl = new Label
                {
                    Text = "\u2022 Zero-Bloat Cleanup: Active transfers will pause and flush state safely. Old binaries and temporary staging folders are cleaned automatically (0 B left behind).",
                    Location = new Point(12, 64),
                    Size = new Size(462, 42),
                    ForeColor = dlg.ForeColor
                };

                string cadenceNote = direction == ShihabVersionSwitchDirection.Rollback
                    ? "\u2022 Rollback Notification Policy: After rolling back, automatic update notifications stay silent for current/older versions and notify you only ONCE when a brand-new GitHub release is published."
                    : "\u2022 Update Cadence: Latest-track automatic notifications run at most once every 4 days. Rolling back later switches to 1x-per-new-release notifications.";
                Label rollbackPolicyLbl = new Label
                {
                    Text = cadenceNote,
                    Location = new Point(12, 112),
                    Size = new Size(462, 48),
                    ForeColor = direction == ShihabVersionSwitchDirection.Rollback
                        ? ShihabThemePalette.GetShihabAccentAmber()
                        : muted
                };

                string legacyNote = isLegacyTarget && entry.InstallMode == ShihabAppInstallMode.InstalledSetup
                    ? "\u2022 Legacy Setup (< v1.3.0) Cleanup Note: Older Setup installers do not support --shihab-cleanup-stage, so staging cleanup is scheduled via Windows MoveFileEx on reboot (and cleared on next launch)."
                    : (isLegacyTarget
                        ? "\u2022 Legacy Target (< v1.3.0) Note: Portable swap purges staging immediately (0 B) and records skipped baseline so older binaries will not nag. (Setup installs < v1.3.0 use Windows MoveFileEx reboot cleanup.)"
                        : "\u2022 Setup Cleanup Note: Releases >= v1.3.0 clean update staging immediately via --shihab-cleanup-stage; legacy < v1.3.0 Setup installers use Windows MoveFileEx reboot cleanup.");
                Label legacySetupLbl = new Label
                {
                    Text = legacyNote,
                    Location = new Point(12, 166),
                    Size = new Size(462, 50),
                    ForeColor = muted
                };

                infoCard.Controls.AddRange(new Control[]
                {
                    secGuaranteeLbl, zeroBloatLbl, rollbackPolicyLbl, legacySetupLbl
                });

                Button confirmBtn = ShihabThemePalette.CreateMehediStyledButton("Confirm & Switch Now", badgeBg, Color.White, 186);
                confirmBtn.Location = new Point(210, 322);
                confirmBtn.DialogResult = DialogResult.OK;

                Button cancelBtn = ShihabThemePalette.CreateMehediStyledButton("Cancel", surf, dlg.ForeColor, 100);
                cancelBtn.Location = new Point(404, 322);
                cancelBtn.DialogResult = DialogResult.Cancel;

                dlg.AcceptButton = confirmBtn;
                dlg.CancelButton = cancelBtn;
                dlg.Controls.AddRange(new Control[] { hdr, infoCard, confirmBtn, cancelBtn });
                return dlg.ShowDialog(this) == DialogResult.OK;
            }
        }
    }
}

