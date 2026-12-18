using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.IO.Enumeration;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;

namespace Isle.Services
{
    /// <summary>
    /// Индекс файлов и папок на локальных дисках для мгновенного поиска в Alt+Пробел (как Everything, но без прав администратора).
    /// Обход — в фоновом потоке с фоновым приоритетом ввода-вывода (Windows пропускает вперёд всех остальных),
    /// хранение компактное: имя (одинаковые имена — одна строка), индекс родителя, флаг «папка».
    /// Готовый индекс кэшируется в %LocalAppData%\Isle\files.idx — после перезапуска поиск работает сразу.
    /// Изменения на дисках ловит FileSystemWatcher (дельта поверх снимка); раз в 6 часов или при переполнении — тихий пересбор.
    /// Ни имена файлов, ни запросы в журнал не пишутся — только количество и время.
    /// </summary>
    internal static class FileIndex
    {
        /// <summary>
        /// Компактный снимок: уникальные имена лежат одним массивом символов (Pool) со смещениями (Off), а у записи — только номер имени.
        /// Раньше это были ~600 тыс. отдельных строк (по ~30 байт служебных данных на каждую) и массив ссылок: на 1,1 млн записей
        /// выходило на ~20–25 МБ больше. Имя записи достаётся без выделения памяти (Name), строка — только для найденных (NameStr).
        /// </summary>
        private sealed class Snap
        {
            public char[] Pool;      // все уникальные имена подряд
            public int[] Off;        // Off[id]..Off[id+1] — имя номер id; длина = число уникальных имён + 1
            public int[] NameId;     // у записи — номер имени (у корня имя — «C:\»)
            public int[] Parent;     // -1 у корня
            public bool[] Dir;
            public int Count;
            public ReadOnlySpan<char> Name(int i) { int id = NameId[i]; return new ReadOnlySpan<char>(Pool, Off[id], Off[id + 1] - Off[id]); }
            public string NameStr(int i) => Name(i).ToString();
            public int UniqueCount => Off.Length - 1;

            /// <summary>Собрать из списка уникальных строк и номеров имён у записей.</summary>
            public static Snap Make(List<string> uniq, int[] nameId, int[] parent, bool[] dir, int count)
            {
                long total = 0;
                foreach (var u in uniq) total += u.Length;
                var pool = new char[total]; var off = new int[uniq.Count + 1];
                int pos = 0;
                for (int k = 0; k < uniq.Count; k++) { off[k] = pos; uniq[k].CopyTo(0, pool, pos, uniq[k].Length); pos += uniq[k].Length; }
                off[uniq.Count] = pos;
                return new Snap { Pool = pool, Off = off, NameId = nameId, Parent = parent, Dir = dir, Count = count };
            }
        }

        /// <summary>Сколько записей и уникальных имён в индексе (для сводки [stats]).</summary>
        public static (int Entries, int Names, int Pending) Stats() { var s = _snap; return (s?.Count ?? 0, s?.UniqueCount ?? 0, Added.Count + Removed.Count); }

        public sealed record Hit(string Path, string Name, bool IsDir, int Score);

        private static Snap _snap;
        private static readonly ConcurrentDictionary<string, bool> Added = new(StringComparer.OrdinalIgnoreCase);
        private static readonly ConcurrentDictionary<string, byte> Removed = new(StringComparer.OrdinalIgnoreCase);
        private static readonly List<FileSystemWatcher> Watchers = new();
        private static int _started, _scanning;
        private static DateTime _builtAt;

        public static bool Ready => _snap != null;
        public static int Count => _snap?.Count ?? 0;

        private static string CachePath => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Isle", "files.idx");

        // содержимое этих папок не индексируем (сами папки находятся): мусор сборок, системное, временное
        private static readonly HashSet<string> SkipInside = new(StringComparer.OrdinalIgnoreCase)
        { "node_modules", ".git", ".svn", ".hg", "__pycache__", ".gradle", ".vs", "$Recycle.Bin", "System Volume Information", "$WinREAgent", "Config.Msi" };
        private static readonly string WinDir = Environment.GetFolderPath(Environment.SpecialFolder.Windows);
        private static readonly string TempDir = Path.GetTempPath().TrimEnd('\\');

