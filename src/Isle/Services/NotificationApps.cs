using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Microsoft.Win32;
using Isle.Native;

namespace Isle.Services
{
    /// <summary>
    /// Кто прислал уведомление: название, значок, мессенджер ли, как открыть.
    ///
    /// Значок (всё кэшируется — декодируется один раз на приложение):
    ///  • приложение на ПК — логотип пакета (AppInfo.DisplayInfo.GetLogo), значок из регистрации уведомлений (IconUri)
    ///    или значок из «Пуска» (shell:AppsFolder\AUMID); иначе — прежний колокольчик;
    ///  • с телефона («Связь с телефоном», AUMID …!YourPhoneNotifications_&lt;пакет&gt;) — значок, который сохранила сама
    ///    «Связь с телефоном», затем значок такого же приложения на ПК (Telegram Desktop, WhatsApp…), иначе — монограмма:
    ///    первая буква на фирменном цвете, нарисованная кодом (никаких файлов логотипов и загрузок из сети).
    ///
    /// Ответить прямо из Isle нельзя: UserNotificationListener отдаёт сторонним приложениям только текст и картинки
    /// уведомления (Notification.Visual → bindings → text elements). Кнопок, полей ввода (toast actions/inputs)
    /// и аргументов запуска в API нет — «нажать» действие уведомления или отправить ответ слушатель не может.
    /// Поэтому клик по плашке просто открывает приложение-отправителя.
    /// </summary>
    public static partial class NotificationApps
    {
        // приложения ПК по куску AUMID/имени: короткое имя и цвет (если Windows не дала DisplayName или значка)
        private static readonly (string key, Known app)[] DesktopApps =
        {
            ("telegram", K("Telegram", "T", 0x2AABEE)), ("discord", K("Discord", "D", 0x5865F2)), ("whatsapp", K("WhatsApp", "W", 0x25D366)),
            ("steam", K("Steam", "S", 0x1B2838)), ("chrome", K("Chrome", "C", 0x4285F4)), ("msedge", K("Edge", "E", 0x0078D4)),
            ("firefox", K("Firefox", "F", 0xFF7139)), ("opera", K("Opera", "O", 0xFF1B2D)), ("yandex", K("Яндекс Браузер", "Я", 0xFC3F1D)),
            ("outlook", K("Outlook", "O", 0x0078D4)), ("microsoft.windowscommunicationsapps", K("Почта", "П", 0x0078D4)),
            ("teams", K("Teams", "T", 0x6264A7)), ("vk", K("VK", "VK", 0x0077FF)), ("slack", K("Slack", "S", 0x4A154B)),
            ("obs", K("OBS", "O", 0x302E31)), ("obsstudio", K("OBS", "O", 0x302E31)), ("epicgames", K("Epic Games", "E", 0x2A2A2A)), ("spotify", K("Spotify", "S", 0x1DB954)),
            ("claude", K("Claude", "C", 0xD97757)), ("viber", K("Viber", "V", 0x7360F2)), ("skype", K("Skype", "S", 0x00AFF0)), ("signal", K("Signal", "S", 0x3A76F0)),
        };

        private static Known LookupDesktop(string text)
        {
            if (string.IsNullOrEmpty(text)) return null;
            foreach (var (key, app) in DesktopApps)
            {
                // короткие ключи («obs», «vk») ищем только как отдельное слово: иначе «Obsidian» стал бы «OBS»
                bool hit = key.Length <= 3 ? HasWord(text, key) : text.Contains(key, StringComparison.OrdinalIgnoreCase);
                if (hit) return app;
            }
            return null;
        }

        /// <summary>Есть ли в тексте слово key (разделители — точка, подчёркивание, восклицательный знак, дефис, пробел, слэш). «obs64» тоже подходит.</summary>
        private static bool HasWord(string text, string key)
        {
            foreach (var part in text.Split(new[] { '.', '_', '!', '-', ' ', '\\', '/' }, StringSplitOptions.RemoveEmptyEntries))
            {
                if (part.Equals(key, StringComparison.OrdinalIgnoreCase)) return true;
                if (part.StartsWith(key, StringComparison.OrdinalIgnoreCase) && part.Length > key.Length
                    && part.Substring(key.Length).All(char.IsDigit)) return true;
            }
            return false;
        }

        /// <summary>Имя приложения из AUMID, когда DisplayName пустой: «Telegram.Desktop» → «Telegram», «Vendor.App_xxx!App» → «App».</summary>
        public static string NameFromAumid(string appId)
        {
            if (string.IsNullOrWhiteSpace(appId)) return "";
            if (LookupDesktop(appId) is { } k) return k.Name;
            var head = appId.Split('!')[0];
            int us = head.IndexOf('_'); if (us > 0) head = head.Substring(0, us);
            var parts = head.Split('.', '\\', '/').Where(x => x.Length > 0).ToArray();
            return parts.Length == 0 ? appId : Capitalize(parts[^1]);
        }

        private static readonly string[] MessengerNames = { "telegram", "whatsapp", "discord", "viber", "signal", "slack", "teams", "skype", "vk", "вконтакте", "messenger", "max", "outlook", "почта", "mail", "gmail", "сообщен", "message" };

        /// <summary>Мессенджер или почта: клик по такому уведомлению открывает приложение, а не ссылку из текста.</summary>
        public static bool IsMessenger(string name) => !string.IsNullOrEmpty(name) && MessengerNames.Any(m => m.Length <= 3
            ? name.Equals(m, StringComparison.OrdinalIgnoreCase) || name.StartsWith(m + " ", StringComparison.OrdinalIgnoreCase)
            : name.Contains(m, StringComparison.OrdinalIgnoreCase));

