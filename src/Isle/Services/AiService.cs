using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;

namespace Isle.Services
{
    public class ChatMessage
    {
        public string Role { get; set; } // user | assistant
        public string Text { get; set; }
        public bool IsUser => Role == "user";
        /// <summary>Вложения: картинки (копии в папке чата) и файлы — путями.</summary>
        public List<string> Attachments { get; set; }
        [System.Text.Json.Serialization.JsonIgnore]
        public List<System.Windows.Media.ImageSource> Thumbs => Attachments?.Where(ChatFiles.IsImage).Select(ChatFiles.Thumb).Where(t => t != null).ToList();
        [System.Text.Json.Serialization.JsonIgnore]
        public bool HasThumbs => Attachments?.Any(ChatFiles.IsImage) == true;
        /// <summary>Действие, которое ждёт подтверждения пользователя (кнопка «Выполнить»).</summary>
        public AiAction Pending { get; set; }
        public bool HasPending => Pending != null;
        public string PendingLabel => Pending?.Label ?? "";
        /// <summary>Клоди у ответа — в разной позе: машет, радуется, думает, подмигивает… (по тексту ответа, стабильно).</summary>
        [System.Text.Json.Serialization.JsonIgnore]
        public System.Windows.Media.ImageSource Avatar => Helpers.Character.AvatarFor(Text);
    }

    public class AiPreset
    {
        public string Id, Title, BaseUrl, Model, KeyUrl, Note;
        public bool Free;
    }

    /// <summary>
    /// Чат с ИИ: Anthropic (Claude) или любой OpenAI-совместимый сервис (Groq, Gemini, OpenRouter, Polza.ai, OpenAI, Ollama…).
    /// Ключ хранится только у пользователя в %AppData%\Isle\settings.json, зашифрованным.
    /// </summary>
    public static class AiService
    {
        private static readonly HttpClient Http = Helpers.Net.Client(TimeSpan.FromSeconds(120));

        public static readonly AiPreset[] Presets =
        {
            new() { Id = "groq", Title = "Groq", Free = true, BaseUrl = "https://api.groq.com/openai/v1", Model = "llama-3.3-70b-versatile",
                    KeyUrl = "https://console.groq.com/keys", Note = "Бесплатно, без карты, очень быстро. Тот же ключ подходит для голоса в текст." },
            new() { Id = "gemini", Title = "Google Gemini", Free = true, BaseUrl = "https://generativelanguage.googleapis.com/v1beta/openai", Model = "gemini-2.5-flash",
                    KeyUrl = "https://aistudio.google.com/apikey", Note = "Бесплатный лимит, хорошо понимает русский." },
            new() { Id = "openrouter", Title = "OpenRouter", Free = true, BaseUrl = "https://openrouter.ai/api/v1", Model = "meta-llama/llama-3.3-70b-instruct:free",
                    KeyUrl = "https://openrouter.ai/keys", Note = "Сотни моделей через один ключ, есть бесплатные (с пометкой :free)." },
            new() { Id = "polza", Title = "Polza.ai", BaseUrl = "https://polza.ai/api/v1", Model = "openai/gpt-4o-mini",
                    KeyUrl = "https://polza.ai",
                    Note = "Российский сервис: сотни моделей (GPT, Claude, Gemini, DeepSeek…) через один ключ, оплата в рублях, без VPN. Тот же ключ подходит для голоса в текст." },
            new() { Id = "openai", Title = "OpenAI", BaseUrl = "https://api.openai.com/v1", Model = "gpt-4o-mini",
                    KeyUrl = "https://platform.openai.com/api-keys", Note = "Платно, по факту использования." },
            new() { Id = "anthropic", Title = "Claude", BaseUrl = "https://api.anthropic.com/v1", Model = "claude-haiku-5-5",
                    KeyUrl = "https://console.anthropic.com/settings/keys", Note = "Модели Claude от Anthropic. Платно, по факту использования." },
            new() { Id = "ollama", Title = "Ollama (на этом ПК)", Free = true, BaseUrl = "http://localhost:11434/v1", Model = "llama3.2",
                    KeyUrl = "https://ollama.com/download", Note = "Модель работает прямо на компьютере, ключ не нужен." },
        };

        public static AiPreset Preset(string id) => Presets.FirstOrDefault(p => p.Id == id);

        private static string SystemPrompt => BasePrompt + AiActions.Prompt;
        private const string BasePrompt =
            "Ты — помощник, встроенный в панель Isle на рабочем столе Windows. Отвечай кратко и по делу, на языке пользователя. " +
            "Используй простой текст без лишней разметки. " +
            "Учитывай весь разговор: короткая реплика — продолжение предыдущего вопроса. Если пользователь спросил «столица Италии», " +
            "а потом пишет просто «Германия», он спрашивает столицу Германии — ответь так же коротко (например: «Берлин»), а не рассказывай про страну. " +
            "Так же с «а для 7?», «а если в евро?», «а завтра?» — подставляй новое значение в прошлый вопрос и отвечай в том же формате.";

        public static event Action<bool> BusyChanged;

