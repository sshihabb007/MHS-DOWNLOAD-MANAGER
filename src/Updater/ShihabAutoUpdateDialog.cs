using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using ShihabMehediShared;

namespace ShihabMehediIDM
{
    public sealed class ShihabAutoUpdateDialog : Form
    {
        private readonly ShihabUpdateCheckResult _updateInfo;
        private readonly ShihabReleaseCatalogEntry _explicitEntry;
        private readonly ShihabUpdateIntentKind _intentKind;
        private readonly ShihabVersionSwitchDirection _direction;
        private readonly string _targetTag;
        private readonly string _targetVersion;
        private readonly string _currentVersion;
        private readonly string _latestKnownVersion;
        private readonly bool _isExplicitSwitch;
        private readonly bool _darkMode;
        private readonly MehediAppConfiguration _config;
        private readonly ShihabStateStore _store;
        private readonly Action _cleanExitCallback;
        private readonly Action _prepareForSwitchCallback;
        private readonly string _secondaryIdleText;
        private readonly string _primaryActionText;

        private CancellationTokenSource _downloadCts;
        private bool _isDownloading;
        private bool _isApplying;

        public bool SwitchAppliedAndRestarting { get; private set; }
        public ShihabUpdateIntentKind IntentKind { get { return _intentKind; } }
        public ShihabVersionSwitchDirection SwitchDirection { get { return _direction; } }
        public string TargetTag { get { return _targetTag; } }
        public string TargetVersion { get { return _targetVersion; } }

        private readonly Panel _progressFillPanel;
        private readonly Panel _progressTrackPanel;
        private readonly Label _statusLabel;
        private readonly Button _updateNowBtn;
        private readonly Button _laterBtn;
        private readonly Button _skipBtn;
        private readonly PictureBox _iconBox;
        private readonly Font _baseFont;
        private readonly Font _titleFont;
        private readonly Font _subFont;
        private readonly Font _notesFont;

        public ShihabAutoUpdateDialog(
            ShihabUpdateCheckResult updateInfo,
            MehediAppConfiguration config,
            ShihabStateStore store,
            Action cleanExitCallback,
            Action prepareForSwitchCallback = null)
            : this(
                updateInfo,
                null,
                ShihabUpdateIntentKind.AutomaticUpgrade,
                ShihabVersionSwitchDirection.Upgrade,
                config,
                store,
                cleanExitCallback,
                prepareForSwitchCallback,
                null)
        {
        }

        public ShihabAutoUpdateDialog(
            ShihabReleaseCatalogEntry catalogEntry,
            ShihabVersionSwitchDirection direction,
            MehediAppConfiguration config,
            ShihabStateStore store,
            Action cleanExitCallback,
            Action prepareForSwitchCallback = null,
            string latestKnownVersion = null)
            : this(
                catalogEntry != null ? catalogEntry.ToUpdateCheckResult(ShihabAutoUpdater.GetCurrentAppVersion()) : new ShihabUpdateCheckResult(),
                catalogEntry,
                ShihabUpdateIntentKind.ExplicitVersionSwitch,
                direction,
                config,
                store,
                cleanExitCallback,
                prepareForSwitchCallback,
                latestKnownVersion)
        {
        }

        public static ShihabAutoUpdateDialog ForVersionSwitch(
            ShihabReleaseCatalogEntry catalogEntry,
            ShihabVersionSwitchDirection direction,
            MehediAppConfiguration config,
            ShihabStateStore store,
            Action cleanExitCallback,
            Action prepareForSwitchCallback = null,
            string latestKnownVersion = null)
        {
            return new ShihabAutoUpdateDialog(
                catalogEntry,
                direction,
                config,
                store,
                cleanExitCallback,
                prepareForSwitchCallback,
                latestKnownVersion);
        }