        /// <summary>Само приложение «Связь с телефоном».</summary>
        public const string PhoneLinkAumid = "Microsoft.YourPhone_8wekyb3d8bbwe!App";
        private const string PhoneMarker = "YourPhoneNotifications_";

        public sealed class Known
        {
            public string Name { get; init; }
            /// <summary>Буквы монограммы (1–2).</summary>
            public string Letter { get; init; }
            public Color Color { get; init; }
            /// <summary>Как это приложение называется на ПК (ищем его AUMID/exe по этому слову).</summary>
            public string Desktop { get; init; }
        }

        private static Known K(string name, string letter, uint rgb, string desktop = null) => new()
        {
            Name = name, Letter = letter, Desktop = desktop,
            Color = Color.FromRgb((byte)(rgb >> 16), (byte)(rgb >> 8), (byte)rgb),
        };

        // пакет телефона (Android / iOS) → приложение. Точное совпадение или начало «пакет.»; частные — раньше общих
        private static readonly (string pkg, Known app)[] PhoneApps =
        {
            ("ph.telegra.Telegraph", K("Telegram", "T", 0x2AABEE, "Telegram")),
            ("org.telegram", K("Telegram", "T", 0x2AABEE, "Telegram")),
            ("org.thunderdog.challegram", K("Telegram X", "T", 0x2AABEE, "Telegram")),
            ("com.whatsapp.w4b", K("WhatsApp Business", "W", 0x25D366, "WhatsApp")),
            ("com.whatsapp", K("WhatsApp", "W", 0x25D366, "WhatsApp")),
            ("net.whatsapp.WhatsApp", K("WhatsApp", "W", 0x25D366, "WhatsApp")),
            ("com.instagram.android", K("Instagram", "I", 0xE1306C, "Instagram")),
            ("com.burbn.instagram", K("Instagram", "I", 0xE1306C, "Instagram")),
            ("com.vkontakte.android", K("ВКонтакте", "VK", 0x0077FF, "VK Messenger")),
            ("com.vk.vkclient", K("ВКонтакте", "VK", 0x0077FF, "VK Messenger")),
            ("com.vk.im", K("VK Мессенджер", "VK", 0x0077FF, "VK Messenger")),
            ("ru.oneme.app", K("MAX", "M", 0x7B4DFF)),
            ("com.discord", K("Discord", "D", 0x5865F2, "Discord")),
            ("com.hammerandchisel.discord", K("Discord", "D", 0x5865F2, "Discord")),
            ("com.viber.voip", K("Viber", "V", 0x7360F2, "Viber")),
            ("com.facebook.orca", K("Messenger", "M", 0x0084FF, "Messenger")),
            ("com.facebook.Messenger", K("Messenger", "M", 0x0084FF, "Messenger")),
            ("com.facebook.katana", K("Facebook", "f", 0x1877F2)),
            ("com.facebook.Facebook", K("Facebook", "f", 0x1877F2)),
            ("org.thoughtcrime.securesms", K("Signal", "S", 0x3A76F0, "Signal")),
            ("org.whispersystems.signal", K("Signal", "S", 0x3A76F0, "Signal")),
            ("com.Slack", K("Slack", "S", 0x4A154B, "Slack")),
            ("com.tinyspeck.chatlyio", K("Slack", "S", 0x4A154B, "Slack")),
            ("com.microsoft.teams", K("Teams", "T", 0x6264A7, "Teams")),
            ("com.microsoft.skype.teams", K("Teams", "T", 0x6264A7, "Teams")),
            ("com.skype.raider", K("Skype", "S", 0x00AFF0, "Skype")),
            ("com.skype.SkypeForiPhone", K("Skype", "S", 0x00AFF0, "Skype")),
            ("com.google.android.apps.messaging", K("Сообщения", "С", 0x1A73E8)),
            ("com.samsung.android.messaging", K("Сообщения", "С", 0x3E91FF)),
            ("com.apple.MobileSMS", K("Сообщения", "С", 0x34C759)),
            ("com.google.android.dialer", K("Телефон", "Т", 0x34A853)),
            ("com.samsung.android.dialer", K("Телефон", "Т", 0x34A853)),
            ("com.google.android.gm", K("Gmail", "G", 0xEA4335)),
            ("com.google.Gmail", K("Gmail", "G", 0xEA4335)),
            ("com.microsoft.office.outlook", K("Outlook", "O", 0x0078D4, "Outlook")),
            ("com.spotify.music", K("Spotify", "S", 0x1DB954, "Spotify")),
            ("com.spotify.client", K("Spotify", "S", 0x1DB954, "Spotify")),
            ("com.google.android.youtube", K("YouTube", "Y", 0xFF0033)),
            ("com.google.ios.youtube", K("YouTube", "Y", 0xFF0033)),
            ("com.twitter.android", K("X", "X", 0x1F1F1F)),
            ("com.atebits.Tweetie2", K("X", "X", 0x1F1F1F)),
            ("com.zhiliaoapp.musically", K("TikTok", "T", 0xFE2C55)),
            ("com.ss.android.ugc.trill", K("TikTok", "T", 0xFE2C55)),
            ("com.snapchat.android", K("Snapchat", "S", 0xFFFC00)),
            ("com.toyopagroup.picaboo", K("Snapchat", "S", 0xFFFC00)),
            ("ru.yandex.music", K("Яндекс Музыка", "Я", 0xFFCC00)),
            ("ru.yandex.mail", K("Яндекс Почта", "Я", 0xFC3F1D)),
            ("ru.yandex.taxi", K("Яндекс Go", "Я", 0xFC3F1D)),
            ("ru.yandex.yandexmaps", K("Яндекс Карты", "Я", 0xFC3F1D)),
            ("ru.yandex.messenger", K("Яндекс Мессенджер", "Я", 0xFC3F1D)),
            ("ru.yandex", K("Яндекс", "Я", 0xFC3F1D)),
            ("com.yandex", K("Яндекс", "Я", 0xFC3F1D)),
            ("ru.mail.mailapp", K("Почта Mail", "@", 0x005FF9)),
            ("ru.sberbankmobile", K("СберБанк", "С", 0x21A038)),
            ("com.idamob.tinkoff.android", K("Т-Банк", "Т", 0xFFDD2D)),
            ("ru.tinkoff", K("Т-Банк", "Т", 0xFFDD2D)),
            ("com.tinkoff", K("Т-Банк", "Т", 0xFFDD2D)),
            ("ru.ozon.app.android", K("Ozon", "O", 0x005BFF)),
            ("com.wildberries.ru", K("Wildberries", "W", 0xCB11AB)),
            ("ru.avito.app", K("Авито", "А", 0x00AAFF)),
        };

