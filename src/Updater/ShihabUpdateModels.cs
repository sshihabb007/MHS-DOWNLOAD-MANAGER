using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.Serialization;
using System.Security.Cryptography;
using ShihabMehediShared;

namespace ShihabMehediIDM
{
    public enum ShihabAppInstallMode
    {
        Portable = 0,
        InstalledSetup = 1
    }

    public enum ShihabVersionSwitchDirection
    {
        Upgrade = 0,
        Rollback = 1,
        Reinstall = 2
    }

    public enum ShihabUpdateIntentKind
    {
        AutomaticUpgrade = 0,
        ExplicitVersionSwitch = 1
    }

    public struct ShihabUpdateIntent
    {
        public ShihabUpdateIntentKind Kind;
        public string TargetTag;

        public static ShihabUpdateIntent AutomaticUpgrade()
        {
            ShihabUpdateIntent intent = new ShihabUpdateIntent();
            intent.Kind = ShihabUpdateIntentKind.AutomaticUpgrade;
            intent.TargetTag = "";
            return intent;
        }

        public static ShihabUpdateIntent ExplicitSwitch(string targetTag)
        {
            ShihabUpdateIntent intent = new ShihabUpdateIntent();
            intent.Kind = ShihabUpdateIntentKind.ExplicitVersionSwitch;
            intent.TargetTag = targetTag ?? "";
            return intent;
        }
    }

    public enum ShihabUpdateNotificationDecision
    {
        Notify = 0,
        Suppress = 1
    }

    [DataContract]
    public sealed class ShihabGitHubAssetDto
    {
        [DataMember(Name = "name")] public string Name { get; set; }
        [DataMember(Name = "size")] public long Size { get; set; }
        [DataMember(Name = "browser_download_url")] public string BrowserDownloadUrl { get; set; }
        [DataMember(Name = "content_type")] public string ContentType { get; set; }
        [DataMember(Name = "digest")] public string Digest { get; set; }
    }

    [DataContract]
    public sealed class ShihabGitHubReleaseDto
    {
        [DataMember(Name = "tag_name")] public string TagName { get; set; }
        [DataMember(Name = "name")] public string Name { get; set; }
        [DataMember(Name = "body")] public string Body { get; set; }
        [DataMember(Name = "html_url")] public string HtmlUrl { get; set; }
        [DataMember(Name = "published_at")] public string PublishedAt { get; set; }
        [DataMember(Name = "draft")] public bool Draft { get; set; }
        [DataMember(Name = "prerelease")] public bool Prerelease { get; set; }
        [DataMember(Name = "assets")] public List<ShihabGitHubAssetDto> Assets { get; set; }
    }

    public sealed class ShihabUpdateCheckResult
    {
        public bool Ok { get; set; }
        public bool UpdateAvailable { get; set; }
        public string CurrentVersion { get; set; }
        public string LatestVersion { get; set; }
        public string TagName { get; set; }
        public string ReleaseTitle { get; set; }
        public string ReleaseNotes { get; set; }
        public string HtmlUrl { get; set; }
        public string PublishedAt { get; set; }
        public bool IsPrerelease { get; set; }
        public ShihabAppInstallMode InstallMode { get; set; }
        public ShihabGitHubAssetDto PrimaryAsset { get; set; }
        public ShihabGitHubAssetDto ExtensionZipAsset { get; set; }
        public ShihabGitHubAssetDto Sha256SumsAsset { get; set; }
        public string ExpectedPrimarySha256 { get; set; }
        public string ExpectedExtensionSha256 { get; set; }
        public string ErrorMessage { get; set; }

        public ShihabUpdateCheckResult()
        {
            CurrentVersion = ShihabAutoUpdater.GetCurrentAppVersion();
            LatestVersion = CurrentVersion;
            TagName = "";
            ReleaseTitle = "";
            ReleaseNotes = "";
            HtmlUrl = "https://github.com/sshihabb007/MHS-DOWNLOAD-MANAGER/releases";
            PublishedAt = "";
            ExpectedPrimarySha256 = "";
            ExpectedExtensionSha256 = "";
            ErrorMessage = "";
        }

        public ShihabUpdateCheckResult CloneWithUpdateAvailable(bool updateAvailable)
        {
            ShihabUpdateCheckResult copy = new ShihabUpdateCheckResult();
            copy.Ok = Ok;
            copy.UpdateAvailable = updateAvailable;
            copy.CurrentVersion = CurrentVersion;
            copy.LatestVersion = LatestVersion;
            copy.TagName = TagName;
            copy.ReleaseTitle = ReleaseTitle;
            copy.ReleaseNotes = ReleaseNotes;
            copy.HtmlUrl = HtmlUrl;
            copy.PublishedAt = PublishedAt;
            copy.IsPrerelease = IsPrerelease;
            copy.InstallMode = InstallMode;
            copy.PrimaryAsset = PrimaryAsset;
            copy.ExtensionZipAsset = ExtensionZipAsset;
            copy.Sha256SumsAsset = Sha256SumsAsset;
            copy.ExpectedPrimarySha256 = ExpectedPrimarySha256;
            copy.ExpectedExtensionSha256 = ExpectedExtensionSha256;
            copy.ErrorMessage = ErrorMessage;
            return copy;
        }
    }

