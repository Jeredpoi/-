using System;
using System.Collections.Generic;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using System.Windows.Threading;
using Mgmt = Windows.UI.Notifications.Management;
using Notif = Windows.UI.Notifications;

namespace Isle.Services
{
    /// <summary>
    /// Показывает уведомления других приложений в острове.
    /// Требует разрешения Windows «Доступ к уведомлениям»; если система не даёт доступ
    /// (бывает у неупакованных приложений) — модуль тихо отключается.
    /// </summary>
    public class NotificationService
    {
        private Mgmt.UserNotificationListener _listener;
        private readonly Dictionary<uint, string> _seen = new();
        private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromSeconds(2) };
        public bool Available { get; private set; }
        public string Status { get; private set; } = "Не запущено";

        public async Task StartAsync()
        {
            try
            {
                _listener = Mgmt.UserNotificationListener.Current;
                var access = await _listener.RequestAccessAsync();
                if (access != Mgmt.UserNotificationListenerAccessStatus.Allowed)
                {
                    Status = "Windows не дал доступ к уведомлениям";
                    return;
                }
                foreach (var n in await _listener.GetNotificationsAsync(Notif.NotificationKinds.Toast)) _seen[n.Id] = Fingerprint(n);
                Available = true;
                Status = "Работает";
                _timer.Tick += async (_, __) => await Poll();
                // Мгновенно — по событию Windows «уведомления изменились». Оно работает только у приложений-пакетов (MSIX),
                // у обычного exe Windows отказывает — тогда опрашиваем чаще, раз в секунду.
                try
                {
                    _listener.NotificationChanged += (_, __) => System.Windows.Application.Current?.Dispatcher.InvokeAsync(async () => await Poll());
                    // у обычного exe Windows событие часто «принимает», но не присылает — поэтому опрос всё равно частый
                    _timer.Interval = TimeSpan.FromSeconds(1.5);
                    // «только в острове» — чаще, чтобы плашка Windows успевала мелькнуть как можно меньше
                    _timer.Tick += (_, __) =>
                    {
                        var want = TimeSpan.FromMilliseconds(AppSettings.Current.NotificationsOnlyInIsland ? 400 : 1500);
                        if (_timer.Interval != want) _timer.Interval = want;
                    };
                }
                catch { _timer.Interval = TimeSpan.FromSeconds(1); }
                _timer.Start();
            }
            catch (Exception ex)
            {
                Status = "Недоступно: " + Isle.Helpers.ErrorText.Short(ex);
            }
        }

        private bool _polling;