        /// <summary>
        /// Расставляет знаки препинания и заглавные буквы в надиктованном тексте, не меняя слов.
        /// Если ключа нет или сервис не ответил — возвращает текст как есть.
        /// </summary>
        public static async Task<string> PunctuateAsync(string text)
        {
            var s = AppSettings.Current;
            if (string.IsNullOrWhiteSpace(text) || text.Length > 4000) return text;
            if (string.IsNullOrWhiteSpace(s.AiKey) && s.AiPreset != "ollama") return text;
            const string sys = "Ты корректор. Расставь знаки препинания и заглавные буквы в тексте пользователя. " +
                               "Не меняй, не добавляй и не убирай слова, не переводи, не отвечай на текст. Верни только исправленный текст.";
            try
            {
                using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(12));
                string result;
                if (s.AiProvider == "anthropic")
                {
                    var body = new { model = s.AiModel, max_tokens = 600, system = sys, messages = new[] { new { role = "user", content = text } } };
                    using var req = new HttpRequestMessage(HttpMethod.Post, "https://api.anthropic.com/v1/messages");
                    AddAuth(req, "anthropic", s.AiKey);
                    req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
                    using var resp = await Http.SendAsync(req, cts.Token);
                    if (!resp.IsSuccessStatusCode) return text;
                    using var doc = JsonDocument.Parse(await resp.Content.ReadAsStringAsync(cts.Token));
                    result = string.Concat(doc.RootElement.GetProperty("content").EnumerateArray()
                        .Where(b => b.TryGetProperty("type", out var t) && t.GetString() == "text").Select(b => b.GetProperty("text").GetString()));
                }
                else
                {
                    var body = new { model = s.AiModel, max_tokens = 600, temperature = 0, messages = new object[] { new { role = "system", content = sys }, new { role = "user", content = text } } };
                    using var req = new HttpRequestMessage(HttpMethod.Post, s.AiBaseUrl.TrimEnd('/') + "/chat/completions");
                    AddAuth(req, "openai", s.AiKey);
                    req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
                    using var resp = await Http.SendAsync(req, cts.Token);
                    if (!resp.IsSuccessStatusCode) return text;
                    using var doc = JsonDocument.Parse(await resp.Content.ReadAsStringAsync(cts.Token));
                    result = doc.RootElement.GetProperty("choices")[0].GetProperty("message").GetProperty("content").GetString() ?? "";
                }
                result = StripThinking(result).Trim('"', '«', '»');
                // защита: если модель «переписала» текст (сильно другая длина) — берём оригинал
                return result.Length > 0 && Math.Abs(result.Length - text.Length) < text.Length * 0.35 + 12 ? result : text;
            }
            catch { return text; }
        }

        /// <summary>
        /// Короткое название разговора (2–5 слов) по первому вопросу и ответу — для «Истории» чатов.
        /// null — нет ключа, сервис не ответил или вернул что-то странное (тогда остаётся первое сообщение).
        /// </summary>
        public static async Task<string> TitleAsync(string question, string answer)
        {
            const string sys = "Придумай короткое название для разговора: 2–5 слов, на языке вопроса, с заглавной буквы, " +
                               "без кавычек, точки в конце и эмодзи. Название передаёт суть, а не пересказывает вопрос. " +
                               "Примеры: «Столицы стран Европы», «Подсчёт синуса и степеней», «Рецепт блинов». Верни только название.";
            var user = "Вопрос: " + (question.Length > 600 ? question.Substring(0, 600) : question)
                     + "\nОтвет: " + ((answer ?? "").Length > 400 ? answer.Substring(0, 400) : answer);
            var t = await QuickAsync(sys, user, 40, 10);
            if (string.IsNullOrWhiteSpace(t)) return null;
            t = t.Split('\n')[0].Trim().Trim('"', '«', '»', '.', ' ', '*', '#');
            if (t.Length < 2 || t.Length > 60) return null;
            return t;
        }

