using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net.Http;
using System.Reflection;
using System.Security.Cryptography;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows.Threading;

namespace Isle.Services
{
    public class UpdateInfo
    {
        public Version Version;
        public string Tag = "";
        public string Notes = "";
        public string SetupUrl = "";
        public string Sha256 = "";
        public long Size;
        public DateTime Published;
    }

    /// <summary>
    /// Обновления из GitHub Releases репозитория Jeredpoi/-: проверка при запуске и раз в полчаса,
    /// скачивание Isle-Setup.exe и тихая установка поверх с перезапуском.
    /// </summary>
    public static class UpdateService
    {
        private const string Repo = "Jeredpoi/-";
        private static readonly HttpClient Http = CreateClient(useProxy: true);
        // Если локальный VPN-прокси открыт, но завис на GitHub, параллельный прямой запрос не даёт
        // ждать весь таймаут прокси. Победит первый полученный ответ; оба запроса ограничены 8 секундами.
        private static readonly HttpClient DirectHttp = CreateClient(useProxy: false);
        private static readonly object CheckSync = new();
        private static Task<UpdateInfo> _activeCheck;
        private static string _etag;
        private static UpdateInfo _lastResult;
        /// <summary>Отдельный клиент для скачивания файла: заголовок GitHub API тут мешает.</summary>
        private static readonly HttpClient Download = Helpers.Net.Client(TimeSpan.FromMinutes(10));
        private static readonly DispatcherTimer Timer = new() { Interval = TimeSpan.FromMinutes(30) }; // GitHub без ключа даёт 60 запросов в час — 2 в час с запасом
        private static string _notified;

        public static UpdateInfo Available { get; private set; }
        public static DateTime? LastCheck { get; private set; }
        public static event Action Changed;

        public static Version Current
        {
            get
            {
                var v = Assembly.GetExecutingAssembly().GetName().Version ?? new Version(0, 0, 0);
                return new Version(v.Major, v.Minor, Math.Max(0, v.Build));
            }
        }

        /// <summary>Версия для людей: «0.3», а не «0.3.0»; сборки после выпуска — «0.3.215».</summary>
        public static string Pretty(Version v) => v == null ? "" : v.Build > 0 ? v.ToString(3) : v.ToString(2);

        private static HttpClient CreateClient(bool useProxy)
        {
            var c = useProxy
                ? Helpers.Net.Client(TimeSpan.FromSeconds(8))
                : new HttpClient(new SocketsHttpHandler { UseProxy = false, ConnectTimeout = TimeSpan.FromSeconds(5) }) { Timeout = TimeSpan.FromSeconds(8) };
            c.DefaultRequestHeaders.UserAgent.ParseAdd("Isle-Updater");
            c.DefaultRequestHeaders.Accept.ParseAdd("application/vnd.github+json");
            return c;
        }

        public static void StartAutoCheck()
        {
            Timer.Tick += async (_, __) => await CheckAsync(true);
            Timer.Start();
            // вскоре после запуска (в том числе вместе с Windows) — чтобы плашка «есть новая версия» была сразу
            _ = Task.Delay(TimeSpan.FromSeconds(8)).ContinueWith(_ =>
                System.Windows.Application.Current?.Dispatcher.InvokeAsync(async () => await CheckAsync(true)));
        }

        /// <summary>Проверить, есть ли версия новее. Возвращает её или null.</summary>
        public static async Task<UpdateInfo> CheckAsync(bool quiet = false)
        {
            if (quiet && !AppSettings.Current.AutoUpdateCheck) return null;
            // Проверка при запуске, таймер и клик по кнопке могут прийти одновременно. Все используют один запрос.
            Task<UpdateInfo> request;
            lock (CheckSync) request = _activeCheck ??= FetchLatestAsync();
            try
            {
                var result = await request;
                if (quiet && result != null && _notified != result.Version?.ToString())
                {
                    _notified = result.Version?.ToString();
                    ShowAvailableToast();
                }
                return result;
            }
            catch (Exception ex)
            {
                if (quiet) return null;
                throw new Exception(ex is TaskCanceledException or TimeoutException
                    ? "GitHub не ответил за 8 секунд. Проверь интернет/VPN и попробуй ещё раз"
                    : ex is HttpRequestException hre && hre.StatusCode == System.Net.HttpStatusCode.NotFound
                        ? "релизов пока нет" : ex.Message);
            }
            finally
            {
                lock (CheckSync)
                    if (ReferenceEquals(_activeCheck, request)) _activeCheck = null;
            }
        }