        private async Task Poll()
        {
            SyncBanners();
            if (!AppSettings.Current.NotificationToasts || _polling) return; // опросы не накладываются друг на друга
            _polling = true;
            try
            {
                // Чтение уведомлений — межпроцессные вызовы WinRT (тексты, приложение, время) по всему центру уведомлений:
                // в потоке интерфейса это занимало 150–200 мс на каждый опрос и давало фризы. Читаем всё в фоне,
                // а здесь только сравниваем с уже показанными и строим плашки для новых.
                var raws = await Task.Run(async () =>
                {
                    var list = await _listener.GetNotificationsAsync(Notif.NotificationKinds.Toast);
                    var r = new List<RawNote>(list.Count);
                    foreach (var n in list)
                    {
                        var rn = new RawNote { N = n, Id = n.Id, Created = DateTime.Now, App = "" };
                        try { rn.Texts = ReadTexts(n); rn.Fingerprint = string.Join("\n", rn.Texts); }
                        catch { rn.Texts = new List<string>(); rn.Fingerprint = n.Id.ToString(); }
                        try { rn.App = n.AppInfo?.DisplayInfo?.DisplayName ?? ""; } catch { }
                        try { rn.AppId = n.AppInfo?.AppUserModelId; } catch { }
                        try { rn.Created = n.CreationTime.LocalDateTime; } catch { }
                        r.Add(rn);
                    }
                    return r;
                });
                var activeIds = new HashSet<uint>(raws.Select(x => x.Id));
                foreach (var stale in _seen.Keys.Where(id => !activeIds.Contains(id)).ToList()) _seen.Remove(stale);
                foreach (var rn in raws.OrderBy(x => x.Created))
                {
                    var n = rn.N;
                    var fingerprint = rn.Fingerprint;
                    bool updated = _seen.TryGetValue(rn.Id, out var previous);
                    if (updated && previous == fingerprint) continue;
                    _seen[rn.Id] = fingerprint;
                    string app = rn.App;
                    var texts = rn.Texts;
                    string appId = rn.AppId;
                    // когда пришло — для подписи «5 мин назад»
                    DateTime created = rn.Created;
                    // у части приложений DisplayName пустой — берём имя из AUMID
                    if (string.IsNullOrWhiteSpace(app)) app = NotificationApps.NameFromAumid(appId);
                    var title = texts.Count > 0 ? texts[0] : app;
                    // «Ножницы» сообщают о снимке, который Isle уже показал своей карточкой с миниатюрой — не дублируем
                    if (DateTime.Now - ClipboardService.LastScreenshotToast < TimeSpan.FromSeconds(15)
                        && (app.Contains("Ножниц", StringComparison.OrdinalIgnoreCase) || app.Contains("Snipping", StringComparison.OrdinalIgnoreCase)
                            || app.Contains("Набросок", StringComparison.OrdinalIgnoreCase) || app.Contains("Snip", StringComparison.OrdinalIgnoreCase)))
                        continue;
                    var body = string.Join(" ", texts.Skip(1));
                    bool phone = IsPhoneLink(app, appId);
                    string name = NotificationApps.DisplayName(app, appId); // «Telegram», а не «Связь с телефоном»
                    // логотип пакета грузим только раз на приложение (дальше — из кэша NotificationApps)
                    var icon = NotificationApps.IconFor(app, appId, NeedsPackageLogo(appId) ? await AppLogoAsync(n, app) : null);
                    if (phone) PhoneLink.AddNotice(new PhoneNotice { App = name, Title = title, Body = body, Logo = icon });
                    // повторы от того же отправителя подряд — одна плашка «3 новых», а не очередь одинаковых
                    string group = (appId ?? app) + "|" + title;
                    int count = updated ? CurrentCount(group) : CountRepeat(group);
                    var toast = BuildToast(name, appId, title, body, icon, phone, count);
                    toast.At = created;
                    // Telegram: launch тоста (peer/msg) берём из базы уведомлений Windows. Запись туда может опаздывать
                    // (особенно когда сообщения идут пачкой), а удалённое у Windows уведомление пропадает из базы —
                    // поэтому плашку показываем сразу, launch ищем в фоне с повторами и только потом убираем уведомление у Windows
                    // То же для любого приложения: по launch его активатор (или ссылка внутри launch) открывает нужное место
                    bool findLaunch = !phone && appId != null;
                    ToastBus.Show(toast);
                    if (BannersSuppressed && appId != null) SuppressBanner(appId); // следующие от этого приложения — без всплывашки Windows
                    // «только в острове»: убираем уведомление у Windows — плашка справа снизу исчезает (без дубля).
                    // В «Не беспокоить» остров уведомление не покажет — тогда оставляем его Windows, чтобы не потерялось.
                    // Остров может его не показать (панель открыта, чёлка спрятана над полноэкранным) — тогда тоже оставляем
                    // в центре уведомлений Windows: раньше такое уведомление терялось совсем
                    bool remove = AppSettings.Current.NotificationsOnlyInIsland && !AppSettings.Current.DoNotDisturb && AppHost.Window?.CanShowNotifications == true;
                    if (findLaunch) _ = FindLaunchAsync(toast, n.Id, appId, n.CreationTime, remove);
                    else if (remove) RemoveFromWindows(n.Id);
                }
                if (_seen.Count > 2000)
                {
                    _seen.Clear();
                    foreach (var n in await _listener.GetNotificationsAsync(Notif.NotificationKinds.Toast)) _seen[n.Id] = Fingerprint(n);
                }
            }
            catch (Exception ex) { App.Log("notification poll: " + ex.Message); }
            finally { _polling = false; }
        }

        /// <summary>Уведомление переслала «Связь с телефоном» (Phone Link) — значит, оно пришло на телефон.</summary>
        public static bool IsPhoneLink(string app, string appId) =>
            (appId?.Contains("YourPhone", StringComparison.OrdinalIgnoreCase) ?? false)
            || (appId?.Contains("PhoneExperience", StringComparison.OrdinalIgnoreCase) ?? false)
            || app.Equals("Связь с телефоном", StringComparison.OrdinalIgnoreCase) || app.Equals("Phone Link", StringComparison.OrdinalIgnoreCase)
            || app.Equals("Ваш телефон", StringComparison.OrdinalIgnoreCase) || app.Equals("Your Phone", StringComparison.OrdinalIgnoreCase);