        /// <summary>Один короткий запрос «система + пользователь» без истории. null при любой ошибке.</summary>
        private static async Task<string> QuickAsync(string sys, string user, int maxTokens, int timeoutSec)
        {
            var s = AppSettings.Current;
            if (string.IsNullOrWhiteSpace(s.AiKey) && s.AiPreset != "ollama") return null;
            try
            {
                using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(timeoutSec));
                if (s.AiProvider == "anthropic")
                {
                    var body = new { model = s.AiModel, max_tokens = maxTokens, system = sys, messages = new[] { new { role = "user", content = user } } };
                    using var req = new HttpRequestMessage(HttpMethod.Post, "https://api.anthropic.com/v1/messages");
                    AddAuth(req, "anthropic", s.AiKey);
                    req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
                    using var resp = await Http.SendAsync(req, cts.Token);
                    if (!resp.IsSuccessStatusCode) return null;
                    using var doc = JsonDocument.Parse(await resp.Content.ReadAsStringAsync(cts.Token));
                    return StripThinking(string.Concat(doc.RootElement.GetProperty("content").EnumerateArray()
                        .Where(b => b.TryGetProperty("type", out var t) && t.GetString() == "text").Select(b => b.GetProperty("text").GetString())));
                }
                else
                {
                    var body = new { model = s.AiModel, max_tokens = maxTokens, temperature = 0.3, messages = new object[] { new { role = "system", content = sys }, new { role = "user", content = user } } };
                    using var req = new HttpRequestMessage(HttpMethod.Post, s.AiBaseUrl.TrimEnd('/') + "/chat/completions");
                    AddAuth(req, "openai", s.AiKey);
                    req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
                    using var resp = await Http.SendAsync(req, cts.Token);
                    if (!resp.IsSuccessStatusCode) return null;
                    using var doc = JsonDocument.Parse(await resp.Content.ReadAsStringAsync(cts.Token));
                    return StripThinking(doc.RootElement.GetProperty("choices")[0].GetProperty("message").GetProperty("content").GetString() ?? "");
                }
            }
            catch { return null; }
        }

        public static async Task<string> AskAsync(IReadOnlyList<ChatMessage> history, CancellationToken ct = default)
        {
            var s = AppSettings.Current;
            if (string.IsNullOrWhiteSpace(s.AiKey) && s.AiPreset != "ollama")
                return "Нужен API-ключ: открой Настройки → ИИ, выбери сервис (например, бесплатный Groq), вставь ключ и нажми «Проверить».";
            BusyChanged?.Invoke(true);
            var sw = System.Diagnostics.Stopwatch.StartNew();
            Journal.Info("ai", "запрос: сервис " + s.AiPreset + ", модель " + s.AiModel + ", сообщений " + history.Count
                + ", последнее " + (history.Count > 0 ? history[^1].Text?.Length ?? 0 : 0) + " симв."); // текст переписки в журнал не пишем
            try
            {
                var answer = s.AiProvider == "anthropic"
                    ? await AnthropicAsync(history, s.AiKey, s.AiModel, ct)
                    : await OpenAiAsync(history, s.AiBaseUrl, s.AiKey, s.AiModel, ct);
                Journal.Info("ai", "ответ за " + sw.ElapsedMilliseconds + " мс: " + (answer?.Length ?? 0) + " симв.");
                return answer;
            }
            catch (Exception ex) { Journal.Error("ai", "ошибка за " + sw.ElapsedMilliseconds + " мс: " + ex.Message); throw; }
            finally { BusyChanged?.Invoke(false); }
        }

        /// <summary>Проверка ключа и модели одним коротким запросом.</summary>
        public static async Task<string> TestAsync(string preset, string baseUrl, string key, string model)
        {
            var hist = new List<ChatMessage> { new() { Role = "user", Text = "Ответь одним словом: работает?" } };
            try
            {
                var r = preset == "anthropic" ? await AnthropicAsync(hist, key, model, default) : await OpenAiAsync(hist, baseUrl, key, model, default);
                return r.StartsWith("Ошибка") ? r : "Работает: «" + Trim(r, 60) + "»";
            }
            catch (Exception ex) { return "Ошибка: " + ex.Message; }
        }

        /// <summary>Список моделей, которые доступны этому ключу.</summary>
        public static async Task<List<string>> ModelsAsync(string preset, string baseUrl, string key)
        {
            var url = (preset == "anthropic" ? "https://api.anthropic.com/v1" : baseUrl.TrimEnd('/')) + "/models";
            using var req = new HttpRequestMessage(HttpMethod.Get, url);
            AddAuth(req, preset, key);
            using var resp = await Http.SendAsync(req);
            var json = await resp.Content.ReadAsStringAsync();
            using var doc = ParseOrThrow(json, (int)resp.StatusCode);
            if (!resp.IsSuccessStatusCode) throw new Exception(ErrorText(doc.RootElement, (int)resp.StatusCode));
            var list = new List<string>();
            if (doc.RootElement.TryGetProperty("data", out var data))
                foreach (var m in data.EnumerateArray())
                    if (m.TryGetProperty("id", out var id))
                    {
                        list.Add(id.GetString());
                        // видит ли модель картинки — если сервис это сообщает (OpenRouter, Polza: architecture.input_modalities)
                        if (ChatFiles.VisionFromModel(m) is bool v) ChatFiles.RememberVision(preset, (id.GetString() ?? "").Replace("models/", ""), v);
                    }
            return list.Where(x => !string.IsNullOrEmpty(x)).Select(x => x.StartsWith("models/") ? x.Substring(7) : x).OrderBy(x => x).ToList();
        }

        private static void AddAuth(HttpRequestMessage req, string preset, string key)
        {
            if (string.IsNullOrWhiteSpace(key)) return;
            if (preset == "anthropic")
            {
                req.Headers.Add("x-api-key", key.Trim());
                req.Headers.Add("anthropic-version", "2023-06-01");
            }
            else req.Headers.Add("Authorization", "Bearer " + key.Trim());
        }

        private static async Task<string> AnthropicAsync(IReadOnlyList<ChatMessage> history, string key, string model, CancellationToken ct)
        {
            var body = new
            {
                model = string.IsNullOrWhiteSpace(model) ? "claude-haiku-5-5" : model,
                max_tokens = 2048,
                system = SystemPrompt,
                messages = history.Select((m, i) => new { role = m.Role, content = ChatFiles.AnthropicContent(m, ChatFiles.SendImages(history, i)) }).ToArray()
            };
            using var req = new HttpRequestMessage(HttpMethod.Post, "https://api.anthropic.com/v1/messages");
            AddAuth(req, "anthropic", key);
            req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
            using var resp = await Http.SendAsync(req, ct);
            var json = await resp.Content.ReadAsStringAsync(ct);
            CheckLimits(resp);
            using var doc = ParseOrThrow(json, (int)resp.StatusCode);
            if (!resp.IsSuccessStatusCode) return "Ошибка: " + ErrorText(doc.RootElement, (int)resp.StatusCode);
            var sb = new StringBuilder();
            foreach (var block in doc.RootElement.GetProperty("content").EnumerateArray())
                if (block.TryGetProperty("type", out var t) && t.GetString() == "text")
                    sb.Append(block.GetProperty("text").GetString());
            return sb.ToString().Trim();
        }

        private static async Task<string> OpenAiAsync(IReadOnlyList<ChatMessage> history, string baseUrl, string key, string model, CancellationToken ct)
        {
            var msgs = new List<object> { new { role = "system", content = SystemPrompt } };
            // весь разговор, пока он помещается в ~14 тыс. символов (бесплатным тарифам вроде Groq важен размер запроса);
            // если сервис всё равно скажет «слишком много» — ниже история укоротится автоматически
            var fitted = Fit(history, 14000);
            msgs.AddRange(fitted.Select((m, i) => (object)new { role = m.Role, content = ChatFiles.OpenAiContent(m, ChatFiles.SendImages(fitted, i)) }));
            int maxTokens = 800;
            string json = null;
            for (int attempt = 0; attempt < 3; attempt++)
            {
                var body = new { model, messages = msgs, max_tokens = maxTokens };
                using var req = new HttpRequestMessage(HttpMethod.Post, baseUrl.TrimEnd('/') + "/chat/completions");
                AddAuth(req, "openai", key);
                req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
                using var resp = await Http.SendAsync(req, ct);
                json = await resp.Content.ReadAsStringAsync(ct);
                CheckLimits(resp);
                if (resp.IsSuccessStatusCode) break;
                using var err = ParseOrThrow(json, (int)resp.StatusCode);
                var text = ErrorText(err.RootElement, (int)resp.StatusCode);
                // «Request too large … Limit 1000, Requested 2048» — повторяем с меньшим ответом
                var lim = System.Text.RegularExpressions.Regex.Match(text, @"Limit\s+(\d+)");
                if (attempt < 2 && (text.Contains("max_tokens") || text.Contains("too large") || text.Contains("Limit")) && lim.Success)
                {
                    maxTokens = Math.Max(150, int.Parse(lim.Groups[1].Value) - 150);
                    if (msgs.Count > 5) msgs.RemoveRange(1, Math.Min(msgs.Count - 5, 6)); // и укорачиваем историю
                    continue;
                }
                return "Ошибка: " + text;
            }
            using var doc = ParseOrThrow(json, 200);
            var content = doc.RootElement.GetProperty("choices")[0].GetProperty("message").GetProperty("content").GetString() ?? "";
            return StripThinking(content);
        }

        /// <summary>
        /// Некоторые модели (qwen, deepseek-r1) присылают рассуждения в &lt;think&gt;…&lt;/think&gt; — пользователю они не нужны.
        /// Если ответ обрезан лимитом, закрывающего тега нет — тогда убираем всё от &lt;think&gt; до конца.
        /// </summary>
        public static string StripThinking(string content)
        {
            content = System.Text.RegularExpressions.Regex.Replace(content ?? "", @"<think>[\s\S]*?</think>", "");
            int open = content.IndexOf("<think>", StringComparison.Ordinal);
            if (open >= 0) content = content.Substring(0, open);
            return content.Trim();
        }

        /// <summary>Разбор ответа сервиса. Вместо JSON иногда приходит HTML-страница (блокировка, VPN, сбой) — даём понятную ошибку.</summary>
        private static JsonDocument ParseOrThrow(string json, int code)
        {
            try { return JsonDocument.Parse(json); }
            catch (JsonException)
            {
                throw new Exception(code == 403 || code == 451
                    ? "сервис недоступен из твоей страны — включи VPN или выбери другой (HTTP " + code + ")"
                    : "сервис ответил не JSON (HTTP " + code + ") — возможно, он перегружен или нужен VPN");
            }
        }

        public static string ErrorText(JsonElement root, int code)
        {
            try
            {
                if (root.ValueKind == JsonValueKind.Array && root.GetArrayLength() > 0) root = root[0];
                if (root.TryGetProperty("error", out var e))
                {
                    if (e.ValueKind == JsonValueKind.String) return e.GetString();
                    if (e.TryGetProperty("message", out var m)) return m.GetString();
                }
            }
            catch { }
            return code == 401 ? "неверный ключ (HTTP 401)" : code == 403 ? "доступ запрещён — возможно, сервис недоступен в вашей стране, попробуйте VPN (HTTP 403)" : "HTTP " + code;
        }

        /// <summary>Последние реплики разговора, которые помещаются в бюджет символов (первая всегда от пользователя).</summary>
        public static List<ChatMessage> Fit(IReadOnlyList<ChatMessage> history, int budget)
        {
            int start = history.Count, total = 0;
            while (start > 0 && (total + (history[start - 1].Text?.Length ?? 0) <= budget || start == history.Count))
            {
                start--;
                total += history[start].Text?.Length ?? 0;
            }
            while (start < history.Count - 1 && history[start].Role != "user") start++;
            return history.Skip(start).ToList();
        }

        private static DateTime _limitWarned = DateTime.MinValue;

        /// <summary>
        /// Предупреждение о лимитах: сервисы присылают, сколько запросов/токенов осталось (Groq, OpenAI, Anthropic, OpenRouter).
        /// Когда почти кончилось или уже кончилось (HTTP 429) — плашка в острове, не чаще раза в 10 минут.
        /// </summary>
        public static void CheckLimits(HttpResponseMessage resp)
        {
            try
            {
                string H(string name) => resp.Headers.TryGetValues(name, out var v) ? v.FirstOrDefault() : null;
                string title = null, sub = null;
                if ((int)resp.StatusCode == 429)
                {
                    var retry = resp.Headers.RetryAfter?.Delta;
                    title = "Лимит ИИ закончился";
                    sub = retry is { } r && r.TotalSeconds > 0
                        ? "Сервис снова ответит через " + (r.TotalMinutes >= 1 ? Math.Ceiling(r.TotalMinutes) + " мин" : Math.Ceiling(r.TotalSeconds) + " с")
                        : "Подожди немного или выбери другую модель в настройках ИИ";
                }
                else
                {
                    foreach (var (rem, lim, what) in new[]
                    {
                        ("x-ratelimit-remaining-requests", "x-ratelimit-limit-requests", "запросов"),
                        ("x-ratelimit-remaining-tokens", "x-ratelimit-limit-tokens", "токенов"),
                        ("anthropic-ratelimit-requests-remaining", "anthropic-ratelimit-requests-limit", "запросов"),
                        ("anthropic-ratelimit-tokens-remaining", "anthropic-ratelimit-tokens-limit", "токенов"),
                        ("x-ratelimit-remaining", "x-ratelimit-limit", "запросов"),
                    })
                    {
                        if (!double.TryParse(H(rem), System.Globalization.NumberStyles.Any, System.Globalization.CultureInfo.InvariantCulture, out var left)
                            || !double.TryParse(H(lim), System.Globalization.NumberStyles.Any, System.Globalization.CultureInfo.InvariantCulture, out var max) || max <= 0) continue;
                        if (left / max <= 0.1)
                        {
                            title = "Лимит ИИ почти закончился";
                            sub = "Осталось " + Math.Max(0, left).ToString("0") + " из " + max.ToString("0") + " " + what;
                            break;
                        }
                    }
                }
                if (title == null || DateTime.Now - _limitWarned < TimeSpan.FromMinutes(10)) return;
                _limitWarned = DateTime.Now;
                System.Windows.Application.Current?.Dispatcher.InvokeAsync(() =>
                    ToastBus.Show(new Toast { Title = title, Subtitle = sub, Icon = Icons.Info, ReplaceKey = "ai-limit", Important = true, Duration = TimeSpan.FromSeconds(6) }));
            }
            catch { }
        }

        /// <summary>
        /// Переписать текст по просьбе («сделай официальнее», «исправь ошибки», «переведи на английский»).
        /// Возвращает только готовый текст; при ошибке бросает исключение с понятным текстом.
        /// </summary>
        public static async Task<string> RewriteAsync(string request, string text)
        {
            var s = AppSettings.Current;
            if (string.IsNullOrWhiteSpace(s.AiKey) && s.AiPreset != "ollama") throw new Exception("нужен API-ключ: Настройки → ИИ");
            const string sys = "Ты редактор текста. Пользователь даёт текст и просьбу, что с ним сделать (сделать официальнее, исправить ошибки, " +
                               "сократить, перевести и т. п.). Выполни просьбу и верни ТОЛЬКО итоговый текст — без кавычек, пояснений и вступлений. " +
                               "Сохраняй язык текста, если не просят перевести.";
            var user = "Просьба: " + request + "\n\nТекст:\n" + text;
            BusyChanged?.Invoke(true);
            try
            {
                using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(40));
                string result;
                if (s.AiProvider == "anthropic")
                {
                    var body = new { model = s.AiModel, max_tokens = 2000, system = sys, messages = new[] { new { role = "user", content = user } } };
                    using var req = new HttpRequestMessage(HttpMethod.Post, "https://api.anthropic.com/v1/messages");
                    AddAuth(req, "anthropic", s.AiKey);
                    req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
                    using var resp = await Http.SendAsync(req, cts.Token);
                    CheckLimits(resp);
                    using var doc = ParseOrThrow(await resp.Content.ReadAsStringAsync(cts.Token), (int)resp.StatusCode);
                    if (!resp.IsSuccessStatusCode) throw new Exception(ErrorText(doc.RootElement, (int)resp.StatusCode));
                    result = string.Concat(doc.RootElement.GetProperty("content").EnumerateArray()
                        .Where(b => b.TryGetProperty("type", out var t) && t.GetString() == "text").Select(b => b.GetProperty("text").GetString()));
                }
                else
                {
                    var body = new { model = s.AiModel, max_tokens = 2000, temperature = 0.3, messages = new object[] { new { role = "system", content = sys }, new { role = "user", content = user } } };
                    using var req = new HttpRequestMessage(HttpMethod.Post, s.AiBaseUrl.TrimEnd('/') + "/chat/completions");
                    AddAuth(req, "openai", s.AiKey);
                    req.Content = new StringContent(JsonSerializer.Serialize(body), Encoding.UTF8, "application/json");
                    using var resp = await Http.SendAsync(req, cts.Token);
                    CheckLimits(resp);
                    using var doc = ParseOrThrow(await resp.Content.ReadAsStringAsync(cts.Token), (int)resp.StatusCode);
                    if (!resp.IsSuccessStatusCode) throw new Exception(ErrorText(doc.RootElement, (int)resp.StatusCode));
                    result = doc.RootElement.GetProperty("choices")[0].GetProperty("message").GetProperty("content").GetString() ?? "";
                }
                result = StripThinking(result).Trim().Trim('"', '«', '»').Trim();
                if (result.Length == 0) throw new Exception("ИИ вернул пустой текст");
                return result;
            }
            catch (OperationCanceledException) { throw new Exception("сервис не ответил вовремя"); }
            finally { BusyChanged?.Invoke(false); }
        }

        private static string Trim(string s, int n) => s.Length > n ? s.Substring(0, n) + "…" : s;
    }
}

