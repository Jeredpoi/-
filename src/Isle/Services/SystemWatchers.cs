using System;
using System.Globalization;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Threading;
using Isle.Native;

namespace Isle.Services
{
    /// <summary>Следит за раскладкой, Caps Lock, батареей и полноэкранными приложениями.</summary>
    public class SystemWatchers
    {
        private readonly DispatcherTimer _fast = new() { Interval = TimeSpan.FromMilliseconds(1000) };
        private long _burstUntil; // до какого момента (TickCount64) опрашиваем раскладку часто
        private readonly DispatcherTimer _slow = new() { Interval = TimeSpan.FromSeconds(5) };
        private int _lastLang = -1;
        private IntPtr _lastFg;

        private static readonly string[] ShellClasses = { "Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "NotifyIconOverflowWindow", "Windows.UI.Core.CoreWindow",
            // консоль отдаёт раскладку по умолчанию, а не ту, что включена — из-за неё значок врал «EN»
            "ConsoleWindowClass" };

        private static IntPtr _skipHwnd;
        private static bool _skipResult;

        /// <summary>Окно, чья раскладка не настоящая (рабочий стол, обои, сам остров). Кэшируем по окну — проверка дорогая.</summary>
        private static bool IsShellOrOwn(IntPtr hwnd)
        {
            if (hwnd == _skipHwnd) return _skipResult;
            _skipResult = IsShellOrOwnUncached(hwnd);
            _skipHwnd = hwnd;
            return _skipResult;
        }

        private static bool IsShellOrOwnUncached(IntPtr hwnd)
        {
            try
            {
                var sb = new StringBuilder(64);
                Win32.GetClassName(hwnd, sb, sb.Capacity);
                if (ShellClasses.Contains(sb.ToString())) return true;
                Win32.GetWindowThreadProcessId(hwnd, out uint pid);
                if (pid == (uint)Environment.ProcessId) return true; // сам Isle (поле ввода в острове)
                using var p = System.Diagnostics.Process.GetProcessById((int)pid);
                var name = p.ProcessName.ToLowerInvariant();
                return name.StartsWith("wallpaper") || name == "lively" || name == "explorer" && sb.ToString() != "CabinetWClass";
            }
            catch { return false; }
        }
        private bool? _lastCaps;
        private bool? _lastCharging;
        private int _lastBattery = -1;
        private bool _warnedLow;
        private bool _lastFullscreen;

        // до первого «настоящего» окна берём раскладку ввода по умолчанию, а не всегда «EN»
        /// <summary>Последнее «настоящее» окно (не рабочий стол, не обои, не сам остров) — туда переключаем раскладку с кнопки.</summary>
        public IntPtr LastRealWindow => _lastFg;

        /// <summary>Раскладку переключил сам Isle — сразу показываем новую, не дожидаясь, пока окно её применит.</summary>
        public void ForceLanguage(int langId)
        {
            if (langId == 0 || langId == _lastLang) return;
            _lastLang = langId;
            LanguageCode = LangCode(langId);
            LanguageChanged?.Invoke();
        }

        /// <summary>Когда (UtcNow.Ticks) нажали сочетание смены раскладки — пишет перехват клавиатуры в MainWindow.</summary>
        public static long LayoutKeysAt;
        private static bool LayoutKeysRecently => DateTime.UtcNow.Ticks - System.Threading.Interlocked.Read(ref LayoutKeysAt) < TimeSpan.FromSeconds(3).Ticks;

        public string LanguageCode { get; private set; } = LangCode((int)((long)Win32.GetKeyboardLayout(0) & 0xFFFF));
        public int BatteryPercent { get; private set; } = -1;
        public bool Charging { get; private set; }
        public bool HasBattery { get; private set; }

        public event Action<bool> FullscreenChanged;
        /// <summary>Сейчас на переднем плане полноэкранное приложение (игра, видео).</summary>
        public bool IsFullscreen => _lastFullscreen;

        /// <summary>Игра вышла вперёд / ушла назад.</summary>
        public event Action<bool> GameChanged;
        public bool InGame { get; private set; }
        /// <summary>В этой игре показываем нагрузку (её не выключили в списке игр).</summary>
        public bool ShowLoad { get; private set; }
        /// <summary>Процесс игры, пока она впереди (иначе null).</summary>
        public string GameProcess { get; private set; }

