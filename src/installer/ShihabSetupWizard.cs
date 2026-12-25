using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Reflection;
using System.Resources;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;
using ShihabMehediShared;

#if SHIHAB_UNINSTALLER_ONLY
[assembly: AssemblyTitle("MHS Download Manager 1.3.0 Uninstaller (Mehedi Hasan Shihab)")]
[assembly: AssemblyDescription("Official Windows x64 Uninstaller for MHS Download Manager 1.3.0 (Mehedi Hasan Shihab)")]
[assembly: AssemblyCompany("Mehedi Hasan Shihab (sshihabb007)")]
[assembly: AssemblyProduct("MHS Download Manager Uninstaller")]
#else
[assembly: AssemblyTitle("MHS Download Manager 1.3.0 Setup (Mehedi Hasan Shihab)")]
[assembly: AssemblyDescription("Official Windows x64 Installer & Uninstaller for MHS Download Manager 1.3.0 (Mehedi Hasan Shihab)")]
[assembly: AssemblyCompany("Mehedi Hasan Shihab (sshihabb007)")]
[assembly: AssemblyProduct("MHS Download Manager Setup")]
#endif
[assembly: AssemblyCopyright("Copyright (c) 2026 Mehedi Hasan Shihab")]
[assembly: AssemblyVersion("1.3.0.0")]
[assembly: AssemblyFileVersion("1.3.0.0")]
[assembly: AssemblyInformationalVersion("1.3.0")]
[assembly: NeutralResourcesLanguage("en-US")]

namespace ShihabMehediInstaller
{
    public sealed class ShihabInstallOptions
    {
        public string MehediInstallDirectory { get; set; }
        public bool ShihabCreateDesktopShortcut { get; set; }
        public bool MehediCreateStartMenuShortcuts { get; set; }
        public bool ShihabLaunchOnStartup { get; set; }
        public bool MehediRegisterNativeHost { get; set; }
        public bool ShihabSkipRegistryAndShortcuts { get; set; }
        public bool ShihabInPlaceUpdateMode { get; set; }
        public int ShihabWaitForPid { get; set; }
        public bool ShihabRelaunchAfterInstall { get; set; }
        public string ShihabUpdatedFromVersion { get; set; }
        public string ShihabCleanupStageDir { get; set; }
        public bool ShihabElevatedWorker { get; set; }
        public bool ShihabMigratedFromLegacyDir { get; set; }

        public ShihabInstallOptions()
        {
            MehediInstallDirectory = MehediInstallerEngine.GetDefaultProgramFilesInstallDirectory();
            ShihabCreateDesktopShortcut = true;
            MehediCreateStartMenuShortcuts = true;
            ShihabLaunchOnStartup = true;
            MehediRegisterNativeHost = true;
            ShihabSkipRegistryAndShortcuts = false;
            ShihabInPlaceUpdateMode = false;
            ShihabWaitForPid = 0;
            ShihabRelaunchAfterInstall = false;
            ShihabUpdatedFromVersion = "";
            ShihabCleanupStageDir = "";
            ShihabElevatedWorker = false;
            ShihabMigratedFromLegacyDir = false;
        }
    }

    public sealed class ShihabInstallManifest
    {
        public int SchemaVersion { get; set; }
        public string AppVersion { get; set; }
        public List<string> RelativeFiles { get; set; }

        public ShihabInstallManifest()
        {
            SchemaVersion = MehediInstallerEngine.InstallManifestSchemaVersion;
            AppVersion = "";
            RelativeFiles = new List<string>();
        }
    }

    public static class ShihabSetupTheme
    {
        public const string ShihabProductTitle = "MHS Download Manager 1.3.0 (Mehedi Hasan Shihab)";
        public const string MehediVersionText = "1.3.0";
        public const string ShihabUninstallRegKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\MHSDownloadManager";
        public const string MehediRunRegKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
        public const string ShihabRunValueName = "MHSDownloadManager";

        [DllImport("dwmapi.dll", EntryPoint = "DwmSetWindowAttribute")]
        private static extern int SetMehediDwmAttribute(IntPtr shihabHwnd, int mehediAttr, ref int shihabValue, int mehediSize);

        [DllImport("user32.dll")]
        private static extern IntPtr SendMessage(IntPtr hWnd, int msg, IntPtr wParam, IntPtr lParam);

