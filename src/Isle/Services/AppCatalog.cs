using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Isle.Helpers;
using Isle.Native;

namespace Isle.Services
{
    /// <summary>
    /// Каталог программ для Alt+Пробел: ярлыки меню «Пуск» плюс папка оболочки AppsFolder, где лежат и приложения из Store
    /// (Калькулятор, Ножницы, Камера) — ярлыков .lnk у них нет. Скан и значки — в фоновых STA-потоках.
    /// Названия программ и запросы в журнал не пишутся.
    /// </summary>
    internal static class AppCatalog
    {
        /// <summary>Names[0] — нормализованное имя, дальше — псевдонимы («калькулятор» — «calc»).</summary>
        public sealed record Entry(string Name, string Path, string[] Names);

        public const string AppsPrefix = @"shell:AppsFolder\";

        private static readonly object Sync = new();
        private static volatile IReadOnlyList<Entry> _apps;   // список подменяется целиком, сам никогда не меняется
        private static bool _scanning;
        private static DateTime _at;

        public static IReadOnlyList<Entry> Apps => _apps;

        /// <summary>Список появился или изменился. Приходит из фонового потока.</summary>
        public static event Action Changed;

        /// <summary>Собрать список, если его ещё нет или он старше 10 минут. Сразу возвращает управление.</summary>
        public static void Ensure()
        {
            lock (Sync)
            {
                if (_scanning || (_apps != null && DateTime.UtcNow - _at < TimeSpan.FromMinutes(10))) return;
                _scanning = true;
            }
            try
            {
                var t = new Thread(ScanThread) { IsBackground = true, Priority = ThreadPriority.BelowNormal, Name = "Isle app catalog" };
                t.SetApartmentState(ApartmentState.STA);
                t.Start();
            }
            catch (Exception ex) { lock (Sync) _scanning = false; Journal.Warn("cmdbar", "каталог: " + ex.GetType().Name); }
        }

        private static void ScanThread()
        {
            bool changed = false;
            try
            {
                var list = Scan();
                var old = _apps;
                changed = old == null || !old.Select(a => (a.Name, a.Path)).SequenceEqual(list.Select(a => (a.Name, a.Path)));
                lock (Sync) { if (changed) _apps = list; _at = DateTime.UtcNow; }
                foreach (var kv in IconCache) if (kv.Value == null) IconCache.TryRemove(kv.Key, out _); // неудачные значки попробуем ещё раз
            }
            catch (Exception ex) { Journal.Warn("cmdbar", "каталог: " + ex.GetType().Name); }
            finally { lock (Sync) _scanning = false; }
            if (changed) try { Changed?.Invoke(); } catch (Exception ex) { Journal.Warn("cmdbar", "каталог: " + ex.GetType().Name); }
        }

        /// <summary>Полный скан. Вызывать в STA-потоке.</summary>
        internal static List<Entry> Scan()
        {
            var links = new List<(string Name, string Path)>();
            var opts = new EnumerationOptions { RecurseSubdirectories = true, IgnoreInaccessible = true, AttributesToSkip = 0 };
            foreach (var root in new[] { Environment.SpecialFolder.CommonPrograms, Environment.SpecialFolder.Programs })
            {
                var dir = Environment.GetFolderPath(root);
                if (string.IsNullOrEmpty(dir) || !Directory.Exists(dir)) continue;
                try
                {
                    foreach (var f in Directory.EnumerateFiles(dir, "*.lnk", opts))
                        // имя — как в «Пуске»: у системных ярлыков файл «Task Manager.lnk», а показывается «Диспетчер задач»
                        links.Add((DisplayName(f) ?? Path.GetFileNameWithoutExtension(f), f));
                }
                catch (Exception ex) { Journal.Warn("cmdbar", "скан «Пуск»: " + ex.GetType().Name); }
            }
            var store = new List<(string Name, string Id)>();
            try { store = AppsFolder(); }
            catch (Exception ex) { Journal.Warn("cmdbar", "список приложений: " + ex.GetType().Name); }
            return Merge(links, store, Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "explorer.exe"));
        }

        // ---------- сборка списка (чистая логика) ----------

