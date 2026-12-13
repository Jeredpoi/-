using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
using Isle.Native;
using Microsoft.Win32;

namespace Isle.Services
{
    /// <summary>Игра, добавленная вручную: файл .exe или имя процесса (тогда Path, если известен, нужен ещё и для значка).</summary>
    public class ManualGame
    {
        public string Name { get; set; } = "";
        public string Path { get; set; } = "";
        public string ProcessName { get; set; } = "";
    }

    /// <summary>Что нашёл сканер. Folder — всегда с «\» на конце; Hidden — не игра (Proton, SDK…), в список не попадает.</summary>
    internal sealed class FoundGame
    {
        public string Key, Name, Source, Folder, Exe;
        public bool Hidden;
    }

    /// <summary>Строка списка игр. После создания не меняется.</summary>
    internal sealed class GameEntry
    {
        public string Key { get; init; }
        public string Name { get; init; }
        public string Source { get; init; }
        public string Folder { get; init; }
        public string Exe { get; init; }
        /// <summary>Имя процесса без .exe — для добавленных «по процессу».</summary>
        public string ProcessName { get; init; }
        public bool Manual { get; init; }
        public bool Enabled { get; init; }

        /// <summary>Этой ли игре принадлежит процесс. Пути может не быть (античит, права) — тогда сверяем имя файла.</summary>
        internal bool Matches(string path, string process)
        {
            if (!string.IsNullOrEmpty(ProcessName) && string.Equals(ProcessName, process, StringComparison.OrdinalIgnoreCase)) return true;
            if (string.IsNullOrEmpty(path))
                return !string.IsNullOrEmpty(Exe) && !string.IsNullOrEmpty(process) &&
                       string.Equals(GameLibrary.ProcessNameOf(Exe), process, StringComparison.OrdinalIgnoreCase);
            return !string.IsNullOrEmpty(Folder) && path.StartsWith(Folder, StringComparison.OrdinalIgnoreCase)
                || !string.IsNullOrEmpty(Exe) && string.Equals(path, Exe, StringComparison.OrdinalIgnoreCase);
        }
    }

    internal enum GameVerdict { Unknown, Disabled, Manual, Found }

    /// <summary>Неизменяемый снимок списка: GameDetector читает его из UI-потока без замков, подменяется целиком.</summary>
    internal sealed class GameSnapshot
    {
        public static readonly GameSnapshot Empty = new(Array.Empty<GameEntry>());
        public IReadOnlyList<GameEntry> Games { get; }
        private GameSnapshot(GameEntry[] games) => Games = games;

        internal static GameSnapshot Build(IEnumerable<FoundGame> found, IEnumerable<ManualGame> manual, IEnumerable<string> disabled)
        {
            var off = new HashSet<string>((disabled ?? Array.Empty<string>()).Where(k => k != null), StringComparer.OrdinalIgnoreCase);
            var list = new List<GameEntry>();
            var keys = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var manualExe = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var m in manual ?? Array.Empty<ManualGame>())
            {
                var key = GameLibrary.ManualKey(m);
                if (key == null || !keys.Add(key)) continue;
                var exe = string.IsNullOrWhiteSpace(m.Path) ? null : m.Path;
                var process = GameLibrary.CleanProcessName(m.ProcessName);
                if (exe != null) manualExe.Add(exe);
                list.Add(new GameEntry
                {
                    Key = key, Manual = true, Enabled = !off.Contains(key), Source = "Добавлено вручную", Exe = exe, ProcessName = process,
                    Name = !string.IsNullOrWhiteSpace(m.Name) ? m.Name : process ?? GameLibrary.ProcessNameOf(exe)
                });
            }
            foreach (var f in found ?? Array.Empty<FoundGame>())
            {
                // Windows запомнила ту же игру, что добавлена вручную, — второй строки не нужно
                if (f.Folder == null && f.Exe != null && manualExe.Contains(f.Exe)) continue;
                if (!keys.Add(f.Key)) continue;
                list.Add(new GameEntry { Key = f.Key, Name = f.Name, Source = f.Source, Folder = f.Folder, Exe = f.Exe, Enabled = !off.Contains(f.Key) });
            }
            return new GameSnapshot(list.OrderByDescending(g => g.Manual).ThenBy(g => g.Name, StringComparer.CurrentCultureIgnoreCase).ToArray());
        }