        private static readonly Color[] Fallback =
        {
            Color.FromRgb(0x63, 0x66, 0xF1), Color.FromRgb(0x0E, 0xA5, 0xE9), Color.FromRgb(0x10, 0xB9, 0x81), Color.FromRgb(0xF5, 0x9E, 0x0B),
            Color.FromRgb(0xEF, 0x44, 0x44), Color.FromRgb(0xEC, 0x48, 0x99), Color.FromRgb(0x8B, 0x5C, 0xF6), Color.FromRgb(0x14, 0xB8, 0xA6),
        };

        // ===== Кто прислал =====

        /// <summary>Уведомление переслала «Связь с телефоном».</summary>
        public static bool IsPhone(string app, string appId) => NotificationService.IsPhoneLink(app ?? "", appId);

        /// <summary>Пакет приложения на телефоне из AUMID «…!YourPhoneNotifications_ph.telegra.Telegraph» (или null).</summary>
        public static string PhonePackage(string appId)
        {
            if (string.IsNullOrEmpty(appId)) return null;
            int i = appId.IndexOf(PhoneMarker, StringComparison.OrdinalIgnoreCase);
            if (i < 0) return null;
            var pkg = appId.Substring(i + PhoneMarker.Length).Trim();
            return pkg.Length == 0 ? null : pkg;
        }

        /// <summary>Известное приложение телефона по его пакету (или null).</summary>
        public static Known LookupPhone(string pkg)
        {
            if (string.IsNullOrEmpty(pkg)) return null;
            foreach (var (p, app) in PhoneApps)
                if (pkg.Equals(p, StringComparison.OrdinalIgnoreCase) || pkg.StartsWith(p + ".", StringComparison.OrdinalIgnoreCase)) return app;
            return null;
        }

        /// <summary>Человеческое имя приложения: «Telegram» вместо «Связь с телефоном» / пакета.</summary>
        public static string DisplayName(string app, string appId)
        {
            var pkg = PhonePackage(appId);
            if (pkg == null) return app ?? "";
            if (LookupPhone(pkg) is { } k) return k.Name;
            // «Связь с телефоном» иногда сама даёт имя приложения — берём его, если это не её собственное
            if (!string.IsNullOrWhiteSpace(app) && !NotificationService.IsPhoneLink(app, null)) return app;
            return NameFromPackage(pkg);
        }

        /// <summary>«com.example.coolchat.android» → «Coolchat».</summary>
        public static string NameFromPackage(string pkg)
        {
            var skip = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "android", "app", "apps", "client", "mobile", "ios", "iphone", "free", "lite", "pro", "prod", "release" };
            var parts = pkg.Split('.', StringSplitOptions.RemoveEmptyEntries);
            for (int i = parts.Length - 1; i >= 1; i--)
                if (!skip.Contains(parts[i])) return Capitalize(parts[i]);
            return parts.Length > 0 ? Capitalize(parts[^1]) : pkg;
        }

        private static string Capitalize(string s) => s.Length == 0 ? s : char.ToUpper(s[0], CultureInfo.InvariantCulture) + s.Substring(1);

        // ===== Значок =====

        private static readonly Dictionary<string, ImageSource> IconCache = new(StringComparer.OrdinalIgnoreCase);

        /// <summary>Значок этого приложения уже определён (в кэше).</summary>
        public static bool HasIcon(string appId) => appId != null && IconCache.ContainsKey(CacheKey(appId, TargetPx()));

        private static string CacheKey(string id, int px) => id + "|" + px;

        /// <summary>
        /// Сколько физических пикселей нужно значку в плашке: размер плитки (40 DIP) × масштаб экрана × масштаб острова,
        /// округлённый вверх до ступеньки (64/96/128/192/256) — чтобы кэш не плодил десятки размеров.
        /// </summary>
        public static int TargetPx()
        {
            double dpi = 1.0;
            try { if (AppHost.Window != null) dpi = VisualTreeHelper.GetDpi(AppHost.Window).DpiScaleX; } catch { }
            double need = 40 * dpi * Math.Clamp(AppSettings.Current.Scale, 0.7, 2.0);
            foreach (var step in new[] { 64, 96, 128, 192 }) if (need <= step) return step;
            return 256;
        }

