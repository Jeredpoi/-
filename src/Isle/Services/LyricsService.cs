using System;
using System.Collections.Generic;
using System.Net.Http;
using System.Text.Json;
using System.Text.RegularExpressions;
using System.Threading.Tasks;

namespace Isle.Services
{
    public class LyricLine
    {
        public TimeSpan At; public string Text;
        /// <summary>Конец строки (если сервис его знает) и время начала каждого слова — для точного караоке.</summary>
        public TimeSpan? End;
        public List<LyricWord> Words;
        /// <summary>Строка второго голоса (дуэт, бэк-вокал) — в списке на «Главной» стоит справа, как в Spotify. Заполняет источник, если знает.</summary>
        public bool OppositeAligned;
        /// <summary>Бэк-вокал поверх строки (Spicy Lyrics: Background) — слоги со своим временем; null — нет.</summary>
        public List<LyricWord> BgWords;
        public string BgText;
    }

    public class LyricWord
    {
        public TimeSpan At; public string Text;
        /// <summary>Конец слова или слога, если сервис его знает (Spicy Lyrics); иначе — до начала следующего.</summary>
        public TimeSpan? End;
    }

    /// <summary>Синхронизированный текст песен с lrclib.net (бесплатно, без ключа).</summary>
    public static class LyricsService
    {
        private static readonly HttpClient Http = CreateClient();
        private static readonly Dictionary<string, List<LyricLine>> Cache = new();
        private static readonly Regex LineRx = new(@"^\[(\d+):(\d+(?:\.\d+)?)\](.*)$", RegexOptions.Compiled);

        private static HttpClient CreateClient()
        {
            // ответы lrclib теперь с разметкой по словам (lyricsfile) — в разы тяжелее; через VPN 10 с не хватало
            var c = Helpers.Net.Client(TimeSpan.FromSeconds(30));
            c.DefaultRequestHeaders.UserAgent.ParseAdd("Isle/0.1 (desktop island app)");
            return c;
        }

        /// <summary>Последний запрос упал из-за сети (а не «текста нет») — стоит повторить.</summary>
        public static bool LastFailed { get; private set; }
        public static int CacheCount => Cache.Count;   // для сводки [stats]

        public static async Task<List<LyricLine>> GetAsync(string artist, string title, TimeSpan duration)
        {
            if (string.IsNullOrWhiteSpace(title)) return null;
            title = CleanTitle(title);
            var key = artist + "|" + title;
            if (Cache.TryGetValue(key, out var cached)) return cached;
            List<LyricLine> result = null;
            try
            {
                var json = await SearchAsync(artist, title);
                using var doc = JsonDocument.Parse(json);
                JsonElement? best = null;
                double bestScore = double.MaxValue;
                foreach (var item in doc.RootElement.EnumerateArray())
                {
                    if (!item.TryGetProperty("syncedLyrics", out var s) || s.ValueKind != JsonValueKind.String) continue;
                    double dur = item.TryGetProperty("duration", out var d) && d.ValueKind == JsonValueKind.Number ? d.GetDouble() : 0;
                    double diff = duration > TimeSpan.Zero ? Math.Abs(dur - duration.TotalSeconds) : 0;
                    // текст с временем каждого слова — в приоритете, если длительность совпадает (±3 с)
                    bool words = item.TryGetProperty("hasWordSync", out var w) && w.ValueKind == JsonValueKind.True
                                 && item.TryGetProperty("lyricsfile", out var lf) && lf.ValueKind == JsonValueKind.String;
                    double score = diff - (words && diff <= 3 ? 1000 : 0);
                    if (score < bestScore) { bestScore = score; best = item; }
                }
                if (best.HasValue)
                {
                    var b = best.Value;
                    if (b.TryGetProperty("lyricsfile", out var lf) && lf.ValueKind == JsonValueKind.String
                        && b.TryGetProperty("hasWordSync", out var w) && w.ValueKind == JsonValueKind.True)
                        result = ParseLyricsFile(lf.GetString());
                    if (result == null || result.Count == 0) result = Parse(b.GetProperty("syncedLyrics").GetString());
                    Journal.Info("lyrics", "lrclib: " + (result?.Count ?? 0) + " строк, по словам: " + (result != null && result.Exists(l => l.Words != null) ? "да" : "нет"));
                }
            }
            catch (Exception ex)
            {
                // сеть или сервис упали — не запоминаем «нет текста», LyricsState попробует ещё раз
                Journal.Warn("lyrics", "текст не загрузился: " + (ex is TaskCanceledException ? "lrclib не ответил вовремя" : ex.Message));
                LastFailed = true;
                return null;
            }
            LastFailed = false;
            // название трека в журнал не пишем
            if (result == null) Journal.Info("lyrics", "текста в lrclib нет");
            if (Cache.Count >= 300) Cache.Clear(); // программа работает днями — не копим тексты всех песен подряд
            Cache[key] = result;
            return result;
        }

