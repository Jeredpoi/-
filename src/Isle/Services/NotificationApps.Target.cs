using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Microsoft.Win32;

namespace Isle.Services
{
    /// <summary>
    /// Куда ведёт уведомление: exe приложения (даже если Windows не связала его AUMID с ярлыком — Claude и другие
    /// Electron/Squirrel-программы), COM-активатор тостов (тот же путь, что у клика по уведомлению Windows)
    /// и распознавание стандартного значка «просто exe».
    /// </summary>
    public static partial class NotificationApps
    {
        // ===== Стандартный значок «просто exe» =====

        private static string _probeExe;
        private static readonly Dictionary<int, BitmapSource> GenericIcons = new();

        /// <summary>Стандартный значок приложения Windows в таком размере: значок пустого exe без ресурсов.</summary>
        private static BitmapSource GenericIcon(int px)
        {
            if (GenericIcons.TryGetValue(px, out var g)) return g;
            try
            {
                if (_probeExe == null)
                {
                    var dir = Path.Combine(Path.GetTempPath(), "Isle");
                    Directory.CreateDirectory(dir);
                    var path = Path.Combine(dir, "icon-probe.exe");
                    if (!File.Exists(path)) File.WriteAllBytes(path, Array.Empty<byte>());
                    _probeExe = path;
                }
                g = ShellFileIcon(_probeExe, px) as BitmapSource;
            }
            catch { g = null; }
            GenericIcons[px] = g;
            return g;
        }

        /// <summary>Похож ли значок на стандартный «просто exe» (сравнение пикселей с допуском).</summary>
        internal static bool IsGenericIcon(ImageSource img)
        {
            if (img is not BitmapSource b || b.PixelWidth < 16 || b.PixelHeight < 16) return false;
            try
            {
                var g = GenericIcon(b.PixelWidth);
                if (g == null) return false;
                if (g.PixelWidth != b.PixelWidth || g.PixelHeight != b.PixelHeight)
                {
                    g = new TransformedBitmap(g, new ScaleTransform((double)b.PixelWidth / g.PixelWidth, (double)b.PixelHeight / g.PixelHeight));
                    if (g.PixelWidth != b.PixelWidth || g.PixelHeight != b.PixelHeight) return false;
                }
                var a = Pixels(b);
                var c = Pixels(g);
                if (a.Length != c.Length) return false;
                long diff = 0;
                for (int i = 0; i < a.Length; i++) diff += Math.Abs(a[i] - c[i]);
                return diff / (double)a.Length < 12;
            }
            catch { return false; }
        }

        private static byte[] Pixels(BitmapSource b)
        {
            if (b.Format != PixelFormats.Pbgra32) b = new FormatConvertedBitmap(b, PixelFormats.Pbgra32, null, 0);
            var px = new byte[b.PixelWidth * b.PixelHeight * 4];
            b.CopyPixels(px, b.PixelWidth * 4, 0);
            return px;
        }

        private static ImageSource NotGeneric(ImageSource img) => IsGenericIcon(img) ? null : img;

        // ===== exe приложения =====

        private static readonly HashSet<string> StopWords = new(StringComparer.OrdinalIgnoreCase)
        { "com", "squirrel", "exe", "app", "apps", "desktop", "microsoft", "windows", "www", "org", "net", "client", "update", "electron", "inc" };

        /// <summary>Возможные имена процесса: имя приложения без пробелов и куски AUMID («com.squirrel.AnthropicClaude.claude» → claude…).</summary>
        private static List<string> NameTokens(string appName, string appId)
        {
            var list = new List<string>();
            void Add(string t)
            {
                t = t?.Trim();
                if (string.IsNullOrEmpty(t) || t.Length < 3 || StopWords.Contains(t) || t.Any(char.IsWhiteSpace)) return;
                if (!list.Contains(t, StringComparer.OrdinalIgnoreCase)) list.Add(t);
            }
            Add(appName?.Replace(" ", ""));
            if (!string.IsNullOrEmpty(appId))
                foreach (var part in Enumerable.Reverse(appId.Split(new[] { '.', '_', '!', '-', ' ', '\\', '/' }, StringSplitOptions.RemoveEmptyEntries)))
                    Add(part);
            return list;
        }

        /// <summary>
        /// Exe приложения, приславшего уведомление. По порядку: «Пуск» по AUMID; запущенный процесс с подходящим именем
        /// (лучший путь для окна: у Squirrel/Electron настоящий exe лежит в папке версии); ярлык «Пуска» с именем приложения.
        /// Ярлык Squirrel ведёт на Update.exe — его подменяем exe самого приложения рядом. null — не нашли.
        /// </summary>
        internal static string ResolveExe(string appName, string appId)
        {
            var tokens = NameTokens(appName, appId);
            try
            {
                var exe = FixSquirrel(ShellAppExe(appId), tokens);
                if (exe != null) return exe;
                exe = RunningExe(tokens);
                if (exe != null) return exe;
                var lnk = StartMenuLink(appName);
                exe = lnk != null ? FixSquirrel(LinkTarget(lnk), tokens) : null;
                if (exe != null) return exe;
            }
            catch (Exception ex) { Journal.Debug("notify", "поиск exe: " + ex.GetType().Name); }
            return null;
        }