        /// <summary>Запуск один раз за жизнь процесса: кэш → снимок; через 20 с — свежий обход; слежение за дисками.</summary>
        public static void Start()
        {
            if (Interlocked.Exchange(ref _started, 1) == 1) return;
            var t = new Thread(() =>
            {
                try
                {
                    var sw = System.Diagnostics.Stopwatch.StartNew();
                    var cached = LoadCache();
                    if (cached != null) { _snap = cached; Journal.Info("files", "индекс из кэша: " + cached.Count + " записей за " + sw.ElapsedMilliseconds + " мс"); }
                    // кэша нет — поиск пока пустой: обходим почти сразу и в полную силу; есть — обновляем позже и тихо.
                    // Свежий кэш (до 2 часов) не пересобираем: обход на миллион записей — это ~100 МБ временной памяти при каждом запуске
                    TimeSpan age = TimeSpan.MaxValue;
                    if (cached != null) try { age = DateTime.UtcNow - File.GetLastWriteTimeUtc(CachePath); } catch { }
                    if (cached != null && age < TimeSpan.FromHours(2)) _builtAt = DateTime.Now - age;
                    else
                    {
                        Thread.Sleep(cached != null ? 60_000 : 5_000);
                        Rescan("первый обход", background: cached != null);
                    }
                    Background(true);
                    StartWatchers();
                    while (true)
                    {
                        Thread.Sleep(TimeSpan.FromMinutes(10));
                        if (DateTime.Now - _builtAt > TimeSpan.FromHours(6) || Added.Count + Removed.Count > 50_000) Rescan("плановый пересбор", background: true);
                    }
                }
                catch (Exception ex) { Journal.Warn("files", "индекс: " + ex.GetType().Name); }
            }) { IsBackground = true, Priority = ThreadPriority.Lowest, Name = "Isle file index" };
            t.Start();
        }

        [DllImport("kernel32.dll")] private static extern IntPtr GetCurrentThread();
        [DllImport("kernel32.dll")] private static extern bool SetThreadPriority(IntPtr thread, int priority);
        /// <summary>Фоновый режим потока: низкий приоритет процессора и ввода-вывода (диск отдаётся другим программам).</summary>
        private static void Background(bool on) { try { SetThreadPriority(GetCurrentThread(), on ? 0x00010000 : 0x00020000); } catch { } }

        private static void Rescan(string why, bool background)
        {
            if (Interlocked.Exchange(ref _scanning, 1) == 1) return;
            try
            {
                var sw = System.Diagnostics.Stopwatch.StartNew();
                var snap = Build(background);
                _snap = snap; _builtAt = DateTime.Now;
                Added.Clear(); Removed.Clear();
                SaveCache(snap);
                Journal.Info("files", why + ": " + snap.Count + " записей за " + Math.Round(sw.Elapsed.TotalSeconds, 1) + " с");
                // мусор обхода (списки на миллион записей, словарь имён, прежний снимок) — вернуть сразу. Раньше сборка шла «в фоне»
                // и откладывалась: в журнале управляемая куча после обхода висела на 140–150 МБ вместо 80. Раз в несколько часов, на фоновом потоке
                System.Runtime.GCSettings.LargeObjectHeapCompactionMode = System.Runtime.GCLargeObjectHeapCompactionMode.CompactOnce;
                GC.Collect(2, GCCollectionMode.Forced, true, true);
            }
            catch (Exception ex) { Journal.Warn("files", why + ": " + ex.GetType().Name); }
            finally { Volatile.Write(ref _scanning, 0); }
        }

        private static IEnumerable<string> Roots() =>
            DriveInfo.GetDrives().Where(d => { try { return d.DriveType == DriveType.Fixed && d.IsReady; } catch { return false; } }).Select(d => d.RootDirectory.FullName);

