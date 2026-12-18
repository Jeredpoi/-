using System;
using System.Diagnostics;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows;
using System.Windows.Threading;

namespace Isle.Services
{
    /// <summary>
    /// Подробный журнал (временная отладка): всё, что помогает понять лаги и баги по одному файлу.
    /// — мониторы (разрешение, масштаб, Гц) и видеокарты при запуске;
    /// — зависания потока интерфейса (сторож раз в 50 мс: если тик опоздал больше чем на 120 мс — пишем);
    /// — раз в 30 с: процессор и память Isle, кадры общего такта анимаций, как рисуется чёлка, что на переднем плане;
    /// — все исключения, даже пойманные (не больше 30 в минуту, без текста буфера обмена и ключей).
    /// Ничего личного: ни содержимого буфера, ни нажатых клавиш, ни паролей.
    /// </summary>
    public static class DebugProbe
    {
        private static DispatcherTimer _watchdog, _stats;
        private static readonly Stopwatch Clock = Stopwatch.StartNew();
        private static double _lastTick;
        private static TimeSpan _lastCpu;
        private static double _lastCpuAt;
        private static int _exInMinute; private static long _exMinute;
        private static bool _started;
        [ThreadStatic] private static bool _inHandler;

        public static void Start()
        {
            if (!Journal.Verbose || _started) return;
            _started = true;
            Journal.Info("debug", "подробный журнал включён (временная отладка) — его можно выключить в Настройках → Обновления");
            LogDisplays();

            // сторож потока интерфейса
            _lastTick = Clock.Elapsed.TotalMilliseconds;
            _watchdog = new DispatcherTimer(DispatcherPriority.Normal) { Interval = TimeSpan.FromMilliseconds(50) };
            _watchdog.Tick += (_, __) =>
            {
                double now = Clock.Elapsed.TotalMilliseconds, late = now - _lastTick - 50;
                _lastTick = now;
                if (Journal.Verbose && late > 120) Journal.Debug("ui", "поток интерфейса был занят ~" + Math.Round(late) + " мс" + Context());
            };
            _watchdog.Start();

            WatchSlowOperations();
            WatchClicks();

            // сводка раз в 30 с
            using (var p = Process.GetCurrentProcess()) { _lastCpu = p.TotalProcessorTime; _lastCpuAt = Clock.Elapsed.TotalSeconds; }
            Helpers.FrameClock.TakeStats();
            _stats = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromSeconds(30) };
            _stats.Tick += (_, __) => { if (Journal.Verbose) Stats(); };
            _stats.Start();

            // все исключения, даже пойманные: по ним видно, что «тихо» не сработало
            AppDomain.CurrentDomain.FirstChanceException += (_, e) =>
            {
                if (_inHandler) return; // исключение внутри самого обработчика не должно зациклить его
                _inHandler = true;
                try
                {
                    if (!Journal.Verbose) return;
                    var ex = e.Exception;
                    if (ex is OperationCanceledException || ex is ThreadAbortException) return;
                    long minute = Environment.TickCount64 / 60000;
                    if (minute != _exMinute) { _exMinute = minute; _exInMinute = 0; }
                    if (++_exInMinute > 30) return;
                    var st = new StackTrace(ex, false);
                    var where = st.FrameCount > 0 ? st.GetFrame(0)?.GetMethod() : ex.TargetSite;
                    Journal.Debug("exception", ex.GetType().Name + ": " + Journal.Short(ex.Message, 200)
                        + (where != null ? " @ " + where.DeclaringType?.Name + "." + where.Name : "") + " t" + Environment.CurrentManagedThreadId);
                }
                catch { }
                finally { _inHandler = false; }
            };
        }

        // ---------- что именно делал поток интерфейса, когда «был занят» ----------

        private static readonly System.Collections.Generic.Stack<(DispatcherOperation op, double at)> Ops = new();
        private static System.Reflection.FieldInfo _methodField;