        // ===== Плашка уведомления =====

        /// <summary>Повторы в пределах этого окна от того же приложения и отправителя — одна плашка со счётчиком.</summary>
        private static readonly TimeSpan GroupWindow = TimeSpan.FromSeconds(25);
        private readonly Dictionary<string, (int count, DateTime last)> _groups = new();

        private int CountRepeat(string group)
        {
            var now = DateTime.Now;
            int count = _groups.TryGetValue(group, out var g) && now - g.last < GroupWindow ? g.count + 1 : 1;
            _groups[group] = (count, now);
            if (_groups.Count > 200)
                foreach (var old in _groups.Where(x => now - x.Value.last > GroupWindow).Select(x => x.Key).ToList()) _groups.Remove(old);
            return count;
        }

        private void RemoveFromWindows(uint id)
        {
            try { _listener.RemoveNotification(id); Journal.Debug("notify", "убрано у Windows (только в острове)"); }
            catch (Exception ex) { Journal.Debug("notify", "не удалось убрать у Windows: " + ex.Message); }
        }

        /// <summary>launch тоста (Telegram, приложения с активатором) из базы уведомлений: повторы до ~3 с; уведомление у Windows убираем только после поиска.</summary>
        private async Task FindLaunchAsync(Toast toast, uint id, string appId, DateTimeOffset created, bool remove)
        {
            string l = null;
            int tries = 0;
            // у приложений с активатором (Telegram, Electron) запись в базе может опаздывать — ждём дольше; остальным хватит двух попыток
            bool patient = TelegramChat.IsTelegramDesktop(appId) || NotificationApps.HasToastActivator(appId);
            foreach (int wait in patient ? new[] { 0, 250, 500, 1000, 1500 } : new[] { 0, 400 })
            {
                if (wait > 0) await Task.Delay(wait);
                tries++;
                l = await Task.Run(() => NotificationDb.ReadLaunch(id, appId, created));
                if (l != null) break;
            }
            toast.LaunchArgs = l;
            Journal.Debug("notify", l != null ? "launch найден в базе (попытка " + tries + ")" : "launch в базе не найден");
            if (remove) RemoveFromWindows(id);
        }

        private int CurrentCount(string group) => _groups.TryGetValue(group, out var g) && DateTime.Now - g.last < GroupWindow ? g.count : 1;

        /// <summary>
        /// Плашка чужого уведомления (её же можно собрать на стенде: NotificationService.BuildToast(...) → ToastBus.Show).
        /// app — человеческое имя приложения («Telegram»), title — отправитель/заголовок, body — текст,
        /// icon — значок (NotificationApps.IconFor / Monogram), count — сколько подряд от этого отправителя.
        /// </summary>
        public static Toast BuildToast(string app, string appId, string title, string body, System.Windows.Media.ImageSource icon,
                                       bool fromPhone = false, int count = 1)
        {
            app ??= "";
            title = string.IsNullOrWhiteSpace(title) ? app : title.Trim();
            body ??= "";
            var placeholder = MediaPlaceholder(body);
            string link = null, code = null;
            bool messenger = NotificationApps.IsMessenger(app);
            if (placeholder == null)
            {
                code = FindCode(title + " " + body);
                var m = UrlRx.Match(body + " " + title);
                if (m.Success) link = m.Value.TrimEnd('.', ',', ')', ';', '!', '?');
            }
            // путь к файлу/папке из текста (или папка записей OBS) — клик и кнопка-папка ведут туда
            var (file, folder) = placeholder == null ? NotificationPaths.Find(title, body, app, appId) : (null, null);
            string source = app.Equals(title, StringComparison.OrdinalIgnoreCase) ? "" : app;
            if (count > 1) source = count + " " + NewWord(count) + (source.Length > 0 ? " · " + source : "");
            return new Toast
            {
                Kind = ToastKind.Notification,
                Title = title,
                Subtitle = placeholder ?? Truncate(body.Trim(), 220),
                SubtitlePlaceholder = placeholder != null,
                Source = source,
                Icon = fromPhone ? Icons.Phone : Icons.Bell, // если значка приложения нет
                Image = icon,
                FromPhone = fromPhone,
                OpenUrl = messenger ? null : link,
                CopyCode = code,
                OpenFolderPath = code == null && link == null && IsDownload(title, body) ? Environment.GetFolderPath(Environment.SpecialFolder.UserProfile) + "\\Downloads" : null,
                FilePath = file,
                FolderPath = folder,
                AppName = app,
                LaunchAppId = appId, // клик — открыть приложение (с телефона — «Связь с телефоном»)
                Duration = TimeSpan.FromSeconds((count > 1 ? 6 : 5) + Math.Min(4, body.Length / 60)), // длинный текст читается дольше
                // одна плашка на отправителя: повтор обновляет её (или заменяет ждущую в очереди)
                ReplaceKey = "notif|" + (appId ?? app) + "|" + title,
            };
        }

