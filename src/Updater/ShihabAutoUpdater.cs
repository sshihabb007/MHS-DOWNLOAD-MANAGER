using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Runtime.Serialization.Json;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.Win32;
using ShihabMehediShared;

namespace ShihabMehediIDM
{
    public static class ShihabAutoUpdater
    {
        public const string DefaultRepoSlug = "sshihabb007/MHS-DOWNLOAD-MANAGER";
        public const long LatestUserNotificationGapSeconds = 4L * 24L * 60L * 60L;
        public const int MaxVersionHistoryEntries = 10;
        public const string VersionHistoryFileName = "version_history.json";

        private const string UninstallRegKeyPath = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\MHSDownloadManager";
        private const int MaxRedirects = 5;
        private const long MaxJsonApiBytes = 5L * 1024L * 1024L;
        private const long MaxShaSumsBytes = 256L * 1024L;
        private const long MaxReleaseAssetBytes = 256L * 1024L * 1024L;
        private const long MaxVersionHistoryBytes = 64L * 1024L;
        private const int MaxHtmlFallbackReleases = 12;

        private const int MOVEFILE_REPLACE_EXISTING = 0x1;
        private const int MOVEFILE_DELAY_UNTIL_REBOOT = 0x4;
        private const int MOVEFILE_WRITE_THROUGH = 0x8;

        private static readonly Regex ShaLineRx = new Regex(
            @"^([0-9a-fA-F]{64})\s+\*?(.+)$",
            RegexOptions.Compiled | RegexOptions.CultureInvariant,
            TimeSpan.FromMilliseconds(250));

        private static readonly object _updateLock = new object();
        private static readonly object _historyFileLock = new object();
        private static ShihabUpdateCheckResult _lastCachedUpdate;

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool MoveFileExW(string lpExistingFileName, string lpNewFileName, int dwFlags);

        public static ShihabUpdateCheckResult LastCachedUpdate
        {
            get { lock (_updateLock) { return _lastCachedUpdate; } }
        }

        public static void SuppressLastCachedUpdateNotification()
        {
            lock (_updateLock)
            {
                if (_lastCachedUpdate != null && _lastCachedUpdate.UpdateAvailable)
                {
                    _lastCachedUpdate = _lastCachedUpdate.CloneWithUpdateAvailable(false);
                }
            }
        }

        public static void EnforceModernTls()
        {
            try
            {
                ServicePointManager.CheckCertificateRevocationList = true;
                SecurityProtocolType tls12 = SecurityProtocolType.Tls12;
                SecurityProtocolType tls13 = (SecurityProtocolType)12288;
                try
                {
                    ServicePointManager.SecurityProtocol = tls12 | tls13;
                }
                catch
                {
                    ServicePointManager.SecurityProtocol = tls12;
                }
            }
            catch { }
        }

        public static string GetCurrentAppVersion()
        {
            try
            {
                Version v = Assembly.GetExecutingAssembly().GetName().Version;
                if (v != null && (v.Major > 0 || v.Minor > 0 || v.Build > 0 || v.Revision > 0))
                {
                    if (v.Revision > 0)
                    {
                        return string.Format(CultureInfo.InvariantCulture, "{0}.{1}.{2}.{3}", v.Major, v.Minor, Math.Max(0, v.Build), v.Revision);
                    }
                    return string.Format(CultureInfo.InvariantCulture, "{0}.{1}.{2}", v.Major, v.Minor, Math.Max(0, v.Build));
                }
            }
            catch { }
            return "1.3.0";
        }

        public static string NormalizeVersionString(string rawTagOrVer)
        {
            if (string.IsNullOrWhiteSpace(rawTagOrVer)) return "0.0.0";
            string s = rawTagOrVer.Trim();
            while (s.Length > 0 && (s[0] == 'v' || s[0] == 'V'))
            {
                s = s.Substring(1).Trim();
            }
            int plusIdx = s.IndexOf('+');
            if (plusIdx >= 0) s = s.Substring(0, plusIdx);
            return string.IsNullOrWhiteSpace(s) ? "0.0.0" : s;
        }

        public static int CompareSemVer(string versionA, string versionB)
        {
            string normA = NormalizeVersionString(versionA);
            string normB = NormalizeVersionString(versionB);

            string coreA = normA;
            string preA = "";
            int dashA = normA.IndexOf('-');
            if (dashA >= 0)
            {
                coreA = normA.Substring(0, dashA);
                preA = normA.Substring(dashA + 1);
            }

            string coreB = normB;
            string preB = "";
            int dashB = normB.IndexOf('-');
            if (dashB >= 0)
            {
                coreB = normB.Substring(0, dashB);
                preB = normB.Substring(dashB + 1);
            }

            string[] partsA = coreA.Split('.');
            string[] partsB = coreB.Split('.');
            int maxLen = Math.Max(3, Math.Max(partsA.Length, partsB.Length));
            for (int i = 0; i < maxLen; i++)
            {
                long numA = 0;
                long numB = 0;
                if (i < partsA.Length) long.TryParse(partsA[i], NumberStyles.Integer, CultureInfo.InvariantCulture, out numA);
                if (i < partsB.Length) long.TryParse(partsB[i], NumberStyles.Integer, CultureInfo.InvariantCulture, out numB);
                if (numA != numB) return numA > numB ? 1 : -1;
            }

            bool hasPreA = !string.IsNullOrEmpty(preA);
            bool hasPreB = !string.IsNullOrEmpty(preB);
            if (!hasPreA && !hasPreB) return 0;
            if (!hasPreA && hasPreB) return 1;
            if (hasPreA && !hasPreB) return -1;

            string[] preSegA = preA.Split('.');
            string[] preSegB = preB.Split('.');
            int minPre = Math.Min(preSegA.Length, preSegB.Length);
            for (int i = 0; i < minPre; i++)
            {
                long pNumA;
                long pNumB;
                bool isNumA = long.TryParse(preSegA[i], NumberStyles.Integer, CultureInfo.InvariantCulture, out pNumA);
                bool isNumB = long.TryParse(preSegB[i], NumberStyles.Integer, CultureInfo.InvariantCulture, out pNumB);
                if (isNumA && isNumB)
                {
                    if (pNumA != pNumB) return pNumA > pNumB ? 1 : -1;
                }
                else if (isNumA != isNumB)
                {
                    return isNumA ? -1 : 1;
                }
                else
                {
                    int cmp = string.Compare(preSegA[i], preSegB[i], StringComparison.OrdinalIgnoreCase);
                    if (cmp != 0) return cmp > 0 ? 1 : -1;
                }
            }
            return preSegA.Length.CompareTo(preSegB.Length);
        }

        public static int CompareVersions(string versionA, string versionB)
        {
            return CompareSemVer(versionA, versionB);
        }

        public static bool IsNewerVersion(string candidateTag, string currentVersion)
        {
            return CompareSemVer(candidateTag, currentVersion) > 0;
        }

        internal static bool IsValidSha256Hex(string hex)
        {
            if (string.IsNullOrEmpty(hex) || hex.Length != 64) return false;
            for (int i = 0; i < 64; i++)
            {
                char c = hex[i];
                bool ok = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
                if (!ok) return false;
            }
            return true;
        }

        public static bool HasValidInlineSha256Digest(string digest)
        {
            if (string.IsNullOrWhiteSpace(digest)) return false;
            string d = digest.Trim();
            if (!d.StartsWith("sha256:", StringComparison.OrdinalIgnoreCase)) return false;
            string hex = d.Substring(7).Trim();
            return IsValidSha256Hex(hex);
        }

        internal static string ComputeStreamSha256Hex(Stream stream)
        {
            if (stream == null) return "";
            if (stream.CanSeek) stream.Position = 0L;
            using (SHA256 sha = SHA256.Create())
            {
                return BytesToLowerHex(sha.ComputeHash(stream));
            }
        }

        public static ShihabAppInstallMode DetectCurrentInstallMode()
        {
            try
            {
                string exePath = ShihabProcessAndPathSafety.CurrentExePath;
                string exeDir = Path.GetFullPath(Path.GetDirectoryName(exePath)).TrimEnd('\\', '/');
                if (File.Exists(Path.Combine(exeDir, "Uninstall.exe")))
                {
                    return ShihabAppInstallMode.InstalledSetup;
                }
                if (MatchesUninstallLocationKey(RegistryHive.LocalMachine, RegistryView.Registry64, exeDir) ||
                    MatchesUninstallLocationKey(RegistryHive.LocalMachine, RegistryView.Registry32, exeDir) ||
                    MatchesUninstallLocationKey(RegistryHive.CurrentUser, RegistryView.Default, exeDir))
                {
                    return ShihabAppInstallMode.InstalledSetup;
                }
            }
            catch { }
            return ShihabAppInstallMode.Portable;
        }

        private static bool MatchesUninstallLocationKey(RegistryHive hive, RegistryView view, string normalizedExeDir)
        {
            try
            {
                using (RegistryKey baseKey = RegistryKey.OpenBaseKey(hive, view))
                using (RegistryKey rk = baseKey.OpenSubKey(UninstallRegKeyPath, false))
                {
                    if (rk != null)
                    {
                        object locObj = rk.GetValue("InstallLocation");
                        if (locObj != null && !string.IsNullOrWhiteSpace(locObj.ToString()))
                        {
                            string regDir = Path.GetFullPath(locObj.ToString().Trim()).TrimEnd('\\', '/');
                            if (string.Equals(normalizedExeDir, regDir, StringComparison.OrdinalIgnoreCase))
                            {
                                return true;
                            }
                        }
                    }
                }
            }
            catch { }
            return false;
        }

        private static bool IsReparsePointEntry(string path)
        {
            try
            {
                FileAttributes attr = File.GetAttributes(path);
                return (attr & FileAttributes.ReparsePoint) != 0;
            }
            catch
            {
                return true;
            }
        }

        private static bool IsStaleExeDirArtifactName(string fileName)
        {
            if (string.IsNullOrWhiteSpace(fileName)) return false;
            string lower = fileName.Trim().ToLowerInvariant();
            return lower.EndsWith(".old", StringComparison.Ordinal) ||
                   lower.EndsWith(".shihab_new", StringComparison.Ordinal) ||
                   lower.EndsWith(".tmp", StringComparison.Ordinal) ||
                   lower.EndsWith(".part", StringComparison.Ordinal);
        }

        private static bool TryDeleteFileWithRetry(string filePath, int maxAttempts, int delayMs, ShihabUpdateCleanupReport report)
        {
            if (string.IsNullOrWhiteSpace(filePath) || !File.Exists(filePath))
            {
                return true;
            }
            if (IsReparsePointEntry(filePath))
            {
                if (report != null) report.Errors.Add("Skipped reparse-point file: " + filePath);
                return false;
            }

            long sizeBytes = 0L;
            try { sizeBytes = new FileInfo(filePath).Length; } catch { }

            int attempts = Math.Max(1, maxAttempts);
            for (int attempt = 0; attempt < attempts; attempt++)
            {
                try
                {
                    if (!File.Exists(filePath)) return true;
                    FileAttributes attr = File.GetAttributes(filePath);
                    if ((attr & FileAttributes.ReparsePoint) != 0)
                    {
                        if (report != null) report.Errors.Add("Skipped reparse-point file: " + filePath);
                        return false;
                    }
                    if ((attr & FileAttributes.ReadOnly) != 0)
                    {
                        File.SetAttributes(filePath, attr & ~FileAttributes.ReadOnly);
                    }
                    File.Delete(filePath);
                    if (report != null)
                    {
                        report.FilesRemoved++;
                        report.BytesReclaimed += sizeBytes;
                    }
                    return true;
                }
                catch (IOException ex)
                {
                    if (attempt + 1 < attempts && delayMs > 0)
                    {
                        Thread.Sleep(delayMs);
                    }
                    else
                    {
                        if (report != null) report.Errors.Add("Locked or undeletable file " + Path.GetFileName(filePath) + ": " + ex.Message);
                        return false;
                    }
                }
                catch (UnauthorizedAccessException ex)
                {
                    if (attempt + 1 < attempts && delayMs > 0)
                    {
                        Thread.Sleep(delayMs);
                    }
                    else
                    {
                        if (report != null) report.Errors.Add("Access denied deleting " + Path.GetFileName(filePath) + ": " + ex.Message);
                        return false;
                    }
                }
                catch (Exception ex)
                {
                    if (report != null) report.Errors.Add("Failed deleting " + Path.GetFileName(filePath) + ": " + ex.Message);
                    return false;
                }
            }
            return false;
        }

        private static bool SafeDeleteTreeRejectingReparsePoints(string dirPath, int fileRetryAttempts, int fileRetryDelayMs, ShihabUpdateCleanupReport report)
        {
            if (string.IsNullOrWhiteSpace(dirPath) || !Directory.Exists(dirPath))
            {
                return true;
            }
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(dirPath))
            {
                if (report != null) report.Errors.Add("Rejected reparse point in directory path: " + dirPath);
                return false;
            }
            return SafeDeleteTreeRejectingReparsePointsRecursive(dirPath, fileRetryAttempts, fileRetryDelayMs, report);
        }

        private static bool SafeDeleteTreeRejectingReparsePointsRecursive(string dirPath, int fileRetryAttempts, int fileRetryDelayMs, ShihabUpdateCleanupReport report)
        {
            if (IsReparsePointEntry(dirPath))
            {
                if (report != null) report.Errors.Add("Rejected reparse-point directory: " + dirPath);
                return false;
            }

            bool allCleared = true;
            string[] files;
            try
            {
                files = Directory.GetFiles(dirPath);
            }
            catch (Exception ex)
            {
                if (report != null) report.Errors.Add("Failed enumerating files in " + dirPath + ": " + ex.Message);
                return false;
            }

            for (int i = 0; i < files.Length; i++)
            {
                if (!TryDeleteFileWithRetry(files[i], fileRetryAttempts, fileRetryDelayMs, report))
                {
                    allCleared = false;
                }
            }

            string[] subdirs;
            try
            {
                subdirs = Directory.GetDirectories(dirPath);
            }
            catch (Exception ex)
            {
                if (report != null) report.Errors.Add("Failed enumerating directories in " + dirPath + ": " + ex.Message);
                return false;
            }

            for (int i = 0; i < subdirs.Length; i++)
            {
                if (!SafeDeleteTreeRejectingReparsePointsRecursive(subdirs[i], fileRetryAttempts, fileRetryDelayMs, report))
                {
                    allCleared = false;
                }
            }

            if (!allCleared)
            {
                return false;
            }

            try
            {
                if (IsReparsePointEntry(dirPath))
                {
                    if (report != null) report.Errors.Add("Rejected reparse-point directory: " + dirPath);
                    return false;
                }
                if (Directory.GetFiles(dirPath).Length == 0 && Directory.GetDirectories(dirPath).Length == 0)
                {
                    Directory.Delete(dirPath, false);
                    if (report != null) report.DirsRemoved++;
                    return true;
                }
                return false;
            }
            catch (Exception ex)
            {
                if (report != null) report.Errors.Add("Failed removing directory " + dirPath + ": " + ex.Message);
                return false;
            }
        }