        private static readonly Regex NotApp = new(
            @"\buninstall\b|^uninstaller|удалить|удаление|деинсталл|\bhelp\b|справка|\bmanuals?\b|\bdocumentation\b|документация|руководство|\bread ?me\b|\brelease notes\b|\bfaqs?\b|\bwebsite\b|веб-сайт",
            RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
        private static readonly Regex Remover = new(@"\\unins(t|tall|\d+)?\.exe$", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
        private static readonly string[] DocExt = { ".url", ".htm", ".html", ".txt", ".chm", ".pdf", ".rtf", ".md" };

        /// <summary>Удаление программ, справка и ссылки на сайты — не программы. id — путь ярлыка или AppUserModelID.</summary>
        internal static bool IsApp(string name, string id)
        {
            if (string.IsNullOrWhiteSpace(name) || string.IsNullOrWhiteSpace(id) || id.Contains('"')) return false;
            if (new[] { "http:", "https:", "mailto:" }.Any(p => id.StartsWith(p, StringComparison.OrdinalIgnoreCase))) return false;
            if (DocExt.Any(e => id.EndsWith(e, StringComparison.OrdinalIgnoreCase)) || Remover.IsMatch(id)) return false;
            return id.Contains('!') && !id.Contains('\\') || !NotApp.IsMatch(name);   // «!» — приложение из Store: «Get Help» там настоящая программа
        }

        /// <summary>Ярлыки и AppsFolder без повторов по имени; ярлык важнее (в нём рабочая папка и параметры запуска).</summary>
        internal static List<Entry> Merge(IEnumerable<(string Name, string Path)> links, IEnumerable<(string Name, string Id)> store, string explorer)
        {
            var good = new Dictionary<string, (string Name, string Path, string Id)>();
            var bad = new HashSet<string>();
            foreach (var (name, id) in store)
            {
                var key = AppSearch.Norm(name);
                if (!IsApp(name, id)) bad.Add(key);
                else if (!good.ContainsKey(key)) good[key] = (name.Trim(), id.Contains("://") ? id : AppsPrefix + id, id);
            }
            bad.ExceptWith(good.Keys);   // запись ведёт на страницу или справку — значит, и ярлык с этим именем не программа
            var taken = new HashSet<string>();
            foreach (var (name, path) in links)
            {
                var key = AppSearch.Norm(name);
                if (bad.Contains(key) || !IsApp(name, path) || !taken.Add(key)) continue;
                good[key] = (name.Trim(), path, good.TryGetValue(key, out var g) ? g.Id : null);
            }
            var list = new List<Entry>(good.Count + 1);
            foreach (var (name, path, id) in good.Values)
            {
                // «Настройки» Windows путались бы с «Настройками» самого Isle
                bool settings = id != null && id.Contains("immersivecontrolpanel", StringComparison.OrdinalIgnoreCase);
                var shown = settings ? "Параметры Windows" : name;
                list.Add(new Entry(shown, path, AppSearch.NamesFor(shown, path, id)));
            }
            // Проводника в «Пуске» может не быть вовсе, а искать его будут
            if (explorer != null && !list.Any(e => e.Names.Contains("проводник"))) list.Add(new Entry("Проводник", explorer, AppSearch.NamesFor("Проводник", explorer, null)));
            return list.OrderBy(a => a.Name, StringComparer.CurrentCultureIgnoreCase).ThenBy(a => a.Path, StringComparer.Ordinal).ToList();
        }

        // ---------- запуск ----------

        public static void Launch(string path)
        {
            try
            {
                if (path.StartsWith(AppsPrefix, StringComparison.Ordinal)) Process.Start(new ProcessStartInfo("explorer.exe", "\"" + path + "\"") { UseShellExecute = true });
                else Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
            }
            catch (Exception ex) { Journal.Error("cmdbar", "запуск приложения: " + ex.GetType().Name); }
        }

        // ---------- значки ----------

        private static readonly ConcurrentDictionary<string, ImageSource> IconCache = new(StringComparer.OrdinalIgnoreCase);
        private static BlockingCollection<(string Path, Func<bool> Wanted, Action<ImageSource> Done)> _iconQueue;

        /// <summary>Значок из кэша; true и null — уже пробовали, значка нет.</summary>
        public static int IconCount => IconCache.Count;   // для сводки [stats]
        public static bool TryIcon(string path, out ImageSource icon) => IconCache.TryGetValue(path, out icon);

        /// <summary>
        /// Достать значок в фоне (done зовётся из фонового потока, null — не вышло). Строка, которая к тому времени
        /// исчезла (wanted = false), пропускается: при быстром вводе очередь не копится.
        /// </summary>
        public static void LoadIcon(string path, Func<bool> wanted, Action<ImageSource> done)
        {
            lock (IconCache)
                if (_iconQueue == null)
                {
                    _iconQueue = new();
                    var t = new Thread(IconThread) { IsBackground = true, Name = "Isle app icons" };
                    t.SetApartmentState(ApartmentState.STA);
                    t.Start();
                }
            _iconQueue.Add((path, wanted, done));
        }

        private static void IconThread()
        {
            foreach (var (path, wanted, done) in _iconQueue.GetConsumingEnumerable())
            {
                try
                {
                    if (!wanted()) continue;
                    if (!IconCache.TryGetValue(path, out var icon))
                    {
                        icon = ReadIcon(path);
                        if (IconCache.Count >= 300) IconCache.Clear();
                        IconCache[path] = icon;
                    }
                    done(icon);
                }
                catch (Exception ex) { Journal.Debug("cmdbar", "значок: " + ex.GetType().Name); }
            }
        }

        internal static ImageSource ReadIcon(string path)
        {
            bool shell = path.StartsWith(AppsPrefix, StringComparison.Ordinal), link = path.Contains("://");
            if (!shell && !link && Win32.ShellIcon(path) is { } icon) return icon;
            try { return ShellImage(link ? AppsPrefix + path : path, 48); }
            catch { return null; }
        }

        // ---------- оболочка Windows ----------

        [ComImport, Guid("43826d1e-e718-42ee-bc55-a1e261c37bfe"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IShellItem
        {
            [PreserveSig] int BindToHandler(IntPtr pbc, in Guid bhid, in Guid riid, [MarshalAs(UnmanagedType.Interface)] out IEnumShellItems ppv);
            [PreserveSig] int GetParent(out IntPtr parent);
            [PreserveSig] int GetDisplayName(uint sigdn, out IntPtr name);
        }

        [ComImport, Guid("70629033-e363-4a28-a567-0db78006e6d7"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IEnumShellItems
        {
            [PreserveSig] int Next(uint count, [MarshalAs(UnmanagedType.Interface)] out IShellItem item, out uint fetched);
        }

        [ComImport, Guid("bcc18b79-ba16-442f-80c4-8a59c30c463b"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IShellItemImageFactory
        {
            [PreserveSig] int GetImage(SIZE size, uint flags, out IntPtr bitmap);
        }

        [StructLayout(LayoutKind.Sequential)] private struct SIZE { public int Cx, Cy; }

        [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
        private static extern int SHCreateItemFromParsingName(string path, IntPtr pbc, in Guid riid, [MarshalAs(UnmanagedType.Interface)] out IShellItem item);

        private static readonly Guid BhidEnumItems = new("94f60519-2850-4924-aa5a-d15e84868039");
        private const uint NameNormal = 0, NameParsing = 0x80018001; // как на экране; внутреннее имя (для AppsFolder — AppUserModelID)

        private static string NameOf(IShellItem item, uint kind)
        {
            if (item.GetDisplayName(kind, out var p) != 0 || p == IntPtr.Zero) return null;
            try { return Marshal.PtrToStringUni(p); } finally { Marshal.FreeCoTaskMem(p); }
        }

        private static string DisplayName(string file)
        {
            if (SHCreateItemFromParsingName(file, IntPtr.Zero, typeof(IShellItem).GUID, out var item) != 0 || item == null) return null;
            try
            {
                var n = NameOf(item, NameNormal);
                if (string.IsNullOrWhiteSpace(n)) return null;
                return n.EndsWith(".lnk", StringComparison.OrdinalIgnoreCase) ? n[..^4] : n;
            }
            finally { Marshal.FinalReleaseComObject(item); }
        }

        private static List<(string Name, string Id)> AppsFolder()
        {
            var res = new List<(string, string)>();
            Marshal.ThrowExceptionForHR(SHCreateItemFromParsingName("shell:AppsFolder", IntPtr.Zero, typeof(IShellItem).GUID, out var folder));
            IEnumShellItems items = null;
            try
            {
                Marshal.ThrowExceptionForHR(folder.BindToHandler(IntPtr.Zero, BhidEnumItems, typeof(IEnumShellItems).GUID, out items));
                while (items.Next(1, out var item, out uint got) == 0 && got == 1 && item != null)
                    try
                    {
                        string name = NameOf(item, NameNormal), id = NameOf(item, NameParsing);
                        if (name != null && id != null) res.Add((name, id));
                    }
                    finally { Marshal.FinalReleaseComObject(item); }
            }
            finally
            {
                if (items != null) Marshal.FinalReleaseComObject(items);
                Marshal.FinalReleaseComObject(folder);
            }
            return res;
        }

        private static ImageSource ShellImage(string path, int size)
        {
            if (SHCreateItemFromParsingName(path, IntPtr.Zero, typeof(IShellItem).GUID, out var item) != 0 || item == null) return null;
            try
            {
                // 4 = SIIGBF_ICONONLY: именно значок, не миниатюра содержимого
                if (((IShellItemImageFactory)item).GetImage(new SIZE { Cx = size, Cy = size }, 4, out var bmp) != 0 || bmp == IntPtr.Zero) return null;
                try
                {
                    var src = Imaging.CreateBitmapSourceFromHBitmap(bmp, IntPtr.Zero, Int32Rect.Empty, BitmapSizeOptions.FromEmptyOptions());
                    src.Freeze();
                    return src;
                }
                finally { Win32.DeleteObject(bmp); }
            }
            finally { Marshal.FinalReleaseComObject(item); }
        }
    }

    /// <summary>Счётчик запусков пункта командной строки: сколько раз и когда (UTC-тики) последний раз.</summary>
    public sealed class LaunchStat { public int N { get; set; } public long Last { get; set; } }

    /// <summary>Простой калькулятор для командной строки: + − * / ^ % (процент), скобки, запятая или точка. Свой разбор, без eval.</summary>
    internal static class QuickCalc
    {
        public static bool TryEval(string expr, out string result)
        {
            result = null;
            if (string.IsNullOrWhiteSpace(expr) || expr.Length > 120) return false;
            var s = expr.Replace('×', '*').Replace('÷', '/').Replace('−', '-').Replace(',', '.').Replace(" ", "");
            if (s.Length < 3 || !s.Any(char.IsDigit) || !s.Any(c => "+-*/^%".Contains(c))) return false;
            var p = new Parser(s);
            if (!p.Run(out double d) || double.IsNaN(d) || double.IsInfinity(d)) return false;
            result = Math.Round(d, 10).ToString("0.##########", System.Globalization.CultureInfo.CurrentCulture);
            return true;
        }

        private sealed class Parser
        {
            private readonly string _s; private int _i, _depth;
            public Parser(string s) { _s = s; }
            public bool Run(out double v)
            {
                v = 0;
                try { v = Sum(); return _i == _s.Length; }
                catch (FormatException) { return false; }
            }
            private char Cur => _i < _s.Length ? _s[_i] : '\0';
            private double Sum()
            {
                double v = Product();
                while (Cur == '+' || Cur == '-') { char o = _s[_i++]; double r = Product(); v = o == '+' ? v + r : v - r; }
                return v;
            }
            private double Product()
            {
                double v = Power();
                while (Cur == '*' || Cur == '/')
                {
                    char o = _s[_i++]; double r = Power();
                    if (o == '/' && r == 0) throw new FormatException();
                    v = o == '*' ? v * r : v / r;
                }
                return v;
            }
            private double Power()
            {
                double b = Unary();
                if (Cur == '^') { _i++; return Math.Pow(b, Power()); }
                return b;
            }
            private double Unary()
            {
                if (Cur == '-') { _i++; return -Unary(); }
                if (Cur == '+') { _i++; return Unary(); }
                double v = Atom();
                while (Cur == '%') { _i++; v /= 100; }
                return v;
            }
            private double Atom()
            {
                if (++_depth > 40) throw new FormatException();
                try
                {
                    if (Cur == '(')
                    {
                        _i++; double v = Sum();
                        if (Cur != ')') throw new FormatException();
                        _i++; return v;
                    }
                    int from = _i;
                    while (char.IsDigit(Cur) || Cur == '.') _i++;
                    if (from == _i || !double.TryParse(_s.AsSpan(from, _i - from), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var n)) throw new FormatException();
                    return n;
                }
                finally { _depth--; }
            }
        }
    }

    /// <summary>Оценка совпадений для Alt+Пробел: имя, псевдонимы системных программ, забытая раскладка, ё = е.</summary>
    internal static class AppSearch
    {
        // Ids — кусок AppUserModelID или конец пути; Names — под какими именами искать (по точному имени программа тоже узнаётся)
        private static readonly (string[] Ids, string[] Names)[] Known =
        {
            (new[] { "WindowsCalculator", @"\calc.exe" }, new[] { "калькулятор", "calculator", "calc" }),
            (new[] { "WindowsNotepad", @"\notepad.exe" }, new[] { "блокнот", "notepad" }),
            (new[] { @"\explorer.exe", "Microsoft.Windows.Explorer" }, new[] { "проводник", "explorer", "file explorer" }),
            (new[] { "immersivecontrolpanel" }, new[] { "параметры windows", "настройки windows", "settings", "windows settings" }),
            (new[] { @"\taskmgr.exe" }, new[] { "диспетчер задач", "task manager", "taskmgr" }),
            (new[] { "Microsoft.ScreenSketch", @"\SnippingTool.exe" }, new[] { "ножницы", "snipping tool", "snip & sketch" }),
            (new[] { "Microsoft.WindowsCamera" }, new[] { "камера", "camera" }),
            (new[] { "Microsoft.WindowsAlarms" }, new[] { "часы", "clock", "будильник", "alarms & clock" }),
            (new[] { "Microsoft.Windows.Photos" }, new[] { "фото", "фотографии", "photos" }),
            (new[] { "Microsoft.WindowsTerminal" }, new[] { "терминал", "terminal", "windows terminal" }),
            (new[] { @"\cmd.exe" }, new[] { "командная строка", "cmd", "command prompt" }),
            (new[] { "Microsoft.Paint", @"\mspaint.exe" }, new[] { "paint", "паинт", "пейнт", "mspaint" }),
            (new[] { "Microsoft.WindowsStore" }, new[] { "microsoft store", "магазин", "store" }),
            (new[] { "Microsoft.Windows.ControlPanel" }, new[] { "панель управления", "control panel" }),
            (new[] { @"\regedit.exe" }, new[] { "редактор реестра", "regedit", "registry editor" }),
        };

        /// <summary>Добавка к оценке за частоту и недавность запусков: до 15 баллов, чтобы не перебить разницу между классами совпадений.</summary>
        public static int Boost(int count, long lastTicks, DateTime nowUtc)
        {
            if (count <= 0) return 0;
            double b = Math.Min(8, Math.Log2(count + 1) * 2.5);
            var age = nowUtc - new DateTime(Math.Clamp(lastTicks, DateTime.MinValue.Ticks, DateTime.MaxValue.Ticks), DateTimeKind.Utc);
            b += age.TotalHours < 24 ? 7 : age.TotalDays < 7 ? 4 : age.TotalDays < 30 ? 2 : 0;
            return (int)Math.Min(15, b);
        }

        /// <summary>Порядок для пустого запроса: чем выше, тем раньше (частота и недавность вместе).</summary>
        public static int Frecency(int count, long lastTicks, DateTime nowUtc) => count <= 0 ? 0 : Boost(count, lastTicks, nowUtc) * 100 + Math.Min(count, 99);

        /// <summary>
        /// Какие символы названия совпали с запросом (для подсветки): подстрока, начала слов или первые буквы слов.
        /// Пары (начало, длина) в исходной строке; пусто — подсвечивать нечего.
        /// </summary>
        public static List<(int Start, int Len)> MatchRanges(string title, string q, string other)
        {
            var res = new List<(int, int)>();
            var hay = Norm(title);
            if (hay.Length != (title ?? "").Length || string.IsNullOrEmpty(q)) return res;
            foreach (var cand in new[] { q, other })
            {
                if (string.IsNullOrEmpty(cand)) continue;
                int i = hay.IndexOf(cand, StringComparison.Ordinal);
                if (i >= 0) { res.Add((i, cand.Length)); return res; }
            }
            var words = new List<(int Start, int Len)>();
            int from = -1;
            for (int i = 0; i <= hay.Length; i++)
            {
                bool w = i < hay.Length && char.IsLetterOrDigit(hay[i]);
                if (w && from < 0) from = i;
                else if (!w && from >= 0) { words.Add((from, i - from)); from = -1; }
            }
            var parts = q.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length > 1)
            {
                foreach (var p in parts)
                {
                    var w = words.FirstOrDefault(x => x.Len > 0 && string.CompareOrdinal(hay, x.Start, p, 0, p.Length) == 0);
                    if (w.Len == 0) { res.Clear(); return res; }
                    res.Add((w.Start, p.Length));
                }
                return res;
            }
            if (words.Count > 1 && q.Length <= words.Count && q.Select((c, k) => hay[words[k].Start] == c).All(x => x))
                for (int k = 0; k < q.Length; k++) res.Add((words[k].Start, 1));
            return res;
        }

        public static string Norm(string s) => (s ?? "").Trim().ToLowerInvariant().Replace('ё', 'е');

        /// <summary>Запрос, набранный в другой раскладке («rfkmr» → «кальк»); null, если переключать нечего.</summary>
        public static string OtherLayout(string q)
        {
            q = (q ?? "").Trim().ToLowerInvariant();
            if (q.Length < 3 || !q.Any(char.IsLetter)) return null;
            var r = Norm(TextTools.SwitchLayout(q));
            return r == Norm(q) ? null : r;
        }

        public static string[] NamesFor(string name, string path, string id)
        {
            string n = Norm(name);
            // Path.* зовём только для настоящих файлов: AppUserModelID — не путь
            string file = path != null && path.EndsWith(".lnk", StringComparison.OrdinalIgnoreCase) ? Norm(Path.GetFileNameWithoutExtension(path)) : null;
            foreach (var (ids, names) in Known)
                if (names.Contains(n) || (file != null && names.Contains(file))
                    || ids.Any(k => (id != null && id.Contains(k, StringComparison.OrdinalIgnoreCase)) || (path != null && path.EndsWith(k, StringComparison.OrdinalIgnoreCase))))
                    return new[] { n }.Concat(names.Where(x => x != n)).ToArray();
            return new[] { n };
        }

        /// <summary>
        /// q и other — уже нормализованные запросы (как набран и в другой раскладке). 0 — не подходит.
        /// Псевдоним чуть слабее имени, чужая раскладка — чуть слабее набранного; для обоих годится только начало слова.
        /// </summary>
        public static int Score(string[] names, string q, string other)
        {
            int best = One(names[0], q);
            for (int i = 1; i < names.Length; i++) best = Math.Max(best, Strong(names[i], q) - 5);
            if (other != null)
                for (int i = 0; i < names.Length; i++) best = Math.Max(best, Strong(names[i], other) - (i == 0 ? 10 : 15));
            return best;
        }

        private static int Strong(string hay, string q) { int s = Whole(hay, q); return s >= 80 ? s : 0; }

        /// <summary>Целиком, начало строки, начало слова, просто подстрока.</summary>
        private static int Whole(string hay, string q)
        {
            int i = hay.IndexOf(q, StringComparison.Ordinal);
            if (i < 0) return 0;
            if (i == 0) return hay.Length == q.Length ? 120 : 100;
            for (; i > 0; i = hay.IndexOf(q, i + 1, StringComparison.Ordinal))
                if (!char.IsLetterOrDigit(hay[i - 1])) return 80;
            return 60;
        }

        internal static int One(string hay, string q)
        {
            if (q.Length == 0) return 1;
            int s = Whole(hay, q);
            if (s > 0 || q.Length < 2) return s;
            var words = Words(hay);
            var parts = Words(q);
            if (parts.Length == 0 || !q.Any(char.IsLetter)) return 0;   // «2+2*3» — не «PyCharm 2025.3.3»
            if (parts.Length > 1) return parts.All(p => words.Any(w => w.StartsWith(p, StringComparison.Ordinal))) ? 70 : 0; // «code studio»
            if (words.Length > 1 && q.Length <= words.Length && q.Select((c, i) => words[i][0] == c).All(x => x)) return 50; // «vsc» — первые буквы слов
            return q.Length >= 4 && words.Any(w => Near(w, q)) ? 25 : 0;
        }

        /// <summary>Пропущена буква-другая внутри одного слова («клькулятор»); разбросанные по имени буквы не считаются.</summary>
        private static bool Near(string word, string q)
        {
            if (word[0] != q[0]) return false;
            int p = 0, i = 0;
            for (; i < word.Length && p < q.Length; i++) if (word[i] == q[p]) p++;
            return p == q.Length && i <= q.Length + 2;
        }

        private static string[] Words(string s)
        {
            var res = new List<string>();
            int from = -1;
            for (int i = 0; i <= s.Length; i++)
            {
                bool w = i < s.Length && char.IsLetterOrDigit(s[i]);
                if (w && from < 0) from = i;
                else if (!w && from >= 0) { res.Add(s[from..i]); from = -1; }
            }
            return res.ToArray();
        }
    }
}