        private ShihabAutoUpdateDialog(
            ShihabUpdateCheckResult updateInfo,
            ShihabReleaseCatalogEntry explicitEntry,
            ShihabUpdateIntentKind intentKind,
            ShihabVersionSwitchDirection direction,
            MehediAppConfiguration config,
            ShihabStateStore store,
            Action cleanExitCallback,
            Action prepareForSwitchCallback,
            string latestKnownVersion)
        {
            _updateInfo = updateInfo ?? new ShihabUpdateCheckResult();
            _explicitEntry = explicitEntry;
            _intentKind = intentKind;
            _isExplicitSwitch = intentKind == ShihabUpdateIntentKind.ExplicitVersionSwitch;
            _config = config;
            _store = store;
            _cleanExitCallback = cleanExitCallback;
            _prepareForSwitchCallback = prepareForSwitchCallback;
            _currentVersion = !string.IsNullOrWhiteSpace(_updateInfo.CurrentVersion)
                ? ShihabAutoUpdater.NormalizeVersionString(_updateInfo.CurrentVersion)
                : ShihabAutoUpdater.GetCurrentAppVersion();

            string rawTargetVer = _explicitEntry != null && !string.IsNullOrWhiteSpace(_explicitEntry.Version)
                ? _explicitEntry.Version
                : (!string.IsNullOrWhiteSpace(_updateInfo.LatestVersion) ? _updateInfo.LatestVersion : _updateInfo.TagName);
            _targetVersion = ShihabAutoUpdater.NormalizeVersionString(rawTargetVer);

            string rawTag = _explicitEntry != null && !string.IsNullOrWhiteSpace(_explicitEntry.TagName)
                ? _explicitEntry.TagName.Trim()
                : (!string.IsNullOrWhiteSpace(_updateInfo.TagName) ? _updateInfo.TagName.Trim() : ("v" + _targetVersion));
            _targetTag = rawTag;

            if (_isExplicitSwitch)
            {
                _direction = direction;
            }
            else
            {
                int cmp = ShihabAutoUpdater.CompareSemVer(_targetVersion, _currentVersion);
                _direction = cmp < 0
                    ? ShihabVersionSwitchDirection.Rollback
                    : (cmp == 0 ? ShihabVersionSwitchDirection.Reinstall : ShihabVersionSwitchDirection.Upgrade);
            }

            if (!string.IsNullOrWhiteSpace(latestKnownVersion))
            {
                _latestKnownVersion = ShihabAutoUpdater.NormalizeVersionString(latestKnownVersion);
            }
            else if (!_isExplicitSwitch)
            {
                _latestKnownVersion = _targetVersion;
            }
            else if (_explicitEntry != null && _explicitEntry.IsLatest)
            {
                _latestKnownVersion = _targetVersion;
            }
            else
            {
                _latestKnownVersion = "";
            }

            bool dark = config == null || config.ShihabDarkMode;
            _darkMode = dark;

            Color accentColor = GetDirectionAccentColor(_direction);
            Color primaryBtnBg = GetDirectionButtonBackColor(_direction);
            string directionLabel = GetDirectionBadgeText(_direction);

            if (_isExplicitSwitch)
            {
                if (_direction == ShihabVersionSwitchDirection.Rollback)
                {
                    Text = string.Format("Rollback to v{0} \u2014 MHS Download Manager", _targetVersion);
                    _primaryActionText = "Rollback & Restart Now";
                }
                else if (_direction == ShihabVersionSwitchDirection.Reinstall)
                {
                    Text = string.Format("Reinstall v{0} \u2014 MHS Download Manager", _targetVersion);
                    _primaryActionText = "Reinstall & Restart Now";
                }
                else
                {
                    Text = string.Format("Upgrade to v{0} \u2014 MHS Download Manager", _targetVersion);
                    _primaryActionText = "Upgrade & Restart Now";
                }
                _secondaryIdleText = "Close";
            }
            else
            {
                Text = "Software Update Available \u2014 MHS Download Manager";
                _primaryActionText = "Update & Restart Now";
                _secondaryIdleText = "Remind Me Later";
            }

            ClientSize = new Size(620, 448);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false;
            MinimizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            TopMost = true;
            BackColor = ShihabThemePalette.GetMehediWindowBg(dark);
            ForeColor = ShihabThemePalette.GetShihabPrimaryText(dark);
            _baseFont = new Font("Segoe UI", 9.2f);
            _titleFont = new Font("Segoe UI Semibold", 11.2f);
            _subFont = new Font("Segoe UI Semibold", 9f);
            _notesFont = new Font("Consolas", 9f);
            Font = _baseFont;
            Icon = ShihabThemePalette.CreateShihabAppIcon();
            ShihabThemePalette.ApplyMehediNativeDarkFrame(this, dark);
            Shown += delegate { try { Activate(); BringToFront(); } catch { } };

            Panel header = new Panel
            {
                Dock = DockStyle.Top,
                Height = 76,
                BackColor = ShihabThemePalette.GetShihabSidebarBg(dark)
            };
            _iconBox = new PictureBox
            {
                Image = ShihabThemePalette.CreateMehediLogoBitmap(46),
                Location = new Point(18, 15),
                Size = new Size(46, 46),
                SizeMode = PictureBoxSizeMode.StretchImage
            };

            string bannerHeadline;
            if (!_isExplicitSwitch)
            {
                bannerHeadline = "A New Version of MHS Download Manager is Ready!";
            }
            else if (_direction == ShihabVersionSwitchDirection.Rollback)
            {
                bannerHeadline = string.Format("Rollback MHS Download Manager to v{0}", _targetVersion);
            }
            else if (_direction == ShihabVersionSwitchDirection.Reinstall)
            {
                bannerHeadline = string.Format("Reinstall MHS Download Manager v{0}", _targetVersion);
            }
            else
            {
                bannerHeadline = string.Format("Upgrade MHS Download Manager to v{0}", _targetVersion);
            }

            Label titleLbl = new Label
            {
                Text = bannerHeadline,
                Location = new Point(76, 13),
                Size = new Size(528, 24),
                AutoEllipsis = true,
                Font = _titleFont,
                ForeColor = accentColor
            };

            string modeBadge = _updateInfo.InstallMode == ShihabAppInstallMode.InstalledSetup ? "Installed Setup" : "Portable x64";
            string sizeBadge = (_updateInfo.PrimaryAsset != null && _updateInfo.PrimaryAsset.Size > 0)
                ? ("  \u2022  " + ShihabFormatHelpers.FormatMehediBytes(_updateInfo.PrimaryAsset.Size))
                : "";
            string subtitleText = _isExplicitSwitch
                ? string.Format("Current: v{0}   \u2192   Target: v{1}   ({2}  \u2022  {3}{4})",
                    _currentVersion, _targetVersion, directionLabel, modeBadge, sizeBadge)
                : string.Format("Installed: v{0}   \u2192   Latest: v{1}   ({2}{3})",
                    _currentVersion, _targetVersion, modeBadge, sizeBadge);

            Label verSubLbl = new Label
            {
                Text = subtitleText,
                Location = new Point(77, 42),
                Size = new Size(526, 20),
                AutoEllipsis = true,
                Font = _subFont,
                ForeColor = ShihabThemePalette.GetMehediMutedText(dark)
            };
            header.Controls.AddRange(new Control[] { _iconBox, titleLbl, verSubLbl });

            string releaseLabel = string.IsNullOrWhiteSpace(_updateInfo.ReleaseTitle)
                ? ("v" + _targetVersion)
                : _updateInfo.ReleaseTitle;
            Label notesHdr = new Label
            {
                Text = (_isExplicitSwitch ? "Release Notes for " : "What's New in ") + releaseLabel + ":",
                Location = new Point(18, 88),
                Size = new Size(418, 20),
                AutoEllipsis = true,
                Font = _subFont
            };
            LinkLabel ghLink = new LinkLabel
            {
                Text = "View Release on GitHub \u2197",
                Location = new Point(442, 88),
                AutoSize = true,
                LinkColor = ShihabThemePalette.GetMehediAccentCyan()
            };
            Uri initialSafeReleaseUri;
            bool hasValidReleaseLink = TryValidateOfficialReleaseNotesUrl(_updateInfo.HtmlUrl, out initialSafeReleaseUri);
            ghLink.Enabled = hasValidReleaseLink;
            ghLink.LinkClicked += delegate
            {
                try
                {
                    Uri safeUri;
                    if (TryValidateOfficialReleaseNotesUrl(_updateInfo.HtmlUrl, out safeUri))
                    {
                        using (Process p = Process.Start(new ProcessStartInfo(safeUri.AbsoluteUri) { UseShellExecute = true }))
                        {
                        }
                    }
                }
                catch { }
            };

            TextBox notesBox = new TextBox
            {
                Multiline = true,
                ReadOnly = true,
                ScrollBars = ScrollBars.Vertical,
                Location = new Point(18, 114),
                Size = new Size(584, 200),
                BackColor = ShihabThemePalette.GetShihabSurfaceBg(dark),
                ForeColor = ForeColor,
                BorderStyle = BorderStyle.FixedSingle,
                Font = _notesFont,
                Text = string.IsNullOrWhiteSpace(_updateInfo.ReleaseNotes)
                    ? "Verified GitHub release package with SHA-256 cryptographic verification and zero-bloat cleanup."
                    : _updateInfo.ReleaseNotes.Replace("\r\n", "\n").Replace("\n", "\r\n")
            };

            _progressTrackPanel = new Panel
            {
                Location = new Point(18, 326),
                Size = new Size(584, 18),
                BackColor = ShihabThemePalette.GetShihabSurfaceBg(dark),
                BorderStyle = BorderStyle.FixedSingle
            };
            _progressFillPanel = new Panel
            {
                Location = new Point(0, 0),
                Size = new Size(0, 18),
                BackColor = accentColor
            };
            _progressTrackPanel.Controls.Add(_progressFillPanel);

            bool hasVerifiedAssetAndSha = HasVerifiedReleasePackage(_updateInfo, _explicitEntry);
            string initialStatusText;
            Color initialStatusColor;
            if (!hasVerifiedAssetAndSha)
            {
                initialStatusText = _updateInfo.PrimaryAsset == null
                    ? string.Format("No compatible {0} package was found for v{1}.", modeBadge, _targetVersion)
                    : string.Format("Blocked: v{0} is missing a verified SHA-256 checksum source.", _targetVersion);
                initialStatusColor = ShihabThemePalette.GetMehediAccentRed();
            }
            else
            {
                initialStatusText = "SHA-256 verification and zero-bloat cleanup will run automatically before restarting.";
                initialStatusColor = ShihabThemePalette.GetMehediMutedText(dark);
            }

            _statusLabel = new Label
            {
                Text = initialStatusText,
                Location = new Point(18, 350),
                Size = new Size(584, 22),
                AutoEllipsis = true,
                ForeColor = initialStatusColor
            };

            _skipBtn = ShihabThemePalette.CreateMehediStyledButton("Skip This Version", ShihabThemePalette.GetShihabSurfaceBg(dark), ForeColor, 138);
            _skipBtn.Location = new Point(18, 390);
            _skipBtn.Visible = !_isExplicitSwitch;
            _skipBtn.Click += delegate
            {
                if (_isDownloading || _isApplying) return;
                if (_config != null && _store != null)
                {
                    _config.ShihabSkippedUpdateVersion = _targetVersion;
                    _store.SaveMehediConfig(_config);
                }
                DialogResult = DialogResult.Ignore;
                Close();
            };

            _laterBtn = ShihabThemePalette.CreateMehediStyledButton(_secondaryIdleText, ShihabThemePalette.GetShihabSurfaceBg(dark), ForeColor, 138);
            _laterBtn.Location = new Point(260, 390);
            _laterBtn.Click += delegate
            {
                if (_isApplying) return;
                if (_isDownloading && _downloadCts != null)
                {
                    _laterBtn.Enabled = false;
                    _statusLabel.ForeColor = ShihabThemePalette.GetShihabAccentAmber();
                    _statusLabel.Text = "Canceling download...";
                    try { _downloadCts.Cancel(); } catch { }
                    return;
                }
                DialogResult = DialogResult.Cancel;
                Close();
            };

            _updateNowBtn = ShihabThemePalette.CreateMehediStyledButton(_primaryActionText, primaryBtnBg, Color.White, 194);
            _updateNowBtn.Location = new Point(408, 390);
            _updateNowBtn.Enabled = hasVerifiedAssetAndSha;
            _updateNowBtn.Click += delegate { StartOneClickUpdate(); };

            Controls.AddRange(new Control[]
            {
                header, notesHdr, ghLink, notesBox, _progressTrackPanel, _statusLabel,
                _skipBtn, _laterBtn, _updateNowBtn
            });
        }