        private static async Task<UpdateInfo> FetchLatestAsync()
        {
            using var timeout = new System.Threading.CancellationTokenSource(TimeSpan.FromSeconds(8));
            var proxyTask = SendReleaseRequestAsync(Http, timeout.Token);
            var directTask = SendReleaseRequestAsync(DirectHttp, timeout.Token);
            var pending = new System.Collections.Generic.List<Task<HttpResponseMessage>> { proxyTask, directTask };
            HttpResponseMessage response = null;
            Exception failure = null;
            try
            {
                while (pending.Count > 0)
                {
                    var finished = await Task.WhenAny(pending);
                    pending.Remove(finished);
                    try
                    {
                        var candidate = await finished;
                        if (candidate.StatusCode != System.Net.HttpStatusCode.NotModified && !candidate.IsSuccessStatusCode)
                        {
                            failure = new HttpRequestException("GitHub вернул " + (int)candidate.StatusCode, null, candidate.StatusCode);
                            candidate.Dispose();
                            continue;
                        }
                        response = candidate;
                        break;
                    }
                    catch (Exception ex) { failure = ex; }
                }
                if (response == null) throw failure ?? new TimeoutException();
                using (response)
                {
                if (response.StatusCode == System.Net.HttpStatusCode.NotModified)
                {
                    LastCheck = DateTime.Now;
                    return _lastResult;
                }
                response.EnsureSuccessStatusCode();
                using var doc = JsonDocument.Parse(await response.Content.ReadAsStringAsync(timeout.Token));
                var r = doc.RootElement;
                var tag = r.GetProperty("tag_name").GetString() ?? "";
                if (!Version.TryParse(tag.TrimStart('v', 'V'), out var ver)) return null;
                ver = new Version(ver.Major, ver.Minor, Math.Max(0, ver.Build));
                var asset = r.GetProperty("assets").EnumerateArray()
                    .FirstOrDefault(a => (a.GetProperty("name").GetString() ?? "").Equals("Isle-Setup.exe", StringComparison.OrdinalIgnoreCase));
                LastCheck = DateTime.Now;
                _etag = response.Headers.ETag?.ToString() ?? _etag;
                if (asset.ValueKind != JsonValueKind.Object || ver <= Current)
                {
                    Available = null;
                    _lastResult = null;
                    Changed?.Invoke();
                    return null;
                }
                Available = new UpdateInfo
                {
                    Version = ver, Tag = tag,
                    Notes = r.TryGetProperty("body", out var b) ? b.GetString() ?? "" : "",
                    SetupUrl = asset.GetProperty("browser_download_url").GetString(),
                    Sha256 = asset.TryGetProperty("digest", out var digest) && digest.ValueKind == JsonValueKind.String ? digest.GetString() ?? "" : "",
                    Size = asset.TryGetProperty("size", out var s) ? s.GetInt64() : 0,
                    Published = r.TryGetProperty("published_at", out var p) && p.ValueKind == JsonValueKind.String ? p.GetDateTime().ToLocalTime() : DateTime.Now
                };
                _lastResult = Available;
                Changed?.Invoke();
                    return Available;
                }
            }
            finally
            {
                timeout.Cancel();
                foreach (var task in pending)
                    try { using var ignored = await task; } catch { }
            }
        }

        private static async Task<HttpResponseMessage> SendReleaseRequestAsync(HttpClient client, System.Threading.CancellationToken token)
        {
            using var request = new HttpRequestMessage(HttpMethod.Get, "https://api.github.com/repos/" + Repo + "/releases/latest");
            if (!string.IsNullOrEmpty(_etag)) request.Headers.TryAddWithoutValidation("If-None-Match", _etag);
            return await client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, token);
        }

        /// <summary>Плашка «есть новая версия»: клик по ней — сразу скачать и установить.</summary>
        public static void ShowAvailableToast()
        {
            var a = Available;
            if (a == null) return;
            ToastBus.Show(new Toast
            {
                Kind = ToastKind.Success, Title = "Новая версия Isle " + Pretty(a.Version),
                Subtitle = "Нажми — скачаю и установлю" + (a.Size > 0 ? " · " + Mb(a.Size) : ""),
                Icon = Icons.Download, Important = true, Duration = TimeSpan.FromSeconds(12), ReplaceKey = "update",
                OnClick = () => _ = InstallFromToastAsync(),
            });
        }

        private static string Mb(long bytes) => (bytes / 1048576.0).ToString(bytes < 10 * 1048576 ? "0.0" : "0") + " МБ";

        public static bool Installing { get; private set; }

