using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json;

namespace Isle.Services
{
    public static class Storage
    {
        /// <summary>Папка данных. ISLE_DATA_DIR — своя папка для тестов и проверочных сборок: настоящие настройки они трогать не должны.</summary>
        public static readonly string Dir = Environment.GetEnvironmentVariable("ISLE_DATA_DIR") is { Length: > 0 } own ? own
            : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "Isle");

        private static readonly JsonSerializerOptions Opts = new() { WriteIndented = true };

        public static T Load<T>(string name) where T : new()
        {
            try
            {
                var path = Path.Combine(Dir, name);
                if (File.Exists(path))
                {
                    try { return JsonSerializer.Deserialize<T>(File.ReadAllText(path)) ?? new T(); }
                    catch (Exception ex)
                    {
                        // битый файл — сохраняем копию, прежде чем его перезапишут настройками по умолчанию
                        try { File.Copy(path, path + ".bad", true); } catch { }
                        try { Journal.Error("storage", name + " не прочитался (копия: " + name + ".bad): " + ex.Message); } catch { }
                    }
                }
            }
            catch { }
            return new T();
        }

        // одно общее .tmp на файл: две записи сразу (UI и фоновый поток) не должны перемешаться
        private static readonly object SaveLock = new();

        /// <summary>Сериализация в том же виде, что и при записи файла (для тех, кто пишет в фоне готовым текстом).</summary>
        public static string Serialize<T>(T value) => JsonSerializer.Serialize(value, Opts);

        public static void Save<T>(string name, T value) => SaveText(name, Serialize(value));