namespace Isle.Services
{
    public class ChatSession
    {
        public string Id { get; set; } = Guid.NewGuid().ToString("N");
        public string Title { get; set; } = "Разговор";
        /// <summary>Название придумал ИИ — больше не перезаписываем первым сообщением.</summary>
        public bool AiTitle { get; set; }
        public DateTime Updated { get; set; } = DateTime.Now;
        public List<ChatMessage> Messages { get; set; } = new();
    }

    public class ChatHistoryData { public List<ChatSession> Chats { get; set; } = new(); }

    /// <summary>История разговоров с ИИ (до 50 последних), %AppData%\Isle\chats.json.</summary>
    public static class ChatHistory
    {
        private static ChatHistoryData _data;
        private static ChatHistoryData Data => _data ??= Storage.Load<ChatHistoryData>("chats.json");

        // Запись на диск отложенная и в фоне: серия быстрых изменений даёт одну запись.
        // Все изменения данных идут с UI-потока, поэтому снимок сериализуем там же (без гонок),
        // а сам файл пишем в фоновом потоке. Номер снимка не даёт более старому догнать новый.
        private const int FlushDelayMs = 1500;
        private static System.Windows.Threading.DispatcherTimer _flushTimer;
        private static bool _dirty;
        private static long _seq, _written;
        private static readonly object FlushLock = new();