        // Полный опрос идёт раз в 5 с; при смене переднего окна проверяем сразу (и ещё раз чуть позже: игра не сразу на весь экран)
        private Win32.WinEventProc _fgProc; // держим ссылку: иначе сборщик мусора убрал бы обработчик
        private readonly DispatcherTimer _fgSoon = new() { Interval = TimeSpan.FromMilliseconds(400) };
        private int _fgChecks;

        private void WatchForeground()
        {
            _fgSoon.Tick += (_, __) =>
            {
                CheckForeground();
                if (++_fgChecks >= 2) _fgSoon.Stop(); else _fgSoon.Interval = TimeSpan.FromMilliseconds(1500);
            };
            _fgProc = (_, __, ___, ____, _____, ______, _______) =>
            {
                _fgChecks = 0;
                PokeLanguage();
                _fgSoon.Stop(); _fgSoon.Interval = TimeSpan.FromMilliseconds(400); _fgSoon.Start();
            };
            Win32.SetWinEventHook(Win32.EVENT_SYSTEM_FOREGROUND, Win32.EVENT_SYSTEM_FOREGROUND, IntPtr.Zero, _fgProc, 0, 0, Win32.WINEVENT_OUTOFCONTEXT);
        }
        public event Action LanguageChanged;

        public void Start()
        {
            _fast.Tick += (_, __) => Fast();
            StartCapsWatch();
            _slow.Tick += (_, __) => Slow();
            _fast.Start();
            _slow.Start();
            WatchForeground();
            Slow();
            // игру выключили, добавили или нашли — решаем заново сразу, не дожидаясь смены окна
            GameLibrary.Changed += () => _slow.Dispatcher.BeginInvoke(new Action(CheckForeground));
            GameLibrary.Start();
        }

        /// <summary>Перечитать раскладку сейчас (после нажатия кнопки раскладки в острове).</summary>
        public void RefreshLanguage() => ReadLanguage(AppSettings.Current.LayoutToasts);

        private void ReadLanguage(bool toasts)
        {
            // Раскладка — того поля, где стоит курсор ввода, а не просто «окна»
            try
            {
                var fg = Win32.GetForegroundWindow();
                // Рабочий стол, панель задач, обои (Wallpaper Engine) и сам остров «говорят» английскую раскладку по умолчанию —
                // из-за них раньше выскакивала ложная плашка «EN», хотя раскладку никто не менял. Их пропускаем.
                if (fg == IntPtr.Zero || IsShellOrOwn(fg)) return;
                var hkl = Win32.LayoutOf(Win32.FocusWindowOf(fg));
                int langId = (int)((long)hkl & 0xFFFF);
                bool sameWindow = fg == _lastFg;
                _lastFg = fg;
                if (langId != 0 && langId != _lastLang)
                {
                    bool first = _lastLang == -1;
                    _lastLang = langId;
                    LanguageCode = LangCode(langId);
                    LanguageChanged?.Invoke();
                    // плашку показываем только если раскладка сменилась в том же окне (её переключили),
                    // а не потому, что перешли в другое окно со своей раскладкой
                    // и только после сочетания клавиш смены раскладки: иначе плашка «Русский» приходила сама, без переключения
                    if (!first && sameWindow && toasts && !LayoutKeysRecently)
                        Journal.Debug("layout", "раскладка сменилась без сочетания клавиш — плашку не показываем: " + LanguageCode);
                    else if (!first && sameWindow && toasts)
                        ToastBus.Show(new Toast
                        {
                            Kind = ToastKind.Layout, Title = LangName(langId), Badge = LanguageCode, Icon = Icons.Keyboard,
                            ReplaceKey = "layout", Duration = TimeSpan.FromSeconds(1.2)
                        });
                }
            }
            catch { }

        }

        /// <summary>
        /// Частый опрос раскладки (200 мс) нужен только сразу после смены окна или нажатия сочетания смены раскладки;
        /// в остальное время хватает раза в секунду (смену из значка в трее тоже увидим). Зовётся из любого потока.
        /// </summary>
        public void PokeLanguage()
        {
            System.Threading.Interlocked.Exchange(ref _burstUntil, Environment.TickCount64 + BurstMs);
            _fast.Dispatcher.BeginInvoke(new Action(() =>
            {
                if (_fast.Interval != FastInterval) _fast.Interval = FastInterval;
                if (!_fast.IsEnabled) _fast.Start();
                ReadLanguage(AppSettings.Current.LayoutToasts);
            }));
        }