        /// <summary>Каждая операция потока интерфейса дольше 150 мс — в журнал с именем метода (чтобы подвисания было видно поимённо).</summary>
        private static void WatchSlowOperations()
        {
            try
            {
                _methodField = typeof(DispatcherOperation).GetField("_method", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance);
                var hooks = Application.Current.Dispatcher.Hooks;
                hooks.OperationStarted += (_, e) => Ops.Push((e.Operation, Clock.Elapsed.TotalMilliseconds));
                void Done(DispatcherHookEventArgs e)
                {
                    if (Ops.Count == 0) return;
                    var (op, at) = Ops.Pop();
                    double ms = Clock.Elapsed.TotalMilliseconds - at;
                    if (ms > 150 && Journal.Verbose) Journal.Debug("ui", "долгая операция " + Math.Round(ms) + " мс: " + Describe(op) + Context());
                }
                hooks.OperationCompleted += (_, e) => Done(e);
                hooks.OperationAborted += (_, e) => Done(e);
            }
            catch (Exception ex) { Journal.Debug("debug", "не удалось следить за операциями интерфейса: " + ex.Message); }
        }

        private static readonly System.Reflection.FieldInfo _argsField = typeof(DispatcherOperation).GetField("_args", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic);

        /// <summary>Имя async-метода из Action продолжения (MoveNext у AsyncStateMachineBox): «<RefreshWeather>d__12» → «MainWindow.RefreshWeather».</summary>
        private static string AsyncName(object arg)
        {
            try
            {
                if (arg is not Delegate a || a.Target == null) return null;
                var box = a.Target.GetType();
                foreach (var g in box.IsGenericType ? box.GetGenericArguments() : Type.EmptyTypes)
                {
                    if (!g.Name.StartsWith("<")) continue;
                    int end = g.Name.IndexOf('>');
                    var owner = g.DeclaringType;
                    while (owner != null && owner.Name.StartsWith("<")) owner = owner.DeclaringType;
                    return (owner?.Name ?? "?") + "." + (end > 1 ? g.Name.Substring(1, end - 1) : g.Name);
                }
                var mt = a.Method.DeclaringType;
                return mt != null && mt.Name.StartsWith("<") ? mt.Name : null;
            }
            catch { return null; }
        }

        private static string Describe(DispatcherOperation op)
        {
            try
            {
                if (_methodField?.GetValue(op) is Delegate d)
                {
                    var m = d.Method;
                    var type = m.DeclaringType;
                    // лямбда: тип вида <>c__DisplayClass — показываем того, кто её объявил
                    while (type != null && type.Name.StartsWith("<")) type = type.DeclaringType;
                    // продолжение после await: настоящий виновник — async-метод, его машина состояний лежит в аргументе операции
                    string inner = AsyncName(_argsField?.GetValue(op));
                    return (type?.Name ?? "?") + "." + m.Name.Replace("<", "").Replace(">", "") + (inner != null ? " → " + inner : "") + " [" + op.Priority + "]";
                }
            }
            catch { }
            return "? [" + op.Priority + "]";
        }

        // ---------- клики ----------

        /// <summary>Каждый клик по кнопке, переключателю, пункту меню: что нажали и где. Текст записей буфера и сообщений не пишем.</summary>
        private static void WatchClicks()
        {
            void Log(object sender, string what)
            {
                if (!Journal.Verbose || sender is not FrameworkElement el) return;
                try { Journal.Debug("click", what + " «" + Label(el) + "»" + Where(el)); } catch { }
            }
            EventManager.RegisterClassHandler(typeof(System.Windows.Controls.Primitives.ButtonBase), System.Windows.Controls.Primitives.ButtonBase.ClickEvent,
                new RoutedEventHandler((s, _) => Log(s, s is System.Windows.Controls.Primitives.ToggleButton t ? (t.IsChecked == true ? "вкл" : "выкл") : "клик")), true);
            EventManager.RegisterClassHandler(typeof(System.Windows.Controls.MenuItem), System.Windows.Controls.MenuItem.ClickEvent,
                new RoutedEventHandler((s, _) => Log(s, "меню")), true);
        }