        private static readonly System.Text.RegularExpressions.Regex UrlRx = new(@"https?://[^\s<>""]+", System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.Compiled);
        private static readonly System.Text.RegularExpressions.Regex CodeRx = new(@"(?<![\d-])\d{4,8}(?![\d-])", System.Text.RegularExpressions.RegexOptions.Compiled);
        private static readonly string[] CodeWords = { "код", "code", "пароль", "password", "otp", "подтвержд", "verification", "verify", "pin", "одноразов" };

        /// <summary>Код подтверждения (4–8 цифр) — только если рядом слова про код, чтобы не хватать суммы и номера заказов.</summary>
        public static string FindCode(string text)
        {
            if (string.IsNullOrWhiteSpace(text) || !CodeWords.Any(w => text.Contains(w, StringComparison.OrdinalIgnoreCase))) return null;
            var m = CodeRx.Match(text);
            return m.Success ? m.Value : null;
        }

        private static bool IsDownload(string title, string body)
        {
            var t = title + " " + body;
            return t.Contains("загрузка завершена", StringComparison.OrdinalIgnoreCase) || t.Contains("download complete", StringComparison.OrdinalIgnoreCase)
                || t.Contains("загрузка файла", StringComparison.OrdinalIgnoreCase) || t.Contains("downloaded", StringComparison.OrdinalIgnoreCase);
        }

        private static string Truncate(string s, int max) => s.Length <= max ? s : s.Substring(0, max).TrimEnd() + "…";

        private static string NewWord(int n) => n % 10 == 1 && n % 100 != 11 ? "новое" : "новых";

        /// <summary>
        /// Сообщение без текста или только «Sticker» / «Photo» (часто с эмодзи) — аккуратная подпись вместо пустоты.
        /// null — у сообщения обычный текст.
        /// </summary>
        public static string MediaPlaceholder(string body)
        {
            var t = (body ?? "").Trim();
            if (t.Length == 0) return "Новое сообщение";
            if (t.Length > 32) return null; // длинный текст — это текст, даже если в нём есть слово «фото»
            // убираем эмодзи и знаки: «🖼 Photo», «Sticker 😀», «[Стикер]»
            var letters = new System.Text.StringBuilder();
            foreach (var ch in t) if (char.IsLetter(ch) || ch == ' ') letters.Append(char.ToLowerInvariant(ch));
            var w = letters.ToString().Trim();
            if (w.Length == 0) return null; // одни эмодзи — показываем как есть
            static bool Is(string w, params string[] keys) => keys.Any(k => w == k || w.StartsWith(k + " ") || w.EndsWith(" " + k));
            if (Is(w, "sticker", "стикер", "animated sticker", "video sticker")) return "Стикер";
            if (Is(w, "photo", "фото", "фотография", "image", "picture", "изображение", "картинка")) return "Фото";
            if (Is(w, "video", "видео", "video message", "видеосообщение")) return "Видео";
            if (Is(w, "voice message", "голосовое сообщение", "voice", "голосовое", "audio", "аудио", "аудиосообщение")) return "Голосовое сообщение";
            if (Is(w, "gif", "гиф")) return "GIF";
            if (Is(w, "file", "файл", "document", "документ")) return "Файл";
            if (Is(w, "location", "геопозиция", "местоположение")) return "Геопозиция";
            if (Is(w, "contact", "контакт")) return "Контакт";
            return null;
        }