        /// <summary>Ширина исходной картинки в файле без декодирования (0 — не узнать).</summary>
        private static int NativeWidth(Uri uri)
        {
            try { return BitmapFrame.Create(uri, BitmapCreateOptions.DelayCreation | BitmapCreateOptions.IgnoreColorProfile, BitmapCacheOption.None).PixelWidth; }
            catch { return 0; }
        }

        /// <summary>
        /// Значок для уведомления (кэш по AUMID). Вызывать в потоке интерфейса: значки оболочки берутся через COM (STA).
        /// packageLogo — логотип из AppInfo уведомления (уже загруженный), может быть null.
        /// </summary>
        public static ImageSource IconFor(string app, string appId, ImageSource packageLogo)
        {
            int px = TargetPx();
            string key = CacheKey(appId ?? app ?? "", px);
            if (IconCache.TryGetValue(key, out var cached)) return cached ?? packageLogo;
            ImageSource result = null;
            try
            {
                var pkg = PhonePackage(appId);
                if (pkg != null)
                {
                    // 1) значок, который «Связь с телефоном» сохранила для этого приложения телефона
                    result = RegisteredIcon(appId, px);
                    // 2) то же приложение на ПК (Telegram Desktop, WhatsApp…)
                    var known = LookupPhone(pkg);
                    if (result == null && known?.Desktop != null) result = DesktopIcon(known.Desktop, px);
                    // 3) монограмма на фирменном цвете
                    result ??= known != null ? Monogram(known.Letter, known.Color) : Monogram(FirstLetter(DisplayName(app, appId)), FallbackColor(pkg));
                }
                else if (!string.IsNullOrEmpty(appId))
                {
                    bool packaged = appId.Contains('!');
                    // стандартный значок «просто exe» (Windows не знает значка приложения) за значок не считаем — ищем дальше
                    var logo = IsGenericIcon(packageLogo) ? null : packageLogo;
                    // у пакетов (Store) логотип из AppInfo самый точный; у обычных exe он бывает пустым — сначала «Пуск»
                    result = packaged ? logo : null;
                    result ??= NotGeneric(RegisteredIcon(appId, px));
                    result ??= NotGeneric(ShellAppIcon(appId, px));
                    // Windows не связала AUMID с ярлыком (Claude, другие Electron/Squirrel) — значок самого exe или ярлыка с тем же именем
                    if (result == null && ResolveExe(app, appId) is { } exe) result = NotGeneric(ShellFileIcon(exe, px));
                    result ??= StartMenuIcon(app, px);
                    result ??= logo;
                    // собственный логотип уведомления крупнее найденного значка — берём его (растровые значки не растягиваем)
                    if (logo is BitmapSource pl && result is BitmapSource rs && pl.PixelWidth > rs.PixelWidth) result = pl;
                    // совсем без значка — монограмма на цвете узнанного приложения
                    if (result == null)
                    {
                        var kd = LookupDesktop(appId) ?? LookupDesktop(app);
                        result = kd != null ? Monogram(kd.Letter, kd.Color) : Monogram(FirstLetter(app), FallbackColor(appId));
                    }
                }
                else result = packageLogo;
                result = Trim(result);
                // программа отдала Windows крошечный значок (у G HUB — 16×16) — берём крупный у её ярлыка в «Пуске»
                if (pkg == null && result is null or DrawingImage or BitmapSource { PixelWidth: < 48 })
                {
                    var big = Trim(StartMenuIcon(app, px));
                    if (big is BitmapSource nb && (result is not BitmapSource small || nb.PixelWidth > small.PixelWidth)) result = nb;
                }
            }
            catch (Exception ex) { Journal.Debug("notify", "значок приложения: " + ex.Message); }
            IconCache[key] = result;
            return result;
        }

        private static string FirstLetter(string name)
        {
            foreach (var ch in name ?? "") if (char.IsLetterOrDigit(ch)) return char.ToUpper(ch).ToString();
            return "•";
        }

        private static Color FallbackColor(string seed)
        {
            int h = 0;
            foreach (var ch in seed ?? "") h = h * 31 + ch;
            return Fallback[(h & 0x7fffffff) % Fallback.Length];
        }

        private static readonly Dictionary<string, ImageSource> Monograms = new();

        /// <summary>Монограмма 64×64: буква (или две) на фирменном цвете. Векторная, заморожена, кэшируется.</summary>
        public static ImageSource Monogram(string letter, Color color)
        {
            letter = string.IsNullOrEmpty(letter) ? "•" : letter;
            string key = letter + "|" + color;
            if (Monograms.TryGetValue(key, out var cached)) return cached;
            const double S = 64;
            // на светлом фоне (Т-Банк, Snapchat, Яндекс Музыка) буква тёмная
            double lum = (0.2126 * color.R + 0.7152 * color.G + 0.0722 * color.B) / 255;
            var fg = lum > 0.62 ? new SolidColorBrush(Color.FromRgb(0x14, 0x14, 0x16)) : Brushes.White;
            var ft = new FormattedText(letter, CultureInfo.InvariantCulture, FlowDirection.LeftToRight,
                new Typeface(new FontFamily("Segoe UI"), FontStyles.Normal, FontWeights.Bold, FontStretches.Normal),
                letter.Length > 1 ? 26 : 32, fg, 1.0);
            var glyph = ft.BuildGeometry(new Point(0, 0));
            var b = glyph.Bounds;
            if (!b.IsEmpty) glyph.Transform = new TranslateTransform((S - b.Width) / 2 - b.X, (S - b.Height) / 2 - b.Y);
            var bg = new SolidColorBrush(color);
            // лёгкий блик сверху — как у настоящих значков, а не плоская заливка
            var sheen = new LinearGradientBrush(Color.FromArgb(0x26, 0xFF, 0xFF, 0xFF), Color.FromArgb(0x00, 0xFF, 0xFF, 0xFF), 90);
            var group = new DrawingGroup();
            group.Children.Add(new GeometryDrawing(bg, null, new RectangleGeometry(new Rect(0, 0, S, S))));
            group.Children.Add(new GeometryDrawing(sheen, null, new RectangleGeometry(new Rect(0, 0, S, S / 2))));
            group.Children.Add(new GeometryDrawing(fg, null, glyph));
            var img = new DrawingImage(group);
            img.Freeze();
            Monograms[key] = img;
            return img;
        }