        private static string FixSquirrel(string exe, List<string> tokens)
        {
            if (string.IsNullOrEmpty(exe) || !exe.EndsWith(".exe", StringComparison.OrdinalIgnoreCase) || !File.Exists(exe)) return null;
            if (!Path.GetFileName(exe).Equals("Update.exe", StringComparison.OrdinalIgnoreCase)) return exe;
            var dir = Path.GetDirectoryName(exe);
            foreach (var t in tokens)
            {
                var cand = Path.Combine(dir, t + ".exe");
                if (File.Exists(cand)) return cand;
            }
            var others = Directory.GetFiles(dir, "*.exe").Where(f => !Path.GetFileName(f).Equals("Update.exe", StringComparison.OrdinalIgnoreCase)).ToList();
            return others.Count == 1 ? others[0] : null;
        }

        [DllImport("kernel32.dll")] private static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
        [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr h);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] private static extern bool QueryFullProcessImageName(IntPtr h, uint flags, StringBuilder sb, ref int size);

        private static string ProcessPath(int pid)
        {
            var h = OpenProcess(0x1000, false, pid); // PROCESS_QUERY_LIMITED_INFORMATION — работает и для процессов пакетов
            if (h == IntPtr.Zero) return null;
            try
            {
                var sb = new StringBuilder(520);
                int n = sb.Capacity;
                return QueryFullProcessImageName(h, 0, sb, ref n) ? sb.ToString(0, n) : null;
            }
            finally { CloseHandle(h); }
        }

        /// <summary>Exe запущенного процесса с таким именем; процесс с главным окном — в приоритете.</summary>
        private static string RunningExe(List<string> tokens)
        {
            int me = Environment.ProcessId;
            foreach (var t in tokens)
            {
                Process[] procs;
                try { procs = Process.GetProcessesByName(t); } catch { continue; }
                string any = null, windowed = null;
                foreach (var p in procs)
                {
                    try
                    {
                        if (p.Id == me) continue;
                        var path = ProcessPath(p.Id);
                        if (path == null) continue;
                        any ??= path;
                        if (windowed == null && p.MainWindowHandle != IntPtr.Zero) windowed = path;
                    }
                    catch { }
                    finally { p.Dispose(); }
                }
                var found = windowed ?? any;
                if (found != null) return found;
            }
            return null;
        }

        /// <summary>Ярлык «Пуска» с точно таким же названием, как у приложения. null — нет.</summary>
        internal static string StartMenuLink(string app)
        {
            if (string.IsNullOrWhiteSpace(app) || app.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0) return null;
            var opt = new EnumerationOptions { RecurseSubdirectories = true, IgnoreInaccessible = true, MaxRecursionDepth = 4 };
            foreach (var dir in new[] { Environment.SpecialFolder.Programs, Environment.SpecialFolder.CommonPrograms })
            {
                try
                {
                    var lnk = Directory.EnumerateFiles(Environment.GetFolderPath(dir), app + ".lnk", opt).FirstOrDefault();
                    if (lnk != null) return lnk;
                }
                catch { }
            }
            return null;
        }

        /// <summary>Куда ведёт ярлык (System.Link.TargetParsingPath).</summary>
        private static string LinkTarget(string lnk)
        {
            object o = null;
            try
            {
                var g = IID_ShellItem2;
                if (SHCreateItemFromParsingName(lnk, IntPtr.Zero, ref g, out o) != 0 || o is not IShellItem2 item) return null;
                var key = new PROPERTYKEY { fmtid = new Guid("B9B4B3FC-2B51-4A42-B5D8-324146AFCF25"), pid = 2 };
                return item.GetString(ref key, out var path) == 0 ? path : null;
            }
            catch { return null; }
            finally { if (o != null && Marshal.IsComObject(o)) Marshal.ReleaseComObject(o); }
        }

        // ===== COM-активатор тостов =====

        // CLSID активатора тостов Telegram Desktop — на случай, если он не записан ни в реестре, ни в ярлыке
        private static readonly Guid TelegramActivatorClsid = new("F11932D3-6110-4BBC-9B02-B2EC07A1BD19");
        private static readonly ConcurrentDictionary<string, Guid?> Activators = new(StringComparer.OrdinalIgnoreCase);

        /// <summary>
        /// CLSID, которым Windows «нажимает» тост приложения: HKCU\Software\Classes\AppUserModelId\&lt;AUMID&gt;\CustomActivator
        /// или свойство ярлыка System.AppUserModel.ToastActivatorCLSID. null — у приложения его нет.
        /// </summary>
        internal static Guid? ActivatorClsid(string aumid)
        {
            if (string.IsNullOrEmpty(aumid)) return null;
            return Activators.GetOrAdd(aumid, id =>
            {
                try
                {
                    using var k = Registry.CurrentUser.OpenSubKey(@"Software\Classes\AppUserModelId\" + id);
                    if (k?.GetValue("CustomActivator") is string s && Guid.TryParse(s, out var g) && g != Guid.Empty) return g;
                }
                catch { }
                object o = null;
                try
                {
                    o = ShellApp(id, IID_ShellItem2);
                    if (o is IShellItem2 item)
                    {
                        var key = new PROPERTYKEY { fmtid = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), pid = 26 };
                        if (item.GetCLSID(ref key, out var g) == 0 && g != Guid.Empty) return g;
                    }
                }
                catch { }
                finally { if (o != null && Marshal.IsComObject(o)) Marshal.ReleaseComObject(o); }
                if (TelegramChat.IsTelegramDesktop(id)) return TelegramActivatorClsid;
                return null;
            });
        }