        /// <summary>Скачивание с прогрессом прямо в чёлке, затем тихая установка и перезапуск.</summary>
        public static async Task InstallFromToastAsync()
        {
            var a = Available;
            if (a == null || Installing) return;
            string title = "Обновление до " + Pretty(a.Version);
            double last = -1;
            void Show(double p, string sub) => ToastBus.Show(new Toast
            {
                Kind = ToastKind.Download, Title = title, Subtitle = sub, Icon = Icons.Download, Progress = p,
                Accent = System.Windows.Media.Color.FromRgb(0x4A, 0xDE, 0x80), // кольцо загрузки — зелёное, как плашка «Новая версия»
                ReplaceKey = "update", Important = true, Duration = TimeSpan.FromMinutes(10),
            });
            Show(0, "Скачиваю…");
            var progress = new Progress<double>(p =>
            {
                // плашку обновляем не чаще чем на каждый процент
                if (p < 1 && p - last < 0.01) return;
                last = p;
                Show(p, p >= 1 ? "Устанавливаю — Isle перезапустится сам" : "Скачиваю… " + (int)(p * 100) + "%" + (a.Size > 0 ? " · " + Mb((long)(a.Size * p)) + " из " + Mb(a.Size) : ""));
            });
            try { await DownloadAndInstallAsync(a, progress); }
            catch (InvalidOperationException) when (Installing) { } // уже обновляется (кнопкой в настройках) — второй загрузки не будет
            catch (Exception ex)
            {
                Journal.Info("update", "не удалось обновить: " + ex.Message);
                ToastBus.Show(new Toast
                {
                    Kind = ToastKind.Error, Title = "Не удалось обновить", Subtitle = "Нажми, чтобы попробовать ещё раз",
                    Icon = Icons.Restart, Important = true, Duration = TimeSpan.FromSeconds(10), ReplaceKey = "update",
                    OnClick = () => _ = InstallFromToastAsync(),
                });
            }
        }

        /// <summary>Скачивает установщик и запускает тихую установку. Isle закроется и запустится уже новой версией.</summary>
        public static async Task DownloadAndInstallAsync(UpdateInfo info, IProgress<double> progress)
        {
            // одна загрузка за раз: плашка в чёлке и кнопка в настройках писали в один и тот же файл установщика
            if (Installing) throw new InvalidOperationException("Обновление уже скачивается");
            Installing = true;
            try { await DownloadAndRunAsync(info, progress); }
            catch { Installing = false; throw; }
        }

        private static async Task DownloadAndRunAsync(UpdateInfo info, IProgress<double> progress)
        {
            byte[] expectedHash = ParseSha256(info?.Sha256);
            if (expectedHash == null)
                throw new InvalidDataException("GitHub не предоставил корректный SHA-256 установщика; запуск отменён.");

            var path = Path.Combine(Path.GetTempPath(), "Isle-Setup-" + info.Version.ToString(3) + ".exe");
            try
            {
                Download.DefaultRequestHeaders.UserAgent.Clear();
                Download.DefaultRequestHeaders.UserAgent.ParseAdd("Isle-Updater");
                long done = 0;
                using (var resp = await Download.GetAsync(info.SetupUrl, HttpCompletionOption.ResponseHeadersRead))
                {
                    resp.EnsureSuccessStatusCode();
                    long total = resp.Content.Headers.ContentLength ?? info.Size;
                    await using var src = await resp.Content.ReadAsStreamAsync();
                    await using var dst = File.Create(path);
                    var buf = new byte[81920];
                    int n;
                    while ((n = await src.ReadAsync(buf)) > 0)
                    {
                        await dst.WriteAsync(buf.AsMemory(0, n));
                        done += n;
                        if (total > 0) progress?.Report(done / (double)total);
                    }
                    // Связь оборвалась посреди файла — недокачанный установщик не запускаем.
                    if (total > 0 && done < total) throw new IOException("загрузка оборвалась: " + done + " из " + total + " байт");
                }
                if (info.Size > 0 && done != info.Size)
                    throw new IOException("размер установщика не совпал с релизом: " + done + " из " + info.Size + " байт");

                await using var file = File.OpenRead(path);
                var actualHash = await SHA256.HashDataAsync(file);
                if (!CryptographicOperations.FixedTimeEquals(expectedHash, actualHash))
                    throw new InvalidDataException("SHA-256 установщика не совпал с данными релиза GitHub.");
            }
            catch { try { File.Delete(path); } catch { } throw; }
            progress?.Report(1);
            // /VERYSILENT — без окон; установщик сам закроет Isle и запустит новую версию
            Process.Start(new ProcessStartInfo(path, "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART") { UseShellExecute = true });
            await Task.Delay(500);
            System.Windows.Application.Current.Shutdown();
        }

        internal static bool Sha256Matches(string digest, byte[] actualHash)
        {
            var expectedHash = ParseSha256(digest);
            return expectedHash != null && actualHash != null && actualHash.Length == 32
                && CryptographicOperations.FixedTimeEquals(expectedHash, actualHash);
        }

        private static byte[] ParseSha256(string digest)
        {
            if (string.IsNullOrWhiteSpace(digest) || !digest.StartsWith("sha256:", StringComparison.OrdinalIgnoreCase)) return null;
            try
            {
                var bytes = Convert.FromHexString(digest.Substring(7));
                return bytes.Length == 32 ? bytes : null;
            }
            catch (FormatException) { return null; }
        }
    }
}