        /// <summary>
        /// Обход дисков в несколько потоков: каждая папка читается целиком, её содержимое добавляется в общие массивы
        /// одним куском под замком (индексы родителей остаются верными), подпапки уходят в общую очередь.
        /// background — фоновый приоритет процессора и диска (плановые пересборки), иначе — в полную силу.
        /// </summary>
        private static Snap Build(bool background)
        {
            var names = new List<int>(1 << 20); var parent = new List<int>(1 << 20); var dir = new List<bool>(1 << 20);
            var pool = new Dictionary<string, int>(StringComparer.Ordinal); var uniq = new List<string>(1 << 19);
            var sync = new object();
            var queue = new ConcurrentStack<(int idx, string path)>();
            int pending = 0;
            foreach (var root in Roots())
            {
                names.Add(Intern(pool, uniq, root)); parent.Add(-1); dir.Add(true);
                queue.Push((names.Count - 1, root)); pending++;
            }
            var opts = new EnumerationOptions { IgnoreInaccessible = true, RecurseSubdirectories = false, ReturnSpecialDirectories = false, AttributesToSkip = FileAttributes.System | FileAttributes.ReparsePoint };
            void Worker()
            {
                if (background) Background(true);
                var buf = new List<(string Name, bool Dir)>(256);
                var subs = new List<(int, string)>(64);
                while (Volatile.Read(ref pending) > 0)
                {
                    if (!queue.TryPop(out var item)) { Thread.Sleep(1); continue; }
                    var (pi, path) = item;
                    buf.Clear(); subs.Clear();
                    if (!string.Equals(path, WinDir, StringComparison.OrdinalIgnoreCase) && !string.Equals(path, TempDir, StringComparison.OrdinalIgnoreCase))
                    {
                        try
                        {
                            foreach (var e in new FileSystemEnumerable<(string, bool)>(path, (ref FileSystemEntry x) => (x.FileName.ToString(), x.IsDirectory), opts)) buf.Add(e);
                        }
                        catch { }
                    }
                    if (buf.Count > 0)
                        lock (sync)
                        {
                            int first = names.Count;
                            for (int k = 0; k < buf.Count; k++)
                            {
                                var (name, isDir) = buf[k];
                                names.Add(Intern(pool, uniq, name)); parent.Add(pi); dir.Add(isDir);
                                if (isDir && !SkipInside.Contains(name)) subs.Add((first + k, Path.Combine(path, name)));
                            }
                        }
                    if (subs.Count > 0) { Interlocked.Add(ref pending, subs.Count); queue.PushRange(subs.ToArray()); }
                    Interlocked.Decrement(ref pending);
                }
                if (background) Background(false);
            }
            int workers = Math.Clamp(Environment.ProcessorCount / 2, 2, 8);
            var threads = Enumerable.Range(0, workers).Select(_ => new Thread(Worker) { IsBackground = true, Priority = background ? ThreadPriority.Lowest : ThreadPriority.BelowNormal, Name = "Isle file index worker" }).ToList();
            threads.ForEach(t => t.Start());
            threads.ForEach(t => t.Join());
            return Snap.Make(uniq, names.ToArray(), parent.ToArray(), dir.ToArray(), names.Count);
        }

        private static int Intern(Dictionary<string, int> pool, List<string> uniq, string name)
        {
            if (!pool.TryGetValue(name, out int id)) { id = uniq.Count; pool[name] = id; uniq.Add(name); }
            return id;
        }

        private static string FullPath(Snap s, int i)
        {
            var parts = new List<string>(12);
            for (int k = i; k >= 0; k = s.Parent[k]) parts.Add(s.NameStr(k));
            parts.Reverse();
            return Path.Combine(parts.ToArray());
        }

        private static int Depth(Snap s, int i) { int d = 0; for (int k = s.Parent[i]; k >= 0; k = s.Parent[k]) d++; return d; }