        public static List<LyricLine> Parse(string lrc)
        {
            var list = new List<LyricLine>();
            foreach (var raw in lrc.Split('\n'))
            {
                var m = LineRx.Match(raw.Trim());
                if (!m.Success) continue;
                var at = TimeSpan.FromMinutes(int.Parse(m.Groups[1].Value)) +
                         TimeSpan.FromSeconds(double.Parse(m.Groups[2].Value, System.Globalization.CultureInfo.InvariantCulture));
                list.Add(new LyricLine { At = at, Text = m.Groups[3].Value.Trim() });
            }
            return list;
        }

        /// <summary>
        /// Формат lrclib «lyricsfile» (YAML): строки с start_ms/end_ms и словами со start_ms. Читаем только эти поля,
        /// без библиотеки YAML: структура плоская и всегда одинаковая.
        /// </summary>
        public static List<LyricLine> ParseLyricsFile(string yaml)
        {
            try
            {
                var list = new List<LyricLine>();
                bool inLines = false;
                LyricLine line = null; LyricWord word = null;
                foreach (var raw in yaml.Replace("\r", "").Split('\n'))
                {
                    if (raw.Length == 0) continue;
                    int indent = raw.Length - raw.TrimStart(' ').Length;
                    var t = raw.Trim();
                    if (indent == 0 && !t.StartsWith("-")) { inLines = t == "lines:"; continue; }
                    if (!inLines) continue;
                    bool item = t.StartsWith("- ");
                    if (item) t = t.Substring(2);
                    int c = t.IndexOf(':');
                    if (c <= 0) continue;
                    string key = t.Substring(0, c).Trim(), val = t.Substring(c + 1).Trim();
                    if (indent == 0 && item) { line = new LyricLine { Text = "" }; word = null; list.Add(line); }
                    else if (indent >= 2 && item && line != null) { word = new LyricWord { Text = "" }; (line.Words ??= new List<LyricWord>()).Add(word); }
                    if (line == null) continue;
                    bool onWord = word != null && indent >= 2;
                    switch (key)
                    {
                        case "text": if (onWord) word.Text = Scalar(val); else line.Text = Scalar(val).Trim(); break;
                        case "start_ms": if (long.TryParse(val, out var ms)) { if (onWord) word.At = TimeSpan.FromMilliseconds(ms); else line.At = TimeSpan.FromMilliseconds(ms); } break;
                        case "end_ms": if (!onWord && long.TryParse(val, out var me)) line.End = TimeSpan.FromMilliseconds(me); break;
                    }
                }
                foreach (var l in list) if (l.Words != null && l.Words.Count == 0) l.Words = null;
                return list;
            }
            catch { return null; }
        }

        private static string Scalar(string v)
        {
            if (v.Length >= 2 && v[0] == '\'' && v[^1] == '\'') return v.Substring(1, v.Length - 2).Replace("''", "'");
            if (v.Length >= 2 && v[0] == '"' && v[^1] == '"')
            {
                try { return JsonSerializer.Deserialize<string>(v); } catch { return v.Substring(1, v.Length - 2); }
            }
            return v;
        }

        /// <summary>Время слов есть хотя бы у 80 % непустых строк.</summary>
        public static bool HasWords(List<LyricLine> lines)
        {
            if (lines == null) return false;
            int all = 0, words = 0;
            foreach (var l in lines)
            {
                if (string.IsNullOrWhiteSpace(l.Text)) continue;
                all++;
                if (l.Words != null && l.Words.Count > 0) words++;
            }
            return all > 0 && words >= all * 0.8;
        }

        private static string Norm(string t) => Regex.Replace((t ?? "").ToLowerInvariant(), @"[^\p{L}\p{N}]+", "");