        private const int BurstMs = 3000;
        private static readonly TimeSpan FastInterval = TimeSpan.FromMilliseconds(200);
        private static readonly TimeSpan IdleInterval = TimeSpan.FromMilliseconds(1000);

        private void Fast()
        {
            var s = AppSettings.Current;

            ReadLanguage(s.LayoutToasts);
            // «причина» кончилась — возвращаемся к редкому опросу
            if (Environment.TickCount64 > System.Threading.Interlocked.Read(ref _burstUntil) && _fast.Interval != IdleInterval) _fast.Interval = IdleInterval;
        }

        // ---------- Caps Lock: настоящее состояние ----------
        // GetKeyState у фоновой программы показывает устаревшее состояние (оно обновляется, только когда сама программа
        // получает нажатия) — в игре Isle не замечал Caps Lock. Поэтому отдельный поток каждые 120 мс читает состояние
        // окна, которое сейчас впереди (подключаясь к его вводу), и сообщает об изменении. Отдельный поток — чтобы
        // зависшая игра не подвесила интерфейс Isle.
        private System.Threading.Thread _capsThread;
        private bool? _capsTruthSent;

        private void StartCapsWatch()
        {
            if (_capsThread != null) return;
            var ui = System.Windows.Application.Current.Dispatcher;
            _capsThread = new System.Threading.Thread(() =>
            {
                bool loggedFail = false;
                while (true)
                {
                    System.Threading.Thread.Sleep(120);
                    // плашка Caps Lock выключена — незачем каждые 120 мс подключаться к вводу чужого окна (AttachThreadInput)
                    if (!AppSettings.Current.CapsToasts) { _capsTruthSent = null; continue; }
                    bool? caps = ReadCapsTruth(out string how);
                    if (caps == null)
                    {
                        if (!loggedFail) { loggedFail = true; Journal.Debug("caps", "не удалось прочитать состояние у окна впереди (" + how + ") — остаётся перехват клавиатуры"); }
                        continue;
                    }
                    loggedFail = false;
                    if (caps == _capsTruthSent) continue;
                    _capsTruthSent = caps;
                    bool v = caps.Value;
                    ui.BeginInvoke(new Action(() => OnCapsTruth(v, how)));
                }
            }) { IsBackground = true, Name = "Isle Caps Lock", Priority = System.Threading.ThreadPriority.BelowNormal };
            _capsThread.Start();
        }

        private static bool? ReadCapsTruth(out string how)
        {
            how = "";
            try
            {
                var fg = Win32.GetForegroundWindow();
                uint fgThread = Win32.GetWindowThreadProcessId(fg, out _);
                uint me = Win32.GetCurrentThreadId();
                if (fgThread == 0) { how = "нет окна"; return null; }
                if (!Win32.AttachThreadInput(me, fgThread, true)) { how = "окно не даёт подключиться — возможно, запущено от администратора"; return null; }
                try { return (Win32.GetKeyState(Win32.VK_CAPITAL) & 1) != 0; }
                finally { Win32.AttachThreadInput(me, fgThread, false); }
            }
            catch (Exception ex) { how = ex.Message; return null; }
        }

        /// <summary>Настоящее состояние сменилось: если плашка показывает другое (нажатие не дошло до перехвата) — поправляем.</summary>
        private void OnCapsTruth(bool caps, string how)
        {
            if (_lastCaps == caps) return;
            bool afterPress = DateTime.Now - _capsKeyAt < TimeSpan.FromSeconds(3);
            Journal.Info("caps", "состояние: Caps Lock " + (caps ? "вкл" : "выкл") + (_lastCaps.HasValue ? (afterPress ? " (поправка после нажатия)" : " (нажатие не дошло до перехвата)") : " (начальное)"));
            bool first = !_lastCaps.HasValue;
            _lastCaps = caps;
            if (!first) ShowCaps(caps);
        }

        private DateTime _capsKeyAt = DateTime.MinValue;