        /// <summary>Оценка имени: точное совпадение, имя без расширения, начало, начало слова, подстрока; 0 — не подходит.</summary>
        internal static int ScoreName(ReadOnlySpan<char> name, string q)
        {
            int i = name.IndexOf(q.AsSpan(), StringComparison.OrdinalIgnoreCase);
            // ё = е (в запросе ё уже заменена): длина имени не меняется, позиции остаются верными; строка — только в этом редком случае
            if (i < 0 && name.IndexOfAny('ё', 'Ё') >= 0) { var alt = name.ToString().Replace('ё', 'е').Replace('Ё', 'Е'); return ScoreName(alt.AsSpan(), q); }
            if (i < 0) return 0;
            if (name.Length == q.Length) return 1000;
            if (i == 0 && Path.GetFileNameWithoutExtension(name).Length == q.Length) return 900;
            if (i == 0) return 700;
            return name[i - 1] is ' ' or '-' or '_' or '.' or '(' or '[' ? 500 : 300;
        }

        /// <summary>Лучшие совпадения по имени (не меньше двух символов). Параллельно по кускам индекса; отменяется новым вводом.</summary>
        public static List<Hit> Search(string q, int max, CancellationToken ct)
        {
            var res = new List<Hit>();
            q = q?.Trim().Replace('ё', 'е').Replace('Ё', 'Е');
            var s = _snap;
            if (s == null || string.IsNullOrEmpty(q) || q.Length < 2) return res;
            var cands = new ConcurrentBag<(int idx, int score)>();
            const int Chunk = 1 << 16;
            int chunks = (s.Count + Chunk - 1) / Chunk;
            Parallel.For(0, chunks, new ParallelOptions { CancellationToken = ct, MaxDegreeOfParallelism = Math.Max(1, Environment.ProcessorCount / 2) }, c =>
            {
                int from = c * Chunk, to = Math.Min(s.Count, from + Chunk), found = 0;
                for (int i = from; i < to && found < 400; i++)
                {
                    if (s.Parent[i] < 0) continue;
                    int sc = ScoreName(s.Name(i), q);
                    if (sc == 0) continue;
                    cands.Add((i, sc + (s.Dir[i] ? 60 : 0)));
                    found++;
                }
            });
            ct.ThrowIfCancellationRequested();
            // ближе к корню — выше; служебные папки (AppData, ProgramData, Program Files) — ниже пользовательских
            foreach (var (idx, score) in cands.OrderByDescending(x => x.score).Take(max * 40)
                         .Select(x => (x.idx, x.score - Depth(s, x.idx) * 12)).OrderByDescending(x => x.Item2))
            {
                var path = FullPath(s, idx);
                if (Removed.ContainsKey(path)) continue;
                res.Add(new Hit(path, s.NameStr(idx), s.Dir[idx], score - Penalty(path)));
            }
            foreach (var kv in Added)
            {
                var name = Path.GetFileName(kv.Key.TrimEnd('\\'));
                int sc = ScoreName(name, q);
                if (sc > 0 && !Removed.ContainsKey(kv.Key)) res.Add(new Hit(kv.Key, name, kv.Value, sc + (kv.Value ? 60 : 0)));
            }
            // одинаковых имён (папка «dev» в десятке мест) — не больше двух, иначе выдача выглядит как повтор одного и того же
            var seenNames = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
            var outList = new List<Hit>(max);
            foreach (var h in res.OrderByDescending(h => h.Score).ThenBy(h => h.Path.Length)
                                 .GroupBy(h => h.Path, StringComparer.OrdinalIgnoreCase).Select(g => g.First()))
            {
                seenNames.TryGetValue(h.Name, out int k);
                if (k >= 2) continue;
                seenNames[h.Name] = k + 1;
                outList.Add(h);
                if (outList.Count >= max) break;
            }
            return outList;
        }

        // служебные места — сильно ниже пользовательских папок (игровые ресурсы, пакеты Python, плагины программ)
        private static readonly string[] Junk =
        {
            @"\AppData\", @"\ProgramData\", @"\Program Files", @"\steamapps\", @"\site-packages\", @"\.venv\", @"\venv\",
            @"\node_modules\", @"\.nuget\", @"\Windows\", @"\$", @"\SteamLibrary\", @"\Epic Games\", @"\.cache\",
        };