        /// <summary>Значок из регистрации уведомлений: HKCU\Software\Classes\AppUserModelId\&lt;AUMID&gt;\IconUri.</summary>
        private static ImageSource RegisteredIcon(string appId, int px)
        {
            try
            {
                // регистрация бывает и своя у пользователя, и общая на компьютер (G HUB ставится для всех)
                string uri = null;
                foreach (var root in new[] { Registry.CurrentUser, Registry.LocalMachine })
                {
                    using var k = root.OpenSubKey(@"Software\Classes\AppUserModelId\" + appId);
                    uri = k?.GetValue("IconUri") as string;
                    if (!string.IsNullOrWhiteSpace(uri)) break;
                }
                if (string.IsNullOrWhiteSpace(uri)) return null;
                var path = Environment.ExpandEnvironmentVariables(uri.Trim().Trim('"'));
                if (path.StartsWith("file:", StringComparison.OrdinalIgnoreCase)) path = new Uri(path).LocalPath;
                if (!File.Exists(path)) return null;
                if (path.EndsWith(".exe", StringComparison.OrdinalIgnoreCase) || path.EndsWith(".dll", StringComparison.OrdinalIgnoreCase))
                    return ShellFileIcon(path, px) ?? Win32.ShellIcon(path);
                return LoadImageFile(path, px);
            }
            catch { return null; }
        }

        /// <summary>Значок ярлыка из «Пуска» с точно таким же названием, как у приложения. null — ярлыка нет.</summary>
        private static ImageSource StartMenuIcon(string app, int px)
        {
            if (string.IsNullOrWhiteSpace(app) || app.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0) return null;
            var opt = new EnumerationOptions { RecurseSubdirectories = true, IgnoreInaccessible = true, MaxRecursionDepth = 4 };
            foreach (var dir in new[] { Environment.SpecialFolder.CommonPrograms, Environment.SpecialFolder.Programs })
            {
                try
                {
                    var lnk = Directory.EnumerateFiles(Environment.GetFolderPath(dir), app + ".lnk", opt).FirstOrDefault();
                    if (lnk != null && ShellFileIcon(lnk, px) is { } icon && !IsGenericIcon(icon)) return icon;
                }
                catch { }
            }
            return null;
        }

        /// <summary>
        /// Срезает широкие прозрачные поля: мелкий значок Windows кладёт в середину большой пустой картинки, и в плашке он выглядел точкой.
        /// Обычные поля (до ~15 %) не трогаем.
        /// </summary>
        internal static ImageSource Trim(ImageSource image)
        {
            if (image is not BitmapSource src || src.PixelWidth < 8 || src.PixelHeight < 8) return image;
            try
            {
                BitmapSource b = src.Format == PixelFormats.Pbgra32 ? src : new FormatConvertedBitmap(src, PixelFormats.Pbgra32, null, 0);
                int w = b.PixelWidth, h = b.PixelHeight, x0 = w, y0 = h, x1 = -1, y1 = -1;
                var px = new byte[w * h * 4];
                b.CopyPixels(px, w * 4, 0);
                for (int y = 0; y < h; y++)
                    for (int x = 0; x < w; x++)
                        if (px[(y * w + x) * 4 + 3] > 24)
                        {
                            if (x < x0) x0 = x;
                            if (x > x1) x1 = x;
                            if (y < y0) y0 = y;
                            if (y > y1) y1 = y;
                        }
                if (x1 < 0) return image;
                int content = Math.Max(x1 - x0 + 1, y1 - y0 + 1), full = Math.Max(w, h);
                if (content >= full * 0.85) return image;
                int side = Math.Min(Math.Min(w, h), (int)Math.Ceiling(content * 1.08));
                int left = Math.Clamp((x0 + x1 + 1 - side) / 2, 0, w - side), top = Math.Clamp((y0 + y1 + 1 - side) / 2, 0, h - side);
                var cut = new byte[side * side * 4];
                for (int y = 0; y < side; y++) Buffer.BlockCopy(px, ((top + y) * w + left) * 4, cut, y * side * 4, side * 4);
                var r = BitmapSource.Create(side, side, 96, 96, PixelFormats.Pbgra32, null, cut, side * 4);
                r.Freeze();
                return r;
            }
            catch { return image; }
        }

        private static ImageSource LoadImageFile(string path, int px)
        {
            try
            {
                var img = new BitmapImage();
                img.BeginInit();
                img.CacheOption = BitmapCacheOption.OnLoad; // файл не держим открытым
                img.CreateOptions = BitmapCreateOptions.IgnoreColorProfile;
                img.UriSource = new Uri(path);
                // сжимаем только крупные картинки до нужного размера; мелкие не раздуваем (иначе — мыло)
                if (NativeWidth(img.UriSource) > px) img.DecodePixelWidth = px;
                img.EndInit();
                img.Freeze();
                return img;
            }
            catch { return null; }
        }

        private static readonly Dictionary<string, string> DesktopAumids = new(StringComparer.OrdinalIgnoreCase);

        /// <summary>
        /// AUMID приложения на ПК по слову («Telegram»): среди приложений, присылавших уведомления
        /// (HKCU\…\Notifications\Settings), кроме «Связи с телефоном». null — не нашлось.
        /// </summary>
        public static string FindDesktopAumid(string word)
        {
            if (string.IsNullOrEmpty(word)) return null;
            if (DesktopAumids.TryGetValue(word, out var cached)) return cached;
            string found = null;
            try
            {
                using var root = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings");
                string needle = word.Replace(" ", "");
                foreach (var id in root?.GetSubKeyNames() ?? Array.Empty<string>())
                {
                    if (id.Contains("YourPhone", StringComparison.OrdinalIgnoreCase) || id.Contains("CrossDevice", StringComparison.OrdinalIgnoreCase)
                        || id.Contains("PhoneExperience", StringComparison.OrdinalIgnoreCase)) continue;
                    if (id.Replace(" ", "").Contains(needle, StringComparison.OrdinalIgnoreCase)) { found = id; break; }
                }
            }
            catch { }
            DesktopAumids[word] = found;
            return found;
        }

        /// <summary>Значок такого же приложения на ПК: по его AUMID из «Пуска», иначе по exe из известных мест.</summary>
        private static ImageSource DesktopIcon(string word, int px)
        {
            var aumid = FindDesktopAumid(word);
            var icon = aumid != null ? ShellAppIcon(aumid, px) : null;
            if (icon != null) return icon;
            try
            {
                var exe = AppLauncher.Find(word.ToLowerInvariant());
                if (exe != null && !exe.Contains('|') && File.Exists(exe)) return ShellFileIcon(exe, px) ?? Win32.ShellIcon(exe);
            }
            catch { }
            return null;
        }

        // ----- значок и exe из «Пуска»: shell:AppsFolder\<AUMID> -----

        [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
        private static extern int SHCreateItemFromParsingName(string path, IntPtr pbc, ref Guid riid, [MarshalAs(UnmanagedType.Interface)] out object ppv);

        [StructLayout(LayoutKind.Sequential)] private struct SIZE { public int cx, cy; }

        [ComImport, Guid("bcc18b79-ba16-442f-80c4-8a59c30c463b"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IShellItemImageFactory { [PreserveSig] int GetImage(SIZE size, int flags, out IntPtr phbm); }

        [StructLayout(LayoutKind.Sequential)] private struct PROPERTYKEY { public Guid fmtid; public uint pid; }

        [ComImport, Guid("7e9fb0d3-919f-4307-ab2e-9b1860310c93"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IShellItem2
        {
            // IShellItem
            [PreserveSig] int BindToHandler(IntPtr pbc, ref Guid bhid, ref Guid riid, out IntPtr ppv);
            [PreserveSig] int GetParent(out IntPtr ppsi);
            [PreserveSig] int GetDisplayName(uint sigdn, out IntPtr name);
            [PreserveSig] int GetAttributes(uint mask, out uint attrs);
            [PreserveSig] int Compare(IntPtr psi, uint hint, out int order);
            // IShellItem2
            [PreserveSig] int GetPropertyStore(int flags, ref Guid riid, out IntPtr ppv);
            [PreserveSig] int GetPropertyStoreWithCreateObject(int flags, IntPtr punk, ref Guid riid, out IntPtr ppv);
            [PreserveSig] int GetPropertyStoreForKeys(IntPtr keys, uint count, int flags, ref Guid riid, out IntPtr ppv);
            [PreserveSig] int GetPropertyDescriptionList(ref PROPERTYKEY key, ref Guid riid, out IntPtr ppv);
            [PreserveSig] int Update(IntPtr pbc);
            [PreserveSig] int GetProperty(ref PROPERTYKEY key, IntPtr pv);
            [PreserveSig] int GetCLSID(ref PROPERTYKEY key, out Guid clsid);
            [PreserveSig] int GetFileTime(ref PROPERTYKEY key, out long ft);
            [PreserveSig] int GetInt32(ref PROPERTYKEY key, out int i);
            [PreserveSig] int GetString(ref PROPERTYKEY key, [MarshalAs(UnmanagedType.LPWStr)] out string s);
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct BITMAP { public int bmType, bmWidth, bmHeight, bmWidthBytes; public ushort bmPlanes, bmBitsPixel; public IntPtr bmBits; }

        [StructLayout(LayoutKind.Sequential)]
        private struct BITMAPINFOHEADER
        {
            public uint biSize; public int biWidth, biHeight; public ushort biPlanes, biBitCount;
            public uint biCompression, biSizeImage; public int biXPelsPerMeter, biYPelsPerMeter; public uint biClrUsed, biClrImportant;
        }

        [DllImport("gdi32.dll")] private static extern int GetObject(IntPtr h, int size, out BITMAP bm);
        [DllImport("gdi32.dll")] private static extern int GetDIBits(IntPtr hdc, IntPtr hbm, uint start, uint lines, [Out] byte[] bits, ref BITMAPINFOHEADER bmi, uint usage);
        [DllImport("user32.dll")] private static extern IntPtr GetDC(IntPtr hwnd);
        [DllImport("user32.dll")] private static extern int ReleaseDC(IntPtr hwnd, IntPtr hdc);

        private static readonly Guid IID_ShellItem2 = new("7e9fb0d3-919f-4307-ab2e-9b1860310c93");
        private static readonly Guid IID_ImageFactory = new("bcc18b79-ba16-442f-80c4-8a59c30c463b");

        private static object ShellApp(string aumid, Guid iid)
        {
            var g = iid;
            return SHCreateItemFromParsingName(@"shell:AppsFolder\" + aumid, IntPtr.Zero, ref g, out var o) == 0 ? o : null;
        }

        /// <summary>Значок приложения из «Пуска» (shell:AppsFolder\AUMID) — работает и для Store-пакетов, и для обычных exe.</summary>
        public static ImageSource ShellAppIcon(string aumid, int px = 64)
        {
            if (string.IsNullOrEmpty(aumid)) return null;
            return ImageFromFactory(ShellApp(aumid, IID_ImageFactory), px);
        }

        /// <summary>Крупный значок файла (exe/dll) через IShellItemImageFactory — до 256 px вместо 32 px от ExtractIcon.</summary>
        private static ImageSource ShellFileIcon(string path, int px)
        {
            try
            {
                var g = IID_ImageFactory;
                return SHCreateItemFromParsingName(path, IntPtr.Zero, ref g, out var o) == 0 ? ImageFromFactory(o, px) : null;
            }
            catch { return null; }
        }

        private static ImageSource ImageFromFactory(object o, int px)
        {
            IntPtr hbm = IntPtr.Zero;
            try
            {
                if (o is not IShellItemImageFactory f) return null;
                // SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY — значок, а не миниатюра; без растяжения мелкого до запрошенного
                if (f.GetImage(new SIZE { cx = px, cy = px }, 0x1 | 0x4, out hbm) != 0 || hbm == IntPtr.Zero) return null;
                return FromHBitmap(hbm);
            }
            catch { return null; }
            finally
            {
                if (hbm != IntPtr.Zero) Win32.DeleteObject(hbm);
                if (o != null && Marshal.IsComObject(o)) Marshal.ReleaseComObject(o);
            }
        }

        /// <summary>HBITMAP (32 бит, с альфой) → замороженная картинка. CreateBitmapSourceFromHBitmap теряет прозрачность.</summary>
        private static BitmapSource FromHBitmap(IntPtr hbm)
        {
            if (GetObject(hbm, Marshal.SizeOf<BITMAP>(), out var bm) == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0) return null;
            int w = bm.bmWidth, h = Math.Abs(bm.bmHeight), stride = w * 4;
            var bits = new byte[stride * h];
            var bmi = new BITMAPINFOHEADER { biSize = (uint)Marshal.SizeOf<BITMAPINFOHEADER>(), biWidth = w, biHeight = -h, biPlanes = 1, biBitCount = 32 };
            var dc = GetDC(IntPtr.Zero);
            try { if (GetDIBits(dc, hbm, 0, (uint)h, bits, ref bmi, 0) == 0) return null; }
            finally { ReleaseDC(IntPtr.Zero, dc); }
            bool alpha = false;
            for (int i = 3; i < bits.Length; i += 4) if (bits[i] != 0) { alpha = true; break; }
            var src = BitmapSource.Create(w, h, 96, 96, alpha ? PixelFormats.Pbgra32 : PixelFormats.Bgr32, null, bits, stride);
            src.Freeze();
            return src;
        }

        /// <summary>Exe обычного (не Store) приложения из «Пуска» по AUMID — System.Link.TargetParsingPath. null — не узнать.</summary>
        public static string ShellAppExe(string aumid)
        {
            if (string.IsNullOrEmpty(aumid) || aumid.Contains('!')) return null;
            object o = null;
            try
            {
                o = ShellApp(aumid, IID_ShellItem2);
                if (o is not IShellItem2 item) return null;
                var key = new PROPERTYKEY { fmtid = new Guid("B9B4B3FC-2B51-4A42-B5D8-324146AFCF25"), pid = 2 };
                if (item.GetString(ref key, out var path) != 0 || string.IsNullOrEmpty(path)) return null;
                return path.EndsWith(".exe", StringComparison.OrdinalIgnoreCase) && File.Exists(path) ? path : null;
            }
            catch { return null; }
            finally { if (o != null && Marshal.IsComObject(o)) Marshal.ReleaseComObject(o); }
        }

        // ===== Клик =====

        /// <summary>
        /// Открыть то, откуда пришло уведомление. Идёт в фоне (COM-активация и поиск окон не тормозят остров).
        /// 1) есть launch тоста и COM-активатор приложения — делаем ровно то, что сделала бы Windows по клику на тост
        ///    (Telegram открывает нужный чат, Electron-приложения — свою страницу); потом дотягиваем окно вперёд;
        /// 2) Telegram без launch — окно и поиск чата по имени из заголовка;
        /// 3) иначе — окно приложения (по AUMID, по exe, по имени процесса) или запуск.
        /// </summary>
        public static bool Activate(string appId, string title = null, string launchArgs = null, string appName = null)
        {
            if (string.IsNullOrWhiteSpace(appId) && string.IsNullOrWhiteSpace(appName)) return false;
            // разрешение на передний план даём сразу, пока остров — активный процесс (клик только что был по нему)
            NotificationWindows.AllowAnyForeground();
            _ = System.Threading.Tasks.Task.Run(() =>
            {
                try { ActivateCore(appId, title, launchArgs, appName); }
                catch (Exception ex) { Journal.Debug("notify", "клик по уведомлению: " + ex.GetType().Name); }
            });
            return true;
        }

        private static void ActivateCore(string appId, string title, string launchArgs, string appName)
        {
            bool phone = NotificationService.IsPhoneLink(appName ?? "", appId);
            bool hasLaunch = !phone && !string.IsNullOrEmpty(launchArgs) && !string.IsNullOrEmpty(appId);
            // Telegram: прямая ссылка на чат из peer/msg тоста — надёжнее активатора (тот иногда отвечает «ок», но чат не открывает)
            if (hasLaunch && TelegramChat.IsTelegramDesktop(appId) && TelegramChat.DeepLink(launchArgs) is { } tg && OpenUri(tg))
            {
                Journal.Info("notify", "клик по уведомлению → ссылка на чат Telegram");
                FollowToFront(appId, appName);
                return;
            }
            // 1) активатор тостов приложения — ровно то, что сделала бы Windows по клику
            if (hasLaunch && ToastActivate(appId, launchArgs))
            {
                Journal.Info("notify", "клик по уведомлению → активатор приложения");
                FollowToFront(appId, appName);
                return;
            }
            // 2) своя замена активатору: ссылка внутри launch (сайт из уведомления браузера, протокол самого приложения)
            if (hasLaunch && UriFromLaunch(launchArgs, appName, appId) is { } uri && OpenUri(uri))
            {
                Journal.Info("notify", "клик по уведомлению → ссылка из уведомления");
                FollowToFront(appId, appName);
                return;
            }
            // 3) пакет (Store): запуск с аргументом тоста — приложение получает его так же, как при клике по уведомлению
            if (hasLaunch && appId.Contains('!') && NotificationService.LaunchApp(appId, launchArgs))
            {
                Journal.Info("notify", "клик по уведомлению → пакет с аргументом тоста");
                FollowToFront(appId, appName);
                return;
            }
            if (!phone && TelegramChat.IsTelegramDesktop(appId))
            {
                var chat = TelegramChat.ChatName(title);
                var ok = ActivateApp(appId, appName);
                if (ok && chat != null) TelegramChat.OpenChatAsync(chat);
                return;
            }
            ActivateApp(appId, appName);
        }

        private static bool OpenUri(string uri)
        {
            try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(uri) { UseShellExecute = true })?.Dispose(); return true; }
            catch (Exception ex) { Journal.Debug("notify", "ссылка не открылась: " + ex.GetType().Name); return false; }
        }

        /// <summary>После активации тостом приложение само открывает нужное место, но вперёд его окно Windows может не пустить — дотягиваем.</summary>
        private static void FollowToFront(string appId, string appName)
        {
            var exe = ResolveExe(appName, appId);
            var name = exe != null ? Path.GetFileName(exe) : null;
            if (name != null)
                for (int i = 0; i < 8; i++)
                {
                    System.Threading.Thread.Sleep(150);
                    if (string.Equals(NotificationWindows.ForegroundExeName(), name, StringComparison.OrdinalIgnoreCase)) return; // приложение вышло само
                }
            else System.Threading.Thread.Sleep(600);
            if (NotificationWindows.FocusByAumid(appId)) return;
            if (name != null) NotificationWindows.FocusByExeName(name);
        }

        private static bool ActivateApp(string appId, string appName)
        {
            NotificationWindows.AllowAnyForeground();
            if (NotificationService.IsPhoneLink(appName ?? "", appId))
            {
                Journal.Info("notify", "клик по уведомлению с телефона → «Связь с телефоном»");
                if (NotificationWindows.FocusByAumid(PhoneLinkAumid)) return true;
                return NotificationService.LaunchApp(PhoneLinkAumid);
            }
            try
            {
                // 1) окно с тем же AUMID (Store-приложения, PWA)
                if (NotificationWindows.FocusByAumid(appId)) { Journal.Info("notify", "клик по уведомлению → окно по AUMID"); return true; }
                // 2) exe приложения: из «Пуска» по AUMID, среди запущенных процессов, по ярлыку с тем же именем
                var exe = ResolveExe(appName, appId);
                if (exe != null)
                {
                    var name = Path.GetFileName(exe);
                    if (NotificationWindows.FocusByExe(exe) || NotificationWindows.FocusByExeName(name) || AppLauncher.FocusRunning(exe))
                    { Journal.Info("notify", "клик по уведомлению → окно " + name); return true; }
                    // 3) окна нет (свёрнуто в трей) — повторный запуск показывает окно уже работающего экземпляра; потом дотягиваем вперёд
                    System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(exe) { UseShellExecute = true, WorkingDirectory = Path.GetDirectoryName(exe) })?.Dispose();
                    Journal.Info("notify", "клик по уведомлению → запуск " + name);
                    for (int i = 0; i < 20; i++)
                    {
                        System.Threading.Thread.Sleep(150);
                        if (string.Equals(NotificationWindows.ForegroundExeName(), name, StringComparison.OrdinalIgnoreCase)) break;
                        if (i >= 3 && NotificationWindows.FocusByExeName(name)) break;
                    }
                    return true;
                }
            }
            catch (Exception ex) { Journal.Debug("notify", "активация: " + ex.GetType().Name); }
            Journal.Info("notify", "клик по уведомлению → запуск приложения");
            if (!string.IsNullOrEmpty(appId) && NotificationService.LaunchApp(appId)) return true;
            // 4) Windows не знает такой AUMID — ярлык «Пуска» с именем приложения
            var lnk = StartMenuLink(appName);
            if (lnk == null) { Journal.Debug("notify", "клик по уведомлению: приложение не найдено"); return false; }
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(lnk) { UseShellExecute = true })?.Dispose();
            return true;
        }
    }
}