        /// <summary>Выключенная важнее добавленной вручную, а та — найденной.</summary>
        internal GameVerdict Find(string path, string process)
        {
            var best = GameVerdict.Unknown;
            foreach (var g in Games)
            {
                if (!g.Matches(path, process)) continue;
                if (!g.Enabled) return GameVerdict.Disabled;
                if (g.Manual) best = GameVerdict.Manual;
                else if (best == GameVerdict.Unknown) best = GameVerdict.Found;
            }
            return best;
        }
    }

    /// <summary>
    /// Список игр на этом ПК: библиотеки магазинов, список Windows (Game Bar) и добавленное вручную.
    /// Сканирует только в фоне и только файлы и реестр магазинов; результат живёт в памяти до следующего запуска.
    /// </summary>
    internal static class GameLibrary
    {
        /// <summary>Порядок важен: при повторе остаётся запись того, кто выше.</summary>
        private static readonly (string name, Func<List<FoundGame>> scan)[] Sources =
        {
            ("Steam", ScanSteam), ("Epic Games", ScanEpic), ("GOG", ScanGog), ("Ubisoft", ScanUbisoft), ("Riot", ScanRiot),
            ("Xbox", ScanXbox), ("Uninstall", ScanUninstall), ("Windows", ScanGameBar)
        };

        private static readonly object Gate = new();
        private static volatile GameSnapshot _snapshot = GameSnapshot.Empty;
        private static readonly List<FoundGame>[] BySource = new List<FoundGame>[Sources.Length]; // трогает только сканер, а он один
        private static List<FoundGame> _found = new(); // под замком Gate
        private static Task _scan;                     // под замком Gate
        private static volatile bool _scanning, _scanned;
        private static bool _started;

        public static GameSnapshot Snapshot => _snapshot;
        public static bool Scanning => _scanning;
        /// <summary>Хотя бы раз просканировали.</summary>
        public static bool Scanned => _scanned;
        /// <summary>Сменился список, выключатель или началось/закончилось сканирование. Приходит из любого потока.</summary>
        public static event Action Changed;

        /// <summary>Вызывается при запуске из UI-потока: добавленное вручную действует сразу, сканирование — позже, чтобы не мешать старту.</summary>
        public static void Start()
        {
            if (_started) return;
            _started = true;
            Rebuild();
            _ = Task.Delay(TimeSpan.FromSeconds(6)).ContinueWith(_ => { if (!Scanned) ScanAsync(); }, TaskScheduler.Default);
        }

        /// <summary>Сканировать в фоне. Если сканирование уже идёт — второе не запускаем.</summary>
        public static Task ScanAsync()
        {
            Task t;
            lock (Gate)
            {
                if (_scanning) return _scan;
                _scanning = true;
                t = _scan = Task.Run(Scan);
            }
            RaiseChanged();
            return t;
        }

        private static void Scan()
        {
            var sw = Stopwatch.StartNew();
            int failed = 0, count = 0;
            try
            {
                for (int i = 0; i < Sources.Length; i++)
                {
                    try { BySource[i] = Sources[i].scan(); }
                    catch (Exception ex)
                    {
                        // источник не прочитался — остаётся то, что нашли в нём раньше. Текст ошибки не пишем: в нём бывает путь
                        failed++;
                        Journal.Debug("games", "источник " + Sources[i].name + " не прочитался: " + ex.GetType().Name);
                    }
                }
                var merged = Merge(BySource.Where(x => x != null).SelectMany(x => x).Select(Copy));
                foreach (var g in merged)
                    if (g.Folder != null && (g.Exe == null || !File.Exists(g.Exe)))
                        g.Exe = FindMainExe(g.Folder, g.Name);
                // из магазинов ставят и программы (Blender, OBS) — их главный файл в списке «не игр»
                merged.RemoveAll(g => g.Exe != null && GameDetector.IsNotGame(ProcessNameOf(g.Exe)));
                count = merged.Count;
                lock (Gate) _found = merged;
            }
            catch (Exception ex) { failed++; Journal.Error("games", "сканирование прервалось: " + ex.GetType().Name); }
            finally
            {
                _scanned = true;
                _scanning = false;
                Journal.Info("games", "найдено игр: " + count + " за " + sw.ElapsedMilliseconds + " мс" + (failed > 0 ? ", ошибок: " + failed : ""));
                Rebuild();
            }
        }

        private static FoundGame Copy(FoundGame g) => new() { Key = g.Key, Name = g.Name, Source = g.Source, Folder = g.Folder, Exe = g.Exe, Hidden = g.Hidden };

        private static void Rebuild()
        {
            lock (Gate) _snapshot = GameSnapshot.Build(_found, AppSettings.Current.ManualGames, AppSettings.Current.DisabledGames);
            RaiseChanged();
        }

        private static void RaiseChanged()
        {
            try { Changed?.Invoke(); } catch (Exception ex) { Journal.Error("games", "обработчик списка: " + ex.GetType().Name); }
        }

        // ---------- изменения из настроек (UI-поток); списки подменяем целиком: их читает и фоновый поток ----------

        public static void SetEnabled(string key, bool on)
        {
            var s = AppSettings.Current;
            var off = s.DisabledGames.Where(k => !string.Equals(k, key, StringComparison.OrdinalIgnoreCase)).ToList();
            if (!on) off.Add(key);
            s.DisabledGames = off;
            s.Save();
            Rebuild();
        }

        /// <summary>Добавить игру вручную. false — она уже есть в списке (и теперь включена).</summary>
        public static bool AddManual(ManualGame game)
        {
            var key = ManualKey(game);
            if (key == null) return false;
            var process = CleanProcessName(game.ProcessName) ?? ProcessNameOf(game.Path);
            var same = _snapshot.Games.Where(g => g.Key.Equals(key, StringComparison.OrdinalIgnoreCase) || g.Matches(game.Path, process)).ToList();
            // добавляют, чтобы нагрузка показывалась, — прежнее «выключено» у этой же игры снимаем
            var on = new HashSet<string>(same.Select(g => g.Key), StringComparer.OrdinalIgnoreCase) { key };
            // без пути совпало только имя файла (game.exe бывает у многих) — это ещё не та же игра
            bool exists = same.Any(g => g.Key.Equals(key, StringComparison.OrdinalIgnoreCase)
                || !string.IsNullOrEmpty(game.Path) && (g.Manual || !GameDetector.IsNotGame(process)));
            var s = AppSettings.Current;
            s.DisabledGames = s.DisabledGames.Where(k => !on.Contains(k)).ToList();
            if (!exists) s.ManualGames = s.ManualGames.Append(game).ToList();
            s.Save();
            Rebuild();
            return !exists;
        }

        public static void RemoveManual(string key)
        {
            var s = AppSettings.Current;
            s.ManualGames = s.ManualGames.Where(m => !string.Equals(ManualKey(m), key, StringComparison.OrdinalIgnoreCase)).ToList();
            s.DisabledGames = s.DisabledGames.Where(k => !string.Equals(k, key, StringComparison.OrdinalIgnoreCase)).ToList();
            s.Save();
            Rebuild();
        }

        // ---------- имена и пути ----------

        internal static string ManualKey(ManualGame m)
        {
            if (m == null) return null;
            var p = CleanProcessName(m.ProcessName);
            if (p != null) return "proc:" + p.ToLowerInvariant();
            return string.IsNullOrWhiteSpace(m.Path) ? null : "exe:" + m.Path.ToLowerInvariant();
        }

        /// <summary>«game.exe», «"C:\…\game.exe"» → «game»; null — это не имя процесса.</summary>
        internal static string CleanProcessName(string text)
        {
            text = (text ?? "").Trim().Trim('"').Trim();
            text = text.Substring(text.LastIndexOfAny(new[] { '\\', '/' }) + 1);
            if (text.EndsWith(".exe", StringComparison.OrdinalIgnoreCase)) text = text.Substring(0, text.Length - 4);
            text = text.Trim();
            return text.Length == 0 || text.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 ? null : text;
        }

        internal static string ProcessNameOf(string exe) => CleanProcessName(exe) ?? "";

        private static readonly Regex EngineName = new(@"^Bootstrap|JDK|\bJRE\b|\bZulu\b|\b(Unreal|Unity|Electron|Windows|Java|Setup)\b|^Game$", RegexOptions.IgnoreCase | RegexOptions.Compiled);

        /// <summary>Название программы из свойств файла; у движков там бывает своё — тогда имя файла.</summary>
        internal static string NiceName(string exe)
        {
            try
            {
                var n = FileVersionInfo.GetVersionInfo(exe).ProductName?.Trim();
                if (!string.IsNullOrEmpty(n) && n.Length <= 80 && !EngineName.IsMatch(n)) return n;
            }
            catch { }
            return Regex.Replace(ProcessNameOf(exe), @"[-_ ]Win(64|32|GDK)[-_ ]Shipping$", "", RegexOptions.IgnoreCase);
        }

        /// <summary>Папка игры с «\» на конце. null — путь битый или слишком общий (диск, Program Files): в нём «игрой» стало бы всё подряд.</summary>
        internal static string CleanFolder(string path)
        {
            if (string.IsNullOrWhiteSpace(path)) return null;
            try
            {
                path = path.Trim().Trim('"');
                if (!Path.IsPathFullyQualified(path)) return null;
                var full = Path.GetFullPath(path).TrimEnd('\\') + "\\";
                if (full.Length <= 3) return null;
                // и сама общая папка, и любая над ней (C:\Users)
                foreach (var dir in CommonFolders)
                    if (dir.StartsWith(full, StringComparison.OrdinalIgnoreCase)) return null;
                return full;
            }
            catch { return null; }
        }

        private static readonly string[] CommonFolders = new[]
        {
            Environment.SpecialFolder.ProgramFiles, Environment.SpecialFolder.ProgramFilesX86, Environment.SpecialFolder.CommonApplicationData,
            Environment.SpecialFolder.System, Environment.SpecialFolder.DesktopDirectory, Environment.SpecialFolder.MyDocuments,
            Environment.SpecialFolder.ApplicationData, Environment.SpecialFolder.LocalApplicationData
        }.Select(f => Environment.GetFolderPath(f)).Where(d => d.Length > 0).Select(d => d.TrimEnd('\\') + "\\").ToArray();

        private static string CleanFile(string path)
        {
            if (string.IsNullOrWhiteSpace(path)) return null;
            try
            {
                path = path.Trim().Trim('"');
                return Path.IsPathFullyQualified(path) ? Path.GetFullPath(path) : null;
            }
            catch { return null; }
        }

        /// <summary>Повторы — одна запись: та же папка, тот же файл, файл внутри уже найденной папки.</summary>
        internal static List<FoundGame> Merge(IEnumerable<FoundGame> all)
        {
            var result = new List<FoundGame>();
            foreach (var g in all.OrderBy(x => x.Folder == null)) // сначала те, у кого есть папка
            {
                var same = result.FirstOrDefault(r =>
                    g.Folder != null ? string.Equals(r.Folder, g.Folder, StringComparison.OrdinalIgnoreCase)
                    : r.Folder != null && g.Exe.StartsWith(r.Folder, StringComparison.OrdinalIgnoreCase) || string.Equals(r.Exe, g.Exe, StringComparison.OrdinalIgnoreCase));
                if (same == null) result.Add(g);
                else same.Exe ??= g.Exe; // Windows видела, какой файл запускали, — он и есть главный
            }
            result.RemoveAll(g => g.Hidden);
            return result;
        }

        /// <summary>Не сама игра: удаление, установка, отчёты о сбоях, античит. «Crash» целиком не отсекаем — так зовут и игры.</summary>
        private static readonly Regex ServiceExe = new(
            @"^unins|uninst|crash(handler|report|pad|dump|sender|upload|monitor|service|client)|^crash$|redist|^dx(setup|web)|^setup|setup$|^install|installer|helper\d*$|easyanticheat|^eac|battleye|^be(service|launcher)|subprocess|bugreport|prereq|touchup|^cleanup|^dotnet|^ndp\d|^7z|ffmpeg|^python",
            RegexOptions.IgnoreCase | RegexOptions.Compiled);
        private static readonly Regex ServiceDir = new(@"redist|^directx|^support$|^__installer|easyanticheat|battleye|^prereq|^dotnet", RegexOptions.IgnoreCase | RegexOptions.Compiled);

        internal static bool IsServiceExe(string exe) => ServiceExe.IsMatch(ProcessNameOf(exe));

        private static string Plain(string s) => new((s ?? "").Where(char.IsLetterOrDigit).Select(char.ToLowerInvariant).ToArray());

        /// <summary>Главный .exe игры (значок и имя процесса). Вглубь — не больше трёх папок и 300 папок всего.</summary>
        internal static string FindMainExe(string folder, string name)
        {
            string best = null;
            long bestScore = long.MinValue;
            string game = Plain(name), dirName = Plain(Path.GetFileName(folder.TrimEnd('\\')));
            var queue = new Queue<(string dir, int depth)>();
            queue.Enqueue((folder, 0));
            for (int seen = 0; queue.Count > 0 && seen < 300; seen++)
            {
                var (dir, depth) = queue.Dequeue();
                try
                {
                    foreach (var f in new DirectoryInfo(dir).EnumerateFiles("*.exe"))
                    {
                        if (IsServiceExe(f.Name)) continue;
                        var n = Plain(ProcessNameOf(f.Name));
                        if (n.Length == 0) continue;
                        long score = -depth * 5;
                        if (n == game || n == dirName) score += 60;
                        else if (n.Length > 2 && (game.Contains(n) || dirName.Contains(n)) || game.Length > 2 && n.Contains(game)) score += 35;
                        if (n.EndsWith("shipping")) score += 30;
                        if (n.Contains("launcher")) score -= 30;
                        if (n.Contains("server") || n.Contains("editor")) score -= 20;
                        score = score * 1_000_000 + Math.Min(f.Length / 1024, 999_999); // при равенстве — больший файл
                        if (score > bestScore) { bestScore = score; best = f.FullName; }
                    }
                    if (depth >= 3) continue;
                    foreach (var d in new DirectoryInfo(dir).EnumerateDirectories())
                        if ((d.Attributes & FileAttributes.ReparsePoint) == 0 && !ServiceDir.IsMatch(d.Name)) queue.Enqueue((d.FullName, depth + 1));
                }
                catch { } // нет доступа к папке — идём дальше
            }
            return best;
        }

        private static List<string> Files(string dir, string mask)
        {
            try { return Directory.Exists(dir) ? Directory.EnumerateFiles(dir, mask).ToList() : new(); } catch { return new(); }
        }

        private static List<string> Dirs(string dir)
        {
            try { return Directory.Exists(dir) ? Directory.EnumerateDirectories(dir).ToList() : new(); } catch { return new(); }
        }

        // ---------- Steam ----------

        /// <summary>Разбор текстового VDF/ACF Valve: значения — строка или вложенный словарь. Битый хвост не роняет: вернётся прочитанное.</summary>
        internal static Dictionary<string, object> ParseVdf(string text)
        {
            var root = new Dictionary<string, object>(StringComparer.OrdinalIgnoreCase);
            var stack = new Stack<Dictionary<string, object>>();
            stack.Push(root);
            string key = null;
            text ??= "";
            for (int i = 0; i < text.Length; i++)
            {
                char c = text[i];
                if (char.IsWhiteSpace(c) || c == '\uFEFF') continue;
                if (c == '/' && i + 1 < text.Length && text[i + 1] == '/') { while (i < text.Length && text[i] != '\n') i++; continue; }
                if (c == '{')
                {
                    var child = new Dictionary<string, object>(StringComparer.OrdinalIgnoreCase);
                    if (key != null) stack.Peek()[key] = child;
                    stack.Push(child);
                    key = null;
                    continue;
                }
                if (c == '}') { if (stack.Count > 1) stack.Pop(); key = null; continue; }
                var sb = new StringBuilder();
                if (c == '"')
                {
                    for (i++; i < text.Length && text[i] != '"'; i++)
                    {
                        if (text[i] != '\\' || i + 1 >= text.Length) { sb.Append(text[i]); continue; }
                        char n = text[++i];
                        if (n == 'n') sb.Append('\n');
                        else if (n == 't') sb.Append('\t');
                        else if (n is '\\' or '"') sb.Append(n);
                        else sb.Append('\\').Append(n);
                    }
                }
                else
                {
                    while (i < text.Length && !char.IsWhiteSpace(text[i]) && text[i] is not ('"' or '{' or '}')) sb.Append(text[i++]);
                    i--;
                }
                if (key == null) key = sb.ToString();
                else { stack.Peek()[key] = sb.ToString(); key = null; }
            }
            return root;
        }

        /// <summary>Папки библиотек из libraryfolders.vdf — и нового вида (вложенный path), и старого («1» → путь).</summary>
        internal static List<string> ParseSteamLibraries(string vdf)
        {
            var list = new List<string>();
            if (!ParseVdf(vdf).TryGetValue("libraryfolders", out var o) || o is not Dictionary<string, object> libs) return list;
            foreach (var (k, v) in libs)
            {
                if (!int.TryParse(k, out _)) continue;
                var p = v is Dictionary<string, object> d ? d.GetValueOrDefault("path") as string : v as string;
                if (!string.IsNullOrWhiteSpace(p)) list.Add(p);
            }
            return list;
        }

        private static readonly Regex SteamTools = new(
            @"^Steamworks|^Proton( \d|$| Experimental| Hotfix| EasyAntiCheat| BattlEye| Next)|^Steam Linux Runtime|\bSDK\b|\bDedicated Server\b|^Wallpaper Engine|^Soundpad|^Lossless Scaling|^SteamVR|^OBS Studio|^Blender$|^Aseprite$|^Krita|^Godot Engine|^Borderless Gaming|^Fences \d|^Driver Booster",
            RegexOptions.IgnoreCase | RegexOptions.Compiled);

        internal static FoundGame ParseSteamManifest(string acf, string steamapps)
        {
            if (!ParseVdf(acf).TryGetValue("AppState", out var o) || o is not Dictionary<string, object> a) return null;
            string Get(string k) => (a.GetValueOrDefault(k) as string ?? "").Trim();
            string id = Get("appid"), name = Get("name"), dir = Get("installdir");
            // пустая или «..» папка дала бы всю библиотеку
            if (id.Length == 0 || dir.Trim('.', ' ').Length == 0 || dir.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0) return null;
            var folder = CleanFolder(Path.Combine(steamapps, "common", dir));
            if (folder == null) return null;
            if (name.Length == 0) name = dir;
            return new FoundGame { Key = "steam:" + id, Name = name, Source = "Steam", Folder = folder, Hidden = id == "228980" || SteamTools.IsMatch(name) };
        }

        private static List<FoundGame> ScanSteam()
        {
            var roots = new List<string>();
            using (var k = Registry.CurrentUser.OpenSubKey(@"Software\Valve\Steam")) if (k?.GetValue("SteamPath") is string p) roots.Add(p);
            using (var hklm = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, RegistryView.Registry32)) // = WOW6432Node
            using (var k = hklm.OpenSubKey(@"SOFTWARE\Valve\Steam")) if (k?.GetValue("InstallPath") is string p) roots.Add(p);

            var libs = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var r in roots.Select(CleanLibrary).Where(r => r != null).Distinct(StringComparer.OrdinalIgnoreCase))
            {
                libs.Add(r);
                try
                {
                    var file = Path.Combine(r, "steamapps", "libraryfolders.vdf");
                    if (!File.Exists(file)) continue;
                    foreach (var lib in ParseSteamLibraries(File.ReadAllText(file)))
                        if (CleanLibrary(lib) is string clean) libs.Add(clean);
                }
                catch { }
            }
            var games = new List<FoundGame>();
            foreach (var lib in libs)
            {
                var apps = Path.Combine(lib, "steamapps");
                foreach (var file in Files(apps, "appmanifest_*.acf"))
                    try
                    {
                        var g = ParseSteamManifest(File.ReadAllText(file), apps);
                        if (g != null && Directory.Exists(g.Folder)) games.Add(g);
                    }
                    catch { }
            }
            return games;
        }

        /// <summary>Библиотека Steam может быть и корнем диска — здесь это нормально.</summary>
        private static string CleanLibrary(string path)
        {
            try { return Path.IsPathFullyQualified(path) ? Path.GetFullPath(path).TrimEnd('\\') + "\\" : null; } catch { return null; }
        }

        // ---------- Epic ----------

        /// <summary>Запись Epic (*.item). null — битая, DLC, движок, программа или недокачанная.</summary>
        internal static FoundGame ParseEpicItem(string json)
        {
            try
            {
                using var doc = JsonDocument.Parse(json);
                var r = doc.RootElement;
                if (r.ValueKind != JsonValueKind.Object) return null;
                string Get(string k) => r.TryGetProperty(k, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString().Trim() : "";
                string app = Get("AppName"), main = Get("MainGameAppName"), name = Get("DisplayName"), exe = Get("LaunchExecutable");
                var folder = CleanFolder(Get("InstallLocation"));
                if (folder == null || exe.Length == 0) return null; // у DLC и плагинов запускать нечего
                if (main.Length > 0 && app.Length > 0 && !string.Equals(main, app, StringComparison.OrdinalIgnoreCase)) return null;
                if (r.TryGetProperty("bIsIncompleteInstall", out var inc) && inc.ValueKind == JsonValueKind.True) return null;
                if (r.TryGetProperty("AppCategories", out var cats) && cats.ValueKind == JsonValueKind.Array && cats.GetArrayLength() > 0)
                {
                    var set = cats.EnumerateArray().Where(c => c.ValueKind == JsonValueKind.String).Select(c => c.GetString().ToLowerInvariant()).ToList();
                    if (!set.Contains("games") || set.Any(c => c.StartsWith("addons"))) return null;
                }
                return new FoundGame
                {
                    Key = "epic:" + (app.Length > 0 ? app : folder.ToLowerInvariant()), Source = "Epic Games", Folder = folder,
                    Name = name.Length > 0 ? name : Path.GetFileName(folder.TrimEnd('\\')), Exe = CleanFile(Path.Combine(folder, exe))
                };
            }
            catch { return null; }
        }

        private static List<FoundGame> ScanEpic()
        {
            var games = new List<FoundGame>();
            var dir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData), @"Epic\EpicGamesLauncher\Data\Manifests");
            foreach (var file in Files(dir, "*.item"))
                try
                {
                    var g = ParseEpicItem(File.ReadAllText(file));
                    if (g != null && Directory.Exists(g.Folder)) games.Add(g);
                }
                catch { }
            return games;
        }

        // ---------- GOG, Ubisoft, Battle.net, EA, Rockstar: реестр ----------

        private const string UninstallKey = @"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

        /// <summary>Обойти подразделы HKLM (Registry32 = WOW6432Node); битый подраздел не мешает остальным.</summary>
        private static void EachKey(RegistryView view, string path, Action<string, RegistryKey> use)
        {
            using var hklm = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, view);
            using var root = hklm.OpenSubKey(path);
            if (root == null) return;
            foreach (var id in root.GetSubKeyNames())
                try { using var k = root.OpenSubKey(id); if (k != null) use(id, k); } catch { }
        }

        private static string NameOr(string name, string folder) =>
            string.IsNullOrWhiteSpace(name) ? Path.GetFileName(folder.TrimEnd('\\')) : name.Trim();

        private static List<FoundGame> ScanGog()
        {
            var games = new List<FoundGame>();
            EachKey(RegistryView.Registry32, @"SOFTWARE\GOG.com\Games", (id, k) =>
            {
                if (k.GetValue("dependsOn") is string d && d.Trim().Length > 0) return; // дополнение
                var folder = CleanFolder(k.GetValue("path") as string);
                if (folder == null || !Directory.Exists(folder)) return;
                games.Add(new FoundGame { Key = "gog:" + id, Name = NameOr(k.GetValue("gameName") as string, folder), Source = "GOG", Folder = folder, Exe = CleanFile(k.GetValue("exe") as string) });
            });
            return games;
        }

        private static List<FoundGame> ScanUbisoft()
        {
            var games = new List<FoundGame>();
            using var hklm = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, RegistryView.Registry32);
            EachKey(RegistryView.Registry32, @"SOFTWARE\Ubisoft\Launcher\Installs", (id, k) =>
            {
                var folder = CleanFolder(k.GetValue("InstallDir") as string);
                if (folder == null || !Directory.Exists(folder)) return;
                using var u = hklm.OpenSubKey(UninstallKey + @"\Uplay Install " + id);
                games.Add(new FoundGame { Key = "ubisoft:" + id, Name = NameOr(u?.GetValue("DisplayName") as string, folder), Source = "Ubisoft", Folder = folder });
            });
            return games;
        }

        private static List<FoundGame> ScanUninstall()
        {
            var games = new List<FoundGame>();
            foreach (var view in new[] { RegistryView.Registry32, RegistryView.Registry64 })
                EachKey(view, UninstallKey, (id, k) =>
                {
                    var publisher = k.GetValue("Publisher") as string ?? "";
                    bool By(string p) => publisher.Contains(p, StringComparison.OrdinalIgnoreCase);
                    var source = By("Blizzard") || By("Activision") ? "Battle.net" : By("Electronic Arts") ? "EA" : By("Rockstar") ? "Rockstar" : null;
                    var name = (k.GetValue("DisplayName") as string ?? "").Trim();
                    // сами магазины и их части — не игры
                    if (source == null || name.Length == 0 || Regex.IsMatch(name, @"Launcher|^Battle\.net|^EA (app|Desktop)|^Origin$|Social Club|\bSDK\b|Anti-?Cheat", RegexOptions.IgnoreCase)) return;
                    var folder = CleanFolder(k.GetValue("InstallLocation") as string);
                    if (folder != null && Directory.Exists(folder)) games.Add(new FoundGame { Key = "reg:" + id, Name = name, Source = source, Folder = folder });
                });
            return games;
        }

        // ---------- Riot ----------

        /// <summary>Значение строки верхнего уровня из YAML настроек Riot (полный разбор YAML не нужен).</summary>
        internal static string YamlValue(string yaml, string key)
        {
            var m = Regex.Match(yaml ?? "", "^" + Regex.Escape(key) + @"[ \t]*:[ \t]*(?:""((?:[^""\\\r\n]|\\.)*)""|'([^'\r\n]*)'|([^\r\n#]*))", RegexOptions.Multiline);
            if (!m.Success) return null;
            var v = m.Groups[1].Success ? Regex.Replace(m.Groups[1].Value, @"\\(.)", "$1") : m.Groups[2].Success ? m.Groups[2].Value : m.Groups[3].Value;
            v = v.Trim();
            return v.Length == 0 ? null : v;
        }

        internal static FoundGame ParseRiot(string yaml, string product)
        {
            var folder = CleanFolder(YamlValue(yaml, "product_install_full_path"));
            if (folder == null || product.StartsWith("riot_client", StringComparison.OrdinalIgnoreCase) || folder.EndsWith(@"\Riot Client\", StringComparison.OrdinalIgnoreCase)) return null;
            var name = YamlValue(yaml, "shortcut_name");
            if (name != null && name.EndsWith(".lnk", StringComparison.OrdinalIgnoreCase)) name = name.Substring(0, name.Length - 4);
            if (string.IsNullOrWhiteSpace(name))
            {
                // «C:\Riot Games\VALORANT\live» — название в папке выше
                var dir = folder.TrimEnd('\\');
                name = Path.GetFileName(dir);
                if (name.Equals("live", StringComparison.OrdinalIgnoreCase)) name = Path.GetFileName(Path.GetDirectoryName(dir));
            }
            return new FoundGame { Key = "riot:" + product.ToLowerInvariant(), Name = name, Source = "Riot", Folder = folder };
        }

        private static List<FoundGame> ScanRiot()
        {
            var games = new List<FoundGame>();
            foreach (var dir in Dirs(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData), @"Riot Games\Metadata")))
                foreach (var file in Files(dir, "*.product_settings.yaml"))
                    try
                    {
                        var g = ParseRiot(File.ReadAllText(file), Path.GetFileName(dir));
                        if (g != null && Directory.Exists(g.Folder)) games.Add(g);
                    }
                    catch { }
            return games;
        }

        // ---------- Xbox ----------

        private static List<FoundGame> ScanXbox()
        {
            var games = new List<FoundGame>();
            foreach (var drive in DriveInfo.GetDrives())
                try
                {
                    if (drive.DriveType != DriveType.Fixed || !drive.IsReady) continue;
                    foreach (var dir in Dirs(Path.Combine(drive.RootDirectory.FullName, "XboxGames")))
                    {
                        var name = Path.GetFileName(dir);
                        // у игр внутри всегда есть Content; GameSave — папка сохранений
                        if (name.Equals("GameSave", StringComparison.OrdinalIgnoreCase) || !Directory.Exists(Path.Combine(dir, "Content"))) continue;
                        games.Add(new FoundGame { Key = "xbox:" + name.ToLowerInvariant(), Name = name, Source = "Xbox", Folder = dir + "\\" });
                    }
                }
                catch { }
            return games;
        }

        // ---------- Windows (Game Bar) ----------

        private static List<FoundGame> ScanGameBar()
        {
            var games = new List<FoundGame>();
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            using var root = Registry.CurrentUser.OpenSubKey(@"System\GameConfigStore\Children");
            if (root == null) return games;
            foreach (var id in root.GetSubKeyNames())
                try
                {
                    using var k = root.OpenSubKey(id);
                    var exe = CleanFile(k?.GetValue("MatchedExeFullPath") as string);
                    if (exe == null || !seen.Add(exe) || IsServiceExe(exe) || GameDetector.IsNotGame(ProcessNameOf(exe)) || !File.Exists(exe)) continue;
                    games.Add(new FoundGame { Key = "win:" + exe.ToLowerInvariant(), Name = NiceName(exe), Source = "Windows", Exe = exe });
                }
                catch { }
            return games;
        }

        // ---------- запущенные процессы (для «Добавить по процессу») ----------

        private static readonly HashSet<string> ShellProcesses = new(StringComparer.OrdinalIgnoreCase)
            { "explorer", "ApplicationFrameHost", "TextInputHost", "SystemSettings", "ShellExperienceHost", "StartMenuExperienceHost", "SearchHost", "LockApp" };

        /// <summary>Процессы с видимым окном. Вызывать в фоне.</summary>
        internal static List<(string name, string path)> WindowedProcesses()
        {
            var pids = new HashSet<uint>();
            Win32.EnumWindows((hwnd, _) =>
            {
                if (!Win32.IsWindowVisible(hwnd) || Win32.GetWindowText(hwnd, new StringBuilder(8), 8) == 0) return true;
                Win32.GetWindowThreadProcessId(hwnd, out uint pid);
                if (pid != 0 && pid != (uint)Environment.ProcessId) pids.Add(pid);
                return true;
            }, IntPtr.Zero);
            var list = new List<(string name, string path)>();
            foreach (var pid in pids)
            {
                var path = GameDetector.PathOf(pid);
                var name = path.Length > 0 ? ProcessNameOf(path) : GameDetector.NameOf(pid);
                if (name.Length > 0 && !ShellProcesses.Contains(name)) list.Add((name, path));
            }
            return list.GroupBy(x => x.name, StringComparer.OrdinalIgnoreCase).Select(g => g.First())
                .OrderBy(x => x.name, StringComparer.CurrentCultureIgnoreCase).ToList();
        }
    }
}