        /// <summary>
        /// Нажали Caps Lock (из перехвата клавиатуры): переключаем плашку сразу, без ожидания опроса.
        /// Если состояние на самом деле не сменилось (клавиша переназначена), опрос через 0,7 с поправит.
        /// </summary>
        public void OnCapsKey()
        {
            if (!AppSettings.Current.CapsToasts) { _lastCaps = null; return; } // состояние не ведём — при включении прочитаем заново
            if (!_lastCaps.HasValue) _lastCaps = ReadCapsTruth(out _) ?? (Win32.GetKeyState(Win32.VK_CAPITAL) & 1) != 0;
            bool caps = !_lastCaps.Value;
            _lastCaps = caps;
            _capsKeyAt = DateTime.Now;
            Journal.Info("caps", "нажатие: Caps Lock " + (caps ? "вкл" : "выкл"));
            ShowCaps(caps);
        }

        private static void ShowCaps(bool caps)
        {
            if (!AppSettings.Current.CapsToasts) return;
            ToastBus.Show(new Toast
            {
                Kind = ToastKind.Caps, Title = caps ? "Caps Lock включён" : "Caps Lock выключен",
                Icon = Icons.Caps, On = caps, ReplaceKey = "caps", Duration = TimeSpan.FromSeconds(1.4)
            });
        }

        private void Slow()
        {
            var s = AppSettings.Current;
            // Батарея
            if (GetSystemPowerStatus(out var ps))
            {
                HasBattery = ps.BatteryFlag != 128 && ps.BatteryFlag != 255 && ps.BatteryLifePercent != 255; // 128 — батареи нет (обычный ПК), 255 — Windows не знает: тоже не показываем
                Charging = ps.ACLineStatus == 1;
                BatteryPercent = ps.BatteryLifePercent == 255 ? -1 : ps.BatteryLifePercent;
                if (HasBattery && s.BatteryToasts)
                {
                    if (_lastCharging.HasValue && Charging != _lastCharging.Value)
                        ToastBus.Show(new Toast
                        {
                            Kind = ToastKind.Battery,
                            Title = Charging ? "Зарядка" : "От батареи",
                            Subtitle = BatteryPercent + "\u00A0%",
                            Icon = Charging ? Icons.Bolt : Icons.Battery, On = Charging,
                            Accent = System.Windows.Media.Color.FromRgb(0x4A, 0xDE, 0x80),
                            Progress = BatteryPercent / 100.0
                        });
                    if (!Charging && BatteryPercent >= 0 && BatteryPercent <= 15 && !_warnedLow)
                    {
                        _warnedLow = true;
                        ToastBus.Show(new Toast
                        {
                            Kind = ToastKind.Error, Title = "Низкий заряд", Subtitle = BatteryPercent + "\u00A0% · подключи зарядку",
                            Icon = Icons.Battery, Accent = System.Windows.Media.Color.FromRgb(0xF8, 0x71, 0x71),
                            Important = true, Duration = TimeSpan.FromSeconds(4)
                        });
                    }
                    if (Charging || BatteryPercent > 20) _warnedLow = false;
                }
                _lastCharging = Charging;
                _lastBattery = BatteryPercent;
            }

            CheckForeground();
        }

        private void CheckForeground()
        {
            // Полноэкранные приложения (игры, видео, презентации)
            bool fs = IsForegroundFullscreen();
            if (fs != _lastFullscreen)
            {
                _lastFullscreen = fs;
                try
                {
                    var fg = Win32.GetForegroundWindow();
                    Win32.GetWindowRect(fg, out var wr);
                    var cls = new StringBuilder(64); Win32.GetClassName(fg, cls, cls.Capacity);
                    Win32.SHQueryUserNotificationState(out int qs);
                    Journal.Debug("watch", "полноэкранное: " + (fs ? "да" : "нет") + " — " + ProcessOf(fg) + " [" + cls + "] окно " + wr.Left + "," + wr.Top + "–" + wr.Right + "," + wr.Bottom + ", QUNS " + qs);
                }
                catch { }
                FullscreenChanged?.Invoke(fs);
            }

            var front = Win32.GetForegroundWindow();
            Win32.GetWindowThreadProcessId(front, out uint frontPid);
            if (front == IntPtr.Zero || frontPid == (uint)Environment.ProcessId) return; // сам остров впереди — игра никуда не делась
            bool game = GameDetector.IsGame(front, fs, out bool load);
            string process = game ? ProcessOf(front) : null;
            if (game == InGame && load == ShowLoad && process == GameProcess) return; // из игры сразу в другую — тоже смена
            InGame = game;
            ShowLoad = load;
            GameProcess = process;
            Journal.Info("watch", "игра: " + (game ? "да — " + process + (load ? "" : " (нагрузка выключена)") : "нет"));
            GameChanged?.Invoke(game);
        }