    public sealed class ShihabReleaseCatalogEntry
    {
        public string TagName { get; set; }
        public string Version { get; set; }
        public string ReleaseTitle { get; set; }
        public string ReleaseNotes { get; set; }
        public string HtmlUrl { get; set; }
        public string PublishedAt { get; set; }
        public bool IsPrerelease { get; set; }
        public bool IsCurrent { get; set; }
        public bool IsLatest { get; set; }
        public ShihabVersionSwitchDirection Direction { get; set; }
        public ShihabAppInstallMode InstallMode { get; set; }
        public ShihabGitHubAssetDto PrimaryAsset { get; set; }
        public ShihabGitHubAssetDto Sha256SumsAsset { get; set; }
        public ShihabGitHubAssetDto ExtensionZipAsset { get; set; }

        public ShihabReleaseCatalogEntry()
        {
            TagName = "";
            Version = "";
            ReleaseTitle = "";
            ReleaseNotes = "";
            HtmlUrl = "https://github.com/sshihabb007/MHS-DOWNLOAD-MANAGER/releases";
            PublishedAt = "";
            Direction = ShihabVersionSwitchDirection.Reinstall;
            InstallMode = ShihabAppInstallMode.Portable;
        }

        public bool HasVerifiedChecksumSource()
        {
            if (PrimaryAsset == null || string.IsNullOrWhiteSpace(PrimaryAsset.BrowserDownloadUrl))
            {
                return false;
            }
            if (Sha256SumsAsset != null && !string.IsNullOrWhiteSpace(Sha256SumsAsset.BrowserDownloadUrl))
            {
                return true;
            }
            return ShihabAutoUpdater.HasValidInlineSha256Digest(PrimaryAsset.Digest);
        }

        public ShihabUpdateCheckResult ToUpdateCheckResult(string currentVersion)
        {
            string cur = string.IsNullOrWhiteSpace(currentVersion)
                ? ShihabAutoUpdater.GetCurrentAppVersion()
                : ShihabAutoUpdater.NormalizeVersionString(currentVersion);
            string ver = !string.IsNullOrWhiteSpace(Version)
                ? Version
                : ShihabAutoUpdater.NormalizeVersionString(TagName);

            ShihabUpdateCheckResult r = new ShihabUpdateCheckResult();
            r.Ok = true;
            r.CurrentVersion = cur;
            r.LatestVersion = ver;
            r.TagName = TagName ?? "";
            r.ReleaseTitle = !string.IsNullOrWhiteSpace(ReleaseTitle)
                ? ReleaseTitle
                : ("MHS Download Manager " + (!string.IsNullOrWhiteSpace(TagName) ? TagName : ("v" + ver)));
            r.ReleaseNotes = ReleaseNotes ?? "";
            r.HtmlUrl = !string.IsNullOrWhiteSpace(HtmlUrl)
                ? HtmlUrl
                : ("https://github.com/" + ShihabAutoUpdater.DefaultRepoSlug + "/releases");
            r.PublishedAt = PublishedAt ?? "";
            r.IsPrerelease = IsPrerelease;
            r.InstallMode = InstallMode;
            r.PrimaryAsset = PrimaryAsset;
            r.ExtensionZipAsset = ExtensionZipAsset;
            r.Sha256SumsAsset = Sha256SumsAsset;
            r.ExpectedPrimarySha256 = "";
            r.ExpectedExtensionSha256 = "";
            r.UpdateAvailable = ShihabAutoUpdater.CompareSemVer(ver, cur) > 0;
            r.ErrorMessage = "";
            return r;
        }
    }

    public sealed class ShihabReleaseCatalogResult
    {
        public bool Ok { get; set; }
        public string CurrentVersion { get; set; }
        public ShihabAppInstallMode InstallMode { get; set; }
        public List<ShihabReleaseCatalogEntry> Releases { get; set; }
        public string ErrorMessage { get; set; }

        public ShihabReleaseCatalogResult()
        {
            Ok = false;
            CurrentVersion = ShihabAutoUpdater.GetCurrentAppVersion();
            InstallMode = ShihabAppInstallMode.Portable;
            Releases = new List<ShihabReleaseCatalogEntry>();
            ErrorMessage = "";
        }
    }