        /// <summary>Логотип пакета нужен, только пока значок этого приложения ещё не в кэше (и не с телефона — там свой порядок).</summary>
        private static bool NeedsPackageLogo(string appId) =>
            NotificationApps.PhonePackage(appId) == null && !NotificationApps.HasIcon(appId);

        private static readonly Dictionary<string, System.Windows.Media.ImageSource> Logos = new();

        /// <summary>Логотип приложения из уведомления Windows (кэшируется по приложению). null — нет логотипа.</summary>
        private static async Task<System.Windows.Media.ImageSource> AppLogoAsync(Notif.UserNotification n, string app)
        {
            string key = app ?? "";
            try { key = n.AppInfo?.AppUserModelId ?? key; } catch { }
            int px = NotificationApps.TargetPx();
            key += "|" + px;
            if (Logos.TryGetValue(key, out var cached)) return cached;
            System.Windows.Media.ImageSource result = null;
            try
            {
                var logo = n.AppInfo?.DisplayInfo?.GetLogo(new Windows.Foundation.Size(256, 256));
                if (logo != null)
                {
                    using var stream = await logo.OpenReadAsync();
                    using var net = System.IO.WindowsRuntimeStreamExtensions.AsStreamForRead(stream);
                    var ms = new System.IO.MemoryStream();
                    await net.CopyToAsync(ms);
                    ms.Position = 0;
                    // родная ширина логотипа: крупный сжимаем до нужного размера, мелкий не раздуваем
                    int nativeW = System.Windows.Media.Imaging.BitmapFrame.Create(ms, System.Windows.Media.Imaging.BitmapCreateOptions.DelayCreation,
                        System.Windows.Media.Imaging.BitmapCacheOption.None).PixelWidth;
                    ms.Position = 0;
                    var img = new System.Windows.Media.Imaging.BitmapImage();
                    img.BeginInit();
                    img.CacheOption = System.Windows.Media.Imaging.BitmapCacheOption.OnLoad;
                    img.StreamSource = ms;
                    if (nativeW > px) img.DecodePixelWidth = px;
                    img.EndInit();
                    img.Freeze();
                    result = img;
                }
            }
            catch { }
            Logos[key] = result;
            return result;
        }

        [ComImport, Guid("45BA127D-10A8-46EA-8AB7-56EA9078943C")]
        private class ApplicationActivationManager { }