        public void CheckFullscreenNow() => Slow();

        /// <summary>
        /// Процессы рабочего стола, которые растягивают окно на весь экран, но играми/видео не являются
        /// (Fences, обои, виджеты). Из-за них остров раньше ошибочно прятался.
        /// </summary>
        private static readonly string[] DesktopTools =
        {
            "explorer", "fences", "fencessrv", "fencesmenu64", "desktopfences", "stardock", "objectdock", "start11",
            "rainmeter", "wallpaper32", "wallpaper64", "wallpaperengine", "lively", "livelywpf", "deskscapes",
            "nimi places", "tidytabs", "groupy", "displayfusion", "translucenttb", "roundedtb", "isle"
        };

        private static bool IsForegroundFullscreen()
        {
            try
            {
                if (Win32.SHQueryUserNotificationState(out int state) == 0)
                {
                    // 3 = QUNS_RUNNING_D3D_FULL_SCREEN (игры), 4 = QUNS_PRESENTATION_MODE
                    if (state == 3 || state == 4) return true;
                }
                var fg = Win32.GetForegroundWindow();
                if (fg == IntPtr.Zero || fg == Win32.GetDesktopWindow() || fg == Win32.GetShellWindow()) return false;
                // окна самого Isle (слой снимка экрана на весь экран, настройки) — не «полноэкранная игра»
                Win32.GetWindowThreadProcessId(fg, out uint fgPid);
                if (fgPid == (uint)Environment.ProcessId) return false;
                var cls = new StringBuilder(64);
                Win32.GetClassName(fg, cls, cls.Capacity);
                var c = cls.ToString();
                if (c == "WorkerW" || c == "Progman" || c == "Shell_TrayWnd" || c == "Shell_SecondaryTrayWnd") return false;

                var proc = ProcessOf(fg);
                if (DesktopTools.Any(t => proc.StartsWith(t))) return false;

                // Обычное окно, развёрнутое на весь экран (с рамкой; например, эмулятор при скрытой панели задач),
                // — не игра и не видео: раньше из-за него чёлка пряталась, и не было видно даже плашек пипетки и таймера
                const int GWL_STYLE = -16, WS_THICKFRAME = 0x00040000;
                if (Win32.IsZoomed(fg) && (Win32.GetWindowLong(fg, GWL_STYLE) & WS_THICKFRAME) != 0) return false;

                if (!Win32.GetWindowRect(fg, out var r)) return false;
                var mon = Win32.MonitorFromWindow(fg, 2);
                var mi = new Win32.MONITORINFO { cbSize = Marshal.SizeOf<Win32.MONITORINFO>() };
                if (!Win32.GetMonitorInfo(mon, ref mi)) return false;
                return r.Left <= mi.rcMonitor.Left && r.Top <= mi.rcMonitor.Top &&
                       r.Right >= mi.rcMonitor.Right && r.Bottom >= mi.rcMonitor.Bottom;
            }
            catch { return false; }
        }

        private static string ProcessOf(IntPtr hwnd)
        {
            try
            {
                Win32.GetWindowThreadProcessId(hwnd, out uint pid);
                using var p = System.Diagnostics.Process.GetProcessById((int)pid);
                return p.ProcessName.ToLowerInvariant();
            }
            catch { return ""; }
        }

        public static string LangName(int langId)
        {
            try
            {
                var n = CultureInfo.GetCultureInfo(langId).Parent.NativeName;
                return n.Length > 0 ? char.ToUpper(n[0]) + n.Substring(1) : n;
            }
            catch { return ""; }
        }

        public static string LangCode(int langId)
        {
            try
            {
                var ci = CultureInfo.GetCultureInfo(langId);
                return ci.TwoLetterISOLanguageName.ToUpperInvariant();
            }
            catch { return "??"; }
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct SYSTEM_POWER_STATUS
        {
            public byte ACLineStatus, BatteryFlag, BatteryLifePercent, SystemStatusFlag;
            public int BatteryLifeTime, BatteryFullLifeTime;
        }

        [DllImport("kernel32.dll")]
        private static extern bool GetSystemPowerStatus(out SYSTEM_POWER_STATUS s);
    }
}