        /// <summary>Есть ли у приложения активатор тостов — тогда стоит искать launch его уведомлений.</summary>
        public static bool HasToastActivator(string aumid) => ActivatorClsid(aumid) != null;

        [ComImport, Guid("53E31837-6600-4A81-9395-75CFFE746F94"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface INotificationActivationCallback
        {
            [PreserveSig]
            int Activate([MarshalAs(UnmanagedType.LPWStr)] string appUserModelId, [MarshalAs(UnmanagedType.LPWStr)] string invokedArgs,
                         IntPtr data, uint count);
        }

        [DllImport("ole32.dll")]
        private static extern int CoCreateInstance(ref Guid clsid, IntPtr outer, uint ctx, ref Guid iid, [MarshalAs(UnmanagedType.IUnknown)] out object ppv);

        /// <summary>
        /// «Нажать» тост приложения его же аргументом запуска — как это делает Windows. Работает в фоновом (MTA) потоке.
        /// false — активатора нет или он отказал: нужен запасной путь.
        /// </summary>
        internal static bool ToastActivate(string aumid, string launch)
        {
            var clsid = ActivatorClsid(aumid);
            if (clsid == null) return false;
            // Telegram: launch с pid=… понимает только тот же процесс — если он уже закрыт, активатор открыл бы лишь окно
            if (TelegramChat.IsTelegramDesktop(aumid) && !TelegramChat.SameProcessAlive(launch)) return false;
            object com = null;
            try
            {
                var c = clsid.Value;
                var iid = typeof(INotificationActivationCallback).GUID;
                int hr = CoCreateInstance(ref c, IntPtr.Zero, 0x4 /* CLSCTX_LOCAL_SERVER */, ref iid, out com);
                if (hr < 0 || com is not INotificationActivationCallback cb) { Journal.Debug("notify", "активатор: не создан hr=0x" + hr.ToString("X8")); return false; }
                hr = cb.Activate(aumid, launch, IntPtr.Zero, 0);
                Journal.Debug("notify", "активатор: hr=0x" + hr.ToString("X8"));
                return hr >= 0;
            }
            catch (Exception ex) { Journal.Debug("notify", "активатор: " + ex.GetType().Name); return false; }
            finally { if (com != null && Marshal.IsComObject(com)) Marshal.ReleaseComObject(com); }
        }

        // ===== Ссылка внутри launch =====

        private static readonly System.Text.RegularExpressions.Regex LaunchUri =
            new(@"(?<![a-z0-9+.-])([a-z][a-z0-9+.-]{1,30}):(//)?[^\s""'|<>&]+", System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.Compiled);

        /// <summary>
        /// Своя замена активатору: в launch тоста часто лежит адрес — сайт у уведомлений браузера, deep link самого приложения.
        /// Берём http(s) и протоколы, которые открывает то же приложение (обработчик протокола — его exe). Прочее (file:, ms-… и т. п.) не трогаем.
        /// </summary>
        internal static string UriFromLaunch(string launch, string appName, string appId)
        {
            if (string.IsNullOrWhiteSpace(launch)) return null;
            string exeName = null;
            foreach (var text in new[] { launch, SafeUnescape(launch) })
            {
                foreach (System.Text.RegularExpressions.Match m in LaunchUri.Matches(text))
                {
                    var scheme = m.Groups[1].Value.ToLowerInvariant();
                    if (!Uri.TryCreate(m.Value, UriKind.Absolute, out var u)) continue;
                    if (scheme is "http" or "https")
                    {
                        if (m.Groups[2].Success && !string.IsNullOrEmpty(u.Host)) return u.AbsoluteUri;
                        continue;
                    }
                    exeName ??= Path.GetFileName(ResolveExe(appName, appId) ?? "") ?? "";
                    if (exeName.Length > 0 && ProtocolOwnedBy(scheme, exeName)) return m.Value;
                }
            }
            return null;
        }

        private static string SafeUnescape(string s) { try { return Uri.UnescapeDataString(s); } catch { return s; } }

        /// <summary>Протокол открывает именно этот exe: HKCR\&lt;схема&gt;\shell\open\command.</summary>
        private static bool ProtocolOwnedBy(string scheme, string exeName)
        {
            try
            {
                using var k = Registry.ClassesRoot.OpenSubKey(scheme);
                if (k?.GetValue("URL Protocol") == null) return false;
                using var cmd = k.OpenSubKey(@"shell\open\command");
                return cmd?.GetValue("") is string c && c.Contains(exeName, StringComparison.OrdinalIgnoreCase);
            }
            catch { return false; }
        }
    }
}