        [ComImport, Guid("2E941141-7F97-4756-BA1D-9DECDE894A3D"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IApplicationActivationManager
        {
            [PreserveSig]
            int ActivateApplication([MarshalAs(UnmanagedType.LPWStr)] string appUserModelId,
                                    [MarshalAs(UnmanagedType.LPWStr)] string arguments,
                                    uint options, out uint processId);
        }

        /// <summary>Открыть приложение по его AUMID через штатный API активации Windows.</summary>
        public static bool LaunchApp(string appId) => LaunchApp(appId, null);

        /// <summary>Открыть приложение по AUMID с аргументом (у пакетов — аргумент тоста: приложение откроет то же, что по клику на уведомление).</summary>
        public static bool LaunchApp(string appId, string arguments)
        {
            if (string.IsNullOrWhiteSpace(appId)) return false;
            object manager = null;
            try
            {
                manager = new ApplicationActivationManager();
                int hr = ((IApplicationActivationManager)manager).ActivateApplication(appId, arguments, 0, out _);
                if (hr >= 0) return true;
                Journal.Warn("notify", "Windows не активировала приложение по AUMID (0x" + hr.ToString("X8") + "): " + appId);
                if (arguments != null) return false; // с аргументом запасной путь ниже не годится — пусть решает вызывающий
            }
            catch (Exception ex) { Journal.Warn("notify", "активация приложения по AUMID: " + ex.Message); }
            finally { if (manager != null && Marshal.IsComObject(manager)) Marshal.ReleaseComObject(manager); }

            // Резервный способ через обработчик shell:AppsFolder. Не запускаем Explorer с аргументом командной строки:
            // на части систем это оставляет открытое окно Проводника вместо активации выбранного приложения.
            try
            {
                // Process.Start отдаёт дескриптор процесса — освобождаем его сразу (иначе копится при каждом запуске)
                using var started = System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo
                {
                    FileName = "shell:AppsFolder\\" + appId,
                    UseShellExecute = true,
                });
                return true;
            }
            catch (Exception ex) { Journal.Warn("notify", "резервный запуск приложения: " + ex.Message); return false; }
        }

        // ===== Всплывающие баннеры Windows =====
        // «Только в острове»: убрать уведомление у Windows можно лишь после того, как оно пришло, — баннер справа снизу
        // успевал мелькнуть и резко исчезнуть. Поэтому выключаем сам баннер (как переключатель «Показывать баннеры»
        // в Параметры → Уведомления → приложение): уведомление тихо попадает в центр уведомлений, Isle его видит и показывает.
        // Прежние значения запоминаем и возвращаем, когда настройку выключат или включат «Не беспокоить».
        private const string NotifSettingsKey = @"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";
        private static bool BannersSuppressed => AppSettings.Current.NotificationsOnlyInIsland && AppSettings.Current.NotificationToasts && !AppSettings.Current.DoNotDisturb;
        private bool? _bannersState;

        /// <summary>Выход из Isle: вернуть баннеры Windows, иначе без Isle уведомления приходили бы молча.</summary>
        public void RestoreBanners() { _bannersState = null; SyncBanners(false); }

        private void SyncBanners(bool? force = null)
        {
            bool want = force ?? (Available && BannersSuppressed);
            if (_bannersState == want) return;
            _bannersState = want;
            try
            {
                if (want)
                {
                    using var root = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(NotifSettingsKey);
                    foreach (var id in root?.GetSubKeyNames() ?? Array.Empty<string>()) SuppressBanner(id, save: false);
                    AppSettings.Current.Save(); // один раз, а не на каждое приложение
                    Journal.Info("notify", "баннеры Windows выключены: уведомления только в острове");
                }
                else if (AppSettings.Current.BannersOff.Count > 0)
                {
                    foreach (var (id, was) in AppSettings.Current.BannersOff.ToList())
                    {
                        try
                        {
                            using var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(NotifSettingsKey + "\\" + id, true);
                            if (k == null) continue;
                            if (was < 0) k.DeleteValue("ShowBanner", false); else k.SetValue("ShowBanner", was, Microsoft.Win32.RegistryValueKind.DWord);
                        }
                        catch { }
                    }
                    AppSettings.Current.BannersOff.Clear();
                    AppSettings.Current.Save();
                    Journal.Info("notify", "баннеры Windows возвращены как были");
                }
            }
            catch (Exception ex) { Journal.Warn("notify", "баннеры Windows: " + ex.Message); }
        }

        private static void SuppressBanner(string appId, bool save = true)
        {
            var off = AppSettings.Current.BannersOff;
            if (off.ContainsKey(appId) || appId.Contains("Isle", StringComparison.OrdinalIgnoreCase)) return;
            try
            {
                using var k = Microsoft.Win32.Registry.CurrentUser.CreateSubKey(NotifSettingsKey + "\\" + appId, true);
                int was = k.GetValue("ShowBanner") is int v ? v : -1;
                if (was == 0) return; // пользователь сам выключил — не трогаем и не «возвращаем»
                k.SetValue("ShowBanner", 0, Microsoft.Win32.RegistryValueKind.DWord);
                off[appId] = was;
                if (save) AppSettings.Current.Save();
            }
            catch (Exception ex) { Journal.Debug("notify", "баннер не выключить: " + ex.Message); }
        }

        /// <summary>Тексты уведомления: общий шаблон, а если его нет — любой первый шаблон (старые/нестандартные тосты).</summary>
        private static List<string> ReadTexts(Notif.UserNotification n)
        {
            try
            {
                var visual = n.Notification?.Visual;
                var binding = visual?.GetBinding(Notif.KnownNotificationBindings.ToastGeneric) ?? visual?.Bindings?.FirstOrDefault();
                return binding?.GetTextElements()?.Select(t => t.Text).Where(t => !string.IsNullOrWhiteSpace(t)).ToList() ?? new List<string>();
            }
            catch { return new List<string>(); }
        }

        /// <summary>Уведомление, прочитанное в фоне: всё, что нужно для сравнения и плашки, без вызовов WinRT в потоке интерфейса.</summary>
        private sealed class RawNote
        {
            public Notif.UserNotification N;
            public uint Id;
            public List<string> Texts;
            public string Fingerprint, App, AppId;
            public DateTime Created;
        }

        private static string Fingerprint(Notif.UserNotification n)
        {
            try { return string.Join("\n", ReadTexts(n)); }
            catch { return n.Id.ToString(); }
        }
    }
}