        internal static bool TryValidateOfficialReleaseNotesUrl(string rawUrl, out Uri validatedUri)
        {
            validatedUri = null;
            Uri parsed;
            if (!ShihabProcessAndPathSafety.TryValidateHttpUrl(rawUrl, true, out parsed))
            {
                return false;
            }
            if (!ShihabProcessAndPathSafety.IsOfficialMhsReleaseHttpsUri(parsed))
            {
                return false;
            }
            if (!string.Equals(parsed.Host, "github.com", StringComparison.OrdinalIgnoreCase))
            {
                return false;
            }
            string path = parsed.AbsolutePath ?? "";
            if (!path.StartsWith("/sshihabb007/MHS-DOWNLOAD-MANAGER/releases", StringComparison.OrdinalIgnoreCase))
            {
                return false;
            }
            validatedUri = parsed;
            return true;
        }

        internal static Color GetDirectionAccentColor(ShihabVersionSwitchDirection direction)
        {
            if (direction == ShihabVersionSwitchDirection.Rollback)
            {
                return ShihabThemePalette.GetShihabAccentAmber();
            }
            if (direction == ShihabVersionSwitchDirection.Reinstall)
            {
                return ShihabThemePalette.GetShihabAccentBlue();
            }
            return ShihabThemePalette.GetMehediAccentGreen();
        }