        /// <summary>
        /// Одна ли это запись песни: у половины строк нашлось то же начало, и поют его почти одновременно (середина
        /// расхождений — до 0,7 с). Сверяем слова подряд, а не строки: источники по-разному режут текст на строки.
        /// Ремикс, концерт, версия с другим вступлением или чужая песня не пройдут.
        /// </summary>
        public static bool SameRecording(List<LyricLine> a, List<LyricLine> b)
        {
            if (a == null || b == null) return false;
            // весь текст b без пробелов и знаков и время начала каждого слова в нём
            var all = new System.Text.StringBuilder();
            var starts = new Dictionary<int, double>();
            foreach (var l in b)
            {
                if (l.Words == null || l.Words.Count == 0) { starts[all.Length] = l.At.TotalSeconds; all.Append(Norm(l.Text)); continue; }
                foreach (var w in l.Words) { starts.TryAdd(all.Length, w.At.TotalSeconds); all.Append(Norm(w.Text)); }
            }
            var text = all.ToString();
            var diffs = new List<double>();
            int total = 0;
            foreach (var l in a)
            {
                var t = Norm(l.Text);
                if (t.Length == 0) continue;
                total++;
                if (t.Length > 14) t = t.Substring(0, 14);
                // припев повторяется — берём ближайшее по времени место
                double best = double.MaxValue;
                for (int i = text.IndexOf(t, StringComparison.Ordinal); i >= 0; i = text.IndexOf(t, i + 1, StringComparison.Ordinal))
                    if (starts.TryGetValue(i, out var at)) best = Math.Min(best, Math.Abs(at - l.At.TotalSeconds));
                if (best < double.MaxValue) diffs.Add(best);
            }
            if (total == 0 || diffs.Count * 2 < total) return false;
            diffs.Sort();
            return diffs[diffs.Count / 2] <= 0.7;
        }

        private static async Task<string> SearchAsync(string artist, string title)
        {
            var url = "https://lrclib.net/api/search?track_name=" + Uri.EscapeDataString(title) +
                      (string.IsNullOrWhiteSpace(artist) ? "" : "&artist_name=" + Uri.EscapeDataString(CleanArtist(artist)));
            var sw = System.Diagnostics.Stopwatch.StartNew();
            var json = await Http.GetStringAsync(url);
            // по исполнителю ничего (у плеера бывает «Исполнитель — Topic», feat. и т. п.) — ищем общим запросом
            if (!json.Contains("syncedLyrics\":\"") && !string.IsNullOrWhiteSpace(artist))
                json = await Http.GetStringAsync("https://lrclib.net/api/search?q=" + Uri.EscapeDataString(CleanArtist(artist) + " " + title));
            Journal.Debug("lyrics", "поиск за " + sw.ElapsedMilliseconds + " мс, " + json.Length / 1024 + " КБ");
            return json;
        }

        /// <summary>
        /// Та же запись, что и reference (текст только со временем строк), но со временем каждого слова; null — не нашлась.
        /// Перебираем все варианты LRCLIB: под одним названием лежат и чужие песни, и версии с другим вступлением.
        /// </summary>
        public static async Task<List<LyricLine>> FindWordsAsync(string artist, string title, List<LyricLine> reference)
        {
            if (string.IsNullOrWhiteSpace(title)) return null;
            var json = await SearchAsync(artist, CleanTitle(title));
            // разбор — не в потоке интерфейса: вариантов бывает два десятка, каждый со своим текстом
            return await Task.Run(() =>
            {
                using var doc = JsonDocument.Parse(json);
                foreach (var item in doc.RootElement.EnumerateArray())
                {
                    if (!item.TryGetProperty("hasWordSync", out var w) || w.ValueKind != JsonValueKind.True) continue;
                    if (!item.TryGetProperty("lyricsfile", out var lf) || lf.ValueKind != JsonValueKind.String) continue;
                    var lines = ParseLyricsFile(lf.GetString());
                    if (HasWords(lines) && SameRecording(reference, lines)) return lines;
                }
                return null;
            });
        }

        private static string CleanTitle(string t)
        {
            t = Regex.Replace(t, @"\s*[\(\[](official|lyrics?|audio|video|mv|clip|hd|4k)[^\)\]]*[\)\]]", "", RegexOptions.IgnoreCase);
            return t.Trim();
        }

        private static string CleanArtist(string a)
        {
            a = Regex.Replace(a, @"\s*-\s*Topic$", "", RegexOptions.IgnoreCase);
            return a.Trim();
        }
    }
}

namespace Isle.Services
{
    /// <summary>Текст текущей песни — один на всё приложение (плеер на «Главной» и пилюля «С текстом»).</summary>
    public class LyricsState
    {
        public List<LyricLine> Lines { get; private set; }
        public string Key { get; private set; } = "";
        public bool Loading { get; private set; }
        /// <summary>Откуда текст: «Spicy Lyrics» или «LRCLIB» (пусто — текста нет). Для подписи на «Главной».</summary>
        public string Source { get; private set; } = "";
        public const string SourceSpicy = "Spicy Lyrics", SourceLrclib = "LRCLIB";
        /// <summary>Подпись для текста из Spicy Lyrics (провайдер, автор и составитель синхронизации); иначе null.</summary>
        public SpicyLyrics.Credit Credit { get; private set; }
        public event Action Changed;