        [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
        private static extern void SHChangeNotify(int wEventId, uint uFlags, string dwItem1, string dwItem2);

        private static Icon _shihabCachedIcon;
        private static Bitmap _mehediCachedLogo;

        public static void RefreshWindowsShellIconCache(string[] updatedFilePaths, string[] updatedDirPaths)
        {
            const int SHCNE_UPDATEDIR = 0x00001000;
            const int SHCNE_UPDATEITEM = 0x00002000;
            const int SHCNE_ASSOCCHANGED = 0x08000000;
            const uint SHCNF_IDLIST = 0x0000u;
            const uint SHCNF_PATHW = 0x0005u;
            const uint SHCNF_FLUSH = 0x1000u;

            try
            {
                if (updatedFilePaths != null)
                {
                    for (int i = 0; i < updatedFilePaths.Length; i++)
                    {
                        string fp = updatedFilePaths[i];
                        if (!string.IsNullOrWhiteSpace(fp))
                        {
                            SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW | SHCNF_FLUSH, fp, null);
                        }
                    }
                }
                if (updatedDirPaths != null)
                {
                    for (int i = 0; i < updatedDirPaths.Length; i++)
                    {
                        string dp = updatedDirPaths[i];
                        if (!string.IsNullOrWhiteSpace(dp))
                        {
                            SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW | SHCNF_FLUSH, dp, null);
                        }
                    }
                }
                SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, null, null);
            }
            catch { }
        }

        public static Color GetMehediWindowBg() { return Color.FromArgb(18, 19, 25); }
        public static Color GetShihabCardBg() { return Color.FromArgb(24, 26, 36); }
        public static Color GetMehediInputBg() { return Color.FromArgb(29, 32, 45); }
        public static Color GetShihabBorderCol() { return Color.FromArgb(44, 49, 68); }
        public static Color GetMehediPrimaryText() { return Color.FromArgb(236, 240, 250); }
        public static Color GetShihabMutedText() { return Color.FromArgb(148, 156, 182); }
        public static Color GetMehediAccentViolet() { return Color.FromArgb(124, 92, 255); }
        public static Color GetShihabAccentGreen() { return Color.FromArgb(16, 185, 129); }
        public static Color GetMehediAccentRed() { return Color.FromArgb(239, 68, 68); }

        public static void ApplyShihabDarkTitleBar(Form mehediForm)
        {
            if (mehediForm == null) return;
            EventHandler shihabHandler = delegate
            {
                try
                {
                    if (!mehediForm.IsHandleCreated) return;
                    int mehediDark = 1;
                    SetMehediDwmAttribute(mehediForm.Handle, 20, ref mehediDark, sizeof(int));
                    SetMehediDwmAttribute(mehediForm.Handle, 19, ref mehediDark, sizeof(int));
                    int roundPref = 2;
                    SetMehediDwmAttribute(mehediForm.Handle, 33, ref roundPref, sizeof(int));
                    int shihabBorderRef = (68 << 16) | (49 << 8) | 44;
                    SetMehediDwmAttribute(mehediForm.Handle, 34, ref shihabBorderRef, sizeof(int));
                    int shihabCaptionRef = (25 << 16) | (19 << 8) | 18;
                    SetMehediDwmAttribute(mehediForm.Handle, 35, ref shihabCaptionRef, sizeof(int));
                    int mehediTextRef = (250 << 16) | (240 << 8) | 236;
                    SetMehediDwmAttribute(mehediForm.Handle, 36, ref mehediTextRef, sizeof(int));
                    Icon ico = LoadShihabEmbeddedIcon();
                    if (ico != null)
                    {
                        SendMessage(mehediForm.Handle, 0x0080, IntPtr.Zero, ico.Handle);
                        SendMessage(mehediForm.Handle, 0x0080, new IntPtr(1), ico.Handle);
                    }
                }
                catch { }
            };
            if (mehediForm.IsHandleCreated) shihabHandler(mehediForm, EventArgs.Empty);
            mehediForm.HandleCreated += shihabHandler;
            mehediForm.Shown += shihabHandler;
        }

        public static Icon LoadShihabEmbeddedIcon()
        {
            if (_shihabCachedIcon != null) return _shihabCachedIcon;
            try
            {
                string exePath = ShihabProcessAndPathSafety.CurrentExePath;
                if (!string.IsNullOrEmpty(exePath) && File.Exists(exePath))
                {
                    Icon extracted = Icon.ExtractAssociatedIcon(exePath);
                    if (extracted != null)
                    {
                        _shihabCachedIcon = extracted;
                        return _shihabCachedIcon;
                    }
                }
            }
            catch { }
            return SystemIcons.Application;
        }

        public static Bitmap LoadMehediLogoBitmap(int shihabSize)
        {
            if (_mehediCachedLogo == null)
            {
                try
                {
                    Icon ico = LoadShihabEmbeddedIcon();
                    if (ico != null)
                    {
                        _mehediCachedLogo = ico.ToBitmap();
                    }
                }
                catch { }
            }
            int mehediDim = Math.Max(16, shihabSize);
            Bitmap shihabBmp = new Bitmap(mehediDim, mehediDim);
            using (Graphics mehediG = Graphics.FromImage(shihabBmp))
            {
                mehediG.SmoothingMode = SmoothingMode.HighQuality;
                mehediG.InterpolationMode = InterpolationMode.HighQualityBicubic;
                if (_mehediCachedLogo != null)
                {
                    mehediG.DrawImage(_mehediCachedLogo, new Rectangle(0, 0, mehediDim, mehediDim));
                }
                else
                {
                    mehediG.DrawIcon(LoadShihabEmbeddedIcon(), new Rectangle(0, 0, mehediDim, mehediDim));
                }
            }
            return shihabBmp;
        }

        public static Button CreateShihabButton(string mehediText, Color shihabBg, Color mehediFg, int shihabWidth)
        {
            Button mehediBtn = new Button();
            mehediBtn.Text = mehediText;
            mehediBtn.Size = new Size(shihabWidth, 34);
            mehediBtn.FlatStyle = FlatStyle.Flat;
            mehediBtn.FlatAppearance.BorderSize = 1;
            mehediBtn.FlatAppearance.BorderColor = Color.FromArgb(56, 62, 86);
            mehediBtn.FlatAppearance.MouseOverBackColor = Color.FromArgb(
                Math.Min(255, shihabBg.R + 16),
                Math.Min(255, shihabBg.G + 16),
                Math.Min(255, shihabBg.B + 20));
            mehediBtn.BackColor = shihabBg;
            mehediBtn.ForeColor = mehediFg;
            mehediBtn.Font = new Font("Segoe UI Semibold", 9.2f);
            mehediBtn.Cursor = Cursors.Hand;
            return mehediBtn;
        }
    }

    public sealed class ShihabGradientProgressPanel : Panel
    {
        private readonly Font _shihabCaptionFont;
        public int MehediPercent { get; set; }
        public string ShihabCaption { get; set; }

        public ShihabGradientProgressPanel()
        {
            DoubleBuffered = true;
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer, true);
            _shihabCaptionFont = new Font("Segoe UI Semibold", 8.8f);
            ShihabCaption = "0%";
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
            {
                try { _shihabCaptionFont.Dispose(); } catch { }
            }
            base.Dispose(disposing);
        }

        protected override void OnPaint(PaintEventArgs shihabE)
        {
            Graphics mehediG = shihabE.Graphics;
            mehediG.SmoothingMode = SmoothingMode.AntiAlias;
            Rectangle shihabRect = ClientRectangle;
            using (SolidBrush mehediBg = new SolidBrush(ShihabSetupTheme.GetMehediInputBg()))
            {
                mehediG.FillRectangle(mehediBg, shihabRect);
            }

            int mehediClamped = Math.Max(0, Math.Min(100, MehediPercent));
            int shihabFillW = (shihabRect.Width * mehediClamped) / 100;
            if (shihabFillW > 1)
            {
                using (LinearGradientBrush mehediGrad = new LinearGradientBrush(
                    new Rectangle(0, 0, Math.Max(4, shihabRect.Width), Math.Max(4, shihabRect.Height)),
                    Color.FromArgb(56, 189, 248),
                    Color.FromArgb(124, 92, 255),
                    0f))
                {
                    mehediG.FillRectangle(mehediGrad, 0, 0, shihabFillW, shihabRect.Height);
                }
            }

            using (Pen shihabBorder = new Pen(ShihabSetupTheme.GetShihabBorderCol(), 1f))
            {
                mehediG.DrawRectangle(shihabBorder, 0, 0, shihabRect.Width - 1, shihabRect.Height - 1);
            }

            TextRenderer.DrawText(
                mehediG,
                ShihabCaption ?? (mehediClamped + "%"),
                _shihabCaptionFont,
                shihabRect,
                Color.White,
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPrefix);
        }
    }

    public static class MehediInstallerEngine
    {
        public const string InstallManifestFileName = "install_manifest.json";
        public const int InstallManifestSchemaVersion = 1;
        private const int MaxInstallManifestBytes = 64 * 1024;
        private const int MaxManifestJsonDepth = 16;
        private const int MaxManifestRelativeFiles = 4096;
        private const int MaxManifestPathDepth = 64;
        private const int MOVEFILE_DELAY_UNTIL_REBOOT = 0x00000004;
        private static readonly IntPtr RT_RCDATA = new IntPtr(10);
        private const string NativePayloadResourceName = "MHS_INSTALL_PAYLOAD";

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool MoveFileExW(string lpExistingFileName, string lpNewFileName, int dwFlags);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern IntPtr FindResourceW(IntPtr hModule, string lpName, IntPtr lpType);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern uint SizeofResource(IntPtr hModule, IntPtr hResInfo);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern IntPtr LoadResource(IntPtr hModule, IntPtr hResInfo);

        [DllImport("kernel32.dll")]
        private static extern IntPtr LockResource(IntPtr hResData);

        public static Stream OpenEmbeddedPayloadStream()
        {
            IntPtr hResInfo = FindResourceW(IntPtr.Zero, NativePayloadResourceName, RT_RCDATA);
            if (hResInfo != IntPtr.Zero)
            {
                uint resSize = SizeofResource(IntPtr.Zero, hResInfo);
                if (resSize > 0u && resSize <= 256u * 1024u * 1024u)
                {
                    IntPtr hLoaded = LoadResource(IntPtr.Zero, hResInfo);
                    if (hLoaded != IntPtr.Zero)
                    {
                        IntPtr ptr = LockResource(hLoaded);
                        if (ptr != IntPtr.Zero)
                        {
                            byte[] copy = new byte[(int)resSize];
                            Marshal.Copy(ptr, copy, 0, (int)resSize);
                            return new MemoryStream(copy, false);
                        }
                    }
                }
            }
            return typeof(MehediInstallerEngine).Assembly.GetManifestResourceStream("ShihabMehediInstaller.payload.zip");
        }

        public static string GetDefaultProgramFilesInstallDirectory()
        {
            string pf86 = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFilesX86);
            if (string.IsNullOrWhiteSpace(pf86))
            {
                pf86 = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
            }
            if (string.IsNullOrWhiteSpace(pf86))
            {
                pf86 = @"C:\Program Files (x86)";
            }
            return Path.Combine(pf86, "MHS Download Manager");
        }

        public static string GetLegacyLocalAppDataInstallDirectory()
        {
            string localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            if (string.IsNullOrWhiteSpace(localAppData)) return "";
            return Path.Combine(Path.Combine(localAppData, "Programs"), "MHS Download Manager");
        }

        public static string GetAppDataDirectory()
        {
            string localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            if (string.IsNullOrWhiteSpace(localAppData)) return "";
            return Path.Combine(localAppData, "ShihabMehediIDM");
        }

        private static string TryNormalizeDirectoryPath(string rawDir)
        {
            if (string.IsNullOrWhiteSpace(rawDir) || rawDir.IndexOf('\0') >= 0) return "";
            if (ShihabProcessAndPathSafety.IsUncOrDevicePath(rawDir)) return "";
            try
            {
                string full = Path.GetFullPath(rawDir.Trim());
                string root = Path.GetPathRoot(full);
                if (!string.IsNullOrEmpty(root) && string.Equals(full, root, StringComparison.OrdinalIgnoreCase))
                {
                    return full;
                }
                return full.TrimEnd('\\', '/');
            }
            catch
            {
                return "";
            }
        }

        public static string NormalizeManifestRelativePath(string rawRelativePath)
        {
            if (string.IsNullOrWhiteSpace(rawRelativePath)) return null;
            if (rawRelativePath.StartsWith("/", StringComparison.Ordinal) ||
                rawRelativePath.StartsWith("\\", StringComparison.Ordinal) ||
                rawRelativePath.EndsWith("/", StringComparison.Ordinal) ||
                rawRelativePath.EndsWith("\\", StringComparison.Ordinal))
            {
                return null;
            }
            for (int i = 0; i < rawRelativePath.Length; i++)
            {
                char ch = rawRelativePath[i];
                if (ch < 0x20 || ch == 0x7F || ch == ':')
                {
                    return null;
                }
            }
            try
            {
                if (Path.IsPathRooted(rawRelativePath)) return null;
            }
            catch
            {
                return null;
            }

            string[] rawParts = rawRelativePath.Split(new char[] { '/', '\\' }, StringSplitOptions.None);
            if (rawParts.Length == 0 || rawParts.Length > MaxManifestPathDepth)
            {
                return null;
            }

            char[] invalidNameChars = Path.GetInvalidFileNameChars();
            for (int i = 0; i < rawParts.Length; i++)
            {
                string seg = rawParts[i];
                if (string.IsNullOrWhiteSpace(seg) || seg == "." || seg == "..")
                {
                    return null;
                }
                if (seg.EndsWith(".", StringComparison.Ordinal) || seg.EndsWith(" ", StringComparison.Ordinal))
                {
                    return null;
                }
                for (int c = 0; c < seg.Length; c++)
                {
                    char ch = seg[c];
                    if (ch == '*' || ch == '?' || ch == '"' || ch == '<' || ch == '>' || ch == '|' || ch == ':')
                    {
                        return null;
                    }
                    for (int k = 0; k < invalidNameChars.Length; k++)
                    {
                        if (ch == invalidNameChars[k])
                        {
                            return null;
                        }
                    }
                }
                if (ShihabProcessAndPathSafety.IsWindowsReservedDeviceName(seg))
                {
                    return null;
                }
            }

            return string.Join("/", rawParts);
        }

        private static string EscapeRfc8259JsonString(string value)
        {
            if (string.IsNullOrEmpty(value)) return "";
            StringBuilder sb = new StringBuilder(value.Length + 8);
            for (int i = 0; i < value.Length; i++)
            {
                char ch = value[i];
                if (ch == '\\') sb.Append("\\\\");
                else if (ch == '"') sb.Append("\\\"");
                else if (ch == '\b') sb.Append("\\b");
                else if (ch == '\f') sb.Append("\\f");
                else if (ch == '\n') sb.Append("\\n");
                else if (ch == '\r') sb.Append("\\r");
                else if (ch == '\t') sb.Append("\\t");
                else if (ch < 0x20 || ch == 0x7F)
                {
                    sb.Append("\\u");
                    sb.Append(((int)ch).ToString("x4", CultureInfo.InvariantCulture));
                }
                else
                {
                    sb.Append(ch);
                }
            }
            return sb.ToString();
        }

        private static int CompareManifestRelativePaths(string a, string b)
        {
            int ci = string.Compare(a, b, StringComparison.OrdinalIgnoreCase);
            if (ci != 0) return ci;
            return string.Compare(a, b, StringComparison.Ordinal);
        }

        private static List<string> NormalizeAndSortManifestFiles(IList<string> rawFiles, bool throwOnInvalid)
        {
            List<string> result = new List<string>();
            if (rawFiles == null) return result;
            HashSet<string> seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            for (int i = 0; i < rawFiles.Count; i++)
            {
                string raw = rawFiles[i];
                string norm = NormalizeManifestRelativePath(raw);
                if (string.IsNullOrEmpty(norm))
                {
                    if (throwOnInvalid)
                    {
                        throw new InvalidDataException("Invalid install manifest relative path: " + (raw ?? "<null>"));
                    }
                    continue;
                }
                if (string.Equals(norm, InstallManifestFileName, StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }
                if (seen.Add(norm))
                {
                    result.Add(norm);
                }
            }
            result.Sort(CompareManifestRelativePaths);
            return result;
        }

        public static string SerializeInstallManifestJson(ShihabInstallManifest manifest)
        {
            if (manifest == null) throw new ArgumentNullException("manifest");
            List<string> files = manifest.RelativeFiles ?? new List<string>();
            StringBuilder sb = new StringBuilder(256 + files.Count * 32);
            sb.Append("{\r\n  \"schema_version\": ");
            sb.Append(manifest.SchemaVersion.ToString(CultureInfo.InvariantCulture));
            sb.Append(",\r\n  \"app_version\": \"");
            sb.Append(EscapeRfc8259JsonString(manifest.AppVersion ?? ""));
            sb.Append("\",\r\n  \"relative_files\": [");
            if (files.Count > 0)
            {
                sb.Append("\r\n");
                for (int i = 0; i < files.Count; i++)
                {
                    if (i > 0) sb.Append(",\r\n");
                    sb.Append("    \"");
                    sb.Append(EscapeRfc8259JsonString(files[i] ?? ""));
                    sb.Append('"');
                }
                sb.Append("\r\n  ");
            }
            sb.Append("]\r\n}\r\n");
            return sb.ToString();
        }

        private sealed class ManifestJsonParser
        {
            private readonly string _text;
            private int _pos;

            public ManifestJsonParser(string raw)
            {
                if (!string.IsNullOrEmpty(raw) && raw[0] == '\uFEFF')
                {
                    _text = raw.Substring(1);
                }
                else
                {
                    _text = raw ?? "";
                }
                _pos = 0;
            }

            public bool HasMore()
            {
                return _pos < _text.Length;
            }

            private char Peek()
            {
                return _pos < _text.Length ? _text[_pos] : '\0';
            }

            public void SkipWhitespace()
            {
                while (_pos < _text.Length)
                {
                    char c = _text[_pos];
                    if (c == ' ' || c == '\t' || c == '\r' || c == '\n')
                    {
                        _pos++;
                    }
                    else
                    {
                        break;
                    }
                }
            }

            public bool TryConsumeChar(char expected)
            {
                if (_pos < _text.Length && _text[_pos] == expected)
                {
                    _pos++;
                    return true;
                }
                return false;
            }

            private static bool IsAsciiDigit(char ch)
            {
                return ch >= '0' && ch <= '9';
            }

            private static int HexValue(char ch)
            {
                if (ch >= '0' && ch <= '9') return ch - '0';
                if (ch >= 'a' && ch <= 'f') return 10 + (ch - 'a');
                if (ch >= 'A' && ch <= 'F') return 10 + (ch - 'A');
                return -1;
            }

            private bool TryParseHex4(out int codeUnit)
            {
                codeUnit = 0;
                if (_pos + 4 > _text.Length) return false;
                int v = 0;
                for (int i = 0; i < 4; i++)
                {
                    int h = HexValue(_text[_pos + i]);
                    if (h < 0) return false;
                    v = (v << 4) | h;
                }
                _pos += 4;
                codeUnit = v;
                return true;
            }

            public bool TryParseString(out string value)
            {
                value = null;
                if (!TryConsumeChar('"')) return false;
                StringBuilder sb = new StringBuilder();
                while (_pos < _text.Length)
                {
                    char c = _text[_pos++];
                    if (c == '"')
                    {
                        value = sb.ToString();
                        return true;
                    }
                    if (c < 0x20)
                    {
                        return false;
                    }
                    if (c == '\\')
                    {
                        if (_pos >= _text.Length) return false;
                        char esc = _text[_pos++];
                        if (esc == '"') sb.Append('"');
                        else if (esc == '\\') sb.Append('\\');
                        else if (esc == '/') sb.Append('/');
                        else if (esc == 'b') sb.Append('\b');
                        else if (esc == 'f') sb.Append('\f');
                        else if (esc == 'n') sb.Append('\n');
                        else if (esc == 'r') sb.Append('\r');
                        else if (esc == 't') sb.Append('\t');
                        else if (esc == 'u')
                        {
                            int code1;
                            if (!TryParseHex4(out code1)) return false;
                            if (code1 >= 0xD800 && code1 <= 0xDBFF)
                            {
                                if (_pos + 2 > _text.Length || _text[_pos] != '\\' || _text[_pos + 1] != 'u')
                                {
                                    return false;
                                }
                                _pos += 2;
                                int code2;
                                if (!TryParseHex4(out code2) || code2 < 0xDC00 || code2 > 0xDFFF)
                                {
                                    return false;
                                }
                                sb.Append((char)code1);
                                sb.Append((char)code2);
                            }
                            else if (code1 >= 0xDC00 && code1 <= 0xDFFF)
                            {
                                return false;
                            }
                            else
                            {
                                sb.Append((char)code1);
                            }
                        }
                        else
                        {
                            return false;
                        }
                    }
                    else
                    {
                        sb.Append(c);
                    }
                }
                return false;
            }

            public bool TryParseNonNegativeInt32(out int value)
            {
                value = 0;
                if (!HasMore()) return false;
                char first = Peek();
                if (!IsAsciiDigit(first)) return false;
                int acc = 0;
                if (first == '0')
                {
                    _pos++;
                    if (HasMore() && IsAsciiDigit(Peek())) return false;
                }
                else
                {
                    while (HasMore() && IsAsciiDigit(Peek()))
                    {
                        int digit = _text[_pos++] - '0';
                        if (acc > (int.MaxValue - digit) / 10) return false;
                        acc = acc * 10 + digit;
                    }
                }
                if (HasMore())
                {
                    char next = Peek();
                    if (next == '.' || next == 'e' || next == 'E') return false;
                }
                value = acc;
                return true;
            }

            public bool TryParseStringArray(out List<string> items)
            {
                items = null;
                if (!TryConsumeChar('[')) return false;
                SkipWhitespace();
                List<string> list = new List<string>();
                if (TryConsumeChar(']'))
                {
                    items = list;
                    return true;
                }
                while (true)
                {
                    if (list.Count >= MaxManifestRelativeFiles) return false;
                    string item;
                    if (!TryParseString(out item)) return false;
                    list.Add(item);
                    SkipWhitespace();
                    if (TryConsumeChar(','))
                    {
                        SkipWhitespace();
                        continue;
                    }
                    if (TryConsumeChar(']'))
                    {
                        items = list;
                        return true;
                    }
                    return false;
                }
            }

            private bool TryConsumeKeyword(string keyword)
            {
                if (_pos + keyword.Length > _text.Length) return false;
                for (int i = 0; i < keyword.Length; i++)
                {
                    if (_text[_pos + i] != keyword[i]) return false;
                }
                _pos += keyword.Length;
                return true;
            }

            private bool TrySkipNumber()
            {
                if (HasMore() && Peek() == '-') _pos++;
                if (!HasMore()) return false;
                char first = Peek();
                if (first == '0')
                {
                    _pos++;
                    if (HasMore() && IsAsciiDigit(Peek())) return false;
                }
                else if (first >= '1' && first <= '9')
                {
                    while (HasMore() && IsAsciiDigit(Peek())) _pos++;
                }
                else
                {
                    return false;
                }
                if (HasMore() && Peek() == '.')
                {
                    _pos++;
                    if (!HasMore() || !IsAsciiDigit(Peek())) return false;
                    while (HasMore() && IsAsciiDigit(Peek())) _pos++;
                }
                if (HasMore() && (Peek() == 'e' || Peek() == 'E'))
                {
                    _pos++;
                    if (HasMore() && (Peek() == '+' || Peek() == '-')) _pos++;
                    if (!HasMore() || !IsAsciiDigit(Peek())) return false;
                    while (HasMore() && IsAsciiDigit(Peek())) _pos++;
                }
                return true;
            }

            public bool TrySkipValue(int depth)
            {
                if (depth > MaxManifestJsonDepth) return false;
                SkipWhitespace();
                if (!HasMore()) return false;
                char c = Peek();
                if (c == '"')
                {
                    string ignored;
                    return TryParseString(out ignored);
                }
                if (c == '{')
                {
                    _pos++;
                    SkipWhitespace();
                    if (TryConsumeChar('}')) return true;
                    while (true)
                    {
                        string ignoredKey;
                        if (!TryParseString(out ignoredKey)) return false;
                        SkipWhitespace();
                        if (!TryConsumeChar(':')) return false;
                        if (!TrySkipValue(depth + 1)) return false;
                        SkipWhitespace();
                        if (TryConsumeChar(','))
                        {
                            SkipWhitespace();
                            continue;
                        }
                        return TryConsumeChar('}');
                    }
                }
                if (c == '[')
                {
                    _pos++;
                    SkipWhitespace();
                    if (TryConsumeChar(']')) return true;
                    while (true)
                    {
                        if (!TrySkipValue(depth + 1)) return false;
                        SkipWhitespace();
                        if (TryConsumeChar(','))
                        {
                            SkipWhitespace();
                            continue;
                        }
                        return TryConsumeChar(']');
                    }
                }
                if (c == 't') return TryConsumeKeyword("true");
                if (c == 'f') return TryConsumeKeyword("false");
                if (c == 'n') return TryConsumeKeyword("null");
                if (c == '-' || IsAsciiDigit(c)) return TrySkipNumber();
                return false;
            }
        }

        public static ShihabInstallManifest ParseInstallManifestJson(string rawJson)
        {
            if (string.IsNullOrEmpty(rawJson) || rawJson.Length > MaxInstallManifestBytes)
            {
                return null;
            }
            ManifestJsonParser parser = new ManifestJsonParser(rawJson);
            parser.SkipWhitespace();
            if (!parser.TryConsumeChar('{')) return null;
            parser.SkipWhitespace();
            if (parser.TryConsumeChar('}')) return null;

            bool hasSchema = false;
            int schemaVersion = 0;
            bool hasAppVersion = false;
            string appVersion = null;
            bool hasFiles = false;
            List<string> relativeFiles = null;

            while (true)
            {
                string key;
                if (!parser.TryParseString(out key)) return null;
                parser.SkipWhitespace();
                if (!parser.TryConsumeChar(':')) return null;
                parser.SkipWhitespace();

                if (string.Equals(key, "schema_version", StringComparison.Ordinal))
                {
                    if (hasSchema || !parser.TryParseNonNegativeInt32(out schemaVersion)) return null;
                    hasSchema = true;
                }
                else if (string.Equals(key, "app_version", StringComparison.Ordinal))
                {
                    if (hasAppVersion || !parser.TryParseString(out appVersion)) return null;
                    hasAppVersion = true;
                }
                else if (string.Equals(key, "relative_files", StringComparison.Ordinal))
                {
                    if (hasFiles || !parser.TryParseStringArray(out relativeFiles)) return null;
                    hasFiles = true;
                }
                else
                {
                    if (!parser.TrySkipValue(0)) return null;
                }

                parser.SkipWhitespace();
                if (parser.TryConsumeChar(','))
                {
                    parser.SkipWhitespace();
                    continue;
                }
                if (parser.TryConsumeChar('}'))
                {
                    break;
                }
                return null;
            }

            parser.SkipWhitespace();
            if (parser.HasMore()) return null;

            if (!hasSchema || schemaVersion != InstallManifestSchemaVersion) return null;
            if (!hasAppVersion || string.IsNullOrWhiteSpace(appVersion)) return null;
            if (!hasFiles || relativeFiles == null) return null;

            ShihabInstallManifest manifest = new ShihabInstallManifest();
            manifest.SchemaVersion = schemaVersion;
            manifest.AppVersion = appVersion;
            manifest.RelativeFiles = relativeFiles;
            return manifest;
        }

        public static ShihabInstallManifest ReadInstallManifest(string installDir)
        {
            try
            {
                string normRoot = TryNormalizeDirectoryPath(installDir);
                if (string.IsNullOrEmpty(normRoot) ||
                    !Directory.Exists(normRoot) ||
                    ShihabProcessAndPathSafety.HasAnyReparsePointInPath(normRoot))
                {
                    return null;
                }
                string manifestPath = Path.Combine(normRoot, InstallManifestFileName);
                if (!File.Exists(manifestPath) || ShihabProcessAndPathSafety.HasAnyReparsePointInPath(manifestPath))
                {
                    return null;
                }
                FileAttributes attrs = File.GetAttributes(manifestPath);
                if ((attrs & (FileAttributes.ReparsePoint | FileAttributes.Directory)) != 0)
                {
                    return null;
                }

                byte[] rawBytes;
                using (FileStream fs = new FileStream(manifestPath, FileMode.Open, FileAccess.Read, FileShare.Read))
                {
                    if (fs.Length > MaxInstallManifestBytes) return null;
                    using (MemoryStream ms = new MemoryStream())
                    {
                        byte[] buf = new byte[4096];
                        int total = 0;
                        int read;
                        while ((read = fs.Read(buf, 0, buf.Length)) > 0)
                        {
                            total += read;
                            if (total > MaxInstallManifestBytes) return null;
                            ms.Write(buf, 0, read);
                        }
                        rawBytes = ms.ToArray();
                    }
                }

                UTF8Encoding strictUtf8 = new UTF8Encoding(false, true);
                string text = strictUtf8.GetString(rawBytes);
                return ParseInstallManifestJson(text);
            }
            catch
            {
                return null;
            }
        }

        public static void WriteInstallManifestAtomic(string installDir, ShihabInstallManifest manifest)
        {
            if (manifest == null) throw new ArgumentNullException("manifest");
            string normRoot = TryNormalizeDirectoryPath(installDir);
            if (string.IsNullOrEmpty(normRoot) || ShihabProcessAndPathSafety.HasAnyReparsePointInPath(normRoot))
            {
                throw new InvalidOperationException("Refused unsafe install directory for manifest write: " + (installDir ?? ""));
            }

            List<string> normalizedFiles = NormalizeAndSortManifestFiles(manifest.RelativeFiles, true);
            ShihabInstallManifest cleanManifest = new ShihabInstallManifest();
            cleanManifest.SchemaVersion = manifest.SchemaVersion;
            cleanManifest.AppVersion = manifest.AppVersion ?? "";
            cleanManifest.RelativeFiles = normalizedFiles;

            string json = SerializeInstallManifestJson(cleanManifest);
            byte[] utf8Bytes = new UTF8Encoding(false).GetBytes(json);
            if (utf8Bytes.Length > MaxInstallManifestBytes)
            {
                throw new InvalidDataException("Serialized install manifest exceeds maximum allowed size.");
            }

            string manifestPath = Path.Combine(normRoot, InstallManifestFileName);
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(manifestPath))
            {
                throw new InvalidOperationException("Refused reparse point at manifest destination: " + manifestPath);
            }

            string stagedTemp = manifestPath + ".shihab_stage_" + Guid.NewGuid().ToString("N") + ".tmp";
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(stagedTemp))
            {
                throw new InvalidOperationException("Refused reparse point at manifest staging path: " + stagedTemp);
            }

            try
            {
                using (FileStream fs = new FileStream(stagedTemp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                {
                    fs.Write(utf8Bytes, 0, utf8Bytes.Length);
                    fs.Flush(true);
                }

                if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(manifestPath))
                {
                    throw new InvalidOperationException("Refused reparse point at manifest destination: " + manifestPath);
                }
                if (File.Exists(manifestPath))
                {
                    FileAttributes existingAttrs = File.GetAttributes(manifestPath);
                    if ((existingAttrs & (FileAttributes.ReparsePoint | FileAttributes.Directory)) != 0)
                    {
                        throw new InvalidOperationException("Refused non-regular file at manifest destination: " + manifestPath);
                    }
                    if ((existingAttrs & FileAttributes.ReadOnly) != 0)
                    {
                        try { File.SetAttributes(manifestPath, existingAttrs & ~FileAttributes.ReadOnly); } catch { }
                    }
                }

                ShihabProcessAndPathSafety.ReplaceFileAtomicallyWithRenameFallback(stagedTemp, manifestPath);
            }
            finally
            {
                try
                {
                    if (File.Exists(stagedTemp) && !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(stagedTemp))
                    {
                        File.Delete(stagedTemp);
                    }
                }
                catch { }
            }
        }

        private static void PruneEmptyAncestorDirectoriesStrictlyUnder(string deletedFilePath, string normRoot)
        {
            string rootPrefix = normRoot.EndsWith("\\", StringComparison.Ordinal) ? normRoot : (normRoot + "\\");
            string curDir = Path.GetDirectoryName(deletedFilePath);
            while (!string.IsNullOrEmpty(curDir))
            {
                string normCur = curDir.TrimEnd('\\', '/');
                if (normCur.Length <= normRoot.Length ||
                    !normCur.StartsWith(rootPrefix, StringComparison.OrdinalIgnoreCase) ||
                    string.Equals(normCur, normRoot, StringComparison.OrdinalIgnoreCase))
                {
                    break;
                }
                if (!Directory.Exists(normCur) || ShihabProcessAndPathSafety.HasAnyReparsePointInPath(normCur))
                {
                    break;
                }
                try
                {
                    FileAttributes dirAttrs = File.GetAttributes(normCur);
                    if ((dirAttrs & FileAttributes.ReparsePoint) != 0 || (dirAttrs & FileAttributes.Directory) == 0)
                    {
                        break;
                    }
                    if (Directory.GetFileSystemEntries(normCur).Length != 0)
                    {
                        break;
                    }
                    Directory.Delete(normCur, false);
                }
                catch
                {
                    break;
                }
                curDir = Path.GetDirectoryName(normCur);
            }
        }

        public static List<string> PruneObsoleteManifestFiles(
            string installDir,
            ShihabInstallManifest oldManifest,
            IList<string> newRelativeFiles)
        {
            List<string> pruned = new List<string>();
            if (oldManifest == null || oldManifest.RelativeFiles == null || oldManifest.RelativeFiles.Count == 0)
            {
                return pruned;
            }
            string normRoot = TryNormalizeDirectoryPath(installDir);
            if (string.IsNullOrEmpty(normRoot) ||
                !Directory.Exists(normRoot) ||
                ShihabProcessAndPathSafety.HasAnyReparsePointInPath(normRoot))
            {
                return pruned;
            }

            string rootPrefix = normRoot.EndsWith("\\", StringComparison.Ordinal) ? normRoot : (normRoot + "\\");
            HashSet<string> keepSet = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            if (newRelativeFiles != null)
            {
                for (int i = 0; i < newRelativeFiles.Count; i++)
                {
                    string normNew = NormalizeManifestRelativePath(newRelativeFiles[i]);
                    if (!string.IsNullOrEmpty(normNew))
                    {
                        keepSet.Add(normNew);
                    }
                }
            }

            HashSet<string> seenOld = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            for (int i = 0; i < oldManifest.RelativeFiles.Count; i++)
            {
                string normOld = NormalizeManifestRelativePath(oldManifest.RelativeFiles[i]);
                if (string.IsNullOrEmpty(normOld)) continue;
                if (!seenOld.Add(normOld) || keepSet.Contains(normOld)) continue;
                if (string.Equals(normOld, InstallManifestFileName, StringComparison.OrdinalIgnoreCase) ||
                    string.Equals(normOld, "Uninstall.exe", StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }

                string fullCandidate;
                if (!ShihabProcessAndPathSafety.ResolvePathStrictlyUnderRoot(normRoot, normOld, out fullCandidate))
                {
                    continue;
                }
                string normCandidate = fullCandidate.TrimEnd('\\', '/');
                if (normCandidate.Length <= normRoot.Length ||
                    !normCandidate.StartsWith(rootPrefix, StringComparison.OrdinalIgnoreCase) ||
                    string.Equals(normCandidate, normRoot, StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }

                string[] segs = normOld.Split('/');
                string cursor = normRoot;
                bool reparseFree = !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(cursor);
                for (int s = 0; s < segs.Length && reparseFree; s++)
                {
                    cursor = Path.Combine(cursor, segs[s]);
                    if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(cursor))
                    {
                        reparseFree = false;
                    }
                }
                if (!reparseFree || ShihabProcessAndPathSafety.HasAnyReparsePointInPath(normCandidate))
                {
                    continue;
                }

                try
                {
                    if (!File.Exists(normCandidate)) continue;
                    FileAttributes fAttrs = File.GetAttributes(normCandidate);
                    if ((fAttrs & (FileAttributes.ReparsePoint | FileAttributes.Directory)) != 0)
                    {
                        continue;
                    }
                    if ((fAttrs & FileAttributes.ReadOnly) != 0)
                    {
                        File.SetAttributes(normCandidate, fAttrs & ~FileAttributes.ReadOnly);
                    }
                    File.Delete(normCandidate);
                    pruned.Add(normOld);
                    PruneEmptyAncestorDirectoriesStrictlyUnder(normCandidate, normRoot);
                }
                catch { }
            }

            return pruned;
        }

        public static void ExtractPayloadZipSafely(
            Stream payloadStream,
            string installRoot,
            out long totalExtractedBytes,
            Action<int, int, string> onEntryExtracted)
        {
            totalExtractedBytes = 0L;
            if (payloadStream == null) throw new ArgumentNullException("payloadStream");
            string normRoot = TryNormalizeDirectoryPath(installRoot);
            if (string.IsNullOrEmpty(normRoot) || ShihabProcessAndPathSafety.HasAnyReparsePointInPath(normRoot))
            {
                throw new InvalidOperationException("Refused unsafe installation directory path (UNC or NTFS reparse point detected): " + (installRoot ?? ""));
            }

            Directory.CreateDirectory(normRoot);
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(normRoot))
            {
                throw new InvalidOperationException("Refused unsafe installation directory path (NTFS reparse point detected): " + normRoot);
            }

            ShihabInstallManifest oldManifest = ReadInstallManifest(normRoot);
            List<string> extractedRawPaths = new List<string>();

            ShihabProcessAndPathSafety.ExtractZipArchiveSafely(
                payloadStream,
                normRoot,
                out totalExtractedBytes,
                delegate(int idx, int totalEntries, string relPath)
                {
                    if (!string.IsNullOrWhiteSpace(relPath))
                    {
                        extractedRawPaths.Add(relPath);
                    }
                    if (onEntryExtracted != null)
                    {
                        onEntryExtracted(idx, totalEntries, relPath);
                    }
                });

            List<string> newRelativeFiles = NormalizeAndSortManifestFiles(extractedRawPaths, false);
            if (oldManifest != null)
            {
                PruneObsoleteManifestFiles(normRoot, oldManifest, newRelativeFiles);
            }

            ShihabInstallManifest updatedManifest = new ShihabInstallManifest();
            updatedManifest.SchemaVersion = InstallManifestSchemaVersion;
            updatedManifest.AppVersion = ShihabSetupTheme.MehediVersionText;
            updatedManifest.RelativeFiles = newRelativeFiles;
            WriteInstallManifestAtomic(normRoot, updatedManifest);

            CleanStaleInstallTempAndOldFiles(normRoot);
        }

        private static bool TryDeleteStageDirectoryRejectingReparsePoints(string dirPath)
        {
            if (string.IsNullOrWhiteSpace(dirPath) || !Directory.Exists(dirPath)) return true;
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(dirPath)) return false;

            FileAttributes dirAttrs;
            try
            {
                dirAttrs = File.GetAttributes(dirPath);
            }
            catch
            {
                return false;
            }
            if ((dirAttrs & FileAttributes.ReparsePoint) != 0 || (dirAttrs & FileAttributes.Directory) == 0)
            {
                return false;
            }

            bool allCleared = true;
            try
            {
                string[] files = Directory.GetFiles(dirPath);
                for (int i = 0; i < files.Length; i++)
                {
                    string f = files[i];
                    try
                    {
                        FileAttributes fAttrs = File.GetAttributes(f);
                        if ((fAttrs & FileAttributes.ReparsePoint) != 0)
                        {
                            allCleared = false;
                            continue;
                        }
                        if ((fAttrs & FileAttributes.ReadOnly) != 0)
                        {
                            File.SetAttributes(f, fAttrs & ~FileAttributes.ReadOnly);
                        }
                        File.Delete(f);
                    }
                    catch
                    {
                        allCleared = false;
                    }
                }
            }
            catch
            {
                allCleared = false;
            }

            try
            {
                string[] subdirs = Directory.GetDirectories(dirPath);
                for (int i = 0; i < subdirs.Length; i++)
                {
                    if (!TryDeleteStageDirectoryRejectingReparsePoints(subdirs[i]))
                    {
                        allCleared = false;
                    }
                }
            }
            catch
            {
                allCleared = false;
            }

            if (!allCleared) return false;
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(dirPath)) return false;
            try
            {
                FileAttributes finalAttrs = File.GetAttributes(dirPath);
                if ((finalAttrs & FileAttributes.ReparsePoint) != 0) return false;
                if (Directory.GetFileSystemEntries(dirPath).Length == 0)
                {
                    Directory.Delete(dirPath, false);
                }
                return !Directory.Exists(dirPath);
            }
            catch
            {
                return false;
            }
        }

        public static int CleanupStaleUpdateStagingDirs(string dataDir, string activeStageDir, string currentExePath)
        {
            string normData = TryNormalizeDirectoryPath(dataDir);
            if (string.IsNullOrEmpty(normData) ||
                !Directory.Exists(normData) ||
                ShihabProcessAndPathSafety.HasAnyReparsePointInPath(normData))
            {
                return 0;
            }

            string updatesDir = Path.Combine(normData, "updates");
            if (!Directory.Exists(updatesDir) || ShihabProcessAndPathSafety.HasAnyReparsePointInPath(updatesDir))
            {
                return 0;
            }

            try
            {
                FileAttributes uAttrs = File.GetAttributes(updatesDir);
                if ((uAttrs & FileAttributes.ReparsePoint) != 0 || (uAttrs & FileAttributes.Directory) == 0)
                {
                    return 0;
                }
            }
            catch
            {
                return 0;
            }

            string normUpdates = updatesDir.TrimEnd('\\', '/');
            string updatesPrefix = normUpdates + "\\";
            string normActive = TryNormalizeDirectoryPath(activeStageDir);
            string normSelfExe = TryNormalizeDirectoryPath(currentExePath);

            string[] childDirs;
            try
            {
                childDirs = Directory.GetDirectories(updatesDir);
            }
            catch
            {
                return 0;
            }

            int deletedCount = 0;
            for (int i = 0; i < childDirs.Length; i++)
            {
                string child = childDirs[i];
                string leaf = Path.GetFileName(child) ?? "";
                if (!leaf.StartsWith("stage_", StringComparison.OrdinalIgnoreCase) || leaf.Length <= "stage_".Length)
                {
                    continue;
                }
                if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(child))
                {
                    continue;
                }
                try
                {
                    FileAttributes cAttrs = File.GetAttributes(child);
                    if ((cAttrs & FileAttributes.ReparsePoint) != 0 || (cAttrs & FileAttributes.Directory) == 0)
                    {
                        continue;
                    }
                }
                catch
                {
                    continue;
                }

                string normChild = TryNormalizeDirectoryPath(child);
                if (string.IsNullOrEmpty(normChild) ||
                    normChild.Length <= normUpdates.Length ||
                    !normChild.StartsWith(updatesPrefix, StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }

                string childPrefix = normChild + "\\";
                if (!string.IsNullOrEmpty(normActive) &&
                    (string.Equals(normChild, normActive, StringComparison.OrdinalIgnoreCase) ||
                     normActive.StartsWith(childPrefix, StringComparison.OrdinalIgnoreCase)))
                {
                    continue;
                }
                if (!string.IsNullOrEmpty(normSelfExe) &&
                    (string.Equals(normChild, normSelfExe, StringComparison.OrdinalIgnoreCase) ||
                     normSelfExe.StartsWith(childPrefix, StringComparison.OrdinalIgnoreCase)))
                {
                    continue;
                }

                if (TryDeleteStageDirectoryRejectingReparsePoints(normChild))
                {
                    deletedCount++;
                }
            }

            try
            {
                if (Directory.Exists(updatesDir) &&
                    !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(updatesDir))
                {
                    FileAttributes uAttrs = File.GetAttributes(updatesDir);
                    if ((uAttrs & FileAttributes.ReparsePoint) == 0 &&
                        Directory.GetFileSystemEntries(updatesDir).Length == 0)
                    {
                        Directory.Delete(updatesDir, false);
                    }
                }
            }
            catch { }

            return deletedCount;
        }

        private static bool IsPathUnderDirectory(string candidatePath, string rootDir)
        {
            if (string.IsNullOrWhiteSpace(candidatePath) || string.IsNullOrWhiteSpace(rootDir)) return false;
            try
            {
                string normCand = Path.GetFullPath(candidatePath).TrimEnd('\\', '/');
                string normRoot = Path.GetFullPath(rootDir).TrimEnd('\\', '/');
                if (string.Equals(normCand, normRoot, StringComparison.OrdinalIgnoreCase)) return true;
                return normCand.StartsWith(normRoot + "\\", StringComparison.OrdinalIgnoreCase);
            }
            catch
            {
                return false;
            }
        }

        public static bool IsPathInPerMachineLocation(string installDir)
        {
            if (string.IsNullOrWhiteSpace(installDir)) return false;
            string pf86 = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFilesX86);
            string pf64 = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
            if (IsPathUnderDirectory(installDir, pf86) || IsPathUnderDirectory(installDir, pf64))
            {
                return true;
            }
            string userProfile = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            if (!string.IsNullOrWhiteSpace(userProfile) && !IsPathUnderDirectory(installDir, userProfile))
            {
                string tempRoot = Path.GetTempPath();
                if (!IsPathUnderDirectory(installDir, tempRoot))
                {
                    return true;
                }
            }
            return false;
        }

        public static bool IsPerMachineInstallDirectory(string installDir)
        {
            return IsShihabProcessElevated() && IsPathInPerMachineLocation(installDir);
        }

        public static bool NeedsElevationForInstall(string installDir, bool skipRegistryAndShortcuts)
        {
            if (IsShihabProcessElevated()) return false;
            if (!CanWriteShihabTargetDirectory(installDir)) return true;
            if (!skipRegistryAndShortcuts && IsPathInPerMachineLocation(installDir)) return true;
            return false;
        }

        public static bool NeedsElevationForUninstall(string installDir, bool skipRegistryAndShortcuts)
        {
            if (IsShihabProcessElevated()) return false;
            if (!CanWriteShihabTargetDirectory(installDir)) return true;
            if (!skipRegistryAndShortcuts)
            {
                if (IsPathInPerMachineLocation(installDir)) return true;
                if (!string.IsNullOrWhiteSpace(TryReadUninstallInstallLocation(RegistryHive.LocalMachine, RegistryView.Registry64)) ||
                    !string.IsNullOrWhiteSpace(TryReadUninstallInstallLocation(RegistryHive.LocalMachine, RegistryView.Registry32)))
                {
                    return true;
                }
            }
            return false;
        }

        public static bool RunElevatedSelfWorker(string[] workerArgs, out int exitCode)
        {
            exitCode = 1;
            try
            {
                string selfExe = ShihabProcessAndPathSafety.CurrentExePath;
                ProcessStartInfo psi = new ProcessStartInfo(
                    selfExe,
                    ShihabProcessAndPathSafety.BuildWindowsArgumentString(workerArgs));
                psi.WorkingDirectory = Path.GetDirectoryName(selfExe);
                psi.UseShellExecute = true;
                psi.Verb = "runas";
                using (Process child = Process.Start(psi))
                {
                    if (child == null) return false;
                    child.WaitForExit();
                    exitCode = child.ExitCode;
                    return true;
                }
            }
            catch (System.ComponentModel.Win32Exception wex)
            {
                exitCode = wex.NativeErrorCode;
                return false;
            }
            catch
            {
                exitCode = 1;
                return false;
            }
        }

        public static string TryReadUninstallInstallLocation(RegistryHive hive, RegistryView view)
        {
            try
            {
                using (RegistryKey baseKey = RegistryKey.OpenBaseKey(hive, view))
                using (RegistryKey rk = baseKey.OpenSubKey(ShihabSetupTheme.ShihabUninstallRegKey, false))
                {
                    if (rk != null)
                    {
                        object locObj = rk.GetValue("InstallLocation");
                        if (locObj != null && !string.IsNullOrWhiteSpace(locObj.ToString()))
                        {
                            return Path.GetFullPath(locObj.ToString().Trim());
                        }
                    }
                }
            }
            catch { }
            return "";
        }

        public static bool LaunchProcessAsNonElevatedUser(string exePath, string arguments, string workingDir)
        {
            if (string.IsNullOrWhiteSpace(exePath) || !File.Exists(exePath)) return false;
            // Setup runs asInvoker and elevates only its installation worker child process, so normal runs are
            // already Medium IL. If the user explicitly ran Setup elevated or with UAC disabled, still launch cleanly.
            try
            {
                ProcessStartInfo psi = new ProcessStartInfo(exePath, arguments ?? "");
                psi.WorkingDirectory = !string.IsNullOrWhiteSpace(workingDir) ? workingDir : Path.GetDirectoryName(exePath);
                psi.UseShellExecute = true;
                Process.Start(psi);
                return true;
            }
            catch
            {
                return false;
            }
        }

        private static Mutex CreateInstallerActiveMutex(out bool createdNew)
        {
            createdNew = false;
            const string mutexName = "Local\\ShihabMehediIDM_InstallerActive";
            try
            {
                MutexSecurity sec = new MutexSecurity();
                sec.AddAccessRule(new MutexAccessRule(
                    new SecurityIdentifier(WellKnownSidType.AuthenticatedUserSid, null),
                    MutexRights.Synchronize | MutexRights.ReadPermissions,
                    AccessControlType.Allow));
                sec.AddAccessRule(new MutexAccessRule(
                    new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null),
                    MutexRights.FullControl,
                    AccessControlType.Allow));
                sec.AddAccessRule(new MutexAccessRule(
                    new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null),
                    MutexRights.FullControl,
                    AccessControlType.Allow));
                return new Mutex(true, mutexName, out createdNew, sec);
            }
            catch
            {
                try
                {
                    return new Mutex(true, mutexName, out createdNew);
                }
                catch
                {
                    return null;
                }
            }
        }

        private static void CleanStaleInstallTempAndOldFiles(string rootDir)
        {
            if (string.IsNullOrWhiteSpace(rootDir) || !Directory.Exists(rootDir)) return;
            string[] dirs = new string[] { rootDir, Path.Combine(rootDir, "extension") };
            string[] patterns = new string[] { "*.old", "*.shihab_stage_*.tmp", ".shihab_write_probe_*.tmp" };
            for (int d = 0; d < dirs.Length; d++)
            {
                if (!Directory.Exists(dirs[d])) continue;
                for (int p = 0; p < patterns.Length; p++)
                {
                    try
                    {
                        string[] matches = Directory.GetFiles(dirs[d], patterns[p], SearchOption.TopDirectoryOnly);
                        for (int i = 0; i < matches.Length; i++)
                        {
                            try
                            {
                                File.Delete(matches[i]);
                            }
                            catch
                            {
                                try { MoveFileExW(matches[i], null, MOVEFILE_DELAY_UNTIL_REBOOT); } catch { }
                            }
                        }
                    }
                    catch { }
                }
            }
        }

        public static bool IsShihabProcessElevated()
        {
            try
            {
                using (WindowsIdentity mehediId = WindowsIdentity.GetCurrent())
                {
                    WindowsPrincipal shihabPrincipal = new WindowsPrincipal(mehediId);
                    return shihabPrincipal.IsInRole(WindowsBuiltInRole.Administrator);
                }
            }
            catch
            {
                return false;
            }
        }

        public static bool CanWriteShihabTargetDirectory(string mehediTargetDir)
        {
            try
            {
                string shihabFull = Path.GetFullPath(mehediTargetDir);
                string mehediProbeDir = shihabFull;
                while (!string.IsNullOrEmpty(mehediProbeDir) && !Directory.Exists(mehediProbeDir))
                {
                    mehediProbeDir = Path.GetDirectoryName(mehediProbeDir);
                }
                if (string.IsNullOrEmpty(mehediProbeDir)) return false;

                string shihabProbeFile = Path.Combine(mehediProbeDir, ".shihab_write_probe_" + Guid.NewGuid().ToString("N") + ".tmp");
                File.WriteAllText(shihabProbeFile, "ok");
                File.Delete(shihabProbeFile);
                return true;
            }
            catch (UnauthorizedAccessException)
            {
                return false;
            }
            catch
            {
                return false;
            }
        }

        public static string ComputeShihabChromiumUnpackedExtensionId(string mehediExtensionDirPath)
        {
            return ShihabProcessAndPathSafety.ComputeChromiumUnpackedExtensionId(mehediExtensionDirPath);
        }

        private static int ResolveConfiguredLocalBridgePort()
        {
            int port = 45779;
            try
            {
                string dataDir = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "ShihabMehediIDM");
                string cfgPath = Path.Combine(dataDir, "shihab_config.json");
                if (File.Exists(cfgPath) && !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(cfgPath))
                {
                    string json = File.ReadAllText(cfgPath, Encoding.UTF8);
                    Match m = Regex.Match(json, "\"MehediLocalBridgePort\"\\s*:\\s*(\\d+)", RegexOptions.CultureInvariant);
                    int parsed;
                    if (m.Success && int.TryParse(m.Groups[1].Value, out parsed) && parsed >= 1024 && parsed <= 65535)
                    {
                        port = parsed;
                    }
                }
            }
            catch { }
            return port;
        }

        private static void TryRequestGracefulBridgeExit(string expectedExePath)
        {
            try
            {
                int port = ResolveConfiguredLocalBridgePort();
                // Verify the listening loopback socket actually belongs to our mdm.exe before sending X-MHS-Bridge-Token.
                int listenerPid;
                if (!ShihabProcessAndPathSafety.TryGetLoopbackListenerPid(port, out listenerPid) ||
                    !ShihabProcessAndPathSafety.TryVerifyProcessIdentity(listenerPid, expectedExePath))
                {
                    return;
                }
                string dataDir = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "ShihabMehediIDM");
                string token = "";
                string tokenPath = Path.Combine(dataDir, "bridge.token");
                if (File.Exists(tokenPath) && !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(tokenPath))
                {
                    token = (File.ReadAllText(tokenPath, Encoding.UTF8) ?? "").Trim();
                }
                HttpWebRequest req = (HttpWebRequest)WebRequest.Create("http://127.0.0.1:" + port + "/shihab/exit");
                req.Method = "POST";
                req.Timeout = 1500;
                req.ReadWriteTimeout = 1500;
                req.Proxy = null;
                req.KeepAlive = false;
                req.ContentLength = 0;
                if (!string.IsNullOrEmpty(token))
                {
                    req.Headers["X-MHS-Bridge-Token"] = token;
                }
                using (HttpWebResponse resp = (HttpWebResponse)req.GetResponse()) { }
            }
            catch { }
        }

        public static void StopOwnedShihabAppInDirectory(string mehediInstallDir, Action<string> shihabLog)
        {
            string mehediTargetExe = Path.GetFullPath(Path.Combine(mehediInstallDir, "mdm.exe"));
            Process[] shihabInitial = Process.GetProcessesByName("mdm");
            bool anyMatch = false;
            for (int i = 0; i < shihabInitial.Length; i++)
            {
                try
                {
                    string pPath = ShihabProcessAndPathSafety.QueryProcessImagePathLimited(shihabInitial[i].Id);
                    if (string.Equals(pPath, mehediTargetExe, StringComparison.OrdinalIgnoreCase))
                    {
                        anyMatch = true;
                    }
                }
                catch { }
                finally
                {
                    shihabInitial[i].Dispose();
                }
            }

            if (anyMatch)
            {
                if (shihabLog != null) shihabLog("Requesting graceful shutdown of running mdm.exe...");
                TryRequestGracefulBridgeExit(mehediTargetExe);
                Stopwatch sw = Stopwatch.StartNew();
                while (sw.ElapsedMilliseconds < 3500)
                {
                    bool stillRunning = false;
                    Process[] checkProcs = Process.GetProcessesByName("mdm");
                    for (int c = 0; c < checkProcs.Length; c++)
                    {
                        try
                        {
                            string cp = ShihabProcessAndPathSafety.QueryProcessImagePathLimited(checkProcs[c].Id);
                            if (string.Equals(cp, mehediTargetExe, StringComparison.OrdinalIgnoreCase) && !checkProcs[c].HasExited)
                            {
                                stillRunning = true;
                            }
                        }
                        catch { }
                        finally { checkProcs[c].Dispose(); }
                    }
                    if (!stillRunning) return;
                    Thread.Sleep(150);
                }
            }

            Process[] shihabProcs = Process.GetProcessesByName("mdm");
            for (int mehediI = 0; mehediI < shihabProcs.Length; mehediI++)
            {
                Process shihabP = shihabProcs[mehediI];
                try
                {
                    string mehediProcPath = ShihabProcessAndPathSafety.QueryProcessImagePathLimited(shihabP.Id);
                    if (string.Equals(mehediProcPath, mehediTargetExe, StringComparison.OrdinalIgnoreCase))
                    {
                        if (shihabLog != null) shihabLog("Stopping running mdm.exe instance (PID " + shihabP.Id + ")...");
                        try { shihabP.CloseMainWindow(); } catch { }
                        if (!shihabP.WaitForExit(1500))
                        {
                            shihabP.Kill();
                            shihabP.WaitForExit(4000);
                        }
                    }
                }
                catch { }
                finally
                {
                    shihabP.Dispose();
                }
            }
        }

        public static void ExecuteShihabInstallation(
            ShihabInstallOptions mehediOpts,
            Action<int, string> shihabProgressCallback)
        {
            string shihabInstallRoot = Path.GetFullPath(mehediOpts.MehediInstallDirectory.Trim());
            string shihabInstalledExe = Path.Combine(shihabInstallRoot, "mdm.exe");
            bool isPerMachineInstall = IsPerMachineInstallDirectory(shihabInstallRoot);
            bool createdInstallerMutex = false;
            Mutex installerActiveMutex = CreateInstallerActiveMutex(out createdInstallerMutex);

            try
            {
            Action<int, string> mehediReport = delegate(int shihabPct, string mehediMsg)
            {
                if (shihabProgressCallback != null)
                {
                    shihabProgressCallback(shihabPct, mehediMsg);
                }
            };

            List<string> legacyDirsToMigrate = new List<string>();
            if (!mehediOpts.ShihabSkipRegistryAndShortcuts)
            {
                HashSet<string> seenLegacyDirs = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                string hkcuOldDir = TryReadUninstallInstallLocation(RegistryHive.CurrentUser, RegistryView.Default);
                string defLocalDir = GetLegacyLocalAppDataInstallDirectory();
                string[] candLegacy = new string[] { hkcuOldDir, defLocalDir };
                for (int ci = 0; ci < candLegacy.Length; ci++)
                {
                    string c = candLegacy[ci];
                    if (string.IsNullOrWhiteSpace(c)) continue;
                    string normC = Path.GetFullPath(c).TrimEnd('\\', '/');
                    if (string.Equals(normC, shihabInstallRoot.TrimEnd('\\', '/'), StringComparison.OrdinalIgnoreCase)) continue;
                    if (File.Exists(Path.Combine(normC, "mdm.exe")) && seenLegacyDirs.Add(normC))
                    {
                        legacyDirsToMigrate.Add(normC);
                    }
                }
            }

            mehediReport(5, "Preparing installation directory: " + shihabInstallRoot);
            if (ShihabProcessAndPathSafety.IsUncOrDevicePath(shihabInstallRoot) ||
                ShihabProcessAndPathSafety.HasAnyReparsePointInPath(shihabInstallRoot))
            {
                throw new InvalidOperationException("Refused unsafe installation directory path (UNC or NTFS reparse point detected): " + shihabInstallRoot);
            }
            Directory.CreateDirectory(shihabInstallRoot);

            if (mehediOpts.ShihabWaitForPid > 0)
            {
                if (ShihabProcessAndPathSafety.TryVerifyProcessIdentity(mehediOpts.ShihabWaitForPid, shihabInstalledExe))
                {
                    try
                    {
                        using (Process shihabWaitProc = Process.GetProcessById(mehediOpts.ShihabWaitForPid))
                        {
                            mehediReport(8, "Waiting for previous mdm.exe instance (PID " + mehediOpts.ShihabWaitForPid + ") to exit...");
                            if (!shihabWaitProc.WaitForExit(12000))
                            {
                                if (ShihabProcessAndPathSafety.TryVerifyProcessIdentity(mehediOpts.ShihabWaitForPid, shihabInstalledExe))
                                {
                                    try { shihabWaitProc.Kill(); shihabWaitProc.WaitForExit(3000); } catch { }
                                }
                            }
                        }
                    }
                    catch { }
                }
            }

            StopOwnedShihabAppInDirectory(shihabInstallRoot, delegate(string shihabMsg) { mehediReport(10, shihabMsg); });
            for (int li = 0; li < legacyDirsToMigrate.Count; li++)
            {
                StopOwnedShihabAppInDirectory(legacyDirsToMigrate[li], delegate(string shihabMsg) { mehediReport(11, shihabMsg); });
            }

            string mehediExtensionDir = Path.Combine(shihabInstallRoot, "extension");
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(mehediExtensionDir))
            {
                throw new InvalidOperationException("Refused unsafe extension directory (NTFS reparse point detected): " + mehediExtensionDir);
            }
            Directory.CreateDirectory(mehediExtensionDir);
            mehediReport(12, "Updating files atomically in place (keeping Browser Extension intact)...");

            Stream shihabPayloadStream = OpenEmbeddedPayloadStream();
            if (shihabPayloadStream == null)
            {
                throw new InvalidOperationException("Embedded installer payload (MHS_INSTALL_PAYLOAD) is missing.");
            }

            long mehediTotalExtractedBytes = 0L;
            using (shihabPayloadStream)
            {
                ExtractPayloadZipSafely(
                    shihabPayloadStream,
                    shihabInstallRoot,
                    out mehediTotalExtractedBytes,
                    delegate(int mehediIdx, int shihabTotalEntries, string mehediRelPath)
                    {
                        int shihabPct = 15 + (mehediIdx * 55) / Math.Max(1, shihabTotalEntries);
                        mehediReport(shihabPct, "Extracting: " + mehediRelPath);
                    });
            }

            string mehediUninstallerPath = Path.Combine(shihabInstallRoot, "Uninstall.exe");
            mehediReport(75, "Verifying uninstaller: Uninstall.exe");
            if (!File.Exists(mehediUninstallerPath))
            {
                throw new InvalidOperationException("Dedicated Uninstall.exe missing from installer package.");
            }

            string[] shihabRequiredExtFiles = new string[]
            {
                "manifest.json",
                "mehedi_content.js",
                "mehedi_page_hook.js",
                "shihab_background.js",
                "shihab_popup.html"
            };
            for (int mehediReqIdx = 0; mehediReqIdx < shihabRequiredExtFiles.Length; mehediReqIdx++)
            {
                string shihabReqFile = Path.Combine(mehediExtensionDir, shihabRequiredExtFiles[mehediReqIdx]);
                if (!File.Exists(shihabReqFile))
                {
                    throw new InvalidOperationException("Unpacked browser extension file missing in installation directory: " + shihabReqFile);
                }
            }

            List<string> updatedShellFiles = new List<string>();
            List<string> updatedShellDirs = new List<string>();
            updatedShellFiles.Add(shihabInstalledExe);
            updatedShellFiles.Add(mehediUninstallerPath);
            updatedShellDirs.Add(shihabInstallRoot);

            if (!mehediOpts.ShihabSkipRegistryAndShortcuts)
            {
                BackupExistingShihabRegistryState();

                string targetDesktopDir = isPerMachineInstall
                    ? Environment.GetFolderPath(Environment.SpecialFolder.CommonDesktopDirectory)
                    : Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);
                if (string.IsNullOrWhiteSpace(targetDesktopDir))
                {
                    targetDesktopDir = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);
                }
                string shihabDesktopLnk = Path.Combine(targetDesktopDir, "MHS Download Manager.lnk");
                string userDesktopDir = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);
                string userDesktopLnk = Path.Combine(userDesktopDir, "MHS Download Manager.lnk");

                bool hadAnyDesktopShortcut = File.Exists(shihabDesktopLnk) || File.Exists(userDesktopLnk);
                bool refreshDesktopShortcut = !mehediOpts.ShihabInPlaceUpdateMode
                    ? mehediOpts.ShihabCreateDesktopShortcut
                    : hadAnyDesktopShortcut;
                if (refreshDesktopShortcut)
                {
                    mehediReport(82, mehediOpts.ShihabInPlaceUpdateMode ? "Refreshing Desktop shortcut icon..." : "Creating Desktop shortcut...");
                    if (mehediOpts.ShihabInPlaceUpdateMode)
                    {
                        try { if (File.Exists(shihabDesktopLnk)) File.Delete(shihabDesktopLnk); } catch { }
                    }
                    CreateShihabShellShortcut(
                        shihabDesktopLnk,
                        shihabInstalledExe,
                        "",
                        shihabInstallRoot,
                        ShihabSetupTheme.ShihabProductTitle,
                        shihabInstalledExe + ",0");
                    updatedShellFiles.Add(shihabDesktopLnk);
                    updatedShellDirs.Add(targetDesktopDir);
                }

                // Remove stale per-user Desktop / OneDrive Desktop shortcut when installing machine-wide to avoid duplicates
                if (isPerMachineInstall && !string.Equals(userDesktopLnk, shihabDesktopLnk, StringComparison.OrdinalIgnoreCase))
                {
                    RemoveShortcutIfTargetingMdm(userDesktopLnk, updatedShellFiles, updatedShellDirs);
                }
                try
                {
                    string userProfileDir = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
                    string oneDriveDesktopLnk = Path.Combine(Path.Combine(userProfileDir, "OneDrive\\Desktop"), "MHS Download Manager.lnk");
                    if (!string.Equals(oneDriveDesktopLnk, shihabDesktopLnk, StringComparison.OrdinalIgnoreCase) &&
                        File.Exists(oneDriveDesktopLnk))
                    {
                        if (isPerMachineInstall)
                        {
                            RemoveShortcutIfTargetingMdm(oneDriveDesktopLnk, updatedShellFiles, updatedShellDirs);
                        }
                        else
                        {
                            string existingTarget = TryGetShortcutTargetPath(oneDriveDesktopLnk);
                            if (string.Equals(existingTarget, shihabInstalledExe, StringComparison.OrdinalIgnoreCase))
                            {
                                try { File.Delete(oneDriveDesktopLnk); } catch { }
                                CreateShihabShellShortcut(
                                    oneDriveDesktopLnk,
                                    shihabInstalledExe,
                                    "",
                                    shihabInstallRoot,
                                    ShihabSetupTheme.ShihabProductTitle,
                                    shihabInstalledExe + ",0");
                                updatedShellFiles.Add(oneDriveDesktopLnk);
                                updatedShellDirs.Add(Path.GetDirectoryName(oneDriveDesktopLnk));
                            }
                        }
                    }
                }
                catch { }

                if (mehediOpts.MehediCreateStartMenuShortcuts)
                {
                    mehediReport(87, "Creating Start Menu shortcuts (App + Extension Folder + Uninstaller)...");
                    string startRoot = isPerMachineInstall
                        ? Environment.GetFolderPath(Environment.SpecialFolder.CommonPrograms)
                        : Environment.GetFolderPath(Environment.SpecialFolder.Programs);
                    if (string.IsNullOrWhiteSpace(startRoot))
                    {
                        startRoot = Environment.GetFolderPath(Environment.SpecialFolder.Programs);
                    }
                    string mehediStartPrograms = Path.Combine(startRoot, "MHS Download Manager");
                    Directory.CreateDirectory(mehediStartPrograms);

                    string startAppLnk = Path.Combine(mehediStartPrograms, "MHS Download Manager.lnk");
                    string startExtLnk = Path.Combine(mehediStartPrograms, "MHS Browser Extension Folder.lnk");
                    string startUninstLnk = Path.Combine(mehediStartPrograms, "Uninstall MHS Download Manager.lnk");

                    if (mehediOpts.ShihabInPlaceUpdateMode)
                    {
                        try { if (File.Exists(startAppLnk)) File.Delete(startAppLnk); } catch { }
                        try { if (File.Exists(startExtLnk)) File.Delete(startExtLnk); } catch { }
                        try { if (File.Exists(startUninstLnk)) File.Delete(startUninstLnk); } catch { }
                    }

                    CreateShihabShellShortcut(
                        startAppLnk,
                        shihabInstalledExe,
                        "",
                        shihabInstallRoot,
                        ShihabSetupTheme.ShihabProductTitle,
                        shihabInstalledExe + ",0");

                    CreateShihabShellShortcut(
                        startExtLnk,
                        mehediExtensionDir,
                        "",
                        mehediExtensionDir,
                        "Open unpacked Chrome / Brave / Edge extension folder",
                        shihabInstalledExe + ",0");

                    CreateShihabShellShortcut(
                        startUninstLnk,
                        mehediUninstallerPath,
                        "--shihab-uninstall",
                        shihabInstallRoot,
                        "Uninstall MHS Download Manager",
                        mehediUninstallerPath + ",0");

                    updatedShellFiles.Add(startAppLnk);
                    updatedShellFiles.Add(startExtLnk);
                    updatedShellFiles.Add(startUninstLnk);
                    updatedShellDirs.Add(mehediStartPrograms);

                    if (isPerMachineInstall)
                    {
                        try
                        {
                            string userStartDir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "MHS Download Manager");
                            if (!string.Equals(userStartDir, mehediStartPrograms, StringComparison.OrdinalIgnoreCase) &&
                                Directory.Exists(userStartDir))
                            {
                                ShihabProcessAndPathSafety.SafeDeleteDirectoryNoFollow(userStartDir);
                            }
                        }
                        catch { }
                    }
                }

                mehediReport(89, "Refreshing pinned Taskbar shortcut icons (if pinned)...");
                List<string> previousExePaths = new List<string>();
                for (int li = 0; li < legacyDirsToMigrate.Count; li++)
                {
                    previousExePaths.Add(Path.Combine(legacyDirsToMigrate[li], "mdm.exe"));
                }
                RefreshPinnedTaskbarShortcuts(shihabInstalledExe, previousExePaths, updatedShellFiles, updatedShellDirs);

                bool hasExistingStartupEntry = HasExistingStartupRegistryEntry();
                if ((mehediOpts.ShihabLaunchOnStartup && !mehediOpts.ShihabInPlaceUpdateMode) ||
                    (mehediOpts.ShihabInPlaceUpdateMode && hasExistingStartupEntry))
                {
                    mehediReport(91, "Configuring Windows startup entry...");
                    using (RegistryKey shihabRunKey = Registry.CurrentUser.CreateSubKey(ShihabSetupTheme.MehediRunRegKey))
                    {
                        if (shihabRunKey != null)
                        {
                            try { shihabRunKey.DeleteValue("MHS_Download_Manager", false); } catch { }
                            shihabRunKey.SetValue(
                                ShihabSetupTheme.ShihabRunValueName,
                                ShihabProcessAndPathSafety.QuoteWindowsArgument(shihabInstalledExe) + " --shihab-minimized",
                                RegistryValueKind.String);
                        }
                    }
                    if (!mehediOpts.ShihabInPlaceUpdateMode)
                    {
                        SyncInstallerStartupConfigFlag(true);
                    }
                }
                else if (!mehediOpts.ShihabInPlaceUpdateMode)
                {
                    try
                    {
                        using (RegistryKey shihabRunKey = Registry.CurrentUser.OpenSubKey(ShihabSetupTheme.MehediRunRegKey, true))
                        {
                            if (shihabRunKey != null)
                            {
                                shihabRunKey.DeleteValue(ShihabSetupTheme.ShihabRunValueName, false);
                                shihabRunKey.DeleteValue("MHS_Download_Manager", false);
                            }
                        }
                    }
                    catch { }
                    SyncInstallerStartupConfigFlag(false);
                }

                mehediReport(93, "Registering magnet: URI & .torrent file associations...");
                RegisterMagnetAndTorrentAssociations(shihabInstalledExe, isPerMachineInstall);

                if (mehediOpts.MehediRegisterNativeHost && Directory.Exists(mehediExtensionDir))
                {
                    mehediReport(95, "Registering 14-Browser Native Messaging host...");
                    RegisterShihabNativeHostForInstalledExtension(shihabInstallRoot, shihabInstalledExe, mehediExtensionDir, isPerMachineInstall);
                }

                mehediReport(97, "Registering Windows Installed Apps entry...");
                RegisterMehediWindowsUninstaller(shihabInstallRoot, shihabInstalledExe, mehediUninstallerPath, mehediTotalExtractedBytes, isPerMachineInstall);

                // Clean up migrated legacy LocalAppData binaries so old mdm.exe cannot conflict with Program Files install
                for (int li = 0; li < legacyDirsToMigrate.Count; li++)
                {
                    string legacyDir = legacyDirsToMigrate[li];
                    mehediReport(98, "Cleaning up migrated legacy binaries in: " + legacyDir);
                    CleanupMigratedLegacyInstallDir(legacyDir);
                    mehediOpts.ShihabMigratedFromLegacyDir = true;
                }

                mehediReport(99, "Refreshing Windows Desktop & Taskbar icon cache...");
                ShihabSetupTheme.RefreshWindowsShellIconCache(updatedShellFiles.ToArray(), updatedShellDirs.ToArray());
            }

            if (!mehediOpts.ShihabElevatedWorker && !IsShihabProcessElevated())
            {
                CleanupStaleUpdateStagingDirs(
                    GetAppDataDirectory(),
                    mehediOpts.ShihabCleanupStageDir,
                    ShihabProcessAndPathSafety.CurrentExePath);
            }

            mehediReport(100, "Installation complete! Browser extension ready at: " + mehediExtensionDir);
            }
            finally
            {
                if (installerActiveMutex != null)
                {
                    try { if (createdInstallerMutex) installerActiveMutex.ReleaseMutex(); } catch { }
                    try { installerActiveMutex.Dispose(); } catch { }
                }
            }
        }

        private static bool HasExistingStartupRegistryEntry()
        {
            try
            {
                using (RegistryKey rk = Registry.CurrentUser.OpenSubKey(ShihabSetupTheme.MehediRunRegKey, false))
                {
                    if (rk == null) return false;
                    return rk.GetValue(ShihabSetupTheme.ShihabRunValueName) != null ||
                           rk.GetValue("MHS_Download_Manager") != null;
                }
            }
            catch
            {
                return false;
            }
        }

        private static void RemoveShortcutIfTargetingMdm(string lnkPath, List<string> updatedFiles, List<string> updatedDirs)
        {
            try
            {
                if (string.IsNullOrWhiteSpace(lnkPath) || !File.Exists(lnkPath)) return;
                string target = TryGetShortcutTargetPath(lnkPath);
                if (!string.IsNullOrEmpty(target) &&
                    string.Equals(Path.GetFileName(target), "mdm.exe", StringComparison.OrdinalIgnoreCase))
                {
                    File.Delete(lnkPath);
                    if (updatedFiles != null) updatedFiles.Add(lnkPath);
                    if (updatedDirs != null) updatedDirs.Add(Path.GetDirectoryName(lnkPath));
                }
            }
            catch { }
        }

        private static void CleanupMigratedLegacyInstallDir(string legacyDir)
        {
            if (string.IsNullOrWhiteSpace(legacyDir) || !Directory.Exists(legacyDir)) return;
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(legacyDir)) return;
            string[] legacyFiles = new string[]
            {
                "mdm.exe", "Uninstall.exe", "README.md", "LICENSE", InstallManifestFileName,
                "shihab_native_host_launcher.cmd", "com.shihab.mehedi.idm.json", "com.shihab.mehedi.idm.firefox.json"
            };
            for (int i = 0; i < legacyFiles.Length; i++)
            {
                string f = Path.Combine(legacyDir, legacyFiles[i]);
                try
                {
                    if (File.Exists(f) && !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(f)) File.Delete(f);
                }
                catch { }
            }
            CleanStaleInstallTempAndOldFiles(legacyDir);
            try
            {
                if (Directory.GetFiles(legacyDir).Length == 0 && Directory.GetDirectories(legacyDir).Length == 0)
                {
                    Directory.Delete(legacyDir, false);
                }
            }
            catch { }
        }

        private static void BackupExistingShihabRegistryState()
        {
            try
            {
                string shihabBackupDir = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "ShihabMehediIDM");
                Directory.CreateDirectory(shihabBackupDir);
                string mehediBackupFile = Path.Combine(shihabBackupDir, "shihab_installer_registry_backup.txt");
                if (File.Exists(mehediBackupFile)) return;

                List<string> shihabLines = new List<string>();
                shihabLines.Add("# MHS Download Manager Installer Additive Registry Backup (" + DateTime.UtcNow.ToString("o") + ")");
                using (RegistryKey mehediRun = Registry.CurrentUser.OpenSubKey(ShihabSetupTheme.MehediRunRegKey, false))
                {
                    if (mehediRun != null)
                    {
                        object shihabExistingRun = mehediRun.GetValue(ShihabSetupTheme.ShihabRunValueName);
                        shihabLines.Add("HKCU_RUN=" + (shihabExistingRun != null ? shihabExistingRun.ToString() : "<none>"));
                    }
                }
                File.WriteAllLines(mehediBackupFile, shihabLines.ToArray(), Encoding.UTF8);
            }
            catch { }
        }

        private static readonly string[] ChromiumNativeHostRegistryKeys = new string[]
        {
            @"Software\Google\Chrome\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Google\Chrome Beta\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Google\Chrome Dev\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Google\Chrome SxS\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Chromium\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Microsoft\Edge\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Microsoft\Edge Beta\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Microsoft\Edge Dev\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\BraveSoftware\Brave-Browser\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Vivaldi\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Opera Software\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Opera Software\Opera GX Stable\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Helium\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Thorium\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Arc\NativeMessagingHosts\com.shihab.mehedi.idm"
        };

        private static readonly string[] FirefoxNativeHostRegistryKeys = new string[]
        {
            @"Software\Mozilla\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Zen\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\LibreWolf\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Floorp\NativeMessagingHosts\com.shihab.mehedi.idm",
            @"Software\Waterfox\NativeMessagingHosts\com.shihab.mehedi.idm"
        };

        private static void WriteNativeHostRegistryKeys(string[] keys, string manifestPath, bool perMachine)
        {
            if (perMachine)
            {
                // Chromium on 64-bit Windows reads HKLM\SOFTWARE\WOW6432Node\...\NativeMessagingHosts (32-bit view),
                // while Firefox reads 64-bit/32-bit HKLM; write both views cleanly.
                RegistryView[] views = new RegistryView[] { RegistryView.Registry64, RegistryView.Registry32 };
                for (int v = 0; v < views.Length; v++)
                {
                    try
                    {
                        using (RegistryKey baseKey = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, views[v]))
                        {
                            for (int i = 0; i < keys.Length; i++)
                            {
                                using (RegistryKey mehediKey = baseKey.CreateSubKey(keys[i]))
                                {
                                    if (mehediKey != null)
                                    {
                                        mehediKey.SetValue("", manifestPath, RegistryValueKind.String);
                                    }
                                }
                            }
                        }
                    }
                    catch { }
                }

                // Clear stale HKCU entries pointing to legacy LocalAppData manifests so they don't shadow HKLM
                string legacyDir = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "ShihabMehediIDM");
                for (int i = 0; i < keys.Length; i++)
                {
                    try
                    {
                        using (RegistryKey cur = Registry.CurrentUser.OpenSubKey(keys[i], false))
                        {
                            string existingVal = cur != null ? Convert.ToString(cur.GetValue("") ?? "") : "";
                            if (!string.IsNullOrEmpty(existingVal) &&
                                existingVal.IndexOf(legacyDir, StringComparison.OrdinalIgnoreCase) >= 0)
                            {
                                Registry.CurrentUser.DeleteSubKeyTree(keys[i], false);
                            }
                        }
                    }
                    catch { }
                }
                return;
            }

            for (int i = 0; i < keys.Length; i++)
            {
                using (RegistryKey mehediKey = Registry.CurrentUser.CreateSubKey(keys[i]))
                {
                    if (mehediKey != null)
                    {
                        mehediKey.SetValue("", manifestPath, RegistryValueKind.String);
                    }
                }
            }
        }

        private static void RemoveNativeHostRegistryKeys(string[] keys)
        {
            for (int i = 0; i < keys.Length; i++)
            {
                try { Registry.CurrentUser.DeleteSubKeyTree(keys[i], false); } catch { }
            }
            if (IsShihabProcessElevated())
            {
                RegistryView[] views = new RegistryView[] { RegistryView.Registry64, RegistryView.Registry32 };
                for (int v = 0; v < views.Length; v++)
                {
                    try
                    {
                        using (RegistryKey baseKey = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, views[v]))
                        {
                            for (int i = 0; i < keys.Length; i++)
                            {
                                try { baseKey.DeleteSubKeyTree(keys[i], false); } catch { }
                            }
                        }
                    }
                    catch { }
                }
            }
        }

        private static string EscapeJsonLiteral(string value)
        {
            if (string.IsNullOrEmpty(value)) return "";
            StringBuilder sb = new StringBuilder(value.Length + 8);
            for (int i = 0; i < value.Length; i++)
            {
                char ch = value[i];
                if (ch == '\\') sb.Append("\\\\");
                else if (ch == '"') sb.Append("\\\"");
                else if (ch == '\r' || ch == '\n') continue;
                else sb.Append(ch);
            }
            return sb.ToString();
        }

        private static void CollectExistingManifestOrigins(string manifestPath, HashSet<string> targetOrigins)
        {
            try
            {
                if (string.IsNullOrWhiteSpace(manifestPath) || !File.Exists(manifestPath)) return;
                string prevRaw = File.ReadAllText(manifestPath, Encoding.UTF8);
                MatchCollection prevMatches = Regex.Matches(prevRaw, @"chrome-extension://([a-p]{32})/?", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
                for (int mi = 0; mi < prevMatches.Count; mi++)
                {
                    string prevId = prevMatches[mi].Groups[1].Value.ToLowerInvariant();
                    targetOrigins.Add("chrome-extension://" + prevId + "/");
                }
            }
            catch { }
        }

        private static void RegisterShihabNativeHostForInstalledExtension(
            string shihabInstallRoot,
            string mehediExePath,
            string shihabExtensionDir,
            bool perMachine)
        {
            try
            {
                string legacyAppDataDir = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "ShihabMehediIDM");
                string manifestDir = perMachine ? shihabInstallRoot : legacyAppDataDir;
                Directory.CreateDirectory(manifestDir);

                string shihabLauncherCmd = Path.Combine(manifestDir, "shihab_native_host_launcher.cmd");
                string batchSafeExe = "\"" + (mehediExePath ?? "").Replace("\"", "").Replace("%", "%%") + "\"";
                File.WriteAllText(
                    shihabLauncherCmd,
                    "@echo off\r\n" + batchSafeExe + " --shihab-native-messaging-host\r\n",
                    Encoding.ASCII);

                string mehediComputedExtId = ComputeShihabChromiumUnpackedExtensionId(shihabExtensionDir);
                string shihabManifestPath = Path.Combine(manifestDir, "com.shihab.mehedi.idm.json");
                HashSet<string> mergedOrigins = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                mergedOrigins.Add("chrome-extension://" + EscapeJsonLiteral(mehediComputedExtId) + "/");
                CollectExistingManifestOrigins(shihabManifestPath, mergedOrigins);
                CollectExistingManifestOrigins(Path.Combine(legacyAppDataDir, "com.shihab.mehedi.idm.json"), mergedOrigins);

                StringBuilder originLines = new StringBuilder();
                int oi = 0;
                foreach (string orig in mergedOrigins)
                {
                    if (oi > 0) originLines.Append(",\r\n");
                    originLines.Append("    \"").Append(orig).Append("\"");
                    oi++;
                }

                string mehediEscapedCmd = EscapeJsonLiteral(shihabLauncherCmd);
                string shihabManifestJson =
                    "{\r\n" +
                    "  \"name\": \"com.shihab.mehedi.idm\",\r\n" +
                    "  \"description\": \"MHS Download Manager Native Messaging Host (mdm.exe)\",\r\n" +
                    "  \"path\": \"" + mehediEscapedCmd + "\",\r\n" +
                    "  \"type\": \"stdio\",\r\n" +
                    "  \"allowed_origins\": [\r\n" +
                    originLines.ToString() + "\r\n" +
                    "  ]\r\n" +
                    "}\r\n";
                File.WriteAllText(shihabManifestPath, shihabManifestJson, new UTF8Encoding(false));
                WriteNativeHostRegistryKeys(ChromiumNativeHostRegistryKeys, shihabManifestPath, perMachine);

                string shihabFirefoxManifestPath = Path.Combine(manifestDir, "com.shihab.mehedi.idm.firefox.json");
                string shihabFirefoxManifestJson =
                    "{\r\n" +
                    "  \"name\": \"com.shihab.mehedi.idm\",\r\n" +
                    "  \"description\": \"MHS Download Manager Native Messaging Host (mdm.exe)\",\r\n" +
                    "  \"path\": \"" + mehediEscapedCmd + "\",\r\n" +
                    "  \"type\": \"stdio\",\r\n" +
                    "  \"allowed_extensions\": [\r\n" +
                    "    \"idm@shihab.mehedi\"\r\n" +
                    "  ]\r\n" +
                    "}\r\n";
                File.WriteAllText(shihabFirefoxManifestPath, shihabFirefoxManifestJson, new UTF8Encoding(false));
                WriteNativeHostRegistryKeys(FirefoxNativeHostRegistryKeys, shihabFirefoxManifestPath, perMachine);
            }
            catch { }
        }

        private static void WriteMagnetAndTorrentToRoot(RegistryKey hiveRoot, string installedExePath)
        {
            string quotedExe = ShihabProcessAndPathSafety.QuoteWindowsArgument(installedExePath);
            string openCmd = quotedExe + " \"%1\"";

            using (RegistryKey magKey = hiveRoot.CreateSubKey(@"Software\Classes\magnet"))
            {
                if (magKey != null)
                {
                    magKey.SetValue("", "URL:Magnet Protocol (MHS Download Manager)", RegistryValueKind.String);
                    magKey.SetValue("URL Protocol", "", RegistryValueKind.String);
                    using (RegistryKey icoKey = magKey.CreateSubKey("DefaultIcon"))
                    {
                        if (icoKey != null) icoKey.SetValue("", quotedExe + ",0", RegistryValueKind.String);
                    }
                    using (RegistryKey cmdKey = magKey.CreateSubKey(@"shell\open\command"))
                    {
                        if (cmdKey != null) cmdKey.SetValue("", openCmd, RegistryValueKind.String);
                    }
                }
            }

            using (RegistryKey extKey = hiveRoot.CreateSubKey(@"Software\Classes\.torrent"))
            {
                if (extKey != null)
                {
                    extKey.SetValue("", "MHSDownloadManager.Torrent", RegistryValueKind.String);
                    extKey.SetValue("Content Type", "application/x-bittorrent", RegistryValueKind.String);
                }
            }
            using (RegistryKey progKey = hiveRoot.CreateSubKey(@"Software\Classes\MHSDownloadManager.Torrent"))
            {
                if (progKey != null)
                {
                    progKey.SetValue("", "BitTorrent Metadata File (MHS Download Manager)", RegistryValueKind.String);
                    using (RegistryKey icoKey = progKey.CreateSubKey("DefaultIcon"))
                    {
                        if (icoKey != null) icoKey.SetValue("", quotedExe + ",0", RegistryValueKind.String);
                    }
                    using (RegistryKey cmdKey = progKey.CreateSubKey(@"shell\open\command"))
                    {
                        if (cmdKey != null) cmdKey.SetValue("", openCmd, RegistryValueKind.String);
                    }
                }
            }
        }

        private static void DeleteMagnetAndTorrentFromRoot(RegistryKey hiveRoot)
        {
            try
            {
                using (RegistryKey magCmd = hiveRoot.OpenSubKey(@"Software\Classes\magnet\shell\open\command", false))
                {
                    string val = magCmd != null ? Convert.ToString(magCmd.GetValue("") ?? "") : "";
                    if (val.IndexOf("mdm.exe", StringComparison.OrdinalIgnoreCase) >= 0)
                    {
                        try { hiveRoot.DeleteSubKeyTree(@"Software\Classes\magnet", false); } catch { }
                    }
                }
            }
            catch { }
            try
            {
                using (RegistryKey extKey = hiveRoot.OpenSubKey(@"Software\Classes\.torrent", true))
                {
                    if (extKey != null)
                    {
                        string curProg = Convert.ToString(extKey.GetValue("") ?? "");
                        if (string.Equals(curProg, "MHSDownloadManager.Torrent", StringComparison.OrdinalIgnoreCase))
                        {
                            extKey.DeleteValue("", false);
                        }
                    }
                }
            }
            catch { }
            try { hiveRoot.DeleteSubKeyTree(@"Software\Classes\MHSDownloadManager.Torrent", false); } catch { }
        }

        private static void RegisterMagnetAndTorrentAssociations(string installedExePath, bool perMachine)
        {
            try
            {
                if (perMachine)
                {
                    WriteMagnetAndTorrentToRoot(Registry.LocalMachine, installedExePath);
                    // Remove legacy HKCU shadowing entries pointing to old mdm.exe paths
                    DeleteMagnetAndTorrentFromRoot(Registry.CurrentUser);
                }
                else
                {
                    WriteMagnetAndTorrentToRoot(Registry.CurrentUser, installedExePath);
                }
            }
            catch { }
        }

        private static void UnregisterMagnetAndTorrentAssociations()
        {
            DeleteMagnetAndTorrentFromRoot(Registry.CurrentUser);
            if (IsShihabProcessElevated())
            {
                DeleteMagnetAndTorrentFromRoot(Registry.LocalMachine);
            }
        }

        private static void SyncInstallerStartupConfigFlag(bool enabled)
        {
            try
            {
                string cfgPath = Path.Combine(
                    Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ShihabMehediIDM"),
                    "shihab_config.json");
                if (!File.Exists(cfgPath) || ShihabProcessAndPathSafety.HasAnyReparsePointInPath(cfgPath)) return;
                string raw = File.ReadAllText(cfgPath, Encoding.UTF8);
                string updated = Regex.Replace(
                    raw,
                    "(\"ShihabLaunchOnStartup\"\\s*:\\s*)(true|false)",
                    "$1" + (enabled ? "true" : "false"),
                    RegexOptions.IgnoreCase);
                if (!string.Equals(raw, updated, StringComparison.Ordinal))
                {
                    File.WriteAllText(cfgPath, updated, new UTF8Encoding(false));
                }
            }
            catch { }
        }

        private static void RegisterMehediWindowsUninstaller(
            string shihabInstallDir,
            string mehediExePath,
            string shihabUninstallExePath,
            long mehediSizeBytes,
            bool perMachine)
        {
            RegistryKey baseRoot = null;
            try
            {
                baseRoot = perMachine
                    ? RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, RegistryView.Registry64)
                    : Registry.CurrentUser;
                using (RegistryKey shihabUninst = baseRoot.CreateSubKey(ShihabSetupTheme.ShihabUninstallRegKey))
                {
                    if (shihabUninst == null) return;
                    shihabUninst.SetValue("DisplayName", ShihabSetupTheme.ShihabProductTitle, RegistryValueKind.String);
                    shihabUninst.SetValue("DisplayVersion", ShihabSetupTheme.MehediVersionText, RegistryValueKind.String);
                    shihabUninst.SetValue("Publisher", "Mehedi Hasan Shihab", RegistryValueKind.String);
                    shihabUninst.SetValue("DisplayIcon", ShihabProcessAndPathSafety.QuoteWindowsArgument(mehediExePath) + ",0", RegistryValueKind.String);
                    shihabUninst.SetValue("InstallLocation", shihabInstallDir, RegistryValueKind.String);
                    shihabUninst.SetValue("UninstallString", ShihabProcessAndPathSafety.QuoteWindowsArgument(shihabUninstallExePath) + " --shihab-uninstall", RegistryValueKind.String);
                    shihabUninst.SetValue("QuietUninstallString", ShihabProcessAndPathSafety.QuoteWindowsArgument(shihabUninstallExePath) + " --shihab-uninstall --shihab-silent", RegistryValueKind.String);
                    shihabUninst.SetValue("URLInfoAbout", "https://github.com/sshihabb007/MHS-DOWNLOAD-MANAGER", RegistryValueKind.String);
                    shihabUninst.SetValue("NoModify", 1, RegistryValueKind.DWord);
                    shihabUninst.SetValue("NoRepair", 1, RegistryValueKind.DWord);
                    int mehediSizeKb = (int)Math.Max(512L, mehediSizeBytes / 1024L);
                    shihabUninst.SetValue("EstimatedSize", mehediSizeKb, RegistryValueKind.DWord);
                }
                if (perMachine)
                {
                    // Prevent duplicate Installed Apps entry from a previous per-user LocalAppData install
                    try { Registry.CurrentUser.DeleteSubKeyTree(ShihabSetupTheme.ShihabUninstallRegKey, false); } catch { }
                }
            }
            catch { }
            finally
            {
                if (perMachine && baseRoot != null)
                {
                    try { baseRoot.Dispose(); } catch { }
                }
            }
        }

        public static string TryGetShortcutTargetPath(string lnkPath)
        {
            return ShihabShellLinkHelper.TryGetShortcutTargetPath(lnkPath);
        }

        private static void RefreshPinnedTaskbarShortcuts(
            string targetExePath,
            List<string> previousExePaths,
            List<string> updatedShellFiles,
            List<string> updatedShellDirs)
        {
            try
            {
                string taskBarDir = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
                    @"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
                if (!Directory.Exists(taskBarDir)) return;

                string normExe = Path.GetFullPath(targetExePath);
                string[] lnks = Directory.GetFiles(taskBarDir, "*.lnk", SearchOption.TopDirectoryOnly);
                bool touchedDir = false;
                for (int i = 0; i < lnks.Length; i++)
                {
                    string lnk = lnks[i];
                    string existingTarget = TryGetShortcutTargetPath(lnk);
                    bool matched = string.Equals(existingTarget, normExe, StringComparison.OrdinalIgnoreCase);
                    if (!matched && previousExePaths != null)
                    {
                        for (int p = 0; p < previousExePaths.Count; p++)
                        {
                            if (!string.IsNullOrWhiteSpace(previousExePaths[p]) &&
                                string.Equals(existingTarget, Path.GetFullPath(previousExePaths[p]), StringComparison.OrdinalIgnoreCase))
                            {
                                matched = true;
                                break;
                            }
                        }
                    }
                    if (matched)
                    {
                        CreateShihabShellShortcut(
                            lnk,
                            normExe,
                            "",
                            Path.GetDirectoryName(normExe),
                            ShihabSetupTheme.ShihabProductTitle,
                            normExe + ",0");
                        try { File.SetLastWriteTimeUtc(lnk, DateTime.UtcNow); } catch { }
                        if (updatedShellFiles != null) updatedShellFiles.Add(lnk);
                        touchedDir = true;
                    }
                }
                if (touchedDir && updatedShellDirs != null)
                {
                    updatedShellDirs.Add(taskBarDir);
                }
            }
            catch { }
        }

        public static void CreateShihabShellShortcut(
            string mehediLnkPath,
            string shihabTargetPath,
            string mehediArguments,
            string shihabWorkingDir,
            string mehediDescription,
            string shihabIconLocation)
        {
            string iconPath = shihabIconLocation ?? "";
            int iconIndex = 0;
            int commaIdx = iconPath.LastIndexOf(',');
            if (commaIdx > 0)
            {
                int parsedIdx;
                if (int.TryParse(iconPath.Substring(commaIdx + 1).Trim(), out parsedIdx))
                {
                    iconIndex = parsedIdx;
                    iconPath = iconPath.Substring(0, commaIdx).Trim();
                }
            }
            ShihabShellLinkHelper.CreateOrUpdateShortcut(
                mehediLnkPath,
                shihabTargetPath,
                mehediArguments,
                shihabWorkingDir,
                mehediDescription,
                iconPath,
                iconIndex);
        }

        public static string ResolveMehediExistingInstallDirForUninstall(string shihabExplicitDir)
        {
            if (!string.IsNullOrWhiteSpace(shihabExplicitDir))
            {
                return Path.GetFullPath(shihabExplicitDir);
            }
            string mehediSelfDir = AppDomain.CurrentDomain.BaseDirectory.TrimEnd('\\', '/');
            if (File.Exists(Path.Combine(mehediSelfDir, "mdm.exe")))
            {
                return mehediSelfDir;
            }
            string fromHklm64 = TryReadUninstallInstallLocation(RegistryHive.LocalMachine, RegistryView.Registry64);
            if (!string.IsNullOrWhiteSpace(fromHklm64)) return fromHklm64;
            string fromHklm32 = TryReadUninstallInstallLocation(RegistryHive.LocalMachine, RegistryView.Registry32);
            if (!string.IsNullOrWhiteSpace(fromHklm32)) return fromHklm32;
            string fromHkcu = TryReadUninstallInstallLocation(RegistryHive.CurrentUser, RegistryView.Default);
            if (!string.IsNullOrWhiteSpace(fromHkcu)) return fromHkcu;
            return "";
        }

        public static void ExecuteMehediUninstall(string shihabInstallDir, bool mehediSkipRegistryAndShortcuts)
        {
            if (string.IsNullOrWhiteSpace(shihabInstallDir) || !Directory.Exists(shihabInstallDir))
            {
                return;
            }
            string mehediFullDir = Path.GetFullPath(shihabInstallDir);
            if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(mehediFullDir))
            {
                return;
            }
            StopOwnedShihabAppInDirectory(mehediFullDir, null);

            ShihabInstallManifest installedManifest = ReadInstallManifest(mehediFullDir);
            if (installedManifest != null)
            {
                PruneObsoleteManifestFiles(mehediFullDir, installedManifest, new List<string>());
            }

            string[] shihabKnownFiles = new string[]
            {
                "mdm.exe",
                "README.md",
                "LICENSE",
                InstallManifestFileName,
                "shihab_native_host_launcher.cmd",
                "com.shihab.mehedi.idm.json",
                "com.shihab.mehedi.idm.firefox.json"
            };
            for (int mehediI = 0; mehediI < shihabKnownFiles.Length; mehediI++)
            {
                string shihabFile = Path.Combine(mehediFullDir, shihabKnownFiles[mehediI]);
                try
                {
                    if (File.Exists(shihabFile) && !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(shihabFile))
                    {
                        File.Delete(shihabFile);
                    }
                }
                catch { }
            }
            CleanStaleInstallTempAndOldFiles(mehediFullDir);

            string mehediExtDir = Path.Combine(mehediFullDir, "extension");
            try
            {
                if (Directory.Exists(mehediExtDir))
                {
                    ShihabProcessAndPathSafety.SafeDeleteDirectoryNoFollow(mehediExtDir);
                }
            }
            catch { }

            if (!mehediSkipRegistryAndShortcuts)
            {
                List<string> deletedFiles = new List<string>();
                List<string> touchedDirs = new List<string>();

                string[] desktopDirs = new string[]
                {
                    Environment.GetFolderPath(Environment.SpecialFolder.CommonDesktopDirectory),
                    Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),
                    Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "OneDrive\\Desktop")
                };
                for (int d = 0; d < desktopDirs.Length; d++)
                {
                    if (string.IsNullOrWhiteSpace(desktopDirs[d])) continue;
                    string lnk = Path.Combine(desktopDirs[d], "MHS Download Manager.lnk");
                    RemoveShortcutIfTargetingMdm(lnk, deletedFiles, touchedDirs);
                }
                try
                {
                    if (touchedDirs.Count > 0)
                    {
                        ShihabSetupTheme.RefreshWindowsShellIconCache(deletedFiles.ToArray(), touchedDirs.ToArray());
                    }
                }
                catch { }

                string[] startRoots = new string[]
                {
                    Environment.GetFolderPath(Environment.SpecialFolder.CommonPrograms),
                    Environment.GetFolderPath(Environment.SpecialFolder.Programs)
                };
                for (int s = 0; s < startRoots.Length; s++)
                {
                    if (string.IsNullOrWhiteSpace(startRoots[s])) continue;
                    try
                    {
                        string dir = Path.Combine(startRoots[s], "MHS Download Manager");
                        if (Directory.Exists(dir)) ShihabProcessAndPathSafety.SafeDeleteDirectoryNoFollow(dir);
                    }
                    catch { }
                }

                try
                {
                    using (RegistryKey shihabRun = Registry.CurrentUser.OpenSubKey(ShihabSetupTheme.MehediRunRegKey, true))
                    {
                        if (shihabRun != null)
                        {
                            shihabRun.DeleteValue(ShihabSetupTheme.ShihabRunValueName, false);
                            shihabRun.DeleteValue("MHS_Download_Manager", false);
                        }
                    }
                }
                catch { }

                try { Registry.CurrentUser.DeleteSubKeyTree(ShihabSetupTheme.ShihabUninstallRegKey, false); } catch { }
                if (IsShihabProcessElevated())
                {
                    RegistryView[] views = new RegistryView[] { RegistryView.Registry64, RegistryView.Registry32 };
                    for (int v = 0; v < views.Length; v++)
                    {
                        try
                        {
                            using (RegistryKey baseKey = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, views[v]))
                            {
                                baseKey.DeleteSubKeyTree(ShihabSetupTheme.ShihabUninstallRegKey, false);
                            }
                        }
                        catch { }
                    }
                }

                UnregisterMagnetAndTorrentAssociations();
                RemoveNativeHostRegistryKeys(ChromiumNativeHostRegistryKeys);
                RemoveNativeHostRegistryKeys(FirefoxNativeHostRegistryKeys);
                try
                {
                    string mehediAppDataDir = Path.Combine(
                        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                        "ShihabMehediIDM");
                    string[] hostArtifacts = new string[]
                    {
                        "shihab_native_host_launcher.cmd",
                        "com.shihab.mehedi.idm.json",
                        "com.shihab.mehedi.idm.firefox.json"
                    };
                    for (int idx = 0; idx < hostArtifacts.Length; idx++)
                    {
                        string artPath = Path.Combine(mehediAppDataDir, hostArtifacts[idx]);
                        if (File.Exists(artPath)) File.Delete(artPath);
                    }
                }
                catch { }
            }

            string shihabSelfExe = ShihabProcessAndPathSafety.CurrentExePath;
            string mehediUninstExe = Path.Combine(mehediFullDir, "Uninstall.exe");
            if (!string.Equals(shihabSelfExe, mehediUninstExe, StringComparison.OrdinalIgnoreCase))
            {
                try
                {
                    if (File.Exists(mehediUninstExe) && !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(mehediUninstExe))
                    {
                        File.Delete(mehediUninstExe);
                    }
                }
                catch { }
                try
                {
                    if (Directory.Exists(mehediFullDir) &&
                        !ShihabProcessAndPathSafety.HasAnyReparsePointInPath(mehediFullDir) &&
                        Directory.GetFiles(mehediFullDir).Length == 0 &&
                        Directory.GetDirectories(mehediFullDir).Length == 0)
                    {
                        Directory.Delete(mehediFullDir, false);
                    }
                }
                catch { }
            }
        }

        public static void ScheduleDeferredSelfUninstallCleanup(string shihabInstallDir)
        {
            try
            {
                if (string.IsNullOrWhiteSpace(shihabInstallDir)) return;
                string mehediFullDir = Path.GetFullPath(shihabInstallDir);
                if (ShihabProcessAndPathSafety.HasAnyReparsePointInPath(mehediFullDir)) return;
                string shihabSelfExe = ShihabProcessAndPathSafety.CurrentExePath;
                string mehediUninstExe = Path.Combine(mehediFullDir, "Uninstall.exe");
                if (!string.Equals(shihabSelfExe, mehediUninstExe, StringComparison.OrdinalIgnoreCase))
                {
                    return;
                }
                // Standard Win32 PendingFileRenameOperations cleanup (succeeds when elevated;
                // avoids spawning cmd.exe or batch/ping scripts).
                if (IsShihabProcessElevated())
                {
                    if (MoveFileExW(mehediUninstExe, null, MOVEFILE_DELAY_UNTIL_REBOOT))
                    {
                        MoveFileExW(mehediFullDir, null, MOVEFILE_DELAY_UNTIL_REBOOT);
                    }
                }
            }
            catch { }
        }
    }

    public sealed class ShihabSetupWizardForm : Form
    {
        private readonly ShihabInstallOptions _shihabOptions;
        private int _mehediCurrentStep = 0;
        private bool _shihabInstallingBusy = false;

        private Panel _mehediStepWelcome;
        private Panel _shihabStepLocation;
        private Panel _mehediStepProgress;
        private Panel _shihabStepFinish;

        private TextBox _mehediInstallDirBox;
        private Label _shihabExtPreviewLabel;
        private CheckBox _mehediDesktopShortcutCheck;
        private CheckBox _shihabStartMenuCheck;
        private CheckBox _mehediStartupCheck;
        private CheckBox _shihabNativeHostCheck;

        private ShihabGradientProgressPanel _mehediProgressBar;
        private TextBox _shihabInstallLogBox;

        private TextBox _mehediFinalExtPathBox;
        private CheckBox _shihabLaunchAppCheck;
        private CheckBox _mehediOpenExtFolderCheck;
        private Label _mehediMigrationNoticeLbl;

        private Button _shihabBackBtn;
        private Button _mehediNextBtn;
        private Button _shihabCancelBtn;

        public ShihabSetupWizardForm(ShihabInstallOptions mehediInitialOpts)
        {
            _shihabOptions = mehediInitialOpts ?? new ShihabInstallOptions();

            Text = ShihabSetupTheme.ShihabProductTitle + " — Setup";
            Size = new Size(650, 480);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = ShihabSetupTheme.GetMehediWindowBg();
            ForeColor = ShihabSetupTheme.GetMehediPrimaryText();
            Font = new Font("Segoe UI", 9.2f);
            Icon = ShihabSetupTheme.LoadShihabEmbeddedIcon();
            ShihabSetupTheme.ApplyShihabDarkTitleBar(this);

            BuildMehediHeaderBanner();
            BuildShihabFooterBar();
            BuildMehediStepPanels();
            ShowShihabWizardStep(0);
        }

        private void BuildMehediHeaderBanner()
        {
            Panel shihabHeader = new Panel
            {
                Dock = DockStyle.Top,
                Height = 68,
                BackColor = ShihabSetupTheme.GetShihabCardBg()
            };
            PictureBox mehediLogo = new PictureBox
            {
                Image = ShihabSetupTheme.LoadMehediLogoBitmap(42),
                Location = new Point(18, 13),
                Size = new Size(42, 42),
                SizeMode = PictureBoxSizeMode.StretchImage
            };
            Label shihabTitle = new Label
            {
                Text = ShihabSetupTheme.ShihabProductTitle,
                Location = new Point(72, 13),
                AutoSize = true,
                Font = new Font("Segoe UI Semibold", 11.5f),
                ForeColor = ShihabSetupTheme.GetMehediPrimaryText()
            };
            Label mehediSub = new Label
            {
                Text = "Windows x64 Desktop Application + Unpacked Chrome / Brave / Edge Extension",
                Location = new Point(73, 38),
                AutoSize = true,
                Font = new Font("Segoe UI", 8.8f),
                ForeColor = ShihabSetupTheme.GetShihabMutedText()
            };
            Panel shihabAccentLine = new Panel
            {
                Dock = DockStyle.Bottom,
                Height = 1,
                BackColor = ShihabSetupTheme.GetShihabBorderCol()
            };
            shihabHeader.Controls.AddRange(new Control[] { mehediLogo, shihabTitle, mehediSub, shihabAccentLine });
            Controls.Add(shihabHeader);
        }

        private void BuildShihabFooterBar()
        {
            Panel mehediFooter = new Panel
            {
                Dock = DockStyle.Bottom,
                Height = 56,
                BackColor = ShihabSetupTheme.GetShihabCardBg()
            };
            Panel shihabTopBorder = new Panel
            {
                Dock = DockStyle.Top,
                Height = 1,
                BackColor = ShihabSetupTheme.GetShihabBorderCol()
            };

            _shihabBackBtn = ShihabSetupTheme.CreateShihabButton("< Back", ShihabSetupTheme.GetMehediInputBg(), ForeColor, 96);
            _shihabBackBtn.Location = new Point(308, 11);
            _shihabBackBtn.Click += delegate { if (_mehediCurrentStep == 1) ShowShihabWizardStep(0); };

            _mehediNextBtn = ShihabSetupTheme.CreateShihabButton("Next >", ShihabSetupTheme.GetMehediAccentViolet(), Color.White, 108);
            _mehediNextBtn.Location = new Point(412, 11);
            _mehediNextBtn.Click += delegate { HandleMehediPrimaryButtonClick(); };

            _shihabCancelBtn = ShihabSetupTheme.CreateShihabButton("Cancel", ShihabSetupTheme.GetMehediInputBg(), ForeColor, 96);
            _shihabCancelBtn.Location = new Point(528, 11);
            _shihabCancelBtn.Click += delegate
            {
                if (!_shihabInstallingBusy)
                {
                    Close();
                }
            };

            mehediFooter.Controls.AddRange(new Control[] { shihabTopBorder, _shihabBackBtn, _mehediNextBtn, _shihabCancelBtn });
            Controls.Add(mehediFooter);
        }

        private void BuildMehediStepPanels()
        {
            Rectangle shihabBodyBounds = new Rectangle(0, 68, 634, 318);

            // Step 0: Welcome
            _mehediStepWelcome = new Panel { Bounds = shihabBodyBounds, BackColor = BackColor };
            Label shihabWelHead = new Label
            {
                Text = "Welcome to MHS Download Manager 1.3.0 Setup",
                Location = new Point(22, 16),
                AutoSize = true,
                Font = new Font("Segoe UI Semibold", 11f)
            };
            Label mehediWelDesc = new Label
            {
                Text = "This wizard will install MHS Download Manager 1.3.0 (Mehedi Hasan Shihab) on your computer,\n" +
                       "keeping the unpacked 'extension' folder inside your installation directory ready to load in Chrome, Brave, Edge, and Firefox.",
                Location = new Point(22, 44),
                Size = new Size(595, 42),
                ForeColor = ShihabSetupTheme.GetShihabMutedText()
            };
            TextBox shihabPlanBox = new TextBox
            {
                Multiline = true,
                ReadOnly = true,
                ScrollBars = ScrollBars.Vertical,
                Location = new Point(22, 94),
                Size = new Size(592, 198),
                BackColor = ShihabSetupTheme.GetShihabCardBg(),
                ForeColor = ForeColor,
                BorderStyle = BorderStyle.FixedSingle,
                Font = new Font("Consolas", 8.8f),
                Text =
                    "Planned Installation Components (" + MehediInstallerEngine.GetDefaultProgramFilesInstallDirectory() + "):\r\n" +
                    "  • mdm.exe          — x64 Download Accelerator (1-128 Sparse Dynamic Segments + MBps/Mbps Switcher)\r\n" +
                    "  • extension\\       — Ready-to-load Unpacked MV3 Extension (Chromium & Firefox)\r\n" +
                    "  • Uninstall.exe    — Dedicated Clean Windows Uninstaller\r\n\r\n" +
                    "Included v1.3.0 Capabilities:\r\n" +
                    "  • Version Manager & Clean Rollback (SHA-256 Verified Switch, Zero-Bloat Staging Cleanup & Smart Notification Cadence)\r\n" +
                    "  • Full BitTorrent P2P & Magnet Engine (BEP-3/5 DHT/6/7/9/11 PEX/14 LSD/15/19/27/53 + Real Seeding)\r\n" +
                    "  • 3-Tab Torrent Inspector (Files/Peers/Trackers) + OS magnet:/.torrent Associations\r\n" +
                    "  • Parallel 8-Worker HLS + Managed Deno JS Runtime + Codec/FPS/HDR + H.264/AAC + Chapters + Live MP4\r\n" +
                    "  • Click'n'Load 2 Server (:9666), 5 Debrid Providers (RD/AD/PM/TorBox/Mega-Debrid) & GDrive Folders\r\n" +
                    "  • 10 Built-In Themes + Custom TOML (WCAG Guard) + 200% Scale + Global Hotkey + Drag-Out + Deferred Rename\r\n" +
                    "  • DPAPI Saved Archive Passwords, HatchZip In-Place Extract, Multi-Server Extension & Incognito Isolation\r\n" +
                    "  • Resilient GitHub Auto-Updater (REST + Web Fallback + SHA-256), Full CLI & 16-Tool MCP Server\r\n\r\n" +
                    "License: MIT License — Copyright (c) 2026 Mehedi Hasan Shihab"
            };
            _mehediStepWelcome.Controls.AddRange(new Control[] { shihabWelHead, mehediWelDesc, shihabPlanBox });

            // Step 1: Install Location & Options
            _shihabStepLocation = new Panel { Bounds = shihabBodyBounds, BackColor = BackColor };
            Label mehediLocTitle = new Label
            {
                Text = "Choose Installation Location & Integration Options",
                UseMnemonic = false,
                Location = new Point(22, 16),
                AutoSize = true,
                Font = new Font("Segoe UI Semibold", 11f)
            };
            Label shihabDirLbl = new Label
            {
                Text = "Destination Folder:",
                Location = new Point(22, 48),
                AutoSize = true,
                ForeColor = ShihabSetupTheme.GetShihabMutedText()
            };
            _mehediInstallDirBox = new TextBox
            {
                Location = new Point(22, 70),
                Size = new Size(492, 26),
                BackColor = ShihabSetupTheme.GetMehediInputBg(),
                ForeColor = ForeColor,
                BorderStyle = BorderStyle.FixedSingle,
                Text = _shihabOptions.MehediInstallDirectory
            };
            Button shihabBrowseBtn = ShihabSetupTheme.CreateShihabButton("Browse...", ShihabSetupTheme.GetMehediInputBg(), ForeColor, 90);
            shihabBrowseBtn.Height = 27;
            shihabBrowseBtn.Location = new Point(524, 68);
            shihabBrowseBtn.Click += delegate
            {
                using (FolderBrowserDialog mehediFbd = new FolderBrowserDialog())
                {
                    mehediFbd.Description = "Select folder where MHS Download Manager will be installed:";
                    mehediFbd.SelectedPath = _mehediInstallDirBox.Text;
                    if (mehediFbd.ShowDialog(this) == DialogResult.OK && !string.IsNullOrWhiteSpace(mehediFbd.SelectedPath))
                    {
                        string shihabPicked = mehediFbd.SelectedPath.Trim();
                        if (!shihabPicked.EndsWith("MHS Download Manager", StringComparison.OrdinalIgnoreCase))
                        {
                            shihabPicked = Path.Combine(shihabPicked, "MHS Download Manager");
                        }
                        _mehediInstallDirBox.Text = shihabPicked;
                    }
                }
            };

            _shihabExtPreviewLabel = new Label
            {
                Location = new Point(22, 103),
                Size = new Size(592, 20),
                AutoEllipsis = true,
                Font = new Font("Segoe UI Semibold", 8.8f),
                ForeColor = Color.FromArgb(56, 189, 248)
            };
            Action mehediRefreshExtPreview = delegate
            {
                string shihabBase = (_mehediInstallDirBox.Text ?? "").Trim();
                _shihabExtPreviewLabel.Text = "Browser Extension Folder will be created at:  " +
                    (string.IsNullOrEmpty(shihabBase) ? "" : Path.Combine(shihabBase, "extension"));
            };
            _mehediInstallDirBox.TextChanged += delegate { mehediRefreshExtPreview(); };
            mehediRefreshExtPreview();

            _mehediDesktopShortcutCheck = new CheckBox
            {
                Text = "Create Desktop shortcut (MHS Download Manager)",
                Location = new Point(24, 140),
                AutoSize = true,
                Checked = _shihabOptions.ShihabCreateDesktopShortcut
            };
            _shihabStartMenuCheck = new CheckBox
            {
                Text = "Create Start Menu shortcuts (App + Extension Folder + Uninstaller)",
                Location = new Point(24, 172),
                AutoSize = true,
                Checked = _shihabOptions.MehediCreateStartMenuShortcuts
            };
            _mehediStartupCheck = new CheckBox
            {
                Text = "Launch MHS Download Manager automatically when Windows starts",
                Location = new Point(24, 204),
                AutoSize = true,
                Checked = _shihabOptions.ShihabLaunchOnStartup
            };
            _shihabNativeHostCheck = new CheckBox
            {
                Text = "Register Chrome, Brave & Edge Native Messaging integration (com.shihab.mehedi.idm)",
                UseMnemonic = false,
                Location = new Point(24, 236),
                AutoSize = true,
                Checked = _shihabOptions.MehediRegisterNativeHost
            };
            _shihabStepLocation.Controls.AddRange(new Control[]
            {
                mehediLocTitle, shihabDirLbl, _mehediInstallDirBox, shihabBrowseBtn, _shihabExtPreviewLabel,
                _mehediDesktopShortcutCheck, _shihabStartMenuCheck, _mehediStartupCheck, _shihabNativeHostCheck
            });

            // Step 2: Installing Progress
            _mehediStepProgress = new Panel { Bounds = shihabBodyBounds, BackColor = BackColor };
            Label shihabProgTitle = new Label
            {
                Text = "Installing MHS Download Manager 1.3.0...",
                Location = new Point(22, 16),
                AutoSize = true,
                Font = new Font("Segoe UI Semibold", 11f)
            };
            _mehediProgressBar = new ShihabGradientProgressPanel
            {
                Location = new Point(22, 50),
                Size = new Size(592, 26)
            };
            _shihabInstallLogBox = new TextBox
            {
                Multiline = true,
                ReadOnly = true,
                ScrollBars = ScrollBars.Vertical,
                Location = new Point(22, 88),
                Size = new Size(592, 204),
                BackColor = ShihabSetupTheme.GetShihabCardBg(),
                ForeColor = ForeColor,
                BorderStyle = BorderStyle.FixedSingle,
                Font = new Font("Consolas", 8.6f)
            };
            _mehediStepProgress.Controls.AddRange(new Control[] { shihabProgTitle, _mehediProgressBar, _shihabInstallLogBox });

            // Step 3: Finish + Extension Instructions
            _shihabStepFinish = new Panel { Bounds = shihabBodyBounds, BackColor = BackColor };
            Label mehediFinTitle = new Label
            {
                Text = "Installation Complete!",
                Location = new Point(22, 14),
                AutoSize = true,
                Font = new Font("Segoe UI Semibold", 11.5f),
                ForeColor = ShihabSetupTheme.GetShihabAccentGreen()
            };
            Label shihabExtGuideLbl = new Label
            {
                Text = "Load the installed Browser Extension from your installation directory (Chrome / Brave / Edge):\n" +
                       "1. Open chrome://extensions or brave://extensions   2. Turn ON Developer mode   3. Click 'Load unpacked' and select:",
                Location = new Point(22, 44),
                Size = new Size(596, 40),
                ForeColor = ShihabSetupTheme.GetShihabMutedText()
            };
            _mehediFinalExtPathBox = new TextBox
            {
                ReadOnly = true,
                Location = new Point(22, 90),
                Size = new Size(376, 26),
                BackColor = ShihabSetupTheme.GetMehediInputBg(),
                ForeColor = Color.FromArgb(56, 189, 248),
                BorderStyle = BorderStyle.FixedSingle,
                Font = new Font("Consolas", 9.0f)
            };
            Button shihabCopyExtBtn = ShihabSetupTheme.CreateShihabButton("Copy Path", ShihabSetupTheme.GetMehediAccentViolet(), Color.White, 96);
            shihabCopyExtBtn.Height = 27;
            shihabCopyExtBtn.Location = new Point(406, 88);
            shihabCopyExtBtn.Click += delegate
            {
                try
                {
                    Clipboard.SetText(_mehediFinalExtPathBox.Text);
                    shihabCopyExtBtn.Text = "Copied!";
                }
                catch { }
            };
            Button mehediOpenExtBtn = ShihabSetupTheme.CreateShihabButton("Open Folder", ShihabSetupTheme.GetMehediInputBg(), ForeColor, 104);
            mehediOpenExtBtn.Height = 27;
            mehediOpenExtBtn.Location = new Point(510, 88);
            mehediOpenExtBtn.Click += delegate
            {
                try
                {
                    if (!string.IsNullOrWhiteSpace(_mehediFinalExtPathBox.Text) && Directory.Exists(_mehediFinalExtPathBox.Text))
                    {
                        ProcessStartInfo expPsi = new ProcessStartInfo(_mehediFinalExtPathBox.Text);
                        expPsi.UseShellExecute = true;
                        Process.Start(expPsi);
                    }
                }
                catch { }
            };
            Label shihabExtKeptNote = new Label
            {
                Text = "Kept in <InstallDir>\\extension — also accessible anytime via Help -> Open Browser Extension Folder.",
                Location = new Point(22, 122),
                Size = new Size(592, 18),
                ForeColor = ShihabSetupTheme.GetShihabMutedText(),
                Font = new Font("Segoe UI", 8.5f)
            };

            _shihabLaunchAppCheck = new CheckBox
            {
                Text = "Launch MHS Download Manager 1.3.0 now",
                Location = new Point(24, 152),
                AutoSize = true,
                Checked = true,
                Font = new Font("Segoe UI Semibold", 9.5f)
            };
            _mehediOpenExtFolderCheck = new CheckBox
            {
                Text = "Open the installed 'extension' folder in File Explorer on Finish (for Chrome / Brave Load unpacked)",
                Location = new Point(24, 184),
                AutoSize = true,
                Checked = true
            };
            _mehediMigrationNoticeLbl = new Label
            {
                Text = "Migrated from your previous AppData install: your downloads and settings were preserved. " +
                       "Please re-select the new 'extension' folder above via Load unpacked in your browser.",
                Location = new Point(22, 220),
                Size = new Size(592, 46),
                ForeColor = Color.FromArgb(251, 191, 36),
                Font = new Font("Segoe UI Semibold", 8.6f),
                Visible = false
            };
            _shihabStepFinish.Controls.AddRange(new Control[]
            {
                mehediFinTitle, shihabExtGuideLbl, _mehediFinalExtPathBox, shihabCopyExtBtn, mehediOpenExtBtn, shihabExtKeptNote,
                _shihabLaunchAppCheck, _mehediOpenExtFolderCheck, _mehediMigrationNoticeLbl
            });

            Controls.AddRange(new Control[] { _mehediStepWelcome, _shihabStepLocation, _mehediStepProgress, _shihabStepFinish });
        }

        private void ShowShihabWizardStep(int mehediStep)
        {
            _mehediCurrentStep = mehediStep;
            _mehediStepWelcome.Visible = (mehediStep == 0);
            _shihabStepLocation.Visible = (mehediStep == 1);
            _mehediStepProgress.Visible = (mehediStep == 2);
            _shihabStepFinish.Visible = (mehediStep == 3);

            _shihabBackBtn.Visible = (mehediStep == 1);
            _shihabCancelBtn.Enabled = (mehediStep < 2);
            _shihabCancelBtn.Visible = (mehediStep < 3);

            if (mehediStep == 0)
            {
                _mehediNextBtn.Text = "Next >";
                _mehediNextBtn.BackColor = ShihabSetupTheme.GetMehediAccentViolet();
            }
            else if (mehediStep == 1)
            {
                _mehediNextBtn.Text = "Install";
                _mehediNextBtn.BackColor = ShihabSetupTheme.GetShihabAccentGreen();
            }
            else if (mehediStep == 2)
            {
                _mehediNextBtn.Enabled = false;
                _mehediNextBtn.Text = "Installing...";
            }
            else if (mehediStep == 3)
            {
                _mehediNextBtn.Enabled = true;
                _mehediNextBtn.Location = new Point(516, 11);
                _mehediNextBtn.Text = "Finish";
                _mehediNextBtn.BackColor = ShihabSetupTheme.GetMehediAccentViolet();
            }
        }

        private void HandleMehediPrimaryButtonClick()
        {
            if (_mehediCurrentStep == 0)
            {
                ShowShihabWizardStep(1);
                return;
            }
            if (_mehediCurrentStep == 1)
            {
                string shihabChosenDir = (_mehediInstallDirBox.Text ?? "").Trim();
                if (string.IsNullOrWhiteSpace(shihabChosenDir))
                {
                    MessageBox.Show(this, "Please choose a valid installation folder.", "MHS Setup", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                    return;
                }

                _shihabOptions.MehediInstallDirectory = Path.GetFullPath(shihabChosenDir);
                _shihabOptions.ShihabCreateDesktopShortcut = _mehediDesktopShortcutCheck.Checked;
                _shihabOptions.MehediCreateStartMenuShortcuts = _shihabStartMenuCheck.Checked;
                _shihabOptions.ShihabLaunchOnStartup = _mehediStartupCheck.Checked;
                _shihabOptions.MehediRegisterNativeHost = _shihabNativeHostCheck.Checked;

                if (MehediInstallerEngine.NeedsElevationForInstall(
                        _shihabOptions.MehediInstallDirectory,
                        _shihabOptions.ShihabSkipRegistryAndShortcuts))
                {
                    StartAsyncElevatedWorkerInstallation();
                    return;
                }

                StartAsyncShihabInstallation();
                return;
            }
            if (_mehediCurrentStep == 3)
            {
                string mehediInstDir = _shihabOptions.MehediInstallDirectory;
                string shihabExtDir = Path.Combine(mehediInstDir, "extension");
                string mehediExePath = Path.Combine(mehediInstDir, "mdm.exe");

                if (_mehediOpenExtFolderCheck.Checked && Directory.Exists(shihabExtDir))
                {
                    try
                    {
                        ProcessStartInfo expPsi = new ProcessStartInfo(shihabExtDir);
                        expPsi.UseShellExecute = true;
                        Process.Start(expPsi);
                    }
                    catch { }
                }
                if (_shihabLaunchAppCheck.Checked && File.Exists(mehediExePath))
                {
                    // Setup runs asInvoker, so the parent UI process launches mdm.exe directly at Medium IL.
                    if (!MehediInstallerEngine.LaunchProcessAsNonElevatedUser(mehediExePath, "", mehediInstDir))
                    {
                        MessageBox.Show(
                            this,
                            "Installation succeeded! Please launch MHS Download Manager from your Desktop or Start Menu shortcut.",
                            "MHS Setup",
                            MessageBoxButtons.OK,
                            MessageBoxIcon.Information);
                    }
                }
                Close();
            }
        }

        private void StartAsyncElevatedWorkerInstallation()
        {
            _shihabInstallingBusy = true;
            ShowShihabWizardStep(2);
            _mehediProgressBar.MehediPercent = 15;
            _mehediProgressBar.ShihabCaption = "Waiting for Administrator approval...";
            _mehediProgressBar.Invalidate();
            _shihabInstallLogBox.AppendText("Requesting Administrator permission to install into: " + _shihabOptions.MehediInstallDirectory + "\r\n");

            List<string> workerArgs = new List<string>();
            workerArgs.Add("--shihab-elevated-worker");
            workerArgs.Add("--shihab-silent");
            workerArgs.Add("--shihab-install-dir");
            workerArgs.Add(_shihabOptions.MehediInstallDirectory ?? "");
            if (!_shihabOptions.ShihabCreateDesktopShortcut) workerArgs.Add("--mehedi-no-desktop");
            if (!_shihabOptions.MehediCreateStartMenuShortcuts) workerArgs.Add("--mehedi-no-startmenu");
            if (!_shihabOptions.ShihabLaunchOnStartup) workerArgs.Add("--mehedi-no-startup");
            if (!_shihabOptions.MehediRegisterNativeHost) workerArgs.Add("--mehedi-no-nativehost");
            if (_shihabOptions.ShihabSkipRegistryAndShortcuts) workerArgs.Add("--shihab-no-registry");

            Task.Run(delegate
            {
                int workerExitCode;
                bool started = MehediInstallerEngine.RunElevatedSelfWorker(workerArgs.ToArray(), out workerExitCode);
                if (IsDisposed) return;
                BeginInvoke((Action)delegate
                {
                    if (IsDisposed) return;
                    _shihabInstallingBusy = false;
                    if (!started && workerExitCode == 1223)
                    {
                        _shihabInstallLogBox.AppendText("Administrator permission was canceled by user.\r\n");
                        MessageBox.Show(
                            this,
                            "Administrator permission was canceled. You can retry or pick a user-writable folder.",
                            "MHS Setup",
                            MessageBoxButtons.OK,
                            MessageBoxIcon.Information);
                        ShowShihabWizardStep(1);
                        return;
                    }
                    if (!started || (workerExitCode != 0 && workerExitCode != 2))
                    {
                        MessageBox.Show(
                            this,
                            "Installation failed (exit code " + workerExitCode + "). See %LOCALAPPDATA%\\ShihabMehediIDM\\crashes\\update_error.log for details.",
                            "MHS Setup Error",
                            MessageBoxButtons.OK,
                            MessageBoxIcon.Error);
                        ShowShihabWizardStep(1);
                        return;
                    }
                    _mehediProgressBar.MehediPercent = 100;
                    _mehediProgressBar.ShihabCaption = "100%";
                    _mehediProgressBar.Invalidate();
                    _shihabInstallLogBox.AppendText("Installation complete!\r\n");
                    if (!MehediInstallerEngine.IsShihabProcessElevated())
                    {
                        MehediInstallerEngine.CleanupStaleUpdateStagingDirs(
                            MehediInstallerEngine.GetAppDataDirectory(),
                            _shihabOptions.ShihabCleanupStageDir,
                            ShihabProcessAndPathSafety.CurrentExePath);
                    }
                    _shihabOptions.ShihabMigratedFromLegacyDir = (workerExitCode == 2);
                    string mehediExtPath = Path.Combine(_shihabOptions.MehediInstallDirectory, "extension");
                    _mehediFinalExtPathBox.Text = mehediExtPath;
                    if (_mehediMigrationNoticeLbl != null)
                    {
                        _mehediMigrationNoticeLbl.Visible = _shihabOptions.ShihabMigratedFromLegacyDir;
                    }
                    try { Clipboard.SetText(mehediExtPath); } catch { }
                    ShowShihabWizardStep(3);
                });
            });
        }

        public void BeginShihabAutoInstallImmediately()
        {
            Shown += delegate { StartAsyncShihabInstallation(); };
        }

        private void StartAsyncShihabInstallation()
        {
            _shihabInstallingBusy = true;
            ShowShihabWizardStep(2);

            Task.Run(delegate
            {
                try
                {
                    MehediInstallerEngine.ExecuteShihabInstallation(_shihabOptions, delegate(int shihabPct, string mehediLine)
                    {
                        if (IsDisposed) return;
                        try
                        {
                            BeginInvoke((Action)delegate
                            {
                                if (IsDisposed) return;
                                _mehediProgressBar.MehediPercent = shihabPct;
                                _mehediProgressBar.ShihabCaption = shihabPct + "%";
                                _mehediProgressBar.Invalidate();
                                _shihabInstallLogBox.AppendText(mehediLine + "\r\n");
                            });
                        }
                        catch { }
                    });

                    if (IsDisposed) return;
                    BeginInvoke((Action)delegate
                    {
                        if (IsDisposed) return;
                        _shihabInstallingBusy = false;
                        string mehediExtPath = Path.Combine(_shihabOptions.MehediInstallDirectory, "extension");
                        _mehediFinalExtPathBox.Text = mehediExtPath;
                        if (_mehediMigrationNoticeLbl != null)
                        {
                            _mehediMigrationNoticeLbl.Visible = _shihabOptions.ShihabMigratedFromLegacyDir;
                        }
                        try { Clipboard.SetText(mehediExtPath); } catch { }
                        ShowShihabWizardStep(3);
                    });
                }
                catch (Exception shihabEx)
                {
                    if (IsDisposed) return;
                    BeginInvoke((Action)delegate
                    {
                        _shihabInstallingBusy = false;
                        MessageBox.Show(
                            this,
                            "Installation failed:\n" + shihabEx.Message,
                            "MHS Setup Error",
                            MessageBoxButtons.OK,
                            MessageBoxIcon.Error);
                        ShowShihabWizardStep(1);
                    });
                }
            });
        }
    }

    public static class MehediSetupEntryPoint
    {
        [DllImport("user32.dll", EntryPoint = "SetProcessDPIAware")]
        private static extern bool EnableShihabDpiAwareness();

        public static void ApplyCommandLineArguments(
            string[] shihabArgs,
            ShihabInstallOptions mehediOpts,
            ref bool shihabSilent,
            ref bool mehediAutoInstall,
            ref bool shihabElevatedWorker,
            ref bool shihabExplicitInstallDir,
            ref bool mehediUninstallMode)
        {
            if (shihabArgs == null || mehediOpts == null) return;
            for (int shihabI = 0; shihabI < shihabArgs.Length; shihabI++)
            {
                string mehediArg = shihabArgs[shihabI] ?? "";
                if (string.Equals(mehediArg, "--shihab-uninstall", StringComparison.OrdinalIgnoreCase) ||
                    string.Equals(mehediArg, "/uninstall", StringComparison.OrdinalIgnoreCase))
                {
                    mehediUninstallMode = true;
                }
                else if (string.Equals(mehediArg, "--shihab-elevated-worker", StringComparison.OrdinalIgnoreCase))
                {
                    shihabElevatedWorker = true;
                    mehediOpts.ShihabElevatedWorker = true;
                }
                else if (string.Equals(mehediArg, "--shihab-silent", StringComparison.OrdinalIgnoreCase) ||
                         string.Equals(mehediArg, "--silent", StringComparison.OrdinalIgnoreCase) ||
                         string.Equals(mehediArg, "/silent", StringComparison.OrdinalIgnoreCase) ||
                         string.Equals(mehediArg, "/verysilent", StringComparison.OrdinalIgnoreCase) ||
                         string.Equals(mehediArg, "/S", StringComparison.OrdinalIgnoreCase) ||
                         string.Equals(mehediArg, "/quiet", StringComparison.OrdinalIgnoreCase))
                {
                    shihabSilent = true;
                }
                else if (string.Equals(mehediArg, "--shihab-auto-install", StringComparison.OrdinalIgnoreCase))
                {
                    mehediAutoInstall = true;
                }
                else if (string.Equals(mehediArg, "--shihab-no-registry", StringComparison.OrdinalIgnoreCase))
                {
                    mehediOpts.ShihabSkipRegistryAndShortcuts = true;
                }
                else if (string.Equals(mehediArg, "--mehedi-no-desktop", StringComparison.OrdinalIgnoreCase))
                {
                    mehediOpts.ShihabCreateDesktopShortcut = false;
                }
                else if (string.Equals(mehediArg, "--mehedi-no-startmenu", StringComparison.OrdinalIgnoreCase))
                {
                    mehediOpts.MehediCreateStartMenuShortcuts = false;
                }
                else if (string.Equals(mehediArg, "--mehedi-no-startup", StringComparison.OrdinalIgnoreCase))
                {
                    mehediOpts.ShihabLaunchOnStartup = false;
                }
                else if (string.Equals(mehediArg, "--mehedi-no-nativehost", StringComparison.OrdinalIgnoreCase))
                {
                    mehediOpts.MehediRegisterNativeHost = false;
                }
                else if ((string.Equals(mehediArg, "--shihab-install-dir", StringComparison.OrdinalIgnoreCase) ||
                          string.Equals(mehediArg, "/D", StringComparison.OrdinalIgnoreCase)) &&
                         shihabI + 1 < shihabArgs.Length)
                {
                    shihabI++;
                    mehediOpts.MehediInstallDirectory = shihabArgs[shihabI];
                    shihabExplicitInstallDir = true;
                }
                else if (mehediArg.StartsWith("--shihab-install-dir=", StringComparison.OrdinalIgnoreCase))
                {
                    string dirVal = mehediArg.Substring("--shihab-install-dir=".Length).Trim();
                    if (!string.IsNullOrWhiteSpace(dirVal))
                    {
                        mehediOpts.MehediInstallDirectory = dirVal;
                        shihabExplicitInstallDir = true;
                    }
                }
                else if (mehediArg.StartsWith("/D=", StringComparison.OrdinalIgnoreCase))
                {
                    string dirVal = mehediArg.Substring("/D=".Length).Trim();
                    if (!string.IsNullOrWhiteSpace(dirVal))
                    {
                        mehediOpts.MehediInstallDirectory = dirVal;
                        shihabExplicitInstallDir = true;
                    }
                }
                else if (string.Equals(mehediArg, "--shihab-update-mode", StringComparison.OrdinalIgnoreCase) ||
                         string.Equals(mehediArg, "--update", StringComparison.OrdinalIgnoreCase))
                {
                    mehediOpts.ShihabInPlaceUpdateMode = true;
                }
                else if (string.Equals(mehediArg, "--shihab-relaunch", StringComparison.OrdinalIgnoreCase) ||
                         string.Equals(mehediArg, "--relaunch", StringComparison.OrdinalIgnoreCase))
                {
                    mehediOpts.ShihabRelaunchAfterInstall = true;
                }
                else if (string.Equals(mehediArg, "--shihab-wait-pid", StringComparison.OrdinalIgnoreCase) &&
                         shihabI + 1 < shihabArgs.Length)
                {
                    shihabI++;
                    int parsedPid;
                    if (int.TryParse(shihabArgs[shihabI], out parsedPid) && parsedPid > 0)
                    {
                        mehediOpts.ShihabWaitForPid = parsedPid;
                    }
                }
                else if (mehediArg.StartsWith("--shihab-wait-pid=", StringComparison.OrdinalIgnoreCase))
                {
                    int parsedPid;
                    if (int.TryParse(mehediArg.Substring("--shihab-wait-pid=".Length).Trim(), out parsedPid) && parsedPid > 0)
                    {
                        mehediOpts.ShihabWaitForPid = parsedPid;
                    }
                }
                else if (string.Equals(mehediArg, "--shihab-updated-from", StringComparison.OrdinalIgnoreCase) &&
                         shihabI + 1 < shihabArgs.Length)
                {
                    shihabI++;
                    mehediOpts.ShihabUpdatedFromVersion = shihabArgs[shihabI] ?? "";
                }
                else if (mehediArg.StartsWith("--shihab-updated-from=", StringComparison.OrdinalIgnoreCase))
                {
                    mehediOpts.ShihabUpdatedFromVersion = mehediArg.Substring("--shihab-updated-from=".Length).Trim();
                }
                else if (string.Equals(mehediArg, "--shihab-cleanup-stage", StringComparison.OrdinalIgnoreCase) &&
                         shihabI + 1 < shihabArgs.Length)
                {
                    shihabI++;
                    string stageVal = (shihabArgs[shihabI] ?? "").Trim();
                    if (!string.IsNullOrWhiteSpace(stageVal))
                    {
                        mehediOpts.ShihabCleanupStageDir = stageVal;
                    }
                }
                else if (mehediArg.StartsWith("--shihab-cleanup-stage=", StringComparison.OrdinalIgnoreCase))
                {
                    string stageVal = mehediArg.Substring("--shihab-cleanup-stage=".Length).Trim();
                    if (!string.IsNullOrWhiteSpace(stageVal))
                    {
                        mehediOpts.ShihabCleanupStageDir = stageVal;
                    }
                }
            }
        }

        [STAThread]
        public static int Main(string[] shihabArgs)
        {
            try { EnableShihabDpiAwareness(); } catch { }
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);

            ShihabInstallOptions mehediOpts = new ShihabInstallOptions();
            bool shihabSilent = false;
            bool mehediAutoInstall = false;
            bool shihabElevatedWorker = false;
            bool shihabExplicitInstallDir = false;
#if SHIHAB_UNINSTALLER_ONLY
            bool mehediUninstallMode = true;
#else
            string shihabSelfLeaf = Path.GetFileNameWithoutExtension(ShihabProcessAndPathSafety.CurrentExePath) ?? "";
            bool mehediUninstallMode = shihabSelfLeaf.StartsWith("Uninstall", StringComparison.OrdinalIgnoreCase);
#endif

            string existingHklmDir = MehediInstallerEngine.TryReadUninstallInstallLocation(RegistryHive.LocalMachine, RegistryView.Registry64);
            if (string.IsNullOrWhiteSpace(existingHklmDir))
            {
                existingHklmDir = MehediInstallerEngine.TryReadUninstallInstallLocation(RegistryHive.LocalMachine, RegistryView.Registry32);
            }
            if (!string.IsNullOrWhiteSpace(existingHklmDir))
            {
                mehediOpts.MehediInstallDirectory = existingHklmDir;
            }

            ApplyCommandLineArguments(
                shihabArgs,
                mehediOpts,
                ref shihabSilent,
                ref mehediAutoInstall,
                ref shihabElevatedWorker,
                ref shihabExplicitInstallDir,
                ref mehediUninstallMode);

            if (mehediUninstallMode)
            {
                string shihabTargetDir = MehediInstallerEngine.ResolveMehediExistingInstallDirForUninstall(
                    shihabExplicitInstallDir ? mehediOpts.MehediInstallDirectory : "");
                if (string.IsNullOrWhiteSpace(shihabTargetDir) || !Directory.Exists(shihabTargetDir))
                {
                    if (!shihabSilent)
                    {
                        MessageBox.Show("MHS Download Manager installation directory was not found.", "MHS Uninstaller", MessageBoxButtons.OK, MessageBoxIcon.Information);
                    }
                    return 0;
                }

                if (!shihabSilent && !shihabElevatedWorker)
                {
                    DialogResult mehediConfirm = MessageBox.Show(
                        "Are you sure you want to uninstall " + ShihabSetupTheme.ShihabProductTitle + " from:\n\n" +
                        shihabTargetDir + "\n\n(Your downloaded files in your Downloads folders will NOT be deleted.)",
                        "Uninstall — " + ShihabSetupTheme.ShihabProductTitle,
                        MessageBoxButtons.YesNo,
                        MessageBoxIcon.Question);
                    if (mehediConfirm != DialogResult.Yes)
                    {
                        return 0;
                    }
                }

                if (!shihabElevatedWorker &&
                    MehediInstallerEngine.NeedsElevationForUninstall(shihabTargetDir, mehediOpts.ShihabSkipRegistryAndShortcuts))
                {
                    List<string> uninstWorkerArgs = new List<string>();
                    uninstWorkerArgs.Add("--shihab-elevated-worker");
                    uninstWorkerArgs.Add("--shihab-uninstall");
                    uninstWorkerArgs.Add("--shihab-silent");
                    uninstWorkerArgs.Add("--shihab-install-dir");
                    uninstWorkerArgs.Add(shihabTargetDir);
                    if (mehediOpts.ShihabSkipRegistryAndShortcuts) uninstWorkerArgs.Add("--shihab-no-registry");

                    int workerCode;
                    bool started = MehediInstallerEngine.RunElevatedSelfWorker(uninstWorkerArgs.ToArray(), out workerCode);
                    if (!started)
                    {
                        if (!shihabSilent && workerCode == 1223)
                        {
                            MessageBox.Show("Uninstall was canceled because Administrator permission was declined.", "MHS Uninstaller", MessageBoxButtons.OK, MessageBoxIcon.Information);
                        }
                        return workerCode != 0 ? workerCode : 1;
                    }
                    if (!shihabSilent && workerCode == 0)
                    {
                        MessageBox.Show(
                            ShihabSetupTheme.ShihabProductTitle + " has been uninstalled cleanly.",
                            "Uninstall Complete",
                            MessageBoxButtons.OK,
                            MessageBoxIcon.Information);
                    }
                    return workerCode;
                }

                MehediInstallerEngine.ExecuteMehediUninstall(shihabTargetDir, mehediOpts.ShihabSkipRegistryAndShortcuts);
                if (!shihabSilent && !shihabElevatedWorker)
                {
                    MessageBox.Show(
                        ShihabSetupTheme.ShihabProductTitle + " has been uninstalled cleanly.",
                        "Uninstall Complete",
                        MessageBoxButtons.OK,
                        MessageBoxIcon.Information);
                }
                MehediInstallerEngine.ScheduleDeferredSelfUninstallCleanup(shihabTargetDir);
                return 0;
            }

            if (shihabSilent)
            {
                try
                {
                    if (!shihabElevatedWorker &&
                        MehediInstallerEngine.NeedsElevationForInstall(
                            mehediOpts.MehediInstallDirectory,
                            mehediOpts.ShihabSkipRegistryAndShortcuts))
                    {
                        List<string> silentWorkerArgs = new List<string>();
                        silentWorkerArgs.Add("--shihab-elevated-worker");
                        silentWorkerArgs.Add("--shihab-silent");
                        silentWorkerArgs.Add("--shihab-install-dir");
                        silentWorkerArgs.Add(mehediOpts.MehediInstallDirectory ?? "");
                        if (mehediOpts.ShihabSkipRegistryAndShortcuts) silentWorkerArgs.Add("--shihab-no-registry");
                        if (!mehediOpts.ShihabCreateDesktopShortcut) silentWorkerArgs.Add("--mehedi-no-desktop");
                        if (!mehediOpts.MehediCreateStartMenuShortcuts) silentWorkerArgs.Add("--mehedi-no-startmenu");
                        if (!mehediOpts.ShihabLaunchOnStartup) silentWorkerArgs.Add("--mehedi-no-startup");
                        if (!mehediOpts.MehediRegisterNativeHost) silentWorkerArgs.Add("--mehedi-no-nativehost");
                        if (mehediOpts.ShihabInPlaceUpdateMode) silentWorkerArgs.Add("--shihab-update-mode");
                        if (mehediOpts.ShihabWaitForPid > 0)
                        {
                            silentWorkerArgs.Add("--shihab-wait-pid");
                            silentWorkerArgs.Add(mehediOpts.ShihabWaitForPid.ToString(System.Globalization.CultureInfo.InvariantCulture));
                        }

                        int workerExit;
                        bool started = MehediInstallerEngine.RunElevatedSelfWorker(silentWorkerArgs.ToArray(), out workerExit);
                        if (!started || (workerExit != 0 && workerExit != 2))
                        {
                            // If user declined UAC during an in-place auto-update, restore the existing Medium-IL mdm.exe.
                            if (workerExit == 1223 && mehediOpts.ShihabRelaunchAfterInstall && mehediOpts.ShihabInPlaceUpdateMode)
                            {
                                try
                                {
                                    string existingExe = Path.Combine(Path.GetFullPath(mehediOpts.MehediInstallDirectory.Trim()), "mdm.exe");
                                    if (File.Exists(existingExe))
                                    {
                                        MehediInstallerEngine.LaunchProcessAsNonElevatedUser(existingExe, "", Path.GetDirectoryName(existingExe));
                                    }
                                }
                                catch { }
                            }
                            return workerExit != 0 ? workerExit : 1;
                        }
                        if (!MehediInstallerEngine.IsShihabProcessElevated())
                        {
                            MehediInstallerEngine.CleanupStaleUpdateStagingDirs(
                                MehediInstallerEngine.GetAppDataDirectory(),
                                mehediOpts.ShihabCleanupStageDir,
                                ShihabProcessAndPathSafety.CurrentExePath);
                        }
                    }
                    else
                    {
                        MehediInstallerEngine.ExecuteShihabInstallation(mehediOpts, null);
                    }

                    if (mehediOpts.ShihabRelaunchAfterInstall && !shihabElevatedWorker)
                    {
                        try
                        {
                            string shihabInstalledExe = Path.Combine(Path.GetFullPath(mehediOpts.MehediInstallDirectory.Trim()), "mdm.exe");
                            if (File.Exists(shihabInstalledExe))
                            {
                                string relaunchArgs = "";
                                if (!string.IsNullOrWhiteSpace(mehediOpts.ShihabUpdatedFromVersion))
                                {
                                    relaunchArgs = ShihabProcessAndPathSafety.BuildWindowsArgumentString(
                                        "--shihab-updated-from",
                                        mehediOpts.ShihabUpdatedFromVersion);
                                }
                                MehediInstallerEngine.LaunchProcessAsNonElevatedUser(
                                    shihabInstalledExe,
                                    relaunchArgs,
                                    Path.GetDirectoryName(shihabInstalledExe));
                            }
                        }
                        catch { }
                    }
                    if (shihabElevatedWorker && mehediOpts.ShihabMigratedFromLegacyDir)
                    {
                        return 2;
                    }
                    return 0;
                }
                catch (Exception silentEx)
                {
                    try
                    {
                        string crashDir = Path.Combine(
                            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "ShihabMehediIDM"),
                            "crashes");
                        if (!ShihabProcessAndPathSafety.HasAnyReparsePointInPath(crashDir))
                        {
                            Directory.CreateDirectory(crashDir);
                            string errFile = Path.Combine(crashDir, "update_error.log");
                            if (!ShihabProcessAndPathSafety.HasAnyReparsePointInPath(errFile))
                            {
                                File.WriteAllText(
                                    errFile,
                                    DateTime.Now.ToString("o") + "\r\n" + silentEx.ToString() + "\r\n",
                                    Encoding.UTF8);
                            }
                        }
                    }
                    catch { }
                    return 1;
                }
            }

            ShihabSetupWizardForm mehediWizard = new ShihabSetupWizardForm(mehediOpts);
            if (mehediAutoInstall)
            {
                mehediWizard.BeginShihabAutoInstallImmediately();
            }
            Application.Run(mehediWizard);
            return 0;
        }
    }
}