        private static int Penalty(string path)
        {
            foreach (var j in Junk) if (path.Contains(j, StringComparison.OrdinalIgnoreCase)) return 400;
            return 0;
        }

        // ---------- слежение за изменениями ----------

        private static bool Ignored(string path) =>
            path.StartsWith(WinDir, StringComparison.OrdinalIgnoreCase) || path.StartsWith(TempDir, StringComparison.OrdinalIgnoreCase)
            || SkipInside.Any(n => path.Contains("\\" + n + "\\", StringComparison.OrdinalIgnoreCase));

        private static void StartWatchers()
        {
            foreach (var root in Roots())
            {
                try
                {
                    var w = new FileSystemWatcher(root) { IncludeSubdirectories = true, NotifyFilter = NotifyFilters.FileName | NotifyFilters.DirectoryName, InternalBufferSize = 64 * 1024 };
                    w.Created += (_, e) => OnAdd(e.FullPath);
                    w.Deleted += (_, e) => OnRemove(e.FullPath);
                    w.Renamed += (_, e) => { OnRemove(e.OldFullPath); OnAdd(e.FullPath); };
                    w.Error += (_, __) => { _builtAt = DateTime.MinValue; };   // буфер переполнен — ближайшая проверка пересоберёт индекс
                    w.EnableRaisingEvents = true;
                    lock (Watchers) Watchers.Add(w);
                }
                catch (Exception ex) { Journal.Debug("files", "слежение за диском: " + ex.GetType().Name); }
            }
        }

        private static void OnAdd(string path)
        {
            if (Ignored(path)) return;
            Removed.TryRemove(path, out _);
            bool isDir = false;
            try { isDir = Directory.Exists(path); } catch { }
            Added[path] = isDir;
        }

        private static void OnRemove(string path)
        {
            if (Ignored(path)) return;
            Added.TryRemove(path, out _);
            Removed[path] = 0;
        }

        // ---------- кэш на диске ----------

        private static void SaveCache(Snap s)
        {
            try
            {
                Directory.CreateDirectory(Path.GetDirectoryName(CachePath)!);
                var tmp = CachePath + ".tmp";
                using (var fs = new FileStream(tmp, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 16))
                using (var w = new BinaryWriter(fs))
                {
                    w.Write(1); // версия формата
                    w.Write(s.UniqueCount);
                    for (int k = 0; k < s.UniqueCount; k++) w.Write(new string(s.Pool, s.Off[k], s.Off[k + 1] - s.Off[k]));
                    w.Write(s.Count);
                    for (int i = 0; i < s.Count; i++) { w.Write(s.NameId[i]); w.Write(s.Parent[i]); w.Write(s.Dir[i]); }
                }
                File.Move(tmp, CachePath, true);
            }
            catch (Exception ex) { Journal.Debug("files", "кэш индекса не сохранён: " + ex.GetType().Name); }
        }

        private static Snap LoadCache()
        {
            try
            {
                if (!File.Exists(CachePath)) return null;
                using var fs = new FileStream(CachePath, FileMode.Open, FileAccess.Read, FileShare.Read, 1 << 16);
                using var r = new BinaryReader(fs);
                if (r.ReadInt32() != 1) return null;
                int u = r.ReadInt32();
                var uniq = new List<string>(u);
                for (int i = 0; i < u; i++) uniq.Add(r.ReadString());
                int n = r.ReadInt32();
                var nameId = new int[n]; var parent = new int[n]; var dir = new bool[n];
                for (int i = 0; i < n; i++) { nameId[i] = r.ReadInt32(); parent[i] = r.ReadInt32(); dir[i] = r.ReadBoolean(); }
                return Snap.Make(uniq, nameId, parent, dir, n);
            }
            catch (Exception ex) { Journal.Debug("files", "кэш индекса не прочитан: " + ex.GetType().Name); return null; }
        }
    }
}