        private static void TryRemoveEmptyUpdatesParentDir(string stageDir, ShihabUpdateCleanupReport report)
        {
            try
            {
                if (string.IsNullOrWhiteSpace(stageDir)) return;
                string fullStage = Path.GetFullPath(stageDir).TrimEnd('\\', '/');
                string parentDir = Path.GetDirectoryName(fullStage);
                if (string.IsNullOrWhiteSpace(parentDir) || !Directory.Exists(parentDir)) return;
                string parentName = Path.GetFileName(parentDir.TrimEnd('\\', '/'));
                if (!string.Equals(parentName, "updates", StringComparison.OrdinalIgnoreCase)) return;
                if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(parentDir)) return;
                if (Directory.GetFiles(parentDir).Length == 0 && Directory.GetDirectories(parentDir).Length == 0)
                {
                    Directory.Delete(parentDir, false);
                    if (report != null) report.DirsRemoved++;
                }
            }
            catch { }
        }

        public static ShihabUpdateCleanupReport PurgeStaleUpdateStaging(string dataDirectory)
        {
            return PurgeStaleUpdateStaging(dataDirectory, 1, 0);
        }

        private static ShihabUpdateCleanupReport PurgeStaleUpdateStaging(string dataDirectory, int fileRetryAttempts, int fileRetryDelayMs)
        {
            ShihabUpdateCleanupReport report = new ShihabUpdateCleanupReport();
            if (string.IsNullOrWhiteSpace(dataDirectory))
            {
                return report;
            }

            try
            {
                string fullData = Path.GetFullPath(dataDirectory);
                string updatesDir = Path.Combine(fullData, "updates");
                if (!Directory.Exists(updatesDir))
                {
                    return report;
                }
                if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(updatesDir))
                {
                    report.Errors.Add("Rejected reparse point in updates staging path: " + updatesDir);
                    return report;
                }

                string[] looseFiles = Directory.GetFiles(updatesDir);
                for (int i = 0; i < looseFiles.Length; i++)
                {
                    TryDeleteFileWithRetry(looseFiles[i], fileRetryAttempts, fileRetryDelayMs, report);
                }

                string[] stageDirs = Directory.GetDirectories(updatesDir, "stage_*");
                for (int i = 0; i < stageDirs.Length; i++)
                {
                    SafeDeleteTreeRejectingReparsePoints(stageDirs[i], fileRetryAttempts, fileRetryDelayMs, report);
                }

                if (Directory.Exists(updatesDir) &&
                    !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(updatesDir) &&
                    Directory.GetFiles(updatesDir).Length == 0 &&
                    Directory.GetDirectories(updatesDir).Length == 0)
                {
                    try
                    {
                        Directory.Delete(updatesDir, false);
                        report.DirsRemoved++;
                    }
                    catch (Exception ex)
                    {
                        report.Errors.Add("Failed removing empty updates directory: " + ex.Message);
                    }
                }
            }
            catch (Exception ex)
            {
                report.Errors.Add("Staging cleanup error: " + ex.Message);
            }

            return report;
        }

        public static ShihabUpdateCleanupReport TidyOldUpdateArtifacts(string dataDirectory)
        {
            return TidyOldUpdateArtifacts(ShihabProcessAndPathSafety.CurrentExePath, dataDirectory);
        }

        public static ShihabUpdateCleanupReport TidyOldUpdateArtifacts(string exePath, string dataDirectory)
        {
            ShihabUpdateCleanupReport report = new ShihabUpdateCleanupReport();

            try
            {
                if (!string.IsNullOrWhiteSpace(exePath))
                {
                    string fullExe = Path.GetFullPath(exePath);
                    string exeDir = Path.GetDirectoryName(fullExe);
                    if (!string.IsNullOrWhiteSpace(exeDir) && Directory.Exists(exeDir))
                    {
                        if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(exeDir))
                        {
                            report.Errors.Add("Rejected reparse point in executable directory: " + exeDir);
                        }
                        else
                        {
                            string[] dirFiles = Directory.GetFiles(exeDir);
                            for (int i = 0; i < dirFiles.Length; i++)
                            {
                                string candidate = dirFiles[i];
                                if (string.Equals(Path.GetFullPath(candidate), fullExe, StringComparison.OrdinalIgnoreCase))
                                {
                                    continue;
                                }
                                string name = Path.GetFileName(candidate);
                                if (IsStaleExeDirArtifactName(name))
                                {
                                    TryDeleteFileWithRetry(candidate, 5, 150, report);
                                }
                            }

                            string extOldDir = Path.Combine(exeDir, "extension.old");
                            if (Directory.Exists(extOldDir))
                            {
                                SafeDeleteTreeRejectingReparsePoints(extOldDir, 5, 150, report);
                            }

                            string extNewDir = Path.Combine(exeDir, "extension.shihab_new");
                            if (Directory.Exists(extNewDir))
                            {
                                SafeDeleteTreeRejectingReparsePoints(extNewDir, 2, 100, report);
                            }
                        }
                    }
                }
            }
            catch (Exception ex)
            {
                report.Errors.Add("Executable directory cleanup error: " + ex.Message);
            }

            ShihabUpdateCleanupReport stageReport = PurgeStaleUpdateStaging(dataDirectory, 5, 150);
            report.FilesRemoved += stageReport.FilesRemoved;
            report.DirsRemoved += stageReport.DirsRemoved;
            report.BytesReclaimed += stageReport.BytesReclaimed;
            for (int i = 0; i < stageReport.Errors.Count; i++)
            {
                report.Errors.Add(stageReport.Errors[i]);
            }

            return report;
        }

        private static long MeasureDirectoryBytesNoFollow(string dirPath)
        {
            if (string.IsNullOrWhiteSpace(dirPath) || !Directory.Exists(dirPath)) return 0L;
            if (IsReparsePointEntry(dirPath)) return 0L;
            long total = 0L;
            try
            {
                string[] files = Directory.GetFiles(dirPath);
                for (int i = 0; i < files.Length; i++)
                {
                    if (IsReparsePointEntry(files[i])) continue;
                    try { total += new FileInfo(files[i]).Length; } catch { }
                }
                string[] subdirs = Directory.GetDirectories(dirPath);
                for (int i = 0; i < subdirs.Length; i++)
                {
                    total += MeasureDirectoryBytesNoFollow(subdirs[i]);
                }
            }
            catch { }
            return total;
        }

        public static long MeasureUpdateStagingBytes(string dataDirectory)
        {
            return MeasureUpdateStagingBytes(ShihabProcessAndPathSafety.CurrentExePath, dataDirectory);
        }

        public static long MeasureUpdateStagingBytes(string exePath, string dataDirectory)
        {
            long total = 0L;

            try
            {
                if (!string.IsNullOrWhiteSpace(exePath))
                {
                    string fullExe = Path.GetFullPath(exePath);
                    string exeDir = Path.GetDirectoryName(fullExe);
                    if (!string.IsNullOrWhiteSpace(exeDir) &&
                        Directory.Exists(exeDir) &&
                        !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(exeDir))
                    {
                        string[] dirFiles = Directory.GetFiles(exeDir);
                        for (int i = 0; i < dirFiles.Length; i++)
                        {
                            string candidate = dirFiles[i];
                            if (string.Equals(Path.GetFullPath(candidate), fullExe, StringComparison.OrdinalIgnoreCase)) continue;
                            if (IsStaleExeDirArtifactName(Path.GetFileName(candidate)) && !IsReparsePointEntry(candidate))
                            {
                                try { total += new FileInfo(candidate).Length; } catch { }
                            }
                        }

                        string extOldDir = Path.Combine(exeDir, "extension.old");
                        if (Directory.Exists(extOldDir) && !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(extOldDir))
                        {
                            total += MeasureDirectoryBytesNoFollow(extOldDir);
                        }

                        string extNewDir = Path.Combine(exeDir, "extension.shihab_new");
                        if (Directory.Exists(extNewDir) && !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(extNewDir))
                        {
                            total += MeasureDirectoryBytesNoFollow(extNewDir);
                        }
                    }
                }
            }
            catch { }

            try
            {
                if (!string.IsNullOrWhiteSpace(dataDirectory))
                {
                    string updatesDir = Path.Combine(Path.GetFullPath(dataDirectory), "updates");
                    if (Directory.Exists(updatesDir) && !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(updatesDir))
                    {
                        total += MeasureDirectoryBytesNoFollow(updatesDir);
                    }
                }
            }
            catch { }

            return total;
        }

        public static bool ScheduleDeleteTreeOnReboot(string rootPath)
        {
            if (string.IsNullOrWhiteSpace(rootPath)) return false;
            try
            {
                string full = Path.GetFullPath(rootPath).TrimEnd('\\', '/');
                string driveRoot = Path.GetPathRoot(full);
                if (string.IsNullOrWhiteSpace(driveRoot) ||
                    string.Equals(full, driveRoot.TrimEnd('\\', '/'), StringComparison.OrdinalIgnoreCase))
                {
                    return false;
                }
                if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(full))
                {
                    return false;
                }
                if (File.Exists(full))
                {
                    if (IsReparsePointEntry(full)) return false;
                    return MoveFileExW(full, null, MOVEFILE_DELAY_UNTIL_REBOOT);
                }
                if (!Directory.Exists(full))
                {
                    return false;
                }
                return ScheduleDeleteDirectoryTreeBottomUp(full);
            }
            catch
            {
                return false;
            }
        }

        private static bool ScheduleDeleteDirectoryTreeBottomUp(string dirPath)
        {
            if (IsReparsePointEntry(dirPath)) return false;
            bool allOk = true;

            string[] files = Directory.GetFiles(dirPath);
            for (int i = 0; i < files.Length; i++)
            {
                if (IsReparsePointEntry(files[i]))
                {
                    allOk = false;
                    continue;
                }
                if (!MoveFileExW(files[i], null, MOVEFILE_DELAY_UNTIL_REBOOT))
                {
                    allOk = false;
                }
            }

            string[] subdirs = Directory.GetDirectories(dirPath);
            for (int i = 0; i < subdirs.Length; i++)
            {
                if (!ScheduleDeleteDirectoryTreeBottomUp(subdirs[i]))
                {
                    allOk = false;
                }
            }

            if (IsReparsePointEntry(dirPath)) return false;
            if (!MoveFileExW(dirPath, null, MOVEFILE_DELAY_UNTIL_REBOOT))
            {
                allOk = false;
            }
            return allOk;
        }

        private static bool IsTrustedUpdateUri(string rawUrl, bool allowCustomOverrideHost, out Uri validatedUri)
        {
            validatedUri = null;
            if (!ShihabProcessAndPathSafety.TryValidateHttpUrl(rawUrl, true, out validatedUri))
            {
                return false;
            }
            if (!string.IsNullOrEmpty(validatedUri.UserInfo))
            {
                validatedUri = null;
                return false;
            }
            if (ShihabProcessAndPathSafety.IsHostDisallowedForOutboundSsrf(validatedUri.Host, true))
            {
                validatedUri = null;
                return false;
            }
            if (!allowCustomOverrideHost && !ShihabProcessAndPathSafety.IsOfficialMhsReleaseHttpsUri(validatedUri))
            {
                validatedUri = null;
                return false;
            }
            return true;
        }

        private static HttpWebRequest CreateSingleHopRequest(Uri uri, MehediAppConfiguration cfg)
        {
            EnforceModernTls();
            HttpWebRequest req = (HttpWebRequest)WebRequest.Create(uri);
            req.Method = "GET";
            req.AllowAutoRedirect = false;
            req.Timeout = 20000;
            req.ReadWriteTimeout = 30000;
            req.AutomaticDecompression = DecompressionMethods.GZip | DecompressionMethods.Deflate;
            req.UserAgent = "MHS-Download-Manager/" + GetCurrentAppVersion() + " (+https://github.com/sshihabb007/MHS-DOWNLOAD-MANAGER)";
            req.Accept = "application/vnd.github+json, application/octet-stream, */*";
            if (cfg != null)
            {
                ShihabDnsAndNetworkManager.ApplyNetworkBindingAndProxy(req, cfg, uri.AbsoluteUri);
            }
            return req;
        }

        private static HttpWebResponse GetUpdateResponseWithSafeRedirects(
            string initialUrl,
            bool allowCustomOverrideHost,
            MehediAppConfiguration cfg,
            CancellationToken cancelToken)
        {
            Uri currentUri;
            if (!IsTrustedUpdateUri(initialUrl, allowCustomOverrideHost, out currentUri))
            {
                throw new InvalidOperationException("Refused untrusted or insecure update URL: " + initialUrl);
            }

            for (int hop = 0; hop <= MaxRedirects; hop++)
            {
                cancelToken.ThrowIfCancellationRequested();
                HttpWebRequest req = CreateSingleHopRequest(currentUri, cfg);
                using (cancelToken.Register(delegate { try { req.Abort(); } catch { } }))
                {
                    HttpWebResponse resp = (HttpWebResponse)req.GetResponse();
                    int code = (int)resp.StatusCode;
                    if (code == 301 || code == 302 || code == 303 || code == 307 || code == 308)
                    {
                        string location = resp.Headers["Location"];
                        resp.Close();
                        if (string.IsNullOrWhiteSpace(location))
                        {
                            throw new WebException("Update server returned redirect without Location header.");
                        }
                        Uri resolvedNext;
                        if (!Uri.TryCreate(currentUri, location.Trim(), out resolvedNext))
                        {
                            throw new WebException("Update server returned malformed redirect URI.");
                        }
                        Uri trustedNext;
                        if (!IsTrustedUpdateUri(resolvedNext.AbsoluteUri, allowCustomOverrideHost, out trustedNext))
                        {
                            throw new InvalidOperationException("Refused insecure or off-origin update redirect: " + resolvedNext.AbsoluteUri);
                        }
                        currentUri = trustedNext;
                        continue;
                    }
                    return resp;
                }
            }
            throw new WebException("Too many update HTTP redirects.");
        }

        private static byte[] ReadBoundedResponseBytes(HttpWebResponse resp, long maxBytes, CancellationToken cancelToken)
        {
            using (Stream st = resp.GetResponseStream())
            using (MemoryStream ms = new MemoryStream())
            {
                if (st == null) return new byte[0];
                byte[] buf = new byte[16384];
                long total = 0;
                int r;
                while ((r = st.Read(buf, 0, buf.Length)) > 0)
                {
                    cancelToken.ThrowIfCancellationRequested();
                    total += r;
                    if (total > maxBytes)
                    {
                        throw new InvalidDataException("Update metadata response exceeds maximum allowed size.");
                    }
                    ms.Write(buf, 0, r);
                }
                return ms.ToArray();
            }
        }

        private static void SelectReleaseAssetsForMode(
            ShihabGitHubReleaseDto release,
            ShihabAppInstallMode mode,
            bool allowCustomOverrideHost,
            out ShihabGitHubAssetDto primaryAsset,
            out ShihabGitHubAssetDto sha256SumsAsset,
            out ShihabGitHubAssetDto extensionZipAsset)
        {
            primaryAsset = null;
            sha256SumsAsset = null;
            extensionZipAsset = null;
            if (release == null || release.Assets == null) return;

            ShihabGitHubAssetDto setupAsset = null;
            ShihabGitHubAssetDto portableAsset = null;

            for (int i = 0; i < release.Assets.Count; i++)
            {
                ShihabGitHubAssetDto a = release.Assets[i];
                if (a == null || string.IsNullOrWhiteSpace(a.Name) || string.IsNullOrWhiteSpace(a.BrowserDownloadUrl)) continue;
                Uri validUrl;
                if (!IsTrustedUpdateUri(a.BrowserDownloadUrl, allowCustomOverrideHost, out validUrl))
                {
                    continue;
                }
                if (a.Size < 0 || a.Size > MaxReleaseAssetBytes) continue;

                string lower = a.Name.Trim().ToLowerInvariant();
                if (lower == "sha256sums.txt" || lower == "sha256sums" || lower.EndsWith(".sha256", StringComparison.Ordinal))
                {
                    if (sha256SumsAsset == null || lower == "sha256sums.txt") sha256SumsAsset = a;
                }
                else if (lower.EndsWith(".zip", StringComparison.Ordinal) && lower.Contains("extension"))
                {
                    extensionZipAsset = a;
                }
                else if (lower.EndsWith(".exe", StringComparison.Ordinal) &&
                         !lower.Contains("arm64") &&
                         !lower.Contains("x86") &&
                         !lower.Contains("uninstall"))
                {
                    if (lower.Contains("setup"))
                    {
                        setupAsset = a;
                    }
                    else if (lower.Contains("portable") || lower == "mdm.exe")
                    {
                        portableAsset = a;
                    }
                }
            }

            if (mode == ShihabAppInstallMode.InstalledSetup)
            {
                primaryAsset = setupAsset;
            }
            else
            {
                // Portable mode NEVER falls back to Setup.exe (would overwrite mdm.exe with Setup.exe).
                primaryAsset = portableAsset;
            }
        }

        private static void SelectMatchingReleaseAssets(
            ShihabGitHubReleaseDto release,
            ShihabAppInstallMode mode,
            bool allowCustomOverrideHost,
            ShihabUpdateCheckResult result)
        {
            ShihabGitHubAssetDto primary;
            ShihabGitHubAssetDto sums;
            ShihabGitHubAssetDto extZip;
            SelectReleaseAssetsForMode(release, mode, allowCustomOverrideHost, out primary, out sums, out extZip);
            result.PrimaryAsset = primary;
            result.Sha256SumsAsset = sums;
            result.ExtensionZipAsset = extZip;
        }

        private static void ApplyResolvedReleaseToResult(
            ShihabGitHubReleaseDto chosen,
            string slug,
            string currentVer,
            MehediAppConfiguration cfg,
            bool ignoreSkippedVersion,
            bool hasCustomOverride,
            ShihabUpdateCheckResult res)
        {
            if (chosen == null)
            {
                res.Ok = true;
                res.UpdateAvailable = false;
                return;
            }

            string latestNorm = NormalizeVersionString(chosen.TagName);
            res.Ok = true;
            res.TagName = chosen.TagName;
            res.LatestVersion = latestNorm;
            res.ReleaseTitle = !string.IsNullOrWhiteSpace(chosen.Name) ? chosen.Name : ("MHS Download Manager " + chosen.TagName);
            res.ReleaseNotes = chosen.Body ?? "";

            string fallbackHtml = "https://github.com/" + slug + "/releases";
            Uri validatedHtml;
            if (!string.IsNullOrWhiteSpace(chosen.HtmlUrl) &&
                IsTrustedUpdateUri(chosen.HtmlUrl, hasCustomOverride, out validatedHtml))
            {
                res.HtmlUrl = validatedHtml.AbsoluteUri;
            }
            else
            {
                res.HtmlUrl = fallbackHtml;
            }

            res.PublishedAt = chosen.PublishedAt ?? "";
            res.IsPrerelease = chosen.Prerelease;

            SelectMatchingReleaseAssets(chosen, res.InstallMode, hasCustomOverride, res);

            bool newer = IsNewerVersion(latestNorm, currentVer);
            if (newer && !ignoreSkippedVersion && cfg != null && !string.IsNullOrWhiteSpace(cfg.ShihabSkippedUpdateVersion))
            {
                if (CompareSemVer(latestNorm, cfg.ShihabSkippedUpdateVersion) == 0)
                {
                    newer = false;
                }
            }
            res.UpdateAvailable = newer;

            if (cfg != null)
            {
                cfg.ShihabLastUpdateCheckUtc = DateTime.UtcNow.ToString("o", CultureInfo.InvariantCulture);
            }
            lock (_updateLock)
            {
                _lastCachedUpdate = res;
            }
        }

        private static string DecodeBasicHtmlEntities(string rawText)
        {
            if (string.IsNullOrEmpty(rawText)) return "";
            string s = Regex.Replace(rawText, @"<script[\s\S]*?</script>", "", RegexOptions.IgnoreCase);
            s = Regex.Replace(s, @"<style[\s\S]*?</style>", "", RegexOptions.IgnoreCase);
            s = Regex.Replace(s, @"<br\s*/?>", "\r\n", RegexOptions.IgnoreCase);
            s = Regex.Replace(s, @"</(?:p|div|li|tr|h[1-6])>", "\r\n", RegexOptions.IgnoreCase);
            s = Regex.Replace(s, @"<li[^>]*>", "• ", RegexOptions.IgnoreCase);
            s = Regex.Replace(s, @"<[^>]+>", "");
            s = s.Replace("&amp;", "&")
                 .Replace("&lt;", "<")
                 .Replace("&gt;", ">")
                 .Replace("&quot;", "\"")
                 .Replace("&#39;", "'")
                 .Replace("&apos;", "'")
                 .Replace("&nbsp;", " ")
                 .Replace("&mdash;", "\u2014")
                 .Replace("&ndash;", "\u2013");
            s = Regex.Replace(s, @"[ \t]{2,}", " ");
            s = Regex.Replace(s, @"(\r?\n){3,}", "\r\n\r\n");
            return s.Trim();
        }

        private static List<ShihabGitHubAssetDto> FetchAssetsFromSha256SumsUrl(
            string slug,
            string tag,
            MehediAppConfiguration cfg,
            CancellationToken cancelToken)
        {
            List<ShihabGitHubAssetDto> assets = new List<ShihabGitHubAssetDto>();
            string sumsUrl = "https://github.com/" + slug + "/releases/download/" + Uri.EscapeDataString(tag) + "/SHA256SUMS.txt";
            try
            {
                using (HttpWebResponse sumsResp = GetUpdateResponseWithSafeRedirects(sumsUrl, false, cfg, cancelToken))
                {
                    byte[] sumsBytes = ReadBoundedResponseBytes(sumsResp, MaxShaSumsBytes, cancelToken);
                    string sumsText = Encoding.UTF8.GetString(sumsBytes ?? new byte[0]).TrimStart('\uFEFF');
                    Dictionary<string, string> parsedSums = ParseSha256SumsText(sumsText);
                    if (parsedSums.Count > 0)
                    {
                        assets.Add(new ShihabGitHubAssetDto
                        {
                            Name = "SHA256SUMS.txt",
                            BrowserDownloadUrl = sumsUrl,
                            Size = sumsBytes != null ? sumsBytes.LongLength : 0
                        });
                        foreach (KeyValuePair<string, string> kv in parsedSums)
                        {
                            if (string.IsNullOrWhiteSpace(kv.Key)) continue;
                            assets.Add(new ShihabGitHubAssetDto
                            {
                                Name = kv.Key,
                                BrowserDownloadUrl = "https://github.com/" + slug + "/releases/download/" + Uri.EscapeDataString(tag) + "/" + Uri.EscapeDataString(kv.Key),
                                Digest = "sha256:" + kv.Value
                            });
                        }
                    }
                }
            }
            catch { }
            return assets;
        }

        private static bool TryResolveLatestReleaseFromGitHubWeb(
            string slug,
            MehediAppConfiguration cfg,
            out ShihabGitHubReleaseDto resolvedDto,
            out bool webNotFound)
        {
            resolvedDto = null;
            webNotFound = false;
            try
            {
                string webLatestUrl = "https://github.com/" + slug + "/releases/latest";
                Uri finalUri = null;
                string html = "";

                using (HttpWebResponse resp = GetUpdateResponseWithSafeRedirects(webLatestUrl, false, cfg, CancellationToken.None))
                {
                    finalUri = resp.ResponseUri;
                    byte[] htmlBytes = ReadBoundedResponseBytes(resp, MaxJsonApiBytes, CancellationToken.None);
                    html = Encoding.UTF8.GetString(htmlBytes ?? new byte[0]);
                }

                string tag = "";
                if (finalUri != null && !string.IsNullOrWhiteSpace(finalUri.AbsolutePath))
                {
                    Match tagPathMatch = Regex.Match(
                        finalUri.AbsolutePath,
                        @"/releases/tag/([^/?#]+)",
                        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
                    if (tagPathMatch.Success)
                    {
                        tag = Uri.UnescapeDataString(tagPathMatch.Groups[1].Value.Trim());
                    }
                }

                if (string.IsNullOrWhiteSpace(tag) && !string.IsNullOrEmpty(html))
                {
                    string escapedSlug = Regex.Escape(slug);
                    Match htmlTagMatch = Regex.Match(
                        html,
                        @"/" + escapedSlug + @"/releases/tag/(v?[0-9]+(?:\.[0-9]+)+(?:-[A-Za-z0-9.-]+)?)",
                        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
                    if (htmlTagMatch.Success)
                    {
                        tag = Uri.UnescapeDataString(htmlTagMatch.Groups[1].Value.Trim());
                    }
                }

                string verNorm = NormalizeVersionString(tag);
                if (string.IsNullOrWhiteSpace(tag) || verNorm == "0.0.0")
                {
                    return false;
                }

                string releaseUrl = "https://github.com/" + slug + "/releases/tag/" + Uri.EscapeDataString(tag);
                string notesSummary = "Release " + tag + " is available on GitHub Releases.\r\n\r\nFull changelog: " + releaseUrl;
                if (!string.IsNullOrEmpty(html))
                {
                    Match bodyMatch = Regex.Match(
                        html,
                        @"<div[^>]*class=""[^""]*markdown-body[^""]*""[^>]*>([\s\S]{1,16384}?)</div>",
                        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
                    if (bodyMatch.Success)
                    {
                        string extracted = DecodeBasicHtmlEntities(bodyMatch.Groups[1].Value);
                        if (!string.IsNullOrWhiteSpace(extracted))
                        {
                            notesSummary = extracted;
                        }
                    }
                }

                List<ShihabGitHubAssetDto> assets = FetchAssetsFromSha256SumsUrl(slug, tag, cfg, CancellationToken.None);

                resolvedDto = new ShihabGitHubReleaseDto
                {
                    TagName = tag,
                    Name = "MHS Download Manager " + tag,
                    Body = notesSummary,
                    HtmlUrl = releaseUrl,
                    Prerelease = tag.IndexOf('-') >= 0,
                    Draft = false,
                    Assets = assets
                };
                return true;
            }
            catch (WebException wex)
            {
                try
                {
                    HttpWebResponse httpResp = wex.Response as HttpWebResponse;
                    if (httpResp != null && httpResp.StatusCode == HttpStatusCode.NotFound)
                    {
                        webNotFound = true;
                    }
                }
                finally
                {
                    try { if (wex.Response != null) wex.Response.Close(); } catch { }
                }
                return false;
            }
            catch
            {
                return false;
            }
        }

        private static bool TryResolveReleaseCatalogFromGitHubWeb(
            string slug,
            MehediAppConfiguration cfg,
            bool includePrereleases,
            CancellationToken cancelToken,
            out List<ShihabGitHubReleaseDto> resolvedDtos,
            out bool webNotFound)
        {
            resolvedDtos = new List<ShihabGitHubReleaseDto>();
            webNotFound = false;
            try
            {
                string webReleasesUrl = "https://github.com/" + slug + "/releases";
                string html = "";
                using (HttpWebResponse resp = GetUpdateResponseWithSafeRedirects(webReleasesUrl, false, cfg, cancelToken))
                {
                    byte[] htmlBytes = ReadBoundedResponseBytes(resp, MaxJsonApiBytes, cancelToken);
                    html = Encoding.UTF8.GetString(htmlBytes ?? new byte[0]);
                }

                if (string.IsNullOrEmpty(html)) return false;

                string escapedSlug = Regex.Escape(slug);
                MatchCollection matches = Regex.Matches(
                    html,
                    @"/" + escapedSlug + @"/releases/tag/(v?[0-9]+(?:\.[0-9]+)+(?:-[A-Za-z0-9.-]+)?)",
                    RegexOptions.IgnoreCase | RegexOptions.CultureInvariant,
                    TimeSpan.FromMilliseconds(500));

                HashSet<string> seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                List<string> tags = new List<string>();
                for (int i = 0; i < matches.Count; i++)
                {
                    string rawTag = Uri.UnescapeDataString(matches[i].Groups[1].Value.Trim());
                    string norm = NormalizeVersionString(rawTag);
                    if (string.IsNullOrWhiteSpace(rawTag) || norm == "0.0.0") continue;
                    bool isPre = norm.IndexOf('-') >= 0;
                    if (!includePrereleases && isPre) continue;
                    if (seen.Add(norm))
                    {
                        tags.Add(rawTag);
                    }
                }

                if (tags.Count == 0) return false;

                tags.Sort(delegate(string a, string b)
                {
                    return CompareSemVer(b, a);
                });

                int count = Math.Min(tags.Count, MaxHtmlFallbackReleases);
                for (int i = 0; i < count; i++)
                {
                    cancelToken.ThrowIfCancellationRequested();
                    string tag = tags[i];
                    string releaseUrl = "https://github.com/" + slug + "/releases/tag/" + Uri.EscapeDataString(tag);
                    List<ShihabGitHubAssetDto> assets = FetchAssetsFromSha256SumsUrl(slug, tag, cfg, cancelToken);
                    resolvedDtos.Add(new ShihabGitHubReleaseDto
                    {
                        TagName = tag,
                        Name = "MHS Download Manager " + tag,
                        Body = "GitHub Release " + tag + " (" + releaseUrl + ")",
                        HtmlUrl = releaseUrl,
                        PublishedAt = "",
                        Prerelease = NormalizeVersionString(tag).IndexOf('-') >= 0,
                        Draft = false,
                        Assets = assets
                    });
                }

                return resolvedDtos.Count > 0;
            }
            catch (OperationCanceledException)
            {
                throw;
            }
            catch (WebException wex)
            {
                try
                {
                    HttpWebResponse httpResp = wex.Response as HttpWebResponse;
                    if (httpResp != null && httpResp.StatusCode == HttpStatusCode.NotFound)
                    {
                        webNotFound = true;
                    }
                }
                finally
                {
                    try { if (wex.Response != null) wex.Response.Close(); } catch { }
                }
                return false;
            }
            catch
            {
                return false;
            }
        }

        public static ShihabReleaseCatalogResult BuildReleaseCatalogFromDtos(
            List<ShihabGitHubReleaseDto> rawDtos,
            string slug,
            string currentVersion,
            ShihabAppInstallMode installMode,
            bool includePrereleases,
            bool allowCustomOverrideHost)
        {
            string normCurrent = string.IsNullOrWhiteSpace(currentVersion)
                ? GetCurrentAppVersion()
                : NormalizeVersionString(currentVersion);
            string safeSlug = ShihabProcessAndPathSafety.IsValidGitHubRepoSlug(slug) ? slug.Trim().Trim('/') : DefaultRepoSlug;

            ShihabReleaseCatalogResult result = new ShihabReleaseCatalogResult();
            result.Ok = true;
            result.CurrentVersion = normCurrent;
            result.InstallMode = installMode;

            if (rawDtos == null || rawDtos.Count == 0)
            {
                return result;
            }

            HashSet<string> seenVersions = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            List<ShihabReleaseCatalogEntry> entries = new List<ShihabReleaseCatalogEntry>();

            for (int i = 0; i < rawDtos.Count; i++)
            {
                ShihabGitHubReleaseDto dto = rawDtos[i];
                if (dto == null || dto.Draft || string.IsNullOrWhiteSpace(dto.TagName)) continue;
                if (!includePrereleases && dto.Prerelease) continue;

                string normVer = NormalizeVersionString(dto.TagName);
                if (string.IsNullOrWhiteSpace(normVer) || normVer == "0.0.0") continue;
                if (!seenVersions.Add(normVer)) continue;

                ShihabGitHubAssetDto primary;
                ShihabGitHubAssetDto sums;
                ShihabGitHubAssetDto extZip;
                SelectReleaseAssetsForMode(dto, installMode, allowCustomOverrideHost, out primary, out sums, out extZip);

                string fallbackUrl = "https://github.com/" + safeSlug + "/releases/tag/" + Uri.EscapeDataString(dto.TagName.Trim());
                Uri validatedHtml;
                string finalHtmlUrl = (!string.IsNullOrWhiteSpace(dto.HtmlUrl) &&
                                       IsTrustedUpdateUri(dto.HtmlUrl, allowCustomOverrideHost, out validatedHtml))
                    ? validatedHtml.AbsoluteUri
                    : fallbackUrl;

                int cmp = CompareSemVer(normVer, normCurrent);
                ShihabVersionSwitchDirection dir = cmp > 0
                    ? ShihabVersionSwitchDirection.Upgrade
                    : (cmp < 0 ? ShihabVersionSwitchDirection.Rollback : ShihabVersionSwitchDirection.Reinstall);

                ShihabReleaseCatalogEntry entry = new ShihabReleaseCatalogEntry();
                entry.TagName = dto.TagName.Trim();
                entry.Version = normVer;
                entry.ReleaseTitle = !string.IsNullOrWhiteSpace(dto.Name)
                    ? dto.Name.Trim()
                    : ("MHS Download Manager " + dto.TagName.Trim());
                entry.ReleaseNotes = dto.Body ?? "";
                entry.HtmlUrl = finalHtmlUrl;
                entry.PublishedAt = dto.PublishedAt ?? "";
                entry.IsPrerelease = dto.Prerelease;
                entry.IsCurrent = (cmp == 0);
                entry.IsLatest = false;
                entry.Direction = dir;
                entry.InstallMode = installMode;
                entry.PrimaryAsset = primary;
                entry.Sha256SumsAsset = sums;
                entry.ExtensionZipAsset = extZip;
                entries.Add(entry);
            }

            entries.Sort(delegate(ShihabReleaseCatalogEntry a, ShihabReleaseCatalogEntry b)
            {
                return CompareSemVer(b.Version, a.Version);
            });

            if (entries.Count > 0)
            {
                entries[0].IsLatest = true;
            }

            result.Releases = entries;
            return result;
        }

        public static Task<ShihabReleaseCatalogResult> ListReleasesAsync(
            MehediAppConfiguration config,
            bool includePrereleases,
            CancellationToken ct)
        {
            return Task.Run(delegate
            {
                return ListReleases(config, includePrereleases, ct);
            });
        }

        public static ShihabReleaseCatalogResult ListReleases(
            MehediAppConfiguration config,
            bool includePrereleases,
            CancellationToken ct)
        {
            ShihabAppInstallMode installMode = DetectCurrentInstallMode();
            string currentVer = GetCurrentAppVersion();
            ShihabReleaseCatalogResult res = new ShihabReleaseCatalogResult();
            res.CurrentVersion = currentVer;
            res.InstallMode = installMode;

            string slug = DefaultRepoSlug;
            bool hasCustomOverride = false;
#if DEBUG
            if (config != null && !string.IsNullOrWhiteSpace(config.ShihabUpdateRepoSlug))
            {
                slug = config.ShihabUpdateRepoSlug.Trim().Trim('/');
            }
            hasCustomOverride = config != null && !string.IsNullOrWhiteSpace(config.ShihabUpdateApiOverrideUrl);
#endif
            if (!ShihabProcessAndPathSafety.IsValidGitHubRepoSlug(slug))
            {
                res.Ok = false;
                res.ErrorMessage = "Invalid GitHub repository slug configuration.";
                return res;
            }

            try
            {
                ct.ThrowIfCancellationRequested();
                string apiUrl = hasCustomOverride
                    ? config.ShihabUpdateApiOverrideUrl.Trim()
                    : ("https://api.github.com/repos/" + slug + "/releases?per_page=30");

                byte[] jsonBytes;
                using (HttpWebResponse resp = GetUpdateResponseWithSafeRedirects(apiUrl, hasCustomOverride, config, ct))
                {
                    jsonBytes = ReadBoundedResponseBytes(resp, MaxJsonApiBytes, ct);
                }

                if (jsonBytes.Length >= 3 && jsonBytes[0] == 0xEF && jsonBytes[1] == 0xBB && jsonBytes[2] == 0xBF)
                {
                    byte[] noBom = new byte[jsonBytes.Length - 3];
                    Buffer.BlockCopy(jsonBytes, 3, noBom, 0, noBom.Length);
                    jsonBytes = noBom;
                }

                List<ShihabGitHubReleaseDto> dtos = new List<ShihabGitHubReleaseDto>();
                string trimmedStart = Encoding.UTF8.GetString(jsonBytes).TrimStart('\uFEFF', ' ', '\t', '\r', '\n');
                if (trimmedStart.StartsWith("[", StringComparison.Ordinal))
                {
                    using (MemoryStream ms = new MemoryStream(jsonBytes))
                    {
                        DataContractJsonSerializer ser = new DataContractJsonSerializer(typeof(List<ShihabGitHubReleaseDto>));
                        List<ShihabGitHubReleaseDto> parsed = ser.ReadObject(ms) as List<ShihabGitHubReleaseDto>;
                        if (parsed != null) dtos = parsed;
                    }
                }
                else if (trimmedStart.StartsWith("{", StringComparison.Ordinal))
                {
                    using (MemoryStream ms = new MemoryStream(jsonBytes))
                    {
                        DataContractJsonSerializer ser = new DataContractJsonSerializer(typeof(ShihabGitHubReleaseDto));
                        ShihabGitHubReleaseDto single = ser.ReadObject(ms) as ShihabGitHubReleaseDto;
                        if (single != null) dtos.Add(single);
                    }
                }

                return BuildReleaseCatalogFromDtos(dtos, slug, currentVer, installMode, includePrereleases, hasCustomOverride);
            }
            catch (OperationCanceledException)
            {
                res.Ok = false;
                res.ErrorMessage = "Release catalog request canceled.";
                return res;
            }
            catch (WebException wex)
            {
                bool apiNotFound = false;
                bool rateLimited = false;
                try
                {
                    HttpWebResponse httpResp = wex.Response as HttpWebResponse;
                    if (httpResp != null)
                    {
                        int code = (int)httpResp.StatusCode;
                        if (code == 404) apiNotFound = true;
                        if (code == 403 || code == 429) rateLimited = true;
                    }
                }
                finally
                {
                    try { if (wex.Response != null) wex.Response.Close(); } catch { }
                }

                if (!hasCustomOverride && (rateLimited || !apiNotFound))
                {
                    try
                    {
                        List<ShihabGitHubReleaseDto> webDtos;
                        bool webNotFound;
                        if (TryResolveReleaseCatalogFromGitHubWeb(slug, config, includePrereleases, ct, out webDtos, out webNotFound))
                        {
                            return BuildReleaseCatalogFromDtos(webDtos, slug, currentVer, installMode, includePrereleases, false);
                        }
                        if (apiNotFound || webNotFound)
                        {
                            res.Ok = true;
                            res.ErrorMessage = "No published GitHub releases yet.";
                            return res;
                        }
                    }
                    catch (OperationCanceledException)
                    {
                        res.Ok = false;
                        res.ErrorMessage = "Release catalog request canceled.";
                        return res;
                    }
                }
                else if (apiNotFound)
                {
                    res.Ok = true;
                    res.ErrorMessage = "No published GitHub releases yet.";
                    return res;
                }

                res.Ok = false;
                res.ErrorMessage = "Failed to fetch GitHub releases: " + wex.Message;
                return res;
            }
            catch (Exception ex)
            {
                if (!hasCustomOverride)
                {
                    try
                    {
                        List<ShihabGitHubReleaseDto> webDtos;
                        bool webNotFound;
                        if (TryResolveReleaseCatalogFromGitHubWeb(slug, config, includePrereleases, ct, out webDtos, out webNotFound))
                        {
                            return BuildReleaseCatalogFromDtos(webDtos, slug, currentVer, installMode, includePrereleases, false);
                        }
                    }
                    catch (OperationCanceledException)
                    {
                        res.Ok = false;
                        res.ErrorMessage = "Release catalog request canceled.";
                        return res;
                    }
                    catch { }
                }
                res.Ok = false;
                res.ErrorMessage = "Failed to fetch GitHub releases: " + ex.Message;
                return res;
            }
        }

        public static ShihabUpdateCheckResult CheckForUpdates(MehediAppConfiguration cfg, bool ignoreSkippedVersion)
        {
            ShihabUpdateCheckResult res = new ShihabUpdateCheckResult();
            res.InstallMode = DetectCurrentInstallMode();
            string currentVer = GetCurrentAppVersion();
            res.CurrentVersion = currentVer;

            string slug = DefaultRepoSlug;
            bool includePre = cfg != null && cfg.ShihabUpdateIncludePrereleases;
            bool hasCustomOverride = false;
#if DEBUG
            if (cfg != null && !string.IsNullOrWhiteSpace(cfg.ShihabUpdateRepoSlug))
            {
                slug = cfg.ShihabUpdateRepoSlug.Trim().Trim('/');
            }
            hasCustomOverride = cfg != null && !string.IsNullOrWhiteSpace(cfg.ShihabUpdateApiOverrideUrl);
#endif
            if (!ShihabProcessAndPathSafety.IsValidGitHubRepoSlug(slug))
            {
                res.Ok = false;
                res.ErrorMessage = "Invalid GitHub repository slug configuration.";
                return res;
            }

            try
            {
                string apiUrl;
                if (hasCustomOverride)
                {
                    apiUrl = cfg.ShihabUpdateApiOverrideUrl.Trim();
                }
                else if (includePre)
                {
                    apiUrl = "https://api.github.com/repos/" + slug + "/releases?per_page=10";
                }
                else
                {
                    apiUrl = "https://api.github.com/repos/" + slug + "/releases/latest";
                }

                byte[] jsonBytes;
                using (HttpWebResponse resp = GetUpdateResponseWithSafeRedirects(apiUrl, hasCustomOverride, cfg, CancellationToken.None))
                {
                    jsonBytes = ReadBoundedResponseBytes(resp, MaxJsonApiBytes, CancellationToken.None);
                }

                if (jsonBytes.Length >= 3 && jsonBytes[0] == 0xEF && jsonBytes[1] == 0xBB && jsonBytes[2] == 0xBF)
                {
                    byte[] noBom = new byte[jsonBytes.Length - 3];
                    Buffer.BlockCopy(jsonBytes, 3, noBom, 0, noBom.Length);
                    jsonBytes = noBom;
                }

                ShihabGitHubReleaseDto chosen = null;
                string trimmedStart = Encoding.UTF8.GetString(jsonBytes).TrimStart('\uFEFF', ' ', '\t', '\r', '\n');
                if (trimmedStart.StartsWith("[", StringComparison.Ordinal))
                {
                    using (MemoryStream ms = new MemoryStream(jsonBytes))
                    {
                        DataContractJsonSerializer ser = new DataContractJsonSerializer(typeof(List<ShihabGitHubReleaseDto>));
                        List<ShihabGitHubReleaseDto> list = ser.ReadObject(ms) as List<ShihabGitHubReleaseDto>;
                        if (list != null)
                        {
                            for (int i = 0; i < list.Count; i++)
                            {
                                ShihabGitHubReleaseDto cand = list[i];
                                if (cand == null || cand.Draft || string.IsNullOrWhiteSpace(cand.TagName)) continue;
                                if (!includePre && cand.Prerelease) continue;
                                if (chosen == null || CompareSemVer(cand.TagName, chosen.TagName) > 0)
                                {
                                    chosen = cand;
                                }
                            }
                        }
                    }
                }
                else
                {
                    using (MemoryStream ms = new MemoryStream(jsonBytes))
                    {
                        DataContractJsonSerializer ser = new DataContractJsonSerializer(typeof(ShihabGitHubReleaseDto));
                        ShihabGitHubReleaseDto single = ser.ReadObject(ms) as ShihabGitHubReleaseDto;
                        if (single != null && !single.Draft && !string.IsNullOrWhiteSpace(single.TagName))
                        {
                            if (includePre || !single.Prerelease)
                            {
                                chosen = single;
                            }
                        }
                    }
                }

                ApplyResolvedReleaseToResult(chosen, slug, currentVer, cfg, ignoreSkippedVersion, hasCustomOverride, res);
                return res;
            }
            catch (WebException wex)
            {
                bool apiNotFound = false;
                try
                {
                    HttpWebResponse httpResp = wex.Response as HttpWebResponse;
                    if (httpResp != null && httpResp.StatusCode == HttpStatusCode.NotFound)
                    {
                        apiNotFound = true;
                    }
                }
                finally
                {
                    try { if (wex.Response != null) wex.Response.Close(); } catch { }
                }

                if (!hasCustomOverride)
                {
                    ShihabGitHubReleaseDto webDto;
                    bool webNotFound;
                    if (TryResolveLatestReleaseFromGitHubWeb(slug, cfg, out webDto, out webNotFound))
                    {
                        ApplyResolvedReleaseToResult(webDto, slug, currentVer, cfg, ignoreSkippedVersion, false, res);
                        return res;
                    }
                    if (apiNotFound || webNotFound)
                    {
                        res.Ok = true;
                        res.UpdateAvailable = false;
                        res.ErrorMessage = "No published GitHub releases yet.";
                        return res;
                    }
                }
                else if (apiNotFound)
                {
                    res.Ok = true;
                    res.UpdateAvailable = false;
                    res.ErrorMessage = "No published GitHub releases yet.";
                    return res;
                }

                res.Ok = false;
                res.ErrorMessage = "Update check failed: " + wex.Message;
                return res;
            }
            catch (Exception ex)
            {
                if (!hasCustomOverride)
                {
                    ShihabGitHubReleaseDto webDto;
                    bool webNotFound;
                    if (TryResolveLatestReleaseFromGitHubWeb(slug, cfg, out webDto, out webNotFound))
                    {
                        ApplyResolvedReleaseToResult(webDto, slug, currentVer, cfg, ignoreSkippedVersion, false, res);
                        return res;
                    }
                }
                res.Ok = false;
                res.ErrorMessage = "Update check failed: " + ex.Message;
                return res;
            }
        }

        public static Dictionary<string, string> ParseSha256SumsText(string sumsContent)
        {
            Dictionary<string, string> map = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            if (string.IsNullOrWhiteSpace(sumsContent)) return map;
            string[] lines = sumsContent.Split(new char[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries);
            for (int i = 0; i < lines.Length; i++)
            {
                string line = lines[i].Trim('\uFEFF', ' ', '\t');
                if (string.IsNullOrEmpty(line) || line.StartsWith("#", StringComparison.Ordinal)) continue;
                try
                {
                    Match m = ShaLineRx.Match(line);
                    if (m.Success)
                    {
                        string hash = m.Groups[1].Value.ToLowerInvariant();
                        string rawFile = m.Groups[2].Value.Trim();
                        string file = ShihabProcessAndPathSafety.SanitizeFileName(Path.GetFileName(rawFile), "");
                        if (!string.IsNullOrEmpty(file))
                        {
                            string existing;
                            if (map.TryGetValue(file, out existing) && !string.Equals(existing, hash, StringComparison.OrdinalIgnoreCase))
                            {
                                map.Remove(file);
                                continue;
                            }
                            map[file] = hash;
                        }
                    }
                }
                catch { }
            }
            return map;
        }

        private static string ResolveExpectedSha256ForAsset(
            ShihabGitHubAssetDto asset,
            Dictionary<string, string> parsedSums)
        {
            if (asset == null) return "";
            string fromSumsHex = "";
            if (parsedSums != null && !string.IsNullOrEmpty(asset.Name))
            {
                string sanitizedAsset = ShihabProcessAndPathSafety.SanitizeFileName(Path.GetFileName(asset.Name), "");
                string fromSums;
                if (!string.IsNullOrEmpty(sanitizedAsset) &&
                    parsedSums.TryGetValue(sanitizedAsset, out fromSums) &&
                    IsValidSha256Hex(fromSums))
                {
                    fromSumsHex = fromSums.ToLowerInvariant();
                }
            }

            string fromDigestHex = "";
            if (!string.IsNullOrWhiteSpace(asset.Digest))
            {
                string d = asset.Digest.Trim();
                if (d.StartsWith("sha256:", StringComparison.OrdinalIgnoreCase))
                {
                    string hex = d.Substring(7).Trim().ToLowerInvariant();
                    if (IsValidSha256Hex(hex))
                    {
                        fromDigestHex = hex;
                    }
                }
            }

            if (!string.IsNullOrEmpty(fromSumsHex) && !string.IsNullOrEmpty(fromDigestHex))
            {
                if (!ShihabProcessAndPathSafety.FixedTimeEqualsAscii(fromSumsHex, fromDigestHex))
                {
                    return "";
                }
                return fromSumsHex;
            }
            if (!string.IsNullOrEmpty(fromSumsHex)) return fromSumsHex;
            return fromDigestHex;
        }

        private static bool DoesTargetTagMatchRelease(string requestedTag, string releaseTag, string releaseVersion)
        {
            if (string.IsNullOrWhiteSpace(requestedTag)) return false;
            string reqTrim = requestedTag.Trim();
            string relTrim = (releaseTag ?? "").Trim();
            if (!string.IsNullOrEmpty(relTrim) && string.Equals(reqTrim, relTrim, StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }
            string reqNorm = NormalizeVersionString(reqTrim);
            string relNorm = !string.IsNullOrWhiteSpace(relTrim)
                ? NormalizeVersionString(relTrim)
                : NormalizeVersionString(releaseVersion);
            if (reqNorm == "0.0.0" || relNorm == "0.0.0") return false;
            return string.Equals(reqNorm, relNorm, StringComparison.OrdinalIgnoreCase) &&
                   CompareSemVer(reqNorm, relNorm) == 0;
        }

        private static bool AssetDownloadUrlMatchesTagIfGitHubDownload(string downloadUrl, string expectedTag)
        {
            if (string.IsNullOrWhiteSpace(downloadUrl) || string.IsNullOrWhiteSpace(expectedTag)) return true;
            Uri u;
            if (!Uri.TryCreate(downloadUrl, UriKind.Absolute, out u)) return false;
            if (!string.Equals(u.Host, "github.com", StringComparison.OrdinalIgnoreCase)) return true;
            Match m = Regex.Match(u.AbsolutePath ?? "", @"/releases/download/([^/]+)/", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
            if (!m.Success) return true;
            string urlTag = Uri.UnescapeDataString(m.Groups[1].Value.Trim());
            return DoesTargetTagMatchRelease(expectedTag, urlTag, "");
        }

        public static Task<ShihabUpdateDownloadResult> DownloadAndVerifyAsync(
            ShihabUpdateCheckResult checkResult,
            MehediAppConfiguration cfg,
            string dataDirectory,
            Action<long, long, string> progressCallback,
            CancellationToken cancelToken)
        {
            return DownloadReleaseWithIntentAsync(
                checkResult,
                cfg,
                dataDirectory,
                ShihabUpdateIntentKind.AutomaticUpgrade,
                checkResult != null ? checkResult.TagName : "",
                progressCallback,
                cancelToken);
        }

        public static Task<ShihabUpdateDownloadResult> DownloadReleaseWithIntentAsync(
            ShihabReleaseCatalogEntry entry,
            MehediAppConfiguration cfg,
            string dataDirectory,
            ShihabUpdateIntentKind intentKind,
            Action<long, long, string> progressCallback,
            CancellationToken cancelToken)
        {
            ShihabUpdateCheckResult checkResult = entry != null ? entry.ToUpdateCheckResult(GetCurrentAppVersion()) : null;
            string tag = entry != null ? entry.TagName : "";
            return DownloadReleaseWithIntentAsync(
                checkResult,
                cfg,
                dataDirectory,
                intentKind,
                tag,
                progressCallback,
                cancelToken);
        }

        public static Task<ShihabUpdateDownloadResult> DownloadReleaseWithIntentAsync(
            ShihabUpdateCheckResult checkResult,
            MehediAppConfiguration cfg,
            string dataDirectory,
            ShihabUpdateIntent intent,
            Action<long, long, string> progressCallback,
            CancellationToken cancelToken)
        {
            return DownloadReleaseWithIntentAsync(
                checkResult,
                cfg,
                dataDirectory,
                intent.Kind,
                intent.TargetTag,
                progressCallback,
                cancelToken);
        }

        public static Task<ShihabUpdateDownloadResult> DownloadReleaseWithIntentAsync(
            ShihabUpdateCheckResult checkResult,
            MehediAppConfiguration cfg,
            string dataDirectory,
            ShihabUpdateIntentKind intentKind,
            string targetTag,
            Action<long, long, string> progressCallback,
            CancellationToken cancelToken)
        {
            return Task.Run(delegate
            {
                return DownloadReleaseWithIntent(
                    checkResult,
                    cfg,
                    dataDirectory,
                    intentKind,
                    targetTag,
                    progressCallback,
                    cancelToken);
            });
        }

        public static ShihabUpdateDownloadResult DownloadReleaseWithIntent(
            ShihabUpdateCheckResult checkResult,
            MehediAppConfiguration cfg,
            string dataDirectory,
            ShihabUpdateIntentKind intentKind,
            string targetTag,
            Action<long, long, string> progressCallback,
            CancellationToken cancelToken)
        {
            ShihabUpdateDownloadResult result = new ShihabUpdateDownloadResult();
            result.IntentKind = intentKind;

            if (checkResult == null || checkResult.PrimaryAsset == null || string.IsNullOrWhiteSpace(checkResult.PrimaryAsset.BrowserDownloadUrl))
            {
                result.ErrorMessage = "Release does not contain a compatible Windows x64 binary asset for the current install mode.";
                return result;
            }

            string primaryAssetName = (checkResult.PrimaryAsset.Name ?? "").Trim();
            bool assetIsSetup = primaryAssetName.IndexOf("setup", StringComparison.OrdinalIgnoreCase) >= 0;
            if (checkResult.InstallMode == ShihabAppInstallMode.Portable && assetIsSetup)
            {
                result.ErrorMessage = "Security check refused update: Setup installer asset cannot be used in Portable install mode.";
                return result;
            }
            if (checkResult.InstallMode == ShihabAppInstallMode.InstalledSetup && !assetIsSetup)
            {
                result.ErrorMessage = "Security check refused update: Installed Setup mode requires the official Setup installer asset.";
                return result;
            }

            string currentVer = GetCurrentAppVersion();
            string candidateVer = !string.IsNullOrWhiteSpace(checkResult.LatestVersion)
                ? NormalizeVersionString(checkResult.LatestVersion)
                : NormalizeVersionString(checkResult.TagName);
            if (string.IsNullOrWhiteSpace(candidateVer) || candidateVer == "0.0.0")
            {
                result.ErrorMessage = "Security check refused update: target release version is invalid.";
                return result;
            }

            int verCmp = CompareSemVer(candidateVer, currentVer);
            result.Direction = verCmp > 0
                ? ShihabVersionSwitchDirection.Upgrade
                : (verCmp < 0 ? ShihabVersionSwitchDirection.Rollback : ShihabVersionSwitchDirection.Reinstall);
            result.TargetVersion = candidateVer;
            result.TargetTag = !string.IsNullOrWhiteSpace(checkResult.TagName) ? checkResult.TagName.Trim() : ("v" + candidateVer);

            if (intentKind == ShihabUpdateIntentKind.AutomaticUpgrade)
            {
                if (verCmp <= 0)
                {
                    result.ErrorMessage = "Security check refused automatic update: candidate version " + candidateVer + " is not newer than current version " + currentVer + ".";
                    return result;
                }
            }
            else
            {
                if (string.IsNullOrWhiteSpace(targetTag))
                {
                    result.ErrorMessage = "Security check refused explicit version switch: target release tag is required.";
                    return result;
                }
                if (!DoesTargetTagMatchRelease(targetTag, checkResult.TagName, candidateVer))
                {
                    result.ErrorMessage = "Security check refused explicit version switch: target tag '" + targetTag + "' does not match release '" + result.TargetTag + "'.";
                    return result;
                }
                if (!AssetDownloadUrlMatchesTagIfGitHubDownload(checkResult.PrimaryAsset.BrowserDownloadUrl, targetTag))
                {
                    result.ErrorMessage = "Security check refused explicit version switch: asset URL tag mismatch for '" + targetTag + "'.";
                    return result;
                }
            }

            if (string.IsNullOrWhiteSpace(dataDirectory))
            {
                result.ErrorMessage = "Update staging data directory is required.";
                return result;
            }

            string runStageDir = "";
            try
            {
                cancelToken.ThrowIfCancellationRequested();

                string fullDataDir = Path.GetFullPath(dataDirectory);
                string updatesDir = Path.Combine(fullDataDir, "updates");
                if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(fullDataDir) ||
                    ShihabProcessAndPathSafety.HasAnyReparsePointInPath(updatesDir))
                {
                    result.ErrorMessage = "Security check refused update: unsafe reparse point in updates directory.";
                    return result;
                }

                // Purge stale staging directories before creating a new one so aborted downloads never accumulate.
                PurgeStaleUpdateStaging(fullDataDir);

                Directory.CreateDirectory(updatesDir);
                runStageDir = Path.Combine(updatesDir, "stage_" + Guid.NewGuid().ToString("N"));
                Directory.CreateDirectory(runStageDir);
                ShihabSecretsVault.ApplyRestrictedUserDirectoryAcl(runStageDir);

                bool hasOverride = false;
#if DEBUG
                hasOverride = cfg != null && !string.IsNullOrWhiteSpace(cfg.ShihabUpdateApiOverrideUrl);
#endif

                Uri validatedPrimaryUri;
                if (!IsTrustedUpdateUri(checkResult.PrimaryAsset.BrowserDownloadUrl, hasOverride, out validatedPrimaryUri))
                {
                    CleanupFailedStage(runStageDir);
                    result.ErrorMessage = "Security check refused update: untrusted or insecure asset URL.";
                    return result;
                }

                Dictionary<string, string> sumsMap = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                if (checkResult.Sha256SumsAsset != null && !string.IsNullOrWhiteSpace(checkResult.Sha256SumsAsset.BrowserDownloadUrl))
                {
                    if (progressCallback != null) progressCallback(0, 100, "Fetching SHA256SUMS.txt cryptographic manifest...");
                    using (HttpWebResponse sumsResp = GetUpdateResponseWithSafeRedirects(checkResult.Sha256SumsAsset.BrowserDownloadUrl, hasOverride, cfg, cancelToken))
                    {
                        byte[] sumBytes = ReadBoundedResponseBytes(sumsResp, MaxShaSumsBytes, cancelToken);
                        sumsMap = ParseSha256SumsText(Encoding.UTF8.GetString(sumBytes));
                    }
                }

                string expectedPrimaryHash = ResolveExpectedSha256ForAsset(checkResult.PrimaryAsset, sumsMap);
                if (!IsValidSha256Hex(expectedPrimaryHash))
                {
                    CleanupFailedStage(runStageDir);
                    result.ErrorMessage = "Security check refused update: missing or conflicting SHA-256 digest in SHA256SUMS.txt or release metadata for " + checkResult.PrimaryAsset.Name;
                    return result;
                }
                checkResult.ExpectedPrimarySha256 = expectedPrimaryHash;

                string safeAssetName = ShihabProcessAndPathSafety.SanitizeFileName(checkResult.PrimaryAsset.Name, "update.exe");
                string tempPart = Path.Combine(runStageDir, safeAssetName + ".download");
                string finalVerified = Path.Combine(runStageDir, safeAssetName);

                string dlErr;
                if (!DownloadStreamWithSha256Check(
                        checkResult.PrimaryAsset.BrowserDownloadUrl,
                        hasOverride,
                        tempPart,
                        finalVerified,
                        expectedPrimaryHash,
                        checkResult.PrimaryAsset.Size,
                        cfg,
                        progressCallback,
                        cancelToken,
                        out dlErr))
                {
                    CleanupFailedStage(runStageDir);
                    result.ErrorMessage = dlErr;
                    return result;
                }
                ShihabSecretsVault.ApplyRestrictedUserFileAcl(finalVerified);

                string verifiedExtPath = "";
                string expectedExtHash = "";
                if (checkResult.InstallMode == ShihabAppInstallMode.Portable &&
                    checkResult.ExtensionZipAsset != null &&
                    !string.IsNullOrWhiteSpace(checkResult.ExtensionZipAsset.BrowserDownloadUrl))
                {
                    string resolvedExtHash = ResolveExpectedSha256ForAsset(checkResult.ExtensionZipAsset, sumsMap);
                    if (IsValidSha256Hex(resolvedExtHash))
                    {
                        checkResult.ExpectedExtensionSha256 = resolvedExtHash;
                        string extName = ShihabProcessAndPathSafety.SanitizeFileName(checkResult.ExtensionZipAsset.Name, "extension.zip");
                        string extPart = Path.Combine(runStageDir, extName + ".download");
                        string extFinal = Path.Combine(runStageDir, extName);
                        string extErr;
                        if (!DownloadStreamWithSha256Check(
                                checkResult.ExtensionZipAsset.BrowserDownloadUrl,
                                hasOverride,
                                extPart,
                                extFinal,
                                resolvedExtHash,
                                checkResult.ExtensionZipAsset.Size,
                                cfg,
                                progressCallback,
                                cancelToken,
                                out extErr))
                        {
                            CleanupFailedStage(runStageDir);
                            result.ErrorMessage = "Extension package verification failed: " + extErr;
                            return result;
                        }
                        ShihabSecretsVault.ApplyRestrictedUserFileAcl(extFinal);
                        verifiedExtPath = extFinal;
                        expectedExtHash = resolvedExtHash;
                    }
                }

                if (progressCallback != null) progressCallback(100, 100, "Verifying SHA-256 over pinned handle...");

                ShihabPinnedVerifiedUpdate pinned = ShihabPinnedVerifiedUpdate.OpenAndVerify(
                    finalVerified,
                    expectedPrimaryHash,
                    runStageDir,
                    verifiedExtPath,
                    expectedExtHash,
                    result.TargetTag,
                    candidateVer,
                    checkResult.InstallMode);

                result.Ok = true;
                result.VerifiedUpdate = pinned;
                result.VerifiedPrimaryPath = pinned.PrimaryFilePath;
                result.VerifiedExtensionZipPath = pinned.ExtensionZipPath;
                result.StageDirectory = pinned.StageDirectory;
                result.ExpectedPrimarySha256 = pinned.ExpectedPrimarySha256;
                result.ExpectedExtensionSha256 = pinned.ExpectedExtensionSha256;
                return result;
            }
            catch (OperationCanceledException)
            {
                CleanupFailedStage(runStageDir);
                result.Ok = false;
                result.ErrorMessage = "Update canceled by user.";
                return result;
            }
            catch (Exception ex)
            {
                CleanupFailedStage(runStageDir);
                result.Ok = false;
                result.ErrorMessage = "Update download failed: " + ex.Message;
                return result;
            }
        }

        private static void CleanupFailedStage(string stageDir)
        {
            if (string.IsNullOrWhiteSpace(stageDir)) return;
            try
            {
                SafeDeleteTreeRejectingReparsePoints(stageDir, 1, 0, null);
                TryRemoveEmptyUpdatesParentDir(stageDir, null);
            }
            catch { }
        }

        public static bool DownloadAndVerifyReleaseUpdate(
            ShihabUpdateCheckResult checkResult,
            MehediAppConfiguration cfg,
            string dataDirectory,
            Action<long, long, string> progressCallback,
            CancellationToken cancelToken,
            out string verifiedPrimaryPath,
            out string verifiedExtZipPath,
            out string errorMessage)
        {
            verifiedPrimaryPath = "";
            verifiedExtZipPath = "";
            errorMessage = "";

            using (ShihabUpdateDownloadResult res = DownloadReleaseWithIntent(
                checkResult,
                cfg,
                dataDirectory,
                ShihabUpdateIntentKind.AutomaticUpgrade,
                checkResult != null ? checkResult.TagName : "",
                progressCallback,
                cancelToken))
            {
                if (!res.Ok)
                {
                    errorMessage = res.ErrorMessage;
                    return false;
                }
                verifiedPrimaryPath = res.VerifiedPrimaryPath;
                verifiedExtZipPath = res.VerifiedExtensionZipPath;
                return true;
            }
        }

        public static bool DownloadStreamWithSha256Check(
            string downloadUrl,
            string tempDownloadPath,
            string finalVerifiedPath,
            string expectedSha256Hex,
            long knownSizeBytes,
            MehediAppConfiguration cfg,
            Action<long, long, string> progressCallback,
            CancellationToken cancelToken,
            out string errorMessage)
        {
            return DownloadStreamWithSha256Check(
                downloadUrl,
                false,
                tempDownloadPath,
                finalVerifiedPath,
                expectedSha256Hex,
                knownSizeBytes,
                cfg,
                progressCallback,
                cancelToken,
                out errorMessage);
        }

        private static bool DownloadStreamWithSha256Check(
            string downloadUrl,
            bool allowCustomOverrideHost,
            string tempDownloadPath,
            string finalVerifiedPath,
            string expectedSha256Hex,
            long knownSizeBytes,
            MehediAppConfiguration cfg,
            Action<long, long, string> progressCallback,
            CancellationToken cancelToken,
            out string errorMessage)
        {
            errorMessage = "";
            if (string.IsNullOrWhiteSpace(expectedSha256Hex) || !IsValidSha256Hex(expectedSha256Hex.Trim()))
            {
                errorMessage = "Security check refused update: expected SHA-256 hash is required.";
                return false;
            }

            try
            {
                if (File.Exists(tempDownloadPath)) File.Delete(tempDownloadPath);
                using (HttpWebResponse resp = GetUpdateResponseWithSafeRedirects(downloadUrl, allowCustomOverrideHost, cfg, cancelToken))
                using (Stream net = resp.GetResponseStream())
                using (SHA256 sha = SHA256.Create())
                {
                    if (net == null)
                    {
                        errorMessage = "Empty HTTP response stream.";
                        return false;
                    }
                    long total = resp.ContentLength > 0 ? resp.ContentLength : knownSizeBytes;
                    if (total > MaxReleaseAssetBytes)
                    {
                        errorMessage = "Release asset exceeds maximum allowed 256 MiB package limit.";
                        return false;
                    }

                    long got = 0;
                    byte[] buf = new byte[65536];
                    using (FileStream fs = new FileStream(tempDownloadPath, FileMode.Create, FileAccess.Write, FileShare.None, 65536))
                    {
                        int r;
                        while ((r = net.Read(buf, 0, buf.Length)) > 0)
                        {
                            if (cancelToken.IsCancellationRequested)
                            {
                                throw new OperationCanceledException("Update download canceled.");
                            }
                            got += r;
                            if (got > MaxReleaseAssetBytes)
                            {
                                throw new InvalidDataException("Update download exceeded maximum permitted 256 MiB size.");
                            }
                            fs.Write(buf, 0, r);
                            sha.TransformBlock(buf, 0, r, null, 0);
                            if (progressCallback != null)
                            {
                                progressCallback(got, total, string.Format("Downloading update ({0} / {1})...",
                                    ShihabFormatHelpers.FormatMehediBytes(got),
                                    total > 0 ? ShihabFormatHelpers.FormatMehediBytes(total) : "Unknown"));
                            }
                        }
                        sha.TransformFinalBlock(new byte[0], 0, 0);
                        fs.Flush(true);
                    }

                    if (knownSizeBytes > 0 && got != knownSizeBytes)
                    {
                        try { File.Delete(tempDownloadPath); } catch { }
                        errorMessage = string.Format("Downloaded size mismatch: expected {0} bytes, got {1} bytes.", knownSizeBytes, got);
                        return false;
                    }

                    string actualHex = BytesToLowerHex(sha.Hash);
                    if (!ShihabProcessAndPathSafety.FixedTimeEqualsAscii(actualHex, expectedSha256Hex.Trim().ToLowerInvariant()))
                    {
                        try { File.Delete(tempDownloadPath); } catch { }
                        errorMessage = string.Format("SHA-256 verification FAILED! Expected {0}, got {1}. Corrupted or tampered file was deleted.",
                            expectedSha256Hex, actualHex);
                        return false;
                    }
                }

                if (File.Exists(finalVerifiedPath)) File.Delete(finalVerifiedPath);
                File.Move(tempDownloadPath, finalVerifiedPath);
                if (progressCallback != null) progressCallback(100, 100, "SHA-256 verified! Ready to install.");
                return true;
            }
            catch (OperationCanceledException)
            {
                try { if (File.Exists(tempDownloadPath)) File.Delete(tempDownloadPath); } catch { }
                errorMessage = "Update canceled by user.";
                return false;
            }
            catch (Exception ex)
            {
                try { if (File.Exists(tempDownloadPath)) File.Delete(tempDownloadPath); } catch { }
                errorMessage = ex.Message;
                return false;
            }
        }

        private static string BytesToLowerHex(byte[] bytes)
        {
            if (bytes == null) return "";
            StringBuilder sb = new StringBuilder(bytes.Length * 2);
            for (int i = 0; i < bytes.Length; i++) sb.Append(bytes[i].ToString("x2"));
            return sb.ToString();
        }

        public static string BuildVerifiedUpdateLaunchArgs(
            ShihabAppInstallMode installMode,
            string installDir,
            string currentVer,
            int currentPid,
            string cleanupStageDir)
        {
            string safeVer = !string.IsNullOrWhiteSpace(currentVer) ? currentVer.Trim() : GetCurrentAppVersion();
            if (installMode == ShihabAppInstallMode.Portable)
            {
                return ShihabProcessAndPathSafety.BuildWindowsArgumentString(
                    "--shihab-updated-from",
                    safeVer);
            }

            List<string> args = new List<string>();
            args.Add("--shihab-silent");
            args.Add("--shihab-update-mode");
            args.Add("--shihab-wait-pid");
            args.Add((currentPid > 0 ? currentPid : ShihabProcessAndPathSafety.CurrentProcessId).ToString(CultureInfo.InvariantCulture));
            args.Add("--shihab-relaunch");
            args.Add("--shihab-updated-from");
            args.Add(safeVer);
            args.Add("--shihab-install-dir");
            args.Add((installDir ?? "").TrimEnd('\\', '/'));
            if (!string.IsNullOrWhiteSpace(cleanupStageDir))
            {
                args.Add("--shihab-cleanup-stage");
                args.Add(Path.GetFullPath(cleanupStageDir).TrimEnd('\\', '/'));
            }
            return ShihabProcessAndPathSafety.BuildWindowsArgumentString(args.ToArray());
        }

        private static int ExtractVerifiedExtensionZipStreamToDirectory(Stream zipStream, string destDir)
        {
            string normRoot = ShihabProcessAndPathSafety.NormalizeFullDirectoryPath(destDir);
            if (string.IsNullOrEmpty(normRoot))
            {
                throw new InvalidOperationException("Invalid extension staging directory.");
            }
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(normRoot))
            {
                throw new InvalidOperationException("Reparse point detected in extension staging path.");
            }
            Directory.CreateDirectory(normRoot);

            const long maxBytes = 64L * 1024L * 1024L;
            const long maxEntries = 512L;
            const double maxCompressionRatio = 100.0;
            long totalWritten = 0L;
            long entryCount = 0L;
            int filesExtracted = 0;
            byte[] buf = new byte[65536];

            if (zipStream.CanSeek) zipStream.Position = 0L;
            using (ZipArchive zip = new ZipArchive(zipStream, ZipArchiveMode.Read, true))
            {
                for (int idx = 0; idx < zip.Entries.Count; idx++)
                {
                    ZipArchiveEntry e = zip.Entries[idx];
                    entryCount++;
                    if (entryCount > maxEntries)
                    {
                        throw new InvalidDataException("Extension archive exceeds maximum permitted entry count.");
                    }
                    if (ShihabProcessAndPathSafety.IsZipEntrySymlinkOrReparse(e))
                    {
                        throw new InvalidDataException("Symlink or reparse entry rejected in extension archive.");
                    }

                    string raw = (e.FullName ?? "").Replace('\\', '/');
                    bool isDir = raw.EndsWith("/", StringComparison.Ordinal);
                    string trimmed = raw.TrimEnd('/');
                    if (trimmed.StartsWith("extension/", StringComparison.OrdinalIgnoreCase))
                    {
                        trimmed = trimmed.Substring("extension/".Length);
                    }
                    if (string.IsNullOrWhiteSpace(trimmed)) continue;

                    string dest;
                    if (!ShihabProcessAndPathSafety.ResolvePathStrictlyUnderRoot(normRoot, trimmed, out dest))
                    {
                        throw new InvalidDataException("Unsafe archive path rejected in extension ZIP: " + raw);
                    }
                    if (ShihabProcessAndPathSafety.HasReparsePointUnderRoot(normRoot, dest))
                    {
                        throw new InvalidDataException("Reparse point detected in extension staging target: " + raw);
                    }

                    if (isDir)
                    {
                        Directory.CreateDirectory(dest);
                        continue;
                    }

                    long declaredLen = e.Length;
                    long compLen = e.CompressedLength;
                    if (declaredLen < 0 || declaredLen > maxBytes - totalWritten)
                    {
                        throw new InvalidDataException("Extension archive exceeds 64 MiB uncompressed limit.");
                    }
                    if (declaredLen > 1048576L)
                    {
                        double ratio = compLen > 0 ? ((double)declaredLen / (double)compLen) : double.MaxValue;
                        if (ratio > maxCompressionRatio)
                        {
                            throw new InvalidDataException("Extension archive compression ratio exceeds safe bound.");
                        }
                    }

                    string parent = Path.GetDirectoryName(dest);
                    if (!string.IsNullOrEmpty(parent))
                    {
                        Directory.CreateDirectory(parent);
                    }
                    if (ShihabProcessAndPathSafety.HasReparsePointUnderRoot(normRoot, dest))
                    {
                        throw new InvalidDataException("Reparse point created during extension staging: " + raw);
                    }

                    long entryWritten = 0L;
                    using (Stream sIn = e.Open())
                    using (FileStream sOut = new FileStream(dest, FileMode.Create, FileAccess.Write, FileShare.None, 65536))
                    {
                        int r;
                        while ((r = sIn.Read(buf, 0, buf.Length)) > 0)
                        {
                            entryWritten += r;
                            totalWritten += r;
                            if (totalWritten > maxBytes)
                            {
                                throw new InvalidDataException("Extension archive stream exceeded 64 MiB limit.");
                            }
                            if (entryWritten > 1048576L && compLen > 0)
                            {
                                double actualRatio = (double)entryWritten / (double)compLen;
                                if (actualRatio > maxCompressionRatio)
                                {
                                    throw new InvalidDataException("Extension archive decompression bomb detected.");
                                }
                            }
                            else if (compLen == 0 && entryWritten > 1048576L)
                            {
                                throw new InvalidDataException("Zero-compressed oversized extension entry rejected.");
                            }
                            sOut.Write(buf, 0, r);
                        }
                        sOut.Flush(true);
                    }
                    filesExtracted++;
                }
            }

            return filesExtracted;
        }

        public static string ApplyPortableInPlaceSwap(
            ShihabPinnedVerifiedUpdate pinnedInstaller,
            string currentExePath,
            string stageDir)
        {
            if (pinnedInstaller == null)
            {
                throw new ArgumentNullException("pinnedInstaller");
            }
            if (pinnedInstaller.IsDisposed || pinnedInstaller.PinnedPrimaryStream == null || !pinnedInstaller.PinnedPrimaryStream.CanRead)
            {
                throw new InvalidOperationException("Pinned verified update handle is closed or unreadable.");
            }
            if (string.IsNullOrWhiteSpace(pinnedInstaller.PrimaryFilePath))
            {
                throw new InvalidOperationException("Pinned update primary file path is missing.");
            }
            if (!IsValidSha256Hex(pinnedInstaller.ExpectedPrimarySha256))
            {
                throw new InvalidOperationException("Pinned update expected SHA-256 digest is missing or invalid.");
            }

            // Defense-in-depth: refuse any Setup installer binary from ever overwriting a portable executable.
            string stagedFileName = Path.GetFileName(pinnedInstaller.PrimaryFilePath) ?? "";
            if (stagedFileName.IndexOf("setup", StringComparison.OrdinalIgnoreCase) >= 0)
            {
                throw new InvalidOperationException("Refused portable swap: staged binary '" + stagedFileName + "' is a Setup installer.");
            }

            if (string.IsNullOrWhiteSpace(currentExePath))
            {
                throw new ArgumentException("Target executable path is required.", "currentExePath");
            }

            string fullCurrentExe = Path.GetFullPath(currentExePath);
            string exeDir = Path.GetDirectoryName(fullCurrentExe);
            if (string.IsNullOrWhiteSpace(exeDir) || !Directory.Exists(exeDir))
            {
                throw new DirectoryNotFoundException("Target executable directory does not exist: " + exeDir);
            }
            if (!File.Exists(fullCurrentExe))
            {
                throw new FileNotFoundException("Target portable executable does not exist.", fullCurrentExe);
            }
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(exeDir) ||
                ShihabProcessAndPathSafety.HasAnyReparsePointInPath(fullCurrentExe))
            {
                throw new InvalidOperationException("Refused portable swap: reparse point detected in executable path or parent directory.");
            }
            if (!CanWriteDirectory(exeDir))
            {
                throw new UnauthorizedAccessException("Cannot replace executable in protected folder (" + exeDir + "). Please download and run the Setup Installer.");
            }

            string newExePath = fullCurrentExe + ".shihab_new";
            string oldExePath = fullCurrentExe + ".old";
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(newExePath) ||
                ShihabProcessAndPathSafety.HasAnyReparsePointInPath(oldExePath))
            {
                throw new InvalidOperationException("Refused portable swap: reparse point detected on swap staging path.");
            }

            string siblingExtDir = Path.Combine(exeDir, "extension");
            string extNewDir = Path.Combine(exeDir, "extension.shihab_new");
            string extOldDir = Path.Combine(exeDir, "extension.old");
            bool stagedExtReady = false;

            try
            {
                if (File.Exists(newExePath))
                {
                    TryDeleteFileWithRetry(newExePath, 3, 100, null);
                    if (File.Exists(newExePath))
                    {
                        throw new IOException("Unable to clear stale staging file: " + newExePath);
                    }
                }

                // Copy verified bytes from the pinned read-locked stream to <exeDir>\mdm.exe.shihab_new.
                pinnedInstaller.PinnedPrimaryStream.Position = 0L;
                using (FileStream writeNewFs = new FileStream(newExePath, FileMode.CreateNew, FileAccess.Write, FileShare.None, 65536))
                {
                    pinnedInstaller.PinnedPrimaryStream.CopyTo(writeNewFs, 65536);
                    writeNewFs.Flush(true);
                }

                // Stage sibling extension folder before committing EXE swap so bad archives never half-apply.
                if (Directory.Exists(siblingExtDir) &&
                    pinnedInstaller.PinnedExtensionStream != null &&
                    pinnedInstaller.PinnedExtensionStream.CanRead &&
                    IsValidSha256Hex(pinnedInstaller.ExpectedExtensionSha256))
                {
                    if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(siblingExtDir) ||
                        ShihabProcessAndPathSafety.HasAnyReparsePointInPath(extNewDir) ||
                        ShihabProcessAndPathSafety.HasAnyReparsePointInPath(extOldDir))
                    {
                        throw new InvalidOperationException("Refused extension swap: reparse point detected in extension path.");
                    }

                    string actualExtZipSha = ComputeStreamSha256Hex(pinnedInstaller.PinnedExtensionStream);
                    if (!ShihabProcessAndPathSafety.FixedTimeEqualsAscii(actualExtZipSha, pinnedInstaller.ExpectedExtensionSha256))
                    {
                        throw new InvalidDataException("Pinned extension ZIP SHA-256 re-verification failed.");
                    }

                    if (Directory.Exists(extNewDir))
                    {
                        SafeDeleteTreeRejectingReparsePoints(extNewDir, 2, 100, null);
                    }
                    int extractedCount = ExtractVerifiedExtensionZipStreamToDirectory(pinnedInstaller.PinnedExtensionStream, extNewDir);
                    if (extractedCount > 0)
                    {
                        stagedExtReady = true;
                    }
                    else
                    {
                        SafeDeleteTreeRejectingReparsePoints(extNewDir, 1, 0, null);
                    }
                }

                // Open non-inheritable pinned handle on .shihab_new (write-locked via FileShare.Read | FileShare.Delete)
                // and re-verify SHA-256 against expected digest before swapping into place.
                using (FileStream verifyNewFs = new FileStream(newExePath, FileMode.Open, FileAccess.Read, FileShare.Read | FileShare.Delete, 65536))
                {
                    ShihabProcessAndPathSafety.DisableHandleInheritance(verifyNewFs.SafeFileHandle.DangerousGetHandle());
                    string newExeActualSha = ComputeStreamSha256Hex(verifyNewFs);
                    if (!ShihabProcessAndPathSafety.FixedTimeEqualsAscii(newExeActualSha, pinnedInstaller.ExpectedPrimarySha256))
                    {
                        throw new InvalidDataException("Staged .shihab_new executable failed SHA-256 integrity verification.");
                    }

                    if (File.Exists(oldExePath))
                    {
                        TryDeleteFileWithRetry(oldExePath, 5, 150, null);
                        if (File.Exists(oldExePath))
                        {
                            throw new IOException("Previous backup executable is still locked: " + oldExePath);
                        }
                    }

                    File.Move(fullCurrentExe, oldExePath);
                    bool movedIntoPlace = false;
                    try
                    {
                        if (!MoveFileExW(newExePath, fullCurrentExe, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH))
                        {
                            int win32Err = Marshal.GetLastWin32Error();
                            throw new IOException("MoveFileExW failed moving .shihab_new into place (Win32 error " + win32Err + ").");
                        }
                        movedIntoPlace = true;
                    }
                    catch
                    {
                        if (!movedIntoPlace)
                        {
                            try
                            {
                                if (!File.Exists(fullCurrentExe) && File.Exists(oldExePath))
                                {
                                    File.Move(oldExePath, fullCurrentExe);
                                }
                            }
                            catch { }
                        }
                        throw;
                    }
                }

                if (stagedExtReady && Directory.Exists(extNewDir))
                {
                    if (Directory.Exists(extOldDir))
                    {
                        SafeDeleteTreeRejectingReparsePoints(extOldDir, 3, 100, null);
                    }
                    bool movedOrigExt = false;
                    try
                    {
                        Directory.Move(siblingExtDir, extOldDir);
                        movedOrigExt = true;
                        Directory.Move(extNewDir, siblingExtDir);
                        SafeDeleteTreeRejectingReparsePoints(extOldDir, 3, 100, null);
                    }
                    catch
                    {
                        if (movedOrigExt)
                        {
                            try
                            {
                                if (!Directory.Exists(siblingExtDir) && Directory.Exists(extOldDir))
                                {
                                    Directory.Move(extOldDir, siblingExtDir);
                                }
                            }
                            catch { }
                        }
                        try
                        {
                            if (Directory.Exists(extNewDir))
                            {
                                SafeDeleteTreeRejectingReparsePoints(extNewDir, 1, 0, null);
                            }
                        }
                        catch { }
                    }
                }

                RefreshPortableShellShortcutsAndIconCache(fullCurrentExe);

                // Dispose pinned handles and IMMEDIATELY purge stageDir + empty updates\ BEFORE returning (0 B left on disk).
                string effectiveStageDir = !string.IsNullOrWhiteSpace(stageDir) ? stageDir : pinnedInstaller.StageDirectory;
                pinnedInstaller.Dispose();
                if (!string.IsNullOrWhiteSpace(effectiveStageDir) && Directory.Exists(effectiveStageDir))
                {
                    SafeDeleteTreeRejectingReparsePoints(effectiveStageDir, 3, 100, null);
                    TryRemoveEmptyUpdatesParentDir(effectiveStageDir, null);
                }

                return fullCurrentExe;
            }
            catch
            {
                try { if (File.Exists(newExePath)) File.Delete(newExePath); } catch { }
                try { if (Directory.Exists(extNewDir)) SafeDeleteTreeRejectingReparsePoints(extNewDir, 1, 0, null); } catch { }
                throw;
            }
        }

        public static bool LaunchVerifiedSetupUpdate(
            ShihabPinnedVerifiedUpdate pinnedUpdate,
            string installDir,
            string currentVer,
            int currentPid,
            out string errorMessage)
        {
            errorMessage = "";
            try
            {
                if (pinnedUpdate == null || pinnedUpdate.IsDisposed || pinnedUpdate.PinnedPrimaryStream == null)
                {
                    errorMessage = "Verified Setup installer handle is missing or closed.";
                    return false;
                }
                if (string.IsNullOrWhiteSpace(pinnedUpdate.PrimaryFilePath) ||
                    !File.Exists(pinnedUpdate.PrimaryFilePath) ||
                    ShihabProcessAndPathSafety.HasAnyReparsePointInPath(pinnedUpdate.PrimaryFilePath))
                {
                    errorMessage = "Verified Setup installer does not exist or failed path safety check.";
                    return false;
                }
                string fileName = Path.GetFileName(pinnedUpdate.PrimaryFilePath) ?? "";
                if (fileName.IndexOf("setup", StringComparison.OrdinalIgnoreCase) < 0)
                {
                    errorMessage = "Installed copy requires the official Setup installer asset to update safely.";
                    return false;
                }

                // Re-hash over open non-inheritable pinned handle right before launching Setup.exe.
                string actualSha = ComputeStreamSha256Hex(pinnedUpdate.PinnedPrimaryStream);
                if (!ShihabProcessAndPathSafety.FixedTimeEqualsAscii(actualSha, pinnedUpdate.ExpectedPrimarySha256))
                {
                    errorMessage = "Pre-launch SHA-256 integrity re-check failed for staged Setup installer.";
                    return false;
                }

                bool targetSupportsCleanupStage = CompareSemVer(pinnedUpdate.TargetVersion, "1.3.0") >= 0;
                string stageDir = pinnedUpdate.StageDirectory;
                string args = BuildVerifiedUpdateLaunchArgs(
                    ShihabAppInstallMode.InstalledSetup,
                    installDir,
                    currentVer,
                    currentPid,
                    targetSupportsCleanupStage ? stageDir : null);

                ProcessStartInfo psi = new ProcessStartInfo(pinnedUpdate.PrimaryFilePath, args);
                psi.WorkingDirectory = Path.GetDirectoryName(pinnedUpdate.PrimaryFilePath);
                psi.UseShellExecute = true;
                try
                {
                    Process.Start(psi);
                }
                catch (Win32Exception wex)
                {
                    if (wex.NativeErrorCode == 1223)
                    {
                        errorMessage = "Update canceled: Administrator permission was declined.";
                        return false;
                    }
                    throw;
                }

                if (!targetSupportsCleanupStage && !string.IsNullOrWhiteSpace(stageDir))
                {
                    // Option A legacy < v1.3.0 fallback: schedule Win32 MoveFileExW reboot deletion (zero subprocesses).
                    ScheduleDeleteTreeOnReboot(stageDir);
                }
                return true;
            }
            catch (Exception ex)
            {
                errorMessage = "Failed to launch Setup installer: " + ex.Message;
                return false;
            }
        }

        public static bool ApplyVerifiedUpdateAndRestart(
            ShihabUpdateCheckResult checkResult,
            string verifiedPrimaryPath,
            string verifiedExtZipPath,
            Action cleanExitCallback,
            out string errorMessage)
        {
            errorMessage = "";
            try
            {
                if (string.IsNullOrWhiteSpace(verifiedPrimaryPath) || !File.Exists(verifiedPrimaryPath) ||
                    ShihabProcessAndPathSafety.HasAnyReparsePointInPath(verifiedPrimaryPath))
                {
                    errorMessage = "Verified update package does not exist on disk or failed path safety check.";
                    return false;
                }

                string expectedPrimary = checkResult != null ? (checkResult.ExpectedPrimarySha256 ?? "") : "";
                string expectedExt = checkResult != null ? (checkResult.ExpectedExtensionSha256 ?? "") : "";
                string targetTag = checkResult != null ? (checkResult.TagName ?? "") : "";
                string targetVer = checkResult != null ? (checkResult.LatestVersion ?? "") : "";
                ShihabAppInstallMode mode = checkResult != null ? checkResult.InstallMode : DetectCurrentInstallMode();
                bool isSetupAsset = (Path.GetFileName(verifiedPrimaryPath) ?? "").IndexOf("Setup", StringComparison.OrdinalIgnoreCase) >= 0;
                if (mode == ShihabAppInstallMode.Portable && isSetupAsset)
                {
                    errorMessage = "Security check refused update: Setup installer asset cannot be applied in Portable install mode.";
                    return false;
                }
                if (mode == ShihabAppInstallMode.InstalledSetup && !isSetupAsset)
                {
                    errorMessage = "Installed copy requires the official Setup installer asset to update safely.";
                    return false;
                }
                string stageDir = Path.GetDirectoryName(Path.GetFullPath(verifiedPrimaryPath)) ?? "";

                using (ShihabPinnedVerifiedUpdate pinned = ShihabPinnedVerifiedUpdate.OpenAndVerify(
                    verifiedPrimaryPath,
                    expectedPrimary,
                    stageDir,
                    !string.IsNullOrWhiteSpace(verifiedExtZipPath) && File.Exists(verifiedExtZipPath) ? verifiedExtZipPath : "",
                    expectedExt,
                    targetTag,
                    targetVer,
                    mode))
                {
                    string currentExe = ShihabProcessAndPathSafety.CurrentExePath;
                    string currentDir = Path.GetFullPath(Path.GetDirectoryName(currentExe)).TrimEnd('\\');
                    string currentVer = GetCurrentAppVersion();
                    int currentPid = ShihabProcessAndPathSafety.CurrentProcessId;

                    if (mode == ShihabAppInstallMode.InstalledSetup)
                    {
                        if (!LaunchVerifiedSetupUpdate(pinned, currentDir, currentVer, currentPid, out errorMessage))
                        {
                            return false;
                        }
                        if (cleanExitCallback != null) cleanExitCallback();
                        return true;
                    }
                    else
                    {
                        string relaunchExe = ApplyPortableInPlaceSwap(pinned, currentExe, stageDir);
                        if (cleanExitCallback != null) cleanExitCallback();

                        ProcessStartInfo relaunchPsi = new ProcessStartInfo(
                            relaunchExe,
                            BuildVerifiedUpdateLaunchArgs(ShihabAppInstallMode.Portable, currentDir, currentVer, currentPid, null));
                        relaunchPsi.WorkingDirectory = currentDir;
                        relaunchPsi.UseShellExecute = true;
                        Process.Start(relaunchPsi);
                        return true;
                    }
                }
            }
            catch (Exception ex)
            {
                errorMessage = "Failed to apply update: " + ex.Message;
                return false;
            }
        }

        private static bool CanWriteDirectory(string dirPath)
        {
            try
            {
                if (string.IsNullOrWhiteSpace(dirPath) || !Directory.Exists(dirPath)) return false;
                string probe = Path.Combine(dirPath, ".mhs_upd_probe_" + Guid.NewGuid().ToString("N") + ".tmp");
                File.WriteAllText(probe, "ok");
                File.Delete(probe);
                return true;
            }
            catch
            {
                return false;
            }
        }

        [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
        private static extern void SHChangeNotify(int wEventId, uint uFlags, string dwItem1, string dwItem2);

        private static void RefreshPortableShellShortcutsAndIconCache(string targetExePath)
        {
            const int SHCNE_UPDATEDIR = 0x00001000;
            const int SHCNE_UPDATEITEM = 0x00002000;
            const int SHCNE_ASSOCCHANGED = 0x08000000;
            const uint SHCNF_IDLIST = 0x0000u;
            const uint SHCNF_PATHW = 0x0005u;
            const uint SHCNF_FLUSH = 0x1000u;

            try
            {
                string normExe = Path.GetFullPath(targetExePath);
                List<string> dirsToCheck = new List<string>();
                dirsToCheck.Add(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory));
                dirsToCheck.Add(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "OneDrive\\Desktop"));
                dirsToCheck.Add(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), @"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"));

                for (int d = 0; d < dirsToCheck.Count; d++)
                {
                    string dir = dirsToCheck[d];
                    if (string.IsNullOrWhiteSpace(dir) || !Directory.Exists(dir)) continue;
                    string[] lnks = Directory.GetFiles(dir, "*.lnk", SearchOption.TopDirectoryOnly);
                    bool updatedDir = false;
                    for (int i = 0; i < lnks.Length; i++)
                    {
                        string lnk = lnks[i];
                        try
                        {
                            if (ShihabShellLinkHelper.RefreshShortcutIconLocation(lnk, normExe, 0))
                            {
                                SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW | SHCNF_FLUSH, lnk, null);
                                updatedDir = true;
                            }
                        }
                        catch { }
                    }
                    if (updatedDir)
                    {
                        SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW | SHCNF_FLUSH, dir, null);
                    }
                }

                SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW | SHCNF_FLUSH, normExe, null);
                SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, null, null);
            }
            catch { }
        }

        public static ShihabUpdateNotificationDecision EvaluateAutoUpdateNotification(
            ShihabVersionHistoryFile state,
            string currentVer,
            string remoteVer,
            DateTime nowUtc,
            bool isManualCheck)
        {
            ShihabVersionHistoryFile effectiveState = state ?? new ShihabVersionHistoryFile();
            DateTime utcNow = nowUtc.Kind == DateTimeKind.Utc ? nowUtc : nowUtc.ToUniversalTime();
            string nowUtcIso = utcNow.ToString("o", CultureInfo.InvariantCulture);

            string normCurrent = NormalizeVersionString(currentVer);
            string normRemote = NormalizeVersionString(remoteVer);
            int cmpRemoteVsCurrent = CompareVersions(normRemote, normCurrent);

            if (isManualCheck)
            {
                if (cmpRemoteVsCurrent <= 0)
                {
                    effectiveState.RolledBackMode = false;
                    return ShihabUpdateNotificationDecision.Suppress;
                }
                return ShihabUpdateNotificationDecision.Notify;
            }

            if (cmpRemoteVsCurrent <= 0)
            {
                effectiveState.RolledBackMode = false;
                return ShihabUpdateNotificationDecision.Suppress;
            }

            if (effectiveState.RolledBackMode)
            {
                if (!string.IsNullOrWhiteSpace(effectiveState.RollbackBaselineVersion) &&
                    CompareVersions(normRemote, effectiveState.RollbackBaselineVersion) <= 0)
                {
                    return ShihabUpdateNotificationDecision.Suppress;
                }

                if (string.IsNullOrWhiteSpace(effectiveState.RollbackNotifiedVersion) ||
                    CompareVersions(normRemote, effectiveState.RollbackNotifiedVersion) > 0)
                {
                    effectiveState.RollbackNotifiedVersion = normRemote;
                    effectiveState.LastUpdateNotificationUtc = nowUtcIso;
                    effectiveState.LastNotifiedVersion = normRemote;
                    return ShihabUpdateNotificationDecision.Notify;
                }

                return ShihabUpdateNotificationDecision.Suppress;
            }

            DateTime lastUtc = DateTime.MinValue;
            bool hasValidLast = !string.IsNullOrWhiteSpace(effectiveState.LastUpdateNotificationUtc) &&
                                DateTime.TryParse(
                                    effectiveState.LastUpdateNotificationUtc.Trim(),
                                    CultureInfo.InvariantCulture,
                                    DateTimeStyles.RoundtripKind,
                                    out lastUtc);
            if (!hasValidLast)
            {
                effectiveState.LastUpdateNotificationUtc = nowUtcIso;
                effectiveState.LastNotifiedVersion = normRemote;
                return ShihabUpdateNotificationDecision.Notify;
            }

            if (lastUtc.Kind == DateTimeKind.Unspecified)
            {
                lastUtc = DateTime.SpecifyKind(lastUtc, DateTimeKind.Utc);
            }
            else if (lastUtc.Kind != DateTimeKind.Utc)
            {
                lastUtc = lastUtc.ToUniversalTime();
            }

            if ((utcNow - lastUtc).TotalSeconds >= (double)LatestUserNotificationGapSeconds)
            {
                effectiveState.LastUpdateNotificationUtc = nowUtcIso;
                effectiveState.LastNotifiedVersion = normRemote;
                return ShihabUpdateNotificationDecision.Notify;
            }

            return ShihabUpdateNotificationDecision.Suppress;
        }

        private static string FormatDirectionToken(ShihabVersionSwitchDirection direction)
        {
            switch (direction)
            {
                case ShihabVersionSwitchDirection.Rollback: return "rollback";
                case ShihabVersionSwitchDirection.Reinstall: return "reinstall";
                default: return "upgrade";
            }
        }

        private static ShihabVersionSwitchDirection ParseDirectionToken(string token)
        {
            if (string.Equals(token, "rollback", StringComparison.OrdinalIgnoreCase))
            {
                return ShihabVersionSwitchDirection.Rollback;
            }
            if (string.Equals(token, "reinstall", StringComparison.OrdinalIgnoreCase))
            {
                return ShihabVersionSwitchDirection.Reinstall;
            }
            return ShihabVersionSwitchDirection.Upgrade;
        }

        public static ShihabVersionHistoryFile LoadVersionHistory(string dataDirectory)
        {
            ShihabVersionHistoryFile fresh = new ShihabVersionHistoryFile();
            if (string.IsNullOrWhiteSpace(dataDirectory))
            {
                return fresh;
            }

            lock (_historyFileLock)
            {
                try
                {
                    string filePath = Path.Combine(Path.GetFullPath(dataDirectory), VersionHistoryFileName);
                    if (!File.Exists(filePath) || ShihabProcessAndPathSafety.HasAnyReparsePointInPath(filePath))
                    {
                        return fresh;
                    }
                    FileInfo fi = new FileInfo(filePath);
                    if (fi.Length <= 0 || fi.Length > MaxVersionHistoryBytes)
                    {
                        return fresh;
                    }
                    string raw = File.ReadAllText(filePath, Encoding.UTF8).TrimStart('\uFEFF');
                    Dictionary<string, object> obj = ShihabJsonCodec.ParseObjectOrNull(raw, 16);
                    if (obj == null)
                    {
                        return fresh;
                    }

                    fresh.RolledBackMode = ShihabJsonCodec.GetBool(obj, "rolled_back_mode", false);
                    fresh.RollbackBaselineVersion = ShihabJsonCodec.GetString(obj, "rollback_baseline_version", "");
                    fresh.RollbackNotifiedVersion = ShihabJsonCodec.GetString(obj, "rollback_notified_version", "");
                    fresh.LastUpdateNotificationUtc = ShihabJsonCodec.GetString(obj, "last_update_notification_utc", "");
                    fresh.LastNotifiedVersion = ShihabJsonCodec.GetString(obj, "last_notified_version", "");

                    List<object> rawEntries = ShihabJsonCodec.GetArray(obj, "entries");
                    if (rawEntries != null)
                    {
                        for (int i = 0; i < rawEntries.Count; i++)
                        {
                            Dictionary<string, object> item = rawEntries[i] as Dictionary<string, object>;
                            if (item == null) continue;
                            ShihabVersionSwitchRecord rec = new ShihabVersionSwitchRecord();
                            rec.FromVersion = ShihabJsonCodec.GetString(item, "from", "");
                            rec.ToVersion = ShihabJsonCodec.GetString(item, "to", "");
                            rec.Direction = ParseDirectionToken(ShihabJsonCodec.GetString(item, "direction", "upgrade"));
                            rec.SwitchedAtUtc = ShihabJsonCodec.GetString(item, "at", "");
                            fresh.Entries.Add(rec);
                        }
                        while (fresh.Entries.Count > MaxVersionHistoryEntries)
                        {
                            fresh.Entries.RemoveAt(0);
                        }
                    }
                    return fresh;
                }
                catch
                {
                    return fresh;
                }
            }
        }

        public static void SaveVersionHistory(string dataDirectory, ShihabVersionHistoryFile state)
        {
            if (string.IsNullOrWhiteSpace(dataDirectory) || state == null)
            {
                return;
            }

            lock (_historyFileLock)
            {
                string tmpPath = "";
                try
                {
                    string fullData = Path.GetFullPath(dataDirectory);
                    if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(fullData))
                    {
                        return;
                    }
                    Directory.CreateDirectory(fullData);
                    string filePath = Path.Combine(fullData, VersionHistoryFileName);
                    if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(filePath))
                    {
                        return;
                    }

                    if (state.Entries == null)
                    {
                        state.Entries = new List<ShihabVersionSwitchRecord>();
                    }
                    while (state.Entries.Count > MaxVersionHistoryEntries)
                    {
                        state.Entries.RemoveAt(0);
                    }

                    List<object> entryMaps = new List<object>(state.Entries.Count);
                    for (int i = 0; i < state.Entries.Count; i++)
                    {
                        ShihabVersionSwitchRecord rec = state.Entries[i];
                        if (rec == null) continue;
                        Dictionary<string, object> em = new Dictionary<string, object>(StringComparer.Ordinal);
                        em["from"] = rec.FromVersion ?? "";
                        em["to"] = rec.ToVersion ?? "";
                        em["direction"] = FormatDirectionToken(rec.Direction);
                        em["at"] = rec.SwitchedAtUtc ?? "";
                        entryMaps.Add(em);
                    }

                    Dictionary<string, object> root = new Dictionary<string, object>(StringComparer.Ordinal);
                    root["rolled_back_mode"] = state.RolledBackMode;
                    root["rollback_baseline_version"] = state.RollbackBaselineVersion ?? "";
                    root["rollback_notified_version"] = state.RollbackNotifiedVersion ?? "";
                    root["last_update_notification_utc"] = state.LastUpdateNotificationUtc ?? "";
                    root["last_notified_version"] = state.LastNotifiedVersion ?? "";
                    root["entries"] = entryMaps;

                    string json = ShihabJsonCodec.Serialize(root);
                    tmpPath = filePath + "." + Path.GetRandomFileName() + ".tmp";
                    using (FileStream fs = new FileStream(tmpPath, FileMode.Create, FileAccess.Write, FileShare.None))
                    {
                        byte[] utf8 = new UTF8Encoding(false).GetBytes(json);
                        fs.Write(utf8, 0, utf8.Length);
                        fs.Flush(true);
                    }
                    ShihabSecretsVault.ApplyRestrictedUserFileAcl(tmpPath);
                    ShihabProcessAndPathSafety.ReplaceFileAtomicallyWithRenameFallback(tmpPath, filePath);
                }
                catch
                {
                    try { if (!string.IsNullOrEmpty(tmpPath) && File.Exists(tmpPath)) File.Delete(tmpPath); } catch { }
                }
            }
        }

        public static ShihabVersionHistoryFile RecordVersionSwitch(
            string dataDirectory,
            string fromVer,
            string toVer,
            ShihabVersionSwitchDirection direction,
            string latestKnownVer)
        {
            ShihabVersionHistoryFile state = LoadVersionHistory(dataDirectory);
            if (state.Entries == null)
            {
                state.Entries = new List<ShihabVersionSwitchRecord>();
            }

            string normFrom = NormalizeVersionString(fromVer);
            string normTo = NormalizeVersionString(toVer);
            string normLatest = !string.IsNullOrWhiteSpace(latestKnownVer) ? NormalizeVersionString(latestKnownVer) : "";
            if (normLatest == "0.0.0") normLatest = "";

            ShihabVersionSwitchRecord rec = new ShihabVersionSwitchRecord();
            rec.FromVersion = normFrom;
            rec.ToVersion = normTo;
            rec.Direction = direction;
            rec.SwitchedAtUtc = DateTime.UtcNow.ToString("o", CultureInfo.InvariantCulture);
            state.Entries.Add(rec);
            while (state.Entries.Count > MaxVersionHistoryEntries)
            {
                state.Entries.RemoveAt(0);
            }

            if (direction == ShihabVersionSwitchDirection.Rollback)
            {
                string baseline = normFrom;
                if (!string.IsNullOrEmpty(normLatest) && CompareVersions(normLatest, baseline) > 0)
                {
                    baseline = normLatest;
                }
                if (!string.IsNullOrWhiteSpace(state.RollbackBaselineVersion) &&
                    CompareVersions(state.RollbackBaselineVersion, baseline) > 0)
                {
                    baseline = NormalizeVersionString(state.RollbackBaselineVersion);
                }
                state.RolledBackMode = true;
                state.RollbackBaselineVersion = baseline;
                state.RollbackNotifiedVersion = "";
            }
            else if (direction == ShihabVersionSwitchDirection.Upgrade)
            {
                bool reachedLatest = string.IsNullOrEmpty(normLatest) || CompareVersions(normTo, normLatest) >= 0;
                bool reachedBaseline = !string.IsNullOrWhiteSpace(state.RollbackBaselineVersion) &&
                                       CompareVersions(normTo, state.RollbackBaselineVersion) >= 0;
                if (reachedLatest || reachedBaseline)
                {
                    state.RolledBackMode = false;
                    state.RollbackBaselineVersion = "";
                    state.RollbackNotifiedVersion = "";
                    state.LastUpdateNotificationUtc = "";
                    state.LastNotifiedVersion = "";
                }
            }
            else if (direction == ShihabVersionSwitchDirection.Reinstall)
            {
                if (!string.IsNullOrEmpty(normLatest) && CompareVersions(normTo, normLatest) >= 0)
                {
                    state.RolledBackMode = false;
                    state.RollbackBaselineVersion = "";
                    state.RollbackNotifiedVersion = "";
                }
            }

            SaveVersionHistory(dataDirectory, state);
            return state;
        }

        public static string PreviousSwitchVersion(ShihabVersionHistoryFile state, string currentVer)
        {
            if (state == null || state.Entries == null || state.Entries.Count == 0)
            {
                return "";
            }
            string normCur = NormalizeVersionString(currentVer);

            for (int i = state.Entries.Count - 1; i >= 0; i--)
            {
                ShihabVersionSwitchRecord rec = state.Entries[i];
                if (rec == null) continue;
                string fromNorm = NormalizeVersionString(rec.FromVersion);
                string toNorm = NormalizeVersionString(rec.ToVersion);
                if (toNorm == normCur && fromNorm != "0.0.0" && CompareVersions(fromNorm, normCur) != 0)
                {
                    return fromNorm;
                }
            }

            for (int i = state.Entries.Count - 1; i >= 0; i--)
            {
                ShihabVersionSwitchRecord rec = state.Entries[i];
                if (rec == null) continue;
                string fromNorm = NormalizeVersionString(rec.FromVersion);
                if (fromNorm != "0.0.0" && CompareVersions(fromNorm, normCur) != 0)
                {
                    return fromNorm;
                }
                string toNorm = NormalizeVersionString(rec.ToVersion);
                if (toNorm != "0.0.0" && CompareVersions(toNorm, normCur) != 0)
                {
                    return toNorm;
                }
            }

            return "";
        }

        public static ShihabVersionHistoryFile ResetNotificationCooldown(string dataDirectory)
        {
            ShihabVersionHistoryFile state = LoadVersionHistory(dataDirectory);
            state.RolledBackMode = false;
            state.RollbackBaselineVersion = "";
            state.RollbackNotifiedVersion = "";
            state.LastUpdateNotificationUtc = "";
            state.LastNotifiedVersion = "";
            SaveVersionHistory(dataDirectory, state);
            return state;
        }
    }
}