        private readonly MediaService _media;
        /// <summary>Трек, для которого Spicy ещё стоит переспросить (Spotify не совпал с Windows), и сколько раз уже спросили.</summary>
        private string _spicyRetryKey;
        private int _spicyRetries;
        private bool _spicyBusy, _wasPlaying;
        /// <summary>Трек, для которого загрузка уже закончилась «текста нет» (не из-за сети) — повторно не ищем.</summary>
        private string _doneKey;

        public LyricsState(MediaService media)
        {
            _media = media;
            media.TrackChanged += m => _ = LoadAsync(m);
            media.Changed += OnMediaChanged;
        }

        /// <summary>Пауза сменилась на «играет» — Spotify Web API к этому моменту уже знает трек: переспросим Spicy.</summary>
        private void OnMediaChanged()
        {
            var m = _media.Current;
            bool playing = m != null && m.IsPlaying;
            if (playing && !_wasPlaying && _spicyRetryKey != null && _spicyRetryKey == m.Artist + "|" + m.Title)
                _ = RetrySpicyAsync(m, _spicyRetryKey, "трек заиграл");
            _wasPlaying = playing;
        }

        /// <summary>Загрузить текст текущего трека заново (например, вставили ключ Spicy Lyrics).</summary>
        public void Reload()
        {
            Key = null;
            Loading = false;
            _doneKey = null;
            _ = LoadAsync(_media.Current);
        }

        public async Task LoadAsync(MediaInfo m)
        {
            if (!AppSettings.Current.LyricsEnabled || m == null || string.IsNullOrEmpty(m.Title)) { Set(null, ""); return; }
            var key = m.Artist + "|" + m.Title;
            // TrackChanged приходит для того же трека ещё раз (догрузилась обложка, перепроверка через 0,8 с): у трека
            // без текста это запускало поиск заново — лишний запрос к Spicy (лимит), сброс счётчика повторов и мигание
            // «Ищу текст песни…» в колонке
            if (key == Key && (Lines != null || Loading || key == _doneKey)) return;
            Key = key;
            Lines = null;
            Loading = true;
            _spicyRetryKey = null;
            _spicyRetries = 0;
            Changed?.Invoke();

            // привязан Spotify и играет именно он — сначала Spicy Lyrics (по слогам); любая неудача — LRCLIB как раньше
            SpicyLyrics.Result spicy = null;
            if (SpicyLyrics.Available)
            {
                try { spicy = await SpicyLyrics.TryGetAsync(m); } catch { spicy = null; }
                if (key != Key) return;
                if (spicy?.Outcome == SpicyLyrics.Outcome.Ok && spicy.Lines != null) { SetSpicy(m, spicy, key); return; }
                // сразу после смены трека (особенно на паузе) Spotify Web API ещё отдаёт прошлую песню —
                // пока показываем LRCLIB, а Spicy переспрашиваем через 3 и 8 с и когда трек заиграет
                if (spicy?.Outcome == SpicyLyrics.Outcome.NoMatch)
                {
                    _spicyRetryKey = key;
                    _ = ScheduleSpicyRetriesAsync(m, key);
                }
            }

            var lyr = await LyricsService.GetAsync(m.Artist, m.Title, m.Duration);
            // сеть подвела — ещё две попытки с паузой, пока играет тот же трек
            for (int attempt = 0; lyr == null && LyricsService.LastFailed && attempt < 2 && key == Key; attempt++)
            {
                await Task.Delay(TimeSpan.FromSeconds(6 * (attempt + 1)));
                if (key != Key) return;
                lyr = await LyricsService.GetAsync(m.Artist, m.Title, m.Duration);
            }
            if (key != Key) return;
            if (Source == SourceSpicy && Lines != null) return; // пока ждали LRCLIB, повтор Spicy уже подставил текст
            Loading = false;
            Set(lyr, key, SourceLrclib);
            _doneKey = lyr == null && LyricsService.LastFailed ? null : key; // сеть подвела — при следующем поводе попробуем снова
            if (spicy?.Outcome == SpicyLyrics.Outcome.Queued) _ = RetryQueuedAsync(m, key);
        }