        internal static Color GetDirectionButtonBackColor(ShihabVersionSwitchDirection direction)
        {
            if (direction == ShihabVersionSwitchDirection.Rollback)
            {
                return Color.FromArgb(186, 112, 0);
            }
            if (direction == ShihabVersionSwitchDirection.Reinstall)
            {
                return ShihabThemePalette.GetShihabAccentBlue();
            }
            return ShihabThemePalette.GetMehediAccentGreen();
        }

        internal static string GetDirectionBadgeText(ShihabVersionSwitchDirection direction)
        {
            if (direction == ShihabVersionSwitchDirection.Rollback) return "ROLLBACK";
            if (direction == ShihabVersionSwitchDirection.Reinstall) return "REINSTALL";
            return "UPGRADE";
        }

        private static bool HasVerifiedReleasePackage(ShihabUpdateCheckResult info, ShihabReleaseCatalogEntry explicitEntry)
        {
            if (explicitEntry != null)
            {
                return explicitEntry.PrimaryAsset != null && explicitEntry.HasVerifiedChecksumSource();
            }
            if (info == null || info.PrimaryAsset == null || string.IsNullOrWhiteSpace(info.PrimaryAsset.BrowserDownloadUrl))
            {
                return false;
            }
            if (info.Sha256SumsAsset != null && !string.IsNullOrWhiteSpace(info.Sha256SumsAsset.BrowserDownloadUrl))
            {
                return true;
            }
            return ShihabAutoUpdater.HasValidInlineSha256Digest(info.PrimaryAsset.Digest);
        }