        private static string Label(FrameworkElement el)
        {
            // кнопка внутри записи (буфер, телефон, уведомление) — без её текста: там может быть личное
            var dc = el.DataContext;
            bool personal = dc is ClipItem || dc is PhoneItem || dc is PhoneNotice;
            string text = personal ? null : FirstText(el);
            string tip = el.ToolTip as string;
            string name = !string.IsNullOrEmpty(el.Name) ? el.Name : null;
            var parts = new System.Collections.Generic.List<string>();
            if (!string.IsNullOrWhiteSpace(text)) parts.Add(Trim(text, 40));
            if (!string.IsNullOrWhiteSpace(tip)) parts.Add(Trim(tip, 50));
            if (name != null) parts.Add("#" + name);
            if (el is System.Windows.Controls.MenuItem mi && mi.Header is string h) parts.Insert(0, Trim(h, 40));
            if (personal) parts.Add("в записи " + dc.GetType().Name);
            return parts.Count > 0 ? string.Join(" · ", parts) : el.GetType().Name;
        }

        private static string FirstText(DependencyObject d, int depth = 0)
        {
            if (d is System.Windows.Controls.TextBox) return null; // поля ввода — никогда
            if (d is System.Windows.Controls.TextBlock tb && !string.IsNullOrWhiteSpace(tb.Text)) return tb.Text;
            if (d is System.Windows.Controls.ContentControl cc && cc.Content is string str) return str;
            if (depth > 6) return null;
            int n = System.Windows.Media.VisualTreeHelper.GetChildrenCount(d);
            for (int i = 0; i < n; i++) if (FirstText(System.Windows.Media.VisualTreeHelper.GetChild(d, i), depth + 1) is string t) return t;
            return null;
        }

        private static string Where(DependencyObject d)
        {
            for (var p = d; p != null; p = System.Windows.Media.VisualTreeHelper.GetParent(p) ?? LogicalTreeHelper.GetParent(p))
                if (p is System.Windows.Controls.UserControl || p is Window) return " (" + p.GetType().Name + ")";
            return "";
        }

        private static string Trim(string s, int max) { s = s.Replace("\n", " ").Trim(); return s.Length > max ? s[..max] + "…" : s; }

        private static string Context()
        {
            try
            {
                var w = AppHost.Window;
                return w == null ? "" : " (чёлка " + w.State + ", " + (w.SoftRender ? "процессор" : "видеокарта") + ")";
            }
            catch { return ""; }
        }

        /// <summary>Сколько элементов в основных кэшах — только числа, без пользовательского текста. Значки уведомлений (NotificationApps) не считаются.</summary>
        private static string CacheCounts()
        {
            string Safe(Func<int> f) { try { return f().ToString(); } catch { return "?"; } }
            var fi = FileIndex.Stats();
            return "индекс файлов " + fi.Entries + " записей / " + fi.Names + " имён / " + fi.Pending + " правок"
                + ", значки оболочки " + Safe(() => Native.Win32.IconCacheCount)
                + ", значки приложений " + Safe(() => AppCatalog.IconCount) + " (приложений " + Safe(() => AppCatalog.Apps?.Count ?? 0) + ")"
                + ", типы файлов " + Safe(() => Helpers.FileBadge.CacheCount)
                + ", Steam " + Safe(() => SteamDownloadService.IconCount)
                + ", буфер " + Safe(() => AppHost.Clipboard?.Items.Count ?? 0) + " (картинок " + Safe(() => AppHost.Clipboard?.Items.Count(x => x.IsImage) ?? 0) + ")"
                + ", миниатюры телефона " + Safe(() => Views.PhoneView.ThumbCount)
                + ", миниатюры чата " + Safe(() => ChatFiles.ThumbCount)
                + ", тексты песен " + Safe(() => LyricsService.CacheCount) + "/" + Safe(() => SpicyLyrics.CacheCount);
        }