        private static void MarkDirty()
        {
            _dirty = true;
            if (_flushTimer == null)
            {
                _flushTimer = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(FlushDelayMs) };
                _flushTimer.Tick += (_, __) => { _flushTimer.Stop(); WriteInBackground(); };
                // при выходе дописываем синхронно — последний ответ не должен потеряться
                var app = System.Windows.Application.Current;
                if (app != null) app.Exit += (_, __) => { _flushTimer.Stop(); if (_dirty) WriteNow(); };
            }
            _flushTimer.Stop();
            _flushTimer.Start();
        }

        /// <summary>Снимок данных (на UI-потоке) — сериализуем здесь, файл пишем где угодно.</summary>
        private static (long seq, string json) Snapshot()
        {
            _dirty = false;
            return (++_seq, Storage.Serialize(Data));
        }

        private static void WriteInBackground()
        {
            var (seq, json) = Snapshot();
            Task.Run(() => WriteFile(seq, json));
        }

        private static void WriteNow()
        {
            var (seq, json) = Snapshot();
            WriteFile(seq, json);
        }

        private static void WriteFile(long seq, string json)
        {
            lock (FlushLock)
            {
                if (seq <= _written) return; // уже записан более новый снимок
                Storage.SaveText("chats.json", json);
                _written = seq;
            }
        }