        private void SafeInvokeUi(Action action)
        {
            if (IsDisposed || Disposing || !IsHandleCreated) return;
            try
            {
                BeginInvoke((Action)delegate
                {
                    if (!IsDisposed && !Disposing)
                    {
                        action();
                    }
                });
            }
            catch { }
        }

        private void SetProgressPercentUi(int percent)
        {
            int clamped = Math.Max(0, Math.Min(100, percent));
            int trackW = _progressTrackPanel.ClientSize.Width;
            _progressFillPanel.Width = (trackW * clamped) / 100;
        }

        private void RestoreIdleButtonsUi(bool enablePrimary)
        {
            _isDownloading = false;
            _isApplying = false;
            _updateNowBtn.Enabled = enablePrimary;
            _skipBtn.Enabled = !_isExplicitSwitch;
            _laterBtn.Enabled = true;
            _laterBtn.Text = _secondaryIdleText;
        }

        private string ResolveDataDirectory()
        {
            return _store != null && !string.IsNullOrWhiteSpace(_store.MehediBaseDirectory)
                ? _store.MehediBaseDirectory
                : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ShihabMehediIDM");
        }

        private void SyncSkippedVersionConfigAfterSwitch(ShihabVersionHistoryFile updatedHistory)
        {
            if (_config == null) return;
            if (_direction == ShihabVersionSwitchDirection.Rollback)
            {
                string baseline = (updatedHistory != null && !string.IsNullOrWhiteSpace(updatedHistory.RollbackBaselineVersion))
                    ? updatedHistory.RollbackBaselineVersion
                    : _currentVersion;
                _config.ShihabSkippedUpdateVersion = baseline ?? "";
            }
            else if (updatedHistory != null && !updatedHistory.RolledBackMode)
            {
                _config.ShihabSkippedUpdateVersion = "";
            }
            else if (_direction == ShihabVersionSwitchDirection.Upgrade &&
                     (string.IsNullOrWhiteSpace(_latestKnownVersion) ||
                      ShihabAutoUpdater.CompareSemVer(_targetVersion, _latestKnownVersion) >= 0))
            {
                _config.ShihabSkippedUpdateVersion = "";
            }

            if (_store != null)
            {
                _store.SaveMehediConfig(_config);
            }
        }