        private static void Stats()
        {
            try
            {
                using var p = Process.GetCurrentProcess();
                double now = Clock.Elapsed.TotalSeconds;
                double cpu = (p.TotalProcessorTime - _lastCpu).TotalSeconds / Math.Max(0.001, now - _lastCpuAt) / Environment.ProcessorCount * 100;
                _lastCpu = p.TotalProcessorTime; _lastCpuAt = now;
                var (fps, worst, running) = Helpers.FrameClock.TakeStats();
                string fg = "";
                try
                {
                    var h = Native.Win32.GetForegroundWindow();
                    Native.Win32.GetWindowThreadProcessId(h, out uint pid);
                    using var fp = Process.GetProcessById((int)pid);
                    fg = fp.ProcessName;
                }
                catch { }
                Journal.Debug("stats", "кэши (шт.): " + CacheCounts());
                Journal.Debug("stats", "процессор Isle " + Math.Round(cpu, 1) + "%, память " + (p.WorkingSet64 >> 20) + " МБ (управляемая " + (GC.GetTotalMemory(false) >> 20)
                    + " МБ, сборок " + GC.CollectionCount(0) + "/" + GC.CollectionCount(1) + "/" + GC.CollectionCount(2) + "), потоков " + p.Threads.Count
                    + "; такт анимаций " + (running ? Math.Round(fps) + " к/с, худший кадр " + Math.Round(worst) + " мс" : "стоит")
                    + ", ограничение " + (Helpers.FrameClock.MaxFps == 0 ? "как у монитора" : Helpers.FrameClock.MaxFps + " к/с")
                    + Context() + ", полноэкранное " + (AppHost.Watchers?.IsFullscreen ?? false) + ", впереди " + fg);
            }
            catch (Exception ex) { Journal.Debug("stats", "сводка не собралась: " + ex.Message); }
        }

        // ---------- мониторы и видеокарты ----------

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct DISPLAY_DEVICE
        {
            public int cb;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string DeviceName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceString;
            public int StateFlags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceID;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string DeviceKey;
        }
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern bool EnumDisplayDevices(string device, int i, ref DISPLAY_DEVICE dd, int flags);

        private static void LogDisplays()
        {
            try
            {
                var sb = new StringBuilder();
                var dd = new DISPLAY_DEVICE { cb = Marshal.SizeOf<DISPLAY_DEVICE>() };
                for (int i = 0; EnumDisplayDevices(null, i, ref dd, 0); i++, dd.cb = Marshal.SizeOf<DISPLAY_DEVICE>())
                {
                    if ((dd.StateFlags & 1) == 0) continue; // не подключён к рабочему столу
                    sb.Append(i > 0 ? "; " : "").Append(dd.DeviceName).Append(" — ").Append(dd.DeviceString)
                      .Append((dd.StateFlags & 4) != 0 ? " (основной)" : "");
                }
                Journal.Debug("display", "выходы: " + sb);
                foreach (var s in System.Windows.Forms.Screen.AllScreens)
                {
                    int hz = Helpers.Display.RefreshHz(s.Bounds.X + s.Bounds.Width / 2, s.Bounds.Y + s.Bounds.Height / 2);
                    Journal.Debug("display", "монитор " + s.DeviceName + (s.Primary ? " (основной)" : "") + ": " + s.Bounds.Width + "×" + s.Bounds.Height
                        + " в " + s.Bounds.X + "," + s.Bounds.Y + ", рабочая область " + s.WorkingArea.Width + "×" + s.WorkingArea.Height + ", " + hz + " Гц, " + s.BitsPerPixel + " бит");
                }
                Journal.Debug("display", "WPF: tier " + (System.Windows.Media.RenderCapability.Tier >> 16) + ", аппаратная отрисовка "
                    + (System.Windows.Media.RenderCapability.IsPixelShaderVersionSupported(2, 0) ? "есть" : "нет")
                    + ", макс. текстура " + System.Windows.Media.RenderCapability.MaxHardwareTextureSize);
            }
            catch (Exception ex) { Journal.Debug("display", "не удалось: " + ex.Message); }
        }
    }
}