    public sealed class ShihabUpdateCleanupReport
    {
        public int FilesRemoved { get; set; }
        public int DirsRemoved { get; set; }
        public long BytesReclaimed { get; set; }
        public List<string> Errors { get; set; }

        public ShihabUpdateCleanupReport()
        {
            FilesRemoved = 0;
            DirsRemoved = 0;
            BytesReclaimed = 0L;
            Errors = new List<string>();
        }
    }

    [DataContract]
    public sealed class ShihabVersionSwitchRecord
    {
        [DataMember(Name = "from")] public string FromVersion { get; set; }
        [DataMember(Name = "to")] public string ToVersion { get; set; }
        [DataMember(Name = "direction")] public ShihabVersionSwitchDirection Direction { get; set; }
        [DataMember(Name = "at")] public string SwitchedAtUtc { get; set; }

        public ShihabVersionSwitchRecord()
        {
            FromVersion = "";
            ToVersion = "";
            Direction = ShihabVersionSwitchDirection.Upgrade;
            SwitchedAtUtc = "";
        }
    }

    [DataContract]
    public sealed class ShihabVersionHistoryFile
    {
        [DataMember(Name = "entries")] public List<ShihabVersionSwitchRecord> Entries { get; set; }
        [DataMember(Name = "rolled_back_mode")] public bool RolledBackMode { get; set; }
        [DataMember(Name = "rollback_baseline_version")] public string RollbackBaselineVersion { get; set; }
        [DataMember(Name = "rollback_notified_version")] public string RollbackNotifiedVersion { get; set; }
        [DataMember(Name = "last_update_notification_utc")] public string LastUpdateNotificationUtc { get; set; }
        [DataMember(Name = "last_notified_version")] public string LastNotifiedVersion { get; set; }

        public ShihabVersionHistoryFile()
        {
            Entries = new List<ShihabVersionSwitchRecord>();
            RolledBackMode = false;
            RollbackBaselineVersion = "";
            RollbackNotifiedVersion = "";
            LastUpdateNotificationUtc = "";
            LastNotifiedVersion = "";
        }
    }

    public sealed class ShihabPinnedVerifiedUpdate : IDisposable
    {
        private bool _disposed;

        public string PrimaryFilePath { get; private set; }
        public string ExpectedPrimarySha256 { get; private set; }
        public string ExtensionZipPath { get; private set; }
        public string ExpectedExtensionSha256 { get; private set; }
        public string StageDirectory { get; private set; }
        public string TargetTag { get; private set; }
        public string TargetVersion { get; private set; }
        public ShihabAppInstallMode InstallMode { get; private set; }
        public FileStream PinnedPrimaryStream { get; private set; }
        public FileStream PinnedExtensionStream { get; private set; }

        public bool IsDisposed
        {
            get { return _disposed; }
        }

        private ShihabPinnedVerifiedUpdate()
        {
            PrimaryFilePath = "";
            ExpectedPrimarySha256 = "";
            ExtensionZipPath = "";
            ExpectedExtensionSha256 = "";
            StageDirectory = "";
            TargetTag = "";
            TargetVersion = "";
            InstallMode = ShihabAppInstallMode.Portable;
        }

        public static ShihabPinnedVerifiedUpdate OpenAndVerify(
            string primaryFilePath,
            string expectedPrimarySha256,
            string stageDirectory,
            string extensionZipPath,
            string expectedExtensionSha256,
            string targetTag,
            string targetVersion,
            ShihabAppInstallMode installMode)
        {
            if (string.IsNullOrWhiteSpace(primaryFilePath) || !File.Exists(primaryFilePath))
            {
                throw new FileNotFoundException("Verified update binary does not exist on disk.", primaryFilePath);
            }
            string fullPrimary = Path.GetFullPath(primaryFilePath);
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(fullPrimary))
            {
                throw new InvalidOperationException("Security check refused pinned open: reparse point detected in primary update path.");
            }
            string cleanExpectedPrimary = (expectedPrimarySha256 ?? "").Trim().ToLowerInvariant();
            if (!ShihabAutoUpdater.IsValidSha256Hex(cleanExpectedPrimary))
            {
                throw new InvalidDataException("Security check refused pinned open: valid 64-char SHA-256 hex digest is required.");
            }