        private void StartOneClickUpdate()
        {
            if (_isDownloading || _isApplying) return;
            _isDownloading = true;
            _updateNowBtn.Enabled = false;
            _skipBtn.Enabled = false;
            _laterBtn.Enabled = true;
            _laterBtn.Text = "Cancel";
            _statusLabel.ForeColor = ShihabThemePalette.GetMehediMutedText(_darkMode);
            _statusLabel.Text = string.Format("Downloading v{0}...", _targetVersion);
            SetProgressPercentUi(4);

            if (_downloadCts != null)
            {
                try { _downloadCts.Dispose(); } catch { }
            }
            _downloadCts = new CancellationTokenSource();
            CancellationToken token = _downloadCts.Token;
            string dataDir = ResolveDataDirectory();
            string targetVer = _targetVersion;
            string targetTag = _targetTag;
            ShihabUpdateIntentKind intentKind = _intentKind;

            Task.Run(delegate
            {
                ShihabUpdateDownloadResult dlRes = null;
                try
                {
                    dlRes = ShihabAutoUpdater.DownloadReleaseWithIntent(
                        _updateInfo,
                        _config,
                        dataDir,
                        intentKind,
                        targetTag,
                        delegate(long got, long total, string msg)
                        {
                            SafeInvokeUi(delegate
                            {
                                string text;
                                int pct;
                                string rawMsg = msg ?? "";
                                if (rawMsg.IndexOf("SHA256SUMS", StringComparison.OrdinalIgnoreCase) >= 0)
                                {
                                    pct = 6;
                                    text = string.Format("Verifying SHA-256 manifest for v{0}...", targetVer);
                                }
                                else if (rawMsg.IndexOf("Verifying SHA-256", StringComparison.OrdinalIgnoreCase) >= 0 ||
                                         rawMsg.IndexOf("SHA-256 verified", StringComparison.OrdinalIgnoreCase) >= 0)
                                {
                                    pct = 84;
                                    text = string.Format("Verifying SHA-256 for v{0}...", targetVer);
                                }
                                else if (total > 0)
                                {
                                    int dlPct = (int)Math.Min(100L, (got * 100L) / total);
                                    pct = 8 + ((dlPct * 72) / 100);
                                    text = string.Format("Downloading v{0} ({1} / {2})...",
                                        targetVer,
                                        ShihabFormatHelpers.FormatMehediBytes(got),
                                        ShihabFormatHelpers.FormatMehediBytes(total));
                                }
                                else
                                {
                                    pct = 45;
                                    text = string.Format("Downloading v{0}...", targetVer);
                                }
                                SetProgressPercentUi(pct);
                                _statusLabel.Text = text;
                            });
                        },
                        token);

                    if (dlRes == null || !dlRes.Ok || dlRes.VerifiedUpdate == null)
                    {
                        bool wasCanceled = token.IsCancellationRequested;
                        string errText = (dlRes != null && !string.IsNullOrWhiteSpace(dlRes.ErrorMessage))
                            ? dlRes.ErrorMessage
                            : (wasCanceled ? "Operation canceled." : "Download or SHA-256 verification failed.");
                        if (dlRes != null)
                        {
                            try { dlRes.Dispose(); } catch { }
                            dlRes = null;
                        }
                        SafeInvokeUi(delegate
                        {
                            RestoreIdleButtonsUi(HasVerifiedReleasePackage(_updateInfo, _explicitEntry));
                            SetProgressPercentUi(0);
                            if (wasCanceled)
                            {
                                _statusLabel.ForeColor = ShihabThemePalette.GetShihabAccentAmber();
                                _statusLabel.Text = string.Format("Canceled before applying v{0}. Click '{1}' to retry.", targetVer, _primaryActionText);
                            }
                            else
                            {
                                _statusLabel.ForeColor = ShihabThemePalette.GetMehediAccentRed();
                                _statusLabel.Text = errText;
                                MessageBox.Show(this, errText, "MHS Auto-Updater", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                            }
                        });
                        return;
                    }

                    SafeInvokeUi(delegate
                    {
                        _isDownloading = false;
                        _isApplying = true;
                        _laterBtn.Enabled = false;
                        SetProgressPercentUi(90);
                        _statusLabel.ForeColor = ShihabThemePalette.GetMehediAccentCyan();
                        _statusLabel.Text = "Swapping & Cleaning Old Files...";
                    });

                    if (_prepareForSwitchCallback != null)
                    {
                        try
                        {
                            if (!IsDisposed && IsHandleCreated)
                            {
                                Invoke((Action)delegate
                                {
                                    _prepareForSwitchCallback();
                                });
                            }
                            else
                            {
                                _prepareForSwitchCallback();
                            }
                        }
                        catch { }
                    }

                    string currentExe = ShihabProcessAndPathSafety.CurrentExePath;
                    string currentDir = Path.GetFullPath(Path.GetDirectoryName(currentExe)).TrimEnd('\\');
                    string currentVer = ShihabAutoUpdater.GetCurrentAppVersion();
                    int currentPid = ShihabProcessAndPathSafety.CurrentProcessId;
                    ShihabPinnedVerifiedUpdate pinned = dlRes.VerifiedUpdate;

                    bool isSetupMode = pinned.InstallMode == ShihabAppInstallMode.InstalledSetup;

                    if (isSetupMode)
                    {
                        string launchErr;
                        if (!ShihabAutoUpdater.LaunchVerifiedSetupUpdate(pinned, currentDir, currentVer, currentPid, out launchErr))
                        {
                            try { dlRes.Dispose(); } catch { }
                            dlRes = null;
                            SafeInvokeUi(delegate
                            {
                                RestoreIdleButtonsUi(HasVerifiedReleasePackage(_updateInfo, _explicitEntry));
                                SetProgressPercentUi(0);
                                _statusLabel.ForeColor = ShihabThemePalette.GetMehediAccentRed();
                                _statusLabel.Text = launchErr;
                                MessageBox.Show(this, launchErr, "MHS Auto-Updater", MessageBoxButtons.OK, MessageBoxIcon.Error);
                            });
                            return;
                        }

                        try { dlRes.Dispose(); } catch { }
                        dlRes = null;

                        ShihabVersionHistoryFile setupHistory = ShihabAutoUpdater.RecordVersionSwitch(
                            dataDir,
                            currentVer,
                            targetVer,
                            _direction,
                            _latestKnownVersion);
                        SyncSkippedVersionConfigAfterSwitch(setupHistory);
                    }
                    else
                    {
                        string relaunchExe = ShihabAutoUpdater.ApplyPortableInPlaceSwap(pinned, currentExe, dlRes.StageDirectory);
                        try { dlRes.Dispose(); } catch { }
                        dlRes = null;

                        ShihabVersionHistoryFile portableHistory = ShihabAutoUpdater.RecordVersionSwitch(
                            dataDir,
                            currentVer,
                            targetVer,
                            _direction,
                            _latestKnownVersion);
                        SyncSkippedVersionConfigAfterSwitch(portableHistory);

                        SafeInvokeUi(delegate
                        {
                            SetProgressPercentUi(100);
                            _statusLabel.ForeColor = ShihabThemePalette.GetMehediAccentGreen();
                            _statusLabel.Text = "Restarting...";
                        });

                        ProcessStartInfo relaunchPsi = new ProcessStartInfo(
                            relaunchExe,
                            ShihabAutoUpdater.BuildVerifiedUpdateLaunchArgs(
                                ShihabAppInstallMode.Portable,
                                currentDir,
                                currentVer,
                                currentPid,
                                null));
                        relaunchPsi.WorkingDirectory = currentDir;
                        relaunchPsi.UseShellExecute = true;
                        using (Process p = Process.Start(relaunchPsi))
                        {
                        }
                    }

                    bool exitInvokedOnUi = false;
                    if (!IsDisposed && !Disposing && IsHandleCreated)
                    {
                        try
                        {
                            BeginInvoke((Action)delegate
                            {
                                if (!IsDisposed && !Disposing)
                                {
                                    SetProgressPercentUi(100);
                                    _statusLabel.ForeColor = ShihabThemePalette.GetMehediAccentGreen();
                                    _statusLabel.Text = "Restarting...";
                                    SwitchAppliedAndRestarting = true;
                                    _isApplying = false;
                                    DialogResult = DialogResult.OK;
                                    Close();
                                }
                                if (_cleanExitCallback != null)
                                {
                                    _cleanExitCallback();
                                }
                            });
                            exitInvokedOnUi = true;
                        }
                        catch { }
                    }
                    if (!exitInvokedOnUi && _cleanExitCallback != null)
                    {
                        try { _cleanExitCallback(); } catch { }
                    }
                }
                catch (Exception ex)
                {
                    if (dlRes != null)
                    {
                        try { dlRes.Dispose(); } catch { }
                        dlRes = null;
                    }
                    string applyErr = "Failed to apply version switch: " + ex.Message;
                    SafeInvokeUi(delegate
                    {
                        RestoreIdleButtonsUi(HasVerifiedReleasePackage(_updateInfo, _explicitEntry));
                        SetProgressPercentUi(0);
                        _statusLabel.ForeColor = ShihabThemePalette.GetMehediAccentRed();
                        _statusLabel.Text = applyErr;
                        MessageBox.Show(this, applyErr, "MHS Auto-Updater", MessageBoxButtons.OK, MessageBoxIcon.Error);
                    });
                }
            });
        }

        protected override void OnFormClosing(FormClosingEventArgs e)
        {
            if (_isApplying && !SwitchAppliedAndRestarting)
            {
                e.Cancel = true;
                return;
            }
            if (_isDownloading && _downloadCts != null)
            {
                try { _downloadCts.Cancel(); } catch { }
            }
            base.OnFormClosing(e);
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
            {
                try { if (_downloadCts != null) { _downloadCts.Cancel(); _downloadCts.Dispose(); _downloadCts = null; } } catch { }
                try { if (_iconBox != null && _iconBox.Image != null) { _iconBox.Image.Dispose(); _iconBox.Image = null; } } catch { }
                try { if (_notesFont != null) _notesFont.Dispose(); } catch { }
                try { if (_titleFont != null) _titleFont.Dispose(); } catch { }
                try { if (_subFont != null) _subFont.Dispose(); } catch { }
                try { if (_baseFont != null) _baseFont.Dispose(); } catch { }
            }
            base.Dispose(disposing);
        }
    }
}