        public static List<ChatSession> All() => Data.Chats.OrderByDescending(c => c.Updated).ToList();

        public static void Save(ChatSession s)
        {
            Data.Chats.RemoveAll(c => c.Id == s.Id);
            Data.Chats.Add(s);
            foreach (var old in Data.Chats.OrderByDescending(c => c.Updated).Skip(50).ToList()) Data.Chats.Remove(old);
            MarkDirty();
        }

        public static void Clear()
        {
            Data.Chats.Clear();
            MarkDirty();
            Changed?.Invoke();
        }

        /// <summary>Удалить один разговор.</summary>
        public static void Delete(string id)
        {
            if (Data.Chats.RemoveAll(c => c.Id == id) == 0) return;
            MarkDirty();
            Changed?.Invoke();
        }

        /// <summary>История изменилась (очистка, удаление) — список «Недавние разговоры» перерисовывается сразу.</summary>
        public static event System.Action Changed;
    }

    /// <summary>
    /// Вложения в чате: копии картинок (уменьшенные) в %AppData%\Isle\chat-files, текст файлов в запрос,
    /// и понимает ли текущая модель картинки.
    /// </summary>
    public static class ChatFiles
    {
        public static readonly string Dir = Path.Combine(Storage.Dir, "chat-files");
        private static readonly HashSet<string> ImageExt = new(StringComparer.OrdinalIgnoreCase) { ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp" };
        private static readonly HashSet<string> TextExt = new(StringComparer.OrdinalIgnoreCase)
        { ".txt", ".md", ".csv", ".json", ".xml", ".html", ".htm", ".css", ".js", ".ts", ".py", ".cs", ".cpp", ".c", ".h", ".java", ".kt", ".go", ".rs", ".php", ".rb", ".sql", ".yml", ".yaml", ".ini", ".log", ".bat", ".ps1", ".sh", ".xaml", ".tsx", ".jsx", ".toml", ".srt" };

        public static bool IsImage(string path) => path != null && ImageExt.Contains(Path.GetExtension(path));
        public static bool IsText(string path) => path != null && TextExt.Contains(Path.GetExtension(path));

        private static readonly Dictionary<string, System.Windows.Media.ImageSource> Thumbs = new();

        public static int ThumbCount => Thumbs.Count;   // для сводки [stats]

        public static System.Windows.Media.ImageSource Thumb(string path)
        {
            if (path == null) return null;
            if (Thumbs.TryGetValue(path, out var t)) return t;
            try
            {
                var b = new System.Windows.Media.Imaging.BitmapImage();
                b.BeginInit(); b.CacheOption = System.Windows.Media.Imaging.BitmapCacheOption.OnLoad; b.UriSource = new Uri(path); b.DecodePixelHeight = 240; b.EndInit(); b.Freeze();
                t = b;
            }
            catch { t = null; }
            // предел памяти: миниатюры дешёвые, старые просто перечитаются
            if (Thumbs.Count >= 64) Thumbs.Clear();
            return Thumbs[path] = t;
        }

        /// <summary>Картинка для чата: уменьшаем до 1568 px по большей стороне (больше модели всё равно не смотрят) и сохраняем JPEG.</summary>
        public static string SaveImage(System.Windows.Media.Imaging.BitmapSource src)
        {
            Directory.CreateDirectory(Dir);
            double k = Math.Min(1, 1568.0 / Math.Max(src.PixelWidth, src.PixelHeight));
            System.Windows.Media.Imaging.BitmapSource img = k < 1 ? new System.Windows.Media.Imaging.TransformedBitmap(src, new System.Windows.Media.ScaleTransform(k, k)) : src;
            if (img.Format != System.Windows.Media.PixelFormats.Bgr24 && img.Format != System.Windows.Media.PixelFormats.Bgra32 && img.Format != System.Windows.Media.PixelFormats.Bgr32)
                img = new System.Windows.Media.Imaging.FormatConvertedBitmap(img, System.Windows.Media.PixelFormats.Bgra32, null, 0);
            // прозрачное — на белом (JPEG без прозрачности, иначе фон станет чёрным)
            var dv = new System.Windows.Media.DrawingVisual();
            using (var dc = dv.RenderOpen())
            {
                dc.DrawRectangle(System.Windows.Media.Brushes.White, null, new System.Windows.Rect(0, 0, img.PixelWidth, img.PixelHeight));
                dc.DrawImage(img, new System.Windows.Rect(0, 0, img.PixelWidth, img.PixelHeight));
            }
            var rtb = new System.Windows.Media.Imaging.RenderTargetBitmap(img.PixelWidth, img.PixelHeight, 96, 96, System.Windows.Media.PixelFormats.Pbgra32);
            rtb.Render(dv);
            var path = Path.Combine(Dir, DateTime.Now.ToString("yyyyMMdd-HHmmss") + "-" + Guid.NewGuid().ToString("N")[..6] + ".jpg");
            var enc = new System.Windows.Media.Imaging.JpegBitmapEncoder { QualityLevel = 85 };
            enc.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(rtb));
            using (var fs = File.Create(path)) enc.Save(fs);
            return path;
        }

        public static string SaveImageFile(string file)
        {
            var b = new System.Windows.Media.Imaging.BitmapImage();
            b.BeginInit(); b.CacheOption = System.Windows.Media.Imaging.BitmapCacheOption.OnLoad; b.UriSource = new Uri(file); b.EndInit(); b.Freeze();
            return SaveImage(b);
        }

        /// <summary>Картинки шлём только в двух последних сообщениях пользователя — дальше по истории они лишь «[картинка]» (меньше токенов).</summary>
        public static bool SendImages(IReadOnlyList<ChatMessage> list, int index)
        {
            int userAfter = 0;
            for (int j = index + 1; j < list.Count; j++) if (list[j].IsUser) userAfter++;
            return userAfter < 2 && Vision();
        }

        /// <summary>Текст сообщения вместе с содержимым текстовых файлов и пометками о прочих вложениях.</summary>
        public static string TextWithFiles(ChatMessage m, bool images)
        {
            if (m.Attachments == null || m.Attachments.Count == 0) return m.Text;
            var sb = new StringBuilder(m.Text ?? "");
            foreach (var a in m.Attachments)
            {
                var name = Path.GetFileName(a);
                // картинка не уходит (модель не видит, или файла уже нет) — хотя бы пометка, чтобы текст не был пустым
                if (IsImage(a)) { if (!images || !File.Exists(a)) sb.Append("\n[картинка: " + name + "]"); continue; }
                if (IsText(a) && File.Exists(a))
                {
                    string body;
                    try { body = File.ReadAllText(a); } catch { body = ""; }
                    if (body.Length > 20000) body = body[..20000] + "\n… (файл обрезан)";
                    sb.Append("\n\nФайл «" + name + "»:\n```\n" + body + "\n```");
                }
                else sb.Append("\n[файл: " + name + " — его содержимое модели недоступно]");
            }
            return sb.ToString();
        }

        private static IEnumerable<string> ImagesOf(ChatMessage m) => m.Attachments?.Where(a => IsImage(a) && File.Exists(a)) ?? Enumerable.Empty<string>();
        private static string Mime(string p) => Path.GetExtension(p).ToLowerInvariant() switch { ".png" => "image/png", ".gif" => "image/gif", ".webp" => "image/webp", _ => "image/jpeg" };

        public static object OpenAiContent(ChatMessage m, bool images)
        {
            var text = TextWithFiles(m, images);
            var imgs = images && m.IsUser ? ImagesOf(m).ToList() : new List<string>();
            if (imgs.Count == 0) return string.IsNullOrWhiteSpace(text) ? "…" : text; // пустое сообщение сервисы отклоняют (400)
            var parts = new List<object> { new { type = "text", text = string.IsNullOrWhiteSpace(text) ? "Что на картинке?" : text } };
            foreach (var i in imgs) parts.Add(new { type = "image_url", image_url = new { url = "data:" + Mime(i) + ";base64," + Convert.ToBase64String(File.ReadAllBytes(i)) } });
            return parts;
        }

        public static object AnthropicContent(ChatMessage m, bool images)
        {
            var text = TextWithFiles(m, images);
            var imgs = images && m.IsUser ? ImagesOf(m).ToList() : new List<string>();
            if (imgs.Count == 0) return string.IsNullOrWhiteSpace(text) ? "…" : text; // пустое сообщение сервисы отклоняют (400)
            var parts = new List<object>();
            foreach (var i in imgs) parts.Add(new { type = "image", source = new { type = "base64", media_type = Mime(i), data = Convert.ToBase64String(File.ReadAllBytes(i)) } });
            parts.Add(new { type = "text", text = string.IsNullOrWhiteSpace(text) ? "Что на картинке?" : text });
            return parts;
        }

        // ---------- видит ли модель картинки ----------
        private static readonly Dictionary<string, bool> Known = new();
        public static void RememberVision(string preset, string model, bool v) { lock (Known) Known[preset + "|" + model] = v; }

        /// <summary>По описанию модели от сервиса (OpenRouter, Polza.ai, другие с input_modalities). null — сервис не сообщил.</summary>
        public static bool? VisionFromModel(JsonElement m)
        {
            static bool? Has(JsonElement el)
            {
                if (!el.TryGetProperty("input_modalities", out var a) || a.ValueKind != JsonValueKind.Array) return null;
                return a.EnumerateArray().Any(x => x.ValueKind == JsonValueKind.String && (x.GetString() ?? "").Contains("image", StringComparison.OrdinalIgnoreCase));
            }
            if (m.TryGetProperty("architecture", out var arch) && arch.ValueKind == JsonValueKind.Object && Has(arch) is bool v1) return v1;
            if (Has(m) is bool v2) return v2;
            if (m.TryGetProperty("capabilities", out var cap) && cap.ValueKind == JsonValueKind.Object && cap.TryGetProperty("vision", out var vis)
                && (vis.ValueKind == JsonValueKind.True || vis.ValueKind == JsonValueKind.False)) return vis.GetBoolean();
            return null;
        }

        /// <summary>Понимает ли текущая модель картинки: что сказал сервис, иначе — по имени модели.</summary>
        public static bool Vision()
        {
            var s = AppSettings.Current;
            var model = s.AiModel ?? "";
            lock (Known) if (Known.TryGetValue(s.AiPreset + "|" + model, out var v)) return v;
            if (s.AiProvider == "anthropic") return true; // все современные Claude видят картинки
            var low = model.ToLowerInvariant();
            string[] yes = { "gpt-4o", "gpt-4.1", "gpt-5", "o3", "o4", "claude", "gemini", "gemma-3", "llava", "vision", "-vl", "vl-", "pixtral", "llama-4", "qwen2.5-vl", "qwen-vl", "grok-4", "grok-2-vision", "mistral-small-3", "mistral-medium", "minicpm-v", "internvl", "glm-4v", "kimi-vl" };
            return yes.Any(low.Contains);
        }

        /// <summary>Узнать у сервиса список моделей с их модальностями (один раз за запуск, в фоне).</summary>
        private static bool _asked;
        public static async Task WarmAsync()
        {
            if (_asked) return;
            var s = AppSettings.Current;
            if (string.IsNullOrWhiteSpace(s.AiKey) && s.AiPreset != "ollama") return;
            _asked = true;
            try { await AiService.ModelsAsync(s.AiPreset, s.AiBaseUrl, s.AiKey); } catch { _asked = false; }
        }
    }
}