        /// <summary>Атомарная запись готового текста: временный файл и замена. Потокобезопасна (общий замок).</summary>
        public static void SaveText(string name, string json)
        {
            lock (SaveLock)
            {
                try
                {
                    Directory.CreateDirectory(Dir);
                    var path = Path.Combine(Dir, name);
                    var tmp = path + ".tmp";
                    File.WriteAllText(tmp, json);
                    File.Move(tmp, path, true);
                }
                catch (Exception ex)
                {
                    // настройки не записались — хотя бы в журнал, а не молча
                    try { Journal.Error("storage", name + " не записался: " + ex.Message); } catch { }
                }
            }
        }
    }

    public class SavedCity
    {
        public string Name { get; set; } = "";
        public double Latitude { get; set; }
        public double Longitude { get; set; }
    }

    public class AppSettings
    {
        // Модули
        public bool MediaEnabled { get; set; } = true;
        public bool LyricsEnabled { get; set; } = true;
        public bool VolumeToasts { get; set; } = true;
        public bool LayoutToasts { get; set; } = true;
        public bool CapsToasts { get; set; } = true;
        public bool BatteryToasts { get; set; } = true;
        /// <summary>Предупреждать, когда садятся беспроводные мышь, наушники, клавиатура (Bluetooth, G HUB).</summary>
        public bool DeviceBatteryToasts { get; set; } = true;
        public bool NotificationToasts { get; set; } = true;
        /// <summary>Убирать плашку Windows: уведомление видно только в острове (без дублей справа снизу).</summary>
        public bool NotificationsOnlyInIsland { get; set; }
        /// <summary>
        /// Какие всплывающие баннеры Windows Isle выключил (AppUserModelId → прежнее значение ShowBanner, −1 — не было).
        /// Нужно, чтобы вернуть всё как было, когда «только в острове» выключат.
        /// </summary>
        public Dictionary<string, int> BannersOff { get; set; } = new();
        public bool ClipboardHistory { get; set; } = true;
        public int ClipboardLimit { get; set; } = 50;
        public bool HideInFullscreen { get; set; } = true;
        public bool ExpandOnHover { get; set; } = true;
        public bool DoNotDisturb { get; set; } = false;

        // OLED-режим: чёлка полностью скрыта, появляется при наведении на верхний край экрана
        public bool OledMode { get; set; } = false;
        public int OledRevealSeconds { get; set; } = 10;
        public double Scale { get; set; } = 1.0;
        /// <summary>По умолчанию остров не попадает на скриншоты, запись и трансляции.</summary>
        public bool ShowInCaptures { get; set; } = false;
        public bool VpnStatus { get; set; } = true;
        public bool ClipboardImages { get; set; } = true;
        public List<string> Launcher { get; set; } = new();

        // Погода
        public string City { get; set; } = "Москва";
        public double Latitude { get; set; } = 55.7558;
        public double Longitude { get; set; } = 37.6173;
        /// <summary>Сохранённые города для вкладки «Погода» (до 6). Первый — основной (City/Latitude/Longitude), по нему температура в острове.</summary>
        public List<SavedCity> Cities { get; set; } = new();
        public const int MaxCities = 6;

        /// <summary>Приводит список в порядок: старый одиночный город мигрирует в список, первый всегда равен основному, без дублей.</summary>
        public List<SavedCity> SyncCities()
        {
            Cities ??= new();
            var primary = new SavedCity { Name = City, Latitude = Latitude, Longitude = Longitude };
            if (Cities.Count == 0) Cities.Add(primary); else Cities[0] = primary;
            for (int i = Cities.Count - 1; i >= 1; i--)
                if (Cities.Take(i).Any(c => string.Equals(c.Name, Cities[i].Name, StringComparison.CurrentCultureIgnoreCase)))
                    Cities.RemoveAt(i);
            if (Cities.Count > MaxCities) Cities.RemoveRange(MaxCities, Cities.Count - MaxCities);
            return Cities;
        }

        /// <summary>Делает город основным (он же — в острове), остальные сохраняет.</summary>
        public void SetPrimaryCity(SavedCity c)
        {
            SyncCities();
            Cities.RemoveAll(x => string.Equals(x.Name, c.Name, StringComparison.CurrentCultureIgnoreCase));
            Cities.Insert(0, c);
            City = c.Name; Latitude = c.Latitude; Longitude = c.Longitude;
            SyncCities();
        }

        // ИИ
        /// <summary>Сервис ИИ: groq | gemini | openrouter | polza | openai | anthropic | ollama | custom.</summary>
        public string AiPreset { get; set; } = "groq";
        /// <summary>Базовый адрес OpenAI-совместимого API (…/v1). Для Anthropic не используется.</summary>
        public string AiBaseUrl { get; set; } = "https://api.groq.com/openai/v1";
        [System.Text.Json.Serialization.JsonIgnore]
        public string AiProvider => AiPreset == "anthropic" ? "anthropic" : "openai";
        /// <summary>Ключ хранится зашифрованным через Windows DPAPI (расшифровать может только этот пользователь Windows).</summary>
        public string AiKeyProtected { get; set; } = "";

        [System.Text.Json.Serialization.JsonIgnore]
        public string AiKey
        {
            get
            {
                if (string.IsNullOrEmpty(AiKeyProtected)) return "";
                try
                {
                    var raw = System.Security.Cryptography.ProtectedData.Unprotect(
                        Convert.FromBase64String(AiKeyProtected), null, System.Security.Cryptography.DataProtectionScope.CurrentUser);
                    return System.Text.Encoding.UTF8.GetString(raw);
                }
                catch { return ""; }
            }
            set
            {
                if (string.IsNullOrEmpty(value)) { AiKeyProtected = ""; return; }
                var enc = System.Security.Cryptography.ProtectedData.Protect(
                    System.Text.Encoding.UTF8.GetBytes(value), null, System.Security.Cryptography.DataProtectionScope.CurrentUser);
                AiKeyProtected = Convert.ToBase64String(enc);
            }
        }
        public string AiModel { get; set; } = "llama-3.3-70b-versatile";

        // Голос в текст (Whisper)
        public string VoicePreset { get; set; } = "groq"; // groq | polza | openai | custom
        public string VoiceBaseUrl { get; set; } = "https://api.groq.com/openai/v1";
        public string VoiceModel { get; set; } = "whisper-large-v3";
        public string VoiceKeyProtected { get; set; } = "";
        public string VoiceLanguage { get; set; } = ""; // "" — сам определит, ru, en
        public bool VoiceAutoPaste { get; set; } = true;
        /// <summary>После распознавания ИИ расставляет знаки препинания (слова не меняет).</summary>
        public bool VoicePunctuate { get; set; } = true;
        [System.Text.Json.Serialization.JsonIgnore]
        public string VoiceKey { get => Unprotect(VoiceKeyProtected); set => VoiceKeyProtected = Protect(value); }

        // OBS (запись экрана через obs-websocket)
        public int ObsPort { get; set; } = 4455;
        /// <summary>Куда OBS кладёт записи, начатые из Isle (пусто — как в настройках OBS).</summary>
        public string ObsRecordFolder { get; set; } = "";
        public string ObsPasswordProtected { get; set; } = "";
        [System.Text.Json.Serialization.JsonIgnore]
        public string ObsPassword { get => Unprotect(ObsPasswordProtected); set => ObsPasswordProtected = Protect(value); }

        // Внешний вид
        public string AccentHex { get; set; } = "#ECECF1";
        public double IslandOpacity { get; set; } = 1.0;
        /// <summary>Нижняя часть пилюли и край под музыку подкрашиваются цветом обложки.</summary>
        public bool CoverTint { get; set; } = true;
        /// <summary>Частота анимаций, кадров/с: 30, 60, 120 или 0 — как у монитора.</summary>
        public int MaxFps { get; set; } = 60;
        /// <summary>Отрисовка острова: always — всегда видеокартой (без переключения на процессор), auto — при занятой видеокарте (игра) уходит на процессор.</summary>
        public string GpuRender { get; set; } = "always";
        /// <summary>Окно острова без layered-битмапа (композиция видеокартой, клики вне острова пропускаются сами). Применяется после перезапуска.</summary>
        public bool IslandGpuExperimental { get; set; }   // GPU-композиция окна острова: экспериментально, по умолчанию выкл (мерцание белым, клики в середине экрана на части систем)
        public string Character { get; set; } = "pixel"; // eyes | pixel | none
        /// <summary>Одежда Клоди: auto — по погоде, иначе имя наряда (Cowboy, Crown, Wizard, Pirate, Chef, Frost, Autumn, Storm, Heat, Winter, Sunny, Summer, None).</summary>
        public string BuddyOutfit { get; set; } = "auto";
        /// <summary>Режим выреза: «off», «browser» — окна ниже чёлки, пока впереди браузер, «always» — всегда.</summary>
        public string NotchMode { get; set; } = "off";
        /// <summary>Порядок вкладок раскрытой чёлки (id). Новые вкладки из обновлений добавляются сами — см. Helpers.IslandTabs.</summary>
        public List<string> TabOrder { get; set; }
        /// <summary>Спрятанные вкладки (Главную спрятать нельзя).</summary>
        public List<string> HiddenTabs { get; set; } = new();
        /// <summary>Последняя открытая вкладка острова — после перезапуска открываем её, а не «Главную».</summary>
        public string LastTab { get; set; } = "home";
        /// <summary>Порт странички для телефона (постоянный — разрешение брандмауэра не теряется).</summary>
        public int PhonePort { get; set; }
        /// <summary>Страничка телефона по https через local-ip.sh (без интернета у телефона — выключить, будет http).</summary>
        public bool PhoneHttps { get; set; } = true;
        /// <summary>
        /// Постоянный ключ странички телефона: привязал один раз — закладка на телефоне работает и после перезапуска.
        /// «Привязать заново» выдаёт новый ключ, старая ссылка перестаёт открываться.
        /// </summary>
        public string PhoneToken { get; set; }
        /// <summary>Напоминания о событиях календаря плашкой в чёлке.</summary>
        public bool CalendarReminders { get; set; } = true;
        /// <summary>Звук в момент начала события.</summary>
        public bool CalendarSound { get; set; } = true;
        /// <summary>Вид календаря: «day», «week», «month».</summary>
        public string CalendarMode { get; set; } = "month";
        /// <summary>Привязанный телефон («iPhone · Safari»), null — ещё не привязан.</summary>
        public string PhonePairedName { get; set; }
        /// <summary>«Новый год на острове» (снег и гирлянда): «auto» — по датам (см. SnowFrom*/SnowTo*), «on» — всегда, «off» — никогда (в интерфейсе: Авто / Вкл / Выкл).</summary>
        public string WinterSnow { get; set; } = "auto";
        /// <summary>Снег из-под острова (при включённом «Новом годе» по датам снег ещё идёт и когда за окном снег).</summary>
        public bool SnowEnabled { get; set; } = true;
        /// <summary>Сколько снега, %: 100..300 с шагом 25 (читает код снегопада).</summary>
        public int SnowAmount { get; set; } = 100;
        /// <summary>Скорость накопления сугробов, %: 50..300 (100 — штатная).</summary>
        public int PileSpeed { get; set; } = 100;
        /// <summary>Снег падает до низа экрана, а не только под островом (читает код снегопада).</summary>
        public bool SnowFullScreen { get; set; } = false;
        /// <summary>Гирлянда: «off» — нет, «blink» — мигает, «wave» — волна яркости вдоль провода, «music» — лампочки живут под музыку.</summary>
        public string GarlandMode { get; set; } = "blink";
        /// <summary>Старое поле «Garland» (auto/on/off): только читаем из старого файла настроек; «off» превращается в GarlandMode = «off». Не пишется.</summary>
        [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
        public string Garland { get => null; set { if (value == "off") GarlandMode = "off"; } }
        /// <summary>Сезон праздников: с какого дня/месяца по какой (включительно). По умолчанию 15 декабря – 15 января.</summary>
        public int SnowFromDay { get; set; } = 15;
        public int SnowFromMonth { get; set; } = 12;
        public int SnowToDay { get; set; } = 15;
        public int SnowToMonth { get; set; } = 1;

        private static readonly string[] MonthsGen = { "января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря" };

        /// <summary>Дата попадает в сезон праздников из настроек (диапазон может переходить через Новый год: 1 дек – 14 янв).</summary>
        public static bool IsHolidaySeason(DateTime d)
        {
            var s = Current;
            int from = Math.Clamp(s.SnowFromMonth, 1, 12) * 100 + Math.Clamp(s.SnowFromDay, 1, 31);
            int to = Math.Clamp(s.SnowToMonth, 1, 12) * 100 + Math.Clamp(s.SnowToDay, 1, 31);
            int x = d.Month * 100 + d.Day;
            return from <= to ? x >= from && x <= to : x >= from || x <= to;
        }

        /// <summary>Праздничное оформление действует сегодня: «Всегда» — да, «Нет» — нет, «По датам» — если сезон.</summary>
        public static bool HolidayActive(DateTime d)
        {
            var m = Current.WinterSnow ?? "auto";
            return m == "on" || (m == "auto" && IsHolidaySeason(d));
        }

        /// <summary>Сезон словами для подписей: «1 декабря – 14 января».</summary>
        public static string SeasonText()
        {
            var s = Current;
            return $"{Math.Clamp(s.SnowFromDay, 1, 31)} {MonthsGen[Math.Clamp(s.SnowFromMonth, 1, 12) - 1]} – {Math.Clamp(s.SnowToDay, 1, 31)} {MonthsGen[Math.Clamp(s.SnowToMonth, 1, 12) - 1]}";
        }

        /// <summary>Нижний край острова танцует под музыку (волны до 5 px).</summary>
        public bool EdgeDance { get; set; } = false;
        /// <summary>Экспериментальные сугробы на окнах; можно выключить отдельно от снегопада.</summary>
        public bool WindowSnowPiles { get; set; } = true;
        /// <summary>Тема: «dark» — чёрная, «sunset» — закат (неон, размытые пальмы за матовым стеклом).</summary>
        public string Theme { get; set; } = "dark";
        public bool FirstRunDone { get; set; } = false;
        /// <summary>Приветствие первого запуска уже показано (или закрыто).</summary>
        public bool WelcomeShown { get; set; }
        /// <summary>Настроек ещё не было на диске — это самый первый запуск Isle на этом компьютере.</summary>
        [System.Text.Json.Serialization.JsonIgnore] public static bool IsFreshInstall { get; private set; }
        /// <summary>Подсказка из трея «Isle запущен» уже показывалась.</summary>
        public bool TrayHintShown { get; set; } = false;
        public bool AutoUpdateCheck { get; set; } = true;
        public bool ScaleFixV2 { get; set; } = false;
        public bool ObsStatus { get; set; } = true;
        /// <summary>Брать скорость, объём и остаток загрузки прямо из Steam (Isle сам включает это в Steam).</summary>
        public bool SteamExactSpeed { get; set; } = true;
        /// <summary>Точная скорость хоть раз заработала — кнопку «Включить точную скорость» больше не показываем.</summary>
        public bool SteamExactActivated { get; set; } = false;
        public bool VoiceDefaultsV2 { get; set; } = false;

        // Музыка
        /// <summary>Пилюля во время музыки: bars (обычная) | title (с названием) | mini (мини-плеер) | lyrics (с текстом).</summary>
        public string MusicPill { get; set; } = "title";
        /// <summary>Плеер на «Главной»: mirror (мягкое зеркало) | fill (заливка) | compact (компактный).</summary>
        public string HomePlayer { get; set; } = "glow";
        /// <summary>Разовый перевод «Зеркала» (бывшего умолчания) на «Свечение» выполнен — выбор «Зеркало» потом сохраняется.</summary>
        public bool HomePlayerGlowMigrated { get; set; }
        public bool LyricsOnHome { get; set; } = true;
        public bool ShowClock { get; set; } = true;
        public bool ClockSeconds { get; set; } = false;
        /// <summary>В игре вместо часов и погоды — нагрузка ПК («процессор · видеокарта · память · сеть»), пока нет музыки, записи и таймера.</summary>
        public bool LoadInGames { get; set; } = true;
        /// <summary>Игры, добавленные вручную (файл .exe или имя процесса). Список подменять целиком: его читает и фоновый поток.</summary>
        public List<ManualGame> ManualGames { get; set; } = new();
        /// <summary>Ключи игр, для которых игровой режим выключен (steam:…, epic:…, proc:…). Тоже подменять целиком.</summary>
        public List<string> DisabledGames { get; set; } = new();

        // Spotify (необязательно): только для текста песен из Spicy Lyrics. Без привязки — LRCLIB, как раньше.
        /// <summary>Client ID своего приложения с developer.spotify.com (вход через PKCE, секрет не нужен).</summary>
        public string SpotifyClientId { get; set; } = "";
        /// <summary>Токены Spotify хранятся зашифрованными через Windows DPAPI — как ключ ИИ.</summary>
        public string SpotifyRefreshProtected { get; set; } = "";
        /// <summary>Ключ developer API Spicy Lyrics (sl_sk_…) — свой у пользователя, зашифрован DPAPI.</summary>
        public string SpicyKeyProtected { get; set; } = "";
        public string SpotifyAccessProtected { get; set; } = "";
        /// <summary>Когда истекает токен доступа (UTC).</summary>
        public DateTime SpotifyTokenExpiry { get; set; }
        /// <summary>Имя привязанного аккаунта Spotify («Не привязан», если пусто).</summary>
        public string SpotifyUserName { get; set; } = "";
        /// <summary>Права, которые Spotify реально выдал токену (через пробел). Пусто — привязка старая, права неизвестны.</summary>
        public string SpotifyScopes { get; set; } = "";
        [System.Text.Json.Serialization.JsonIgnore]
        public string SpotifyRefreshToken { get => Unprotect(SpotifyRefreshProtected); set => SpotifyRefreshProtected = Protect(value); }
        [System.Text.Json.Serialization.JsonIgnore]
        public string SpicyKey { get => Unprotect(SpicyKeyProtected); set => SpicyKeyProtected = Protect(value); }
        [System.Text.Json.Serialization.JsonIgnore]
        public string SpotifyAccessToken { get => Unprotect(SpotifyAccessProtected); set => SpotifyAccessProtected = Protect(value); }

        public static string Protect(string value)
        {
            if (string.IsNullOrEmpty(value)) return "";
            var enc = System.Security.Cryptography.ProtectedData.Protect(
                System.Text.Encoding.UTF8.GetBytes(value), null, System.Security.Cryptography.DataProtectionScope.CurrentUser);
            return Convert.ToBase64String(enc);
        }

        public static string Unprotect(string value)
        {
            if (string.IsNullOrEmpty(value)) return "";
            try
            {
                return System.Text.Encoding.UTF8.GetString(System.Security.Cryptography.ProtectedData.Unprotect(
                    Convert.FromBase64String(value), null, System.Security.Cryptography.DataProtectionScope.CurrentUser));
            }
            catch { return ""; }
        }

        // Прочее
        public string Hotkey { get; set; } = "Ctrl+Alt+Space";
        public string HotkeyCommand { get; set; } = "Ctrl+Alt+K";
        public string HotkeyClipboard { get; set; } = "Ctrl+Alt+V";
        public string HotkeyScreenshot { get; set; } = "Ctrl+Alt+S";
        public string HotkeyVoice { get; set; } = "Ctrl+Alt+D";
        public string HotkeyVoiceCommand { get; set; } = "Ctrl+Alt+A";
        public string HotkeyCollapse { get; set; } = "Escape";
        /// <summary>Командная строка по Alt+Пробел (приложения, действия острова, калькулятор, поиск).</summary>
        public bool CommandBarHotkey { get; set; } = true;
        /// <summary>Сколько раз и когда запускали пункты Alt+Пробел (ключ — «app:путь» или «act:название»): от этого зависит порядок выдачи.</summary>
        public Dictionary<string, LaunchStat> LaunchStats { get; set; } = new();
        /// <summary>Запись выбранной области видео (встроенная запись).</summary>
        public string HotkeyRecord { get; set; } = "Ctrl+Alt+R";
        /// <summary>Чем записывать экран: «isle» — встроенная запись области, «obs» — через OBS.</summary>
        public string RecordEngine { get; set; } = "isle";
        public bool RecordSystemAudio { get; set; } = true;
        public bool RecordMic { get; set; }
        /// <summary>Клавиша PrintScreen делает снимок через Isle (выделение области, карточка в чёлке).</summary>
        public bool PrintScreenIsle { get; set; }
        /// <summary>Сохранять снимки Isle в «Изображения\\Isle» (а не только в буфер обмена).</summary>
        public bool SaveScreenshots { get; set; } = true;
        /// <summary>Рисовать пометки на снимке видеокартой (быстрее, но на части ПК — чёрные прямоугольники). По умолчанию — процессор.</summary>
        public bool CaptureGpuRender { get; set; }
        /// <summary>Снимок, затемнение и мозаику рисует графический слой Windows (видеокарта, частота монитора).</summary>
        public bool CaptureComposition { get; set; } = true;
        /// <summary>Подробный журнал для отладки (временно включён по умолчанию — чтобы по журналу было видно всё).</summary>
        public bool DebugLog { get; set; } = true;
        public bool Use24h { get; set; } = true;

        private static AppSettings _current;
        public static AppSettings Current
        {
            get
            {
                if (_current != null) return _current;
                try { IsFreshInstall = !File.Exists(Path.Combine(Storage.Dir, "settings.json")); } catch { }
                return _current = Migrate(Storage.Load<AppSettings>("settings.json"));
            }
        }

        /// <summary>Старые значения по умолчанию → новые (облегчённый turbo хуже ставит знаки препинания).</summary>
        internal static AppSettings Migrate(AppSettings s)
        {
            if (s == null) return new AppSettings();
            // файл, отредактированный руками или битый по полям, может прислать null вместо списка — иначе падают вкладки и уведомления
            s.BannersOff ??= new();
            s.LaunchStats ??= new();
            s.Launcher ??= new();
            s.HiddenTabs ??= new();
            s.Cities ??= new();
            (s.ManualGames ??= new()).RemoveAll(g => g == null);
            (s.DisabledGames ??= new()).RemoveAll(k => k == null);
            s.AiPreset ??= "groq";
            s.Theme ??= "dark";
            if (s.VoiceModel == "whisper-large-v3-turbo") s.VoiceModel = "whisper-large-v3";
            if (s != null && s.AiPreset is "deepseek" or "pollinations") s.AiPreset = "custom"; // убранные из списка сервисы — адрес и ключ остаются
            if (s != null && s.VoicePreset == "pollinations") s.VoicePreset = "custom";
            // Раньше «Зеркало» было только стилем по умолчанию. Новое «Свечение» — новый дефолт;
            // старый размытый вариант остаётся доступен в настройках — поэтому переводим только один раз.
            if (s != null && !s.HomePlayerGlowMigrated)
            {
                if (s.HomePlayer == "mirror") s.HomePlayer = "glow";
                s.HomePlayerGlowMigrated = true;
            }
            return s;
        }
        private static Dictionary<string, string> _lastSaved;

        internal Dictionary<string, string> SnapshotForLog()
        {
            var now = new Dictionary<string, string>();
            foreach (var p in GetType().GetProperties())
            {
                if (!p.CanRead || p.GetIndexParameters().Length > 0 || p.GetMethod.IsStatic) continue;
                object v;
                try { v = p.GetValue(this); } catch { continue; }
                var str = v is System.Collections.IEnumerable && v is not string ? JsonSerializer.Serialize(v) : v?.ToString() ?? "null";
                // ключи и пароли, а также имена и места, которые ввёл пользователь (город, аккаунт, телефон, папки, программы), — звёздочками
                if (System.Text.RegularExpressions.Regex.IsMatch(p.Name, "Key|Password|Token|Protected|UserName|PairedName|City|Cities|Launcher|LaunchStats|Folder|ManualGames|DisabledGames")) str = string.IsNullOrEmpty(str) || str == "null" ? "(пусто)" : "***";
                now[p.Name] = str;
            }
            return now;
        }

        /// <summary>Запомнить настройки как исходные — следующие сохранения пишут в журнал только отличия.</summary>
        public void LogBaseline() { try { _lastSaved = SnapshotForLog(); } catch { } }

        // ---------- отложенная запись (ползунки) ----------
        private static System.Windows.Threading.DispatcherTimer _saveTimer;
        private static AppSettings _pendingSave;

        /// <summary>
        /// Запись с паузой: ползунок шлёт десятки изменений за секунду — на диск пишем один раз,
        /// когда пользователь перестал двигать на 400 мс. Вызывать с UI-потока.
        /// </summary>
        public void SaveSoon()
        {
            if (_saveTimer == null)
            {
                _saveTimer = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(400) };
                _saveTimer.Tick += (_, __) => FlushPending();
            }
            _pendingSave = this;
            _saveTimer.Stop();
            _saveTimer.Start();
        }

        /// <summary>Дописать отложенное сохранение сразу (при закрытии окна настроек, чтобы последнее движение не потерялось).</summary>
        public static void FlushPending()
        {
            _saveTimer?.Stop();
            var p = _pendingSave;
            _pendingSave = null;
            p?.Save();
        }

        public void Save()
        {
            // в подробный журнал — что именно поменялось (ключи и пароли — звёздочками)
            try
            {
                var now = SnapshotForLog();
                if (_lastSaved != null)
                    foreach (var kv in now)
                        if (!_lastSaved.TryGetValue(kv.Key, out var old) || old != kv.Value)
                            Journal.Info("settings", kv.Key + ": " + Journal.Short(old, 80) + " → " + Journal.Short(kv.Value, 80));
                _lastSaved = now;
            }
            catch { }
            Storage.Save("settings.json", this);
        }
    }

    public class Note
    {
        public string Id { get; set; } = Guid.NewGuid().ToString("N");
        public string Title { get; set; } = "Заметка";
        public string Text { get; set; } = "";
        /// <summary>Форматированный текст (XAML FlowDocument). Text — его простая копия для заголовков и поиска.</summary>
        public string Xaml { get; set; } = "";
        public DateTime Updated { get; set; } = DateTime.Now;
    }

    public class NotesData
    {
        public List<Note> Notes { get; set; } = new();
    }
}