            FileStream primaryFs = null;
            FileStream extFs = null;
            try
            {
                primaryFs = new FileStream(fullPrimary, FileMode.Open, FileAccess.Read, FileShare.Read, 65536);
                ShihabProcessAndPathSafety.DisableHandleInheritance(primaryFs.SafeFileHandle.DangerousGetHandle());
                string actualPrimarySha = ShihabAutoUpdater.ComputeStreamSha256Hex(primaryFs);
                if (!ShihabProcessAndPathSafety.FixedTimeEqualsAscii(actualPrimarySha, cleanExpectedPrimary))
                {
                    throw new InvalidDataException("Pinned handle SHA-256 verification failed for primary update binary.");
                }
                primaryFs.Position = 0L;

                string fullExt = "";
                string cleanExpectedExt = "";
                if (!string.IsNullOrWhiteSpace(extensionZipPath))
                {
                    if (!File.Exists(extensionZipPath))
                    {
                        throw new FileNotFoundException("Verified extension ZIP does not exist on disk.", extensionZipPath);
                    }
                    fullExt = Path.GetFullPath(extensionZipPath);
                    if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(fullExt))
                    {
                        throw new InvalidOperationException("Security check refused pinned open: reparse point detected in extension ZIP path.");
                    }
                    cleanExpectedExt = (expectedExtensionSha256 ?? "").Trim().ToLowerInvariant();
                    if (!ShihabAutoUpdater.IsValidSha256Hex(cleanExpectedExt))
                    {
                        throw new InvalidDataException("Security check refused pinned open: valid SHA-256 digest is required for extension ZIP.");
                    }
                    extFs = new FileStream(fullExt, FileMode.Open, FileAccess.Read, FileShare.Read, 65536);
                    ShihabProcessAndPathSafety.DisableHandleInheritance(extFs.SafeFileHandle.DangerousGetHandle());
                    string actualExtSha = ShihabAutoUpdater.ComputeStreamSha256Hex(extFs);
                    if (!ShihabProcessAndPathSafety.FixedTimeEqualsAscii(actualExtSha, cleanExpectedExt))
                    {
                        throw new InvalidDataException("Pinned handle SHA-256 verification failed for extension ZIP.");
                    }
                    extFs.Position = 0L;
                }

                ShihabPinnedVerifiedUpdate handle = new ShihabPinnedVerifiedUpdate();
                handle.PrimaryFilePath = fullPrimary;
                handle.ExpectedPrimarySha256 = cleanExpectedPrimary;
                handle.ExtensionZipPath = fullExt;
                handle.ExpectedExtensionSha256 = cleanExpectedExt;
                handle.StageDirectory = !string.IsNullOrWhiteSpace(stageDirectory)
                    ? Path.GetFullPath(stageDirectory)
                    : (Path.GetDirectoryName(fullPrimary) ?? "");
                handle.TargetTag = targetTag ?? "";
                handle.TargetVersion = !string.IsNullOrWhiteSpace(targetVersion)
                    ? ShihabAutoUpdater.NormalizeVersionString(targetVersion)
                    : ShihabAutoUpdater.NormalizeVersionString(targetTag);
                handle.InstallMode = installMode;
                handle.PinnedPrimaryStream = primaryFs;
                handle.PinnedExtensionStream = extFs;
                return handle;
            }
            catch
            {
                try { if (extFs != null) extFs.Dispose(); } catch { }
                try { if (primaryFs != null) primaryFs.Dispose(); } catch { }
                throw;
            }
        }

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;
            try
            {
                if (PinnedExtensionStream != null)
                {
                    PinnedExtensionStream.Dispose();
                    PinnedExtensionStream = null;
                }
            }
            catch { }
            try
            {
                if (PinnedPrimaryStream != null)
                {
                    PinnedPrimaryStream.Dispose();
                    PinnedPrimaryStream = null;
                }
            }
            catch { }
        }
    }

    public sealed class ShihabUpdateDownloadResult : IDisposable
    {
        public bool Ok { get; set; }
        public string ErrorMessage { get; set; }
        public ShihabPinnedVerifiedUpdate VerifiedUpdate { get; set; }
        public string VerifiedPrimaryPath { get; set; }
        public string VerifiedExtensionZipPath { get; set; }
        public string StageDirectory { get; set; }
        public string ExpectedPrimarySha256 { get; set; }
        public string ExpectedExtensionSha256 { get; set; }
        public string TargetTag { get; set; }
        public string TargetVersion { get; set; }
        public ShihabUpdateIntentKind IntentKind { get; set; }
        public ShihabVersionSwitchDirection Direction { get; set; }

        public ShihabUpdateDownloadResult()
        {
            Ok = false;
            ErrorMessage = "";
            VerifiedPrimaryPath = "";
            VerifiedExtensionZipPath = "";
            StageDirectory = "";
            ExpectedPrimarySha256 = "";
            ExpectedExtensionSha256 = "";
            TargetTag = "";
            TargetVersion = "";
            IntentKind = ShihabUpdateIntentKind.AutomaticUpgrade;
            Direction = ShihabVersionSwitchDirection.Upgrade;
        }

        public void Dispose()
        {
            if (VerifiedUpdate != null)
            {
                VerifiedUpdate.Dispose();
                VerifiedUpdate = null;
            }
        }
    }
}