        /// <summary>
        /// Spicy Lyrics поставил трек в очередь (503): пока показан LRCLIB, через 20 с спрашиваем ещё один раз.
        /// Пришёл текст и трек тот же — подменяем.
        /// </summary>
        private async Task RetryQueuedAsync(MediaInfo m, string key)
        {
            await Task.Delay(TimeSpan.FromSeconds(20));
            if (key != Key || Loading) return;
            SpicyLyrics.Result r;
            try { r = await SpicyLyrics.TryGetAsync(m, retryQueued: true); } catch { return; }
            if (key != Key || Loading) return;
            if (r?.Outcome == SpicyLyrics.Outcome.Ok && r.Lines != null) SetSpicy(m, r, key);
        }

        private async Task ScheduleSpicyRetriesAsync(MediaInfo m, string key)
        {
            await Task.Delay(TimeSpan.FromSeconds(3));
            await RetrySpicyAsync(m, key, "через 3 с");
            await Task.Delay(TimeSpan.FromSeconds(5));
            await RetrySpicyAsync(m, key, "через 8 с");
        }

        /// <summary>
        /// Ещё раз спросить Spicy Lyrics, пока играет тот же трек. Получилось — подменяем строки (LRCLIB → Spicy).
        /// Не больше 4 попыток на трек.
        /// </summary>
        private async Task RetrySpicyAsync(MediaInfo m, string key, string why)
        {
            if (key != Key || _spicyRetryKey != key || _spicyBusy) return;
            if (++_spicyRetries > 4) { _spicyRetryKey = null; return; }
            if (!SpotifyAuth.IsLinked || !SpotifyAuth.IsSpotifyApp(m.SourceAppId)) { _spicyRetryKey = null; return; }
            _spicyBusy = true;
            SpicyLyrics.Result r;
            try
            {
                Journal.Info("lyrics", "Spicy: повтор (" + why + ")");
                r = await SpicyLyrics.TryGetAsync(m);
            }
            catch { r = null; }
            finally { _spicyBusy = false; }
            if (key != Key || _spicyRetryKey != key) return;
            switch (r?.Outcome)
            {
                case SpicyLyrics.Outcome.Ok when r.Lines != null:
                    _spicyRetryKey = null;
                    Journal.Info("lyrics", "Spicy: текст нашёлся со второй попытки — заменяю " + (string.IsNullOrEmpty(Source) ? "пустой" : Source));
                    SetSpicy(m, r, key);
                    break;
                case SpicyLyrics.Outcome.NoMatch:
                    break; // ждём следующего повода
                case SpicyLyrics.Outcome.Queued:
                    _spicyRetryKey = null;
                    _ = RetryQueuedAsync(m, key);
                    break;
                default:
                    _spicyRetryKey = null; // текста у Spicy нет или сервис на паузе — остаётся LRCLIB
                    break;
            }
        }

        /// <summary>
        /// Показать текст Spicy Lyrics. Если в нём время есть только у строк (так бывает у Apple Music), ищем ту же песню
        /// с временем каждого слова в LRCLIB и подменяем, когда это точно та же запись.
        /// </summary>
        private void SetSpicy(MediaInfo m, SpicyLyrics.Result r, string key)
        {
            Set(r.Lines, key, SourceSpicy, r.Credit);
            if (!LyricsService.HasWords(r.Lines)) _ = UpgradeToWordsAsync(m, r.Lines, key);
        }

        private async Task UpgradeToWordsAsync(MediaInfo m, List<LyricLine> shown, string key)
        {
            List<LyricLine> words;
            try { words = await LyricsService.FindWordsAsync(m.Artist, m.Title, shown); }
            catch (Exception ex) { Journal.Warn("lyrics", "время слов не загрузилось: " + ex.GetType().Name); return; }
            // пока искали, трек сменился или текст уже заменили
            if (key != Key || !ReferenceEquals(Lines, shown)) return;
            bool ok = words != null;
            Journal.Info("lyrics", "у Spicy нет времени слов, LRCLIB: " + (ok ? "беру по словам" : "подходящего нет, подсвечиваю строками"));
            if (ok) Set(words, key, SourceLrclib);
        }

        private void Set(List<LyricLine> lines, string key, string source = "", SpicyLyrics.Credit credit = null)
        {
            Lines = lines;
            Source = lines == null || lines.Count == 0 ? "" : source;
            Credit = Source == SourceSpicy ? credit : null;
            Key = key;
            Loading = false;
            Changed?.Invoke();
        }

        public int IndexAt(TimeSpan pos) => Lines == null ? -1 : Lines.FindLastIndex(l => l.At <= pos + TimeSpan.FromMilliseconds(250));

        public string LineAt(TimeSpan pos)
        {
            int i = IndexAt(pos);
            if (i < 0 || Lines == null) return "";
            var t = Lines[i].Text;
            return t.Length == 0 ? "♪" : t;
        }
    }
}
