using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using Isle.Helpers;
using Isle.Native;
using Isle.Services;

namespace Isle.Views
{
    /// <summary>
    /// Командная строка по Alt+Пробел: приложения из меню «Пуск» и Store (AppCatalog), файлы и папки со всех дисков (FileIndex), действия острова, калькулятор, поиск в интернете.
    /// Текст запроса нигде не пишется в журнал (приватность) — в журнал попадают только ошибки.
    /// </summary>
    public sealed class CommandBarWindow : Window
    {
        private sealed record Item(string Key, string Title, string Subtitle, string IconData, string Path, Action Run, int Score, bool Delay, Action Reveal = null, Action Admin = null, string Complete = null, List<(int Start, int Len)> Hl = null);

        private const int MaxRows = 7;

        // ---------- действия острова (те же вызовы, что у плиток на «Главной» и вкладок) ----------
        private sealed record Act(string Title, string Subtitle, string Icon, string Keys, Action Run, bool Delay);

        private static List<Act> Actions()
        {
            var l = new List<Act>
            {
                new("Скриншот области", "Выделить область экрана", Icons.Crop, "скриншот снимок область screenshot region", () => _ = Tools.RegionShot(), true),
                new("Скриншот всего экрана", "Снимок экрана целиком", Icons.Monitor, "скриншот снимок весь экран full screen", () => _ = Tools.FullShot(), true),
                new("Текст с экрана", "Распознать текст в области", Icons.Scan, "текст экран распознать ocr", () => _ = Tools.OcrShot(), true),
                new("QR-код", "Считать QR-код с экрана", Icons.Qr, "qr код куар", () => _ = Tools.QrShot(), true),
                new("Пипетка", "Выбрать цвет с экрана", Icons.Pipette, "пипетка цвет color picker", () => _ = Tools.Pipette(), true),
                new("Чистый текст", "Убрать форматирование из буфера", Icons.Eraser, "чистый текст форматирование clean", () => Tools.CleanText(), false),
                new("Запись экрана", "Записать видео области", Icons.Record, "запись экрана видео record", () => Tools.Record(), true),
            };
            foreach (var t in IslandTabs.All.Where(t => t.Id != "home"))
            {
                var id = t.Id;
                l.Add(new("Открыть: " + t.Title, "Вкладка острова", typeof(Icons).GetField(t.Icon)?.GetValue(null) as string ?? Icons.Info,
                    t.Title + " вкладка " + id + " open tab",
                    () => { AppHost.Window.Expand(id); AppHost.Window.FocusIsland(); }, false));
            }
            l.Add(new("Настройки", "Окно настроек Isle", Icons.Gear, "настройки параметры settings", () => AppHost.Window.OpenSettings(), false));
            return l;
        }

        // ---------- окно ----------
        private readonly TextBox _box;
        private readonly StackPanel _list = new();
        private readonly TextBlock _foot;
        private readonly Border _card;
        private readonly TranslateTransform _slide = new();
        private readonly List<Item> _items = new();
        private readonly List<Row> _rows = new();
        private readonly List<Act> _acts = Actions();
        private readonly object _paneRes = Application.Current?.TryFindResource("Pane");   // сменилась тема — окно пересоздаём
        private int _sel, _peakRows;
        private bool _touched;      // строку выбрали стрелками или мышью — при догрузке файлов и программ выбор остаётся на ней
        private bool _resetting, _menuOpen, _warming, _allowClose, _retried;
        private string _q;          // запрос, для которого построен список
        private Win32.POINT _mouse; // где курсор был в прошлый раз: строки, выехавшие под неподвижный курсор, выбор не перехватывают
        private Item _web; // строка «Искать в интернете» — Ctrl+Shift+Enter открывает её сразу
        // файлы и папки: ищем в фоне, результат подставляем, только если запрос в поле не поменялся
        private List<FileIndex.Hit> _files;
        private string _filesQ;
        private System.Threading.CancellationTokenSource _filesCts;
        private const int MaxFiles = 5;

        private string _filesPending;   // запрос, который сейчас ищется (или уже найден)

        private void KickFileSearch(string q)
        {
            if (_filesPending == q) return;
            _filesCts?.Cancel();
            _filesPending = q;
            if (q.Length < 2) { _files = null; _filesQ = null; return; }
            if (_filesQ == q) return;
            var cts = _filesCts = new System.Threading.CancellationTokenSource();
            _ = Task.Run(async () =>
            {
                await Task.Delay(60, cts.Token);   // пока печатают — не ищем на каждую букву
                while (!FileIndex.Ready) await Task.Delay(300, cts.Token);   // индекс ещё читается — файлы появятся сами
                var hits = FileIndex.Search(q, MaxFiles, cts.Token);
                if (hits.Count == 0 && AppSearch.OtherLayout(q) is { } other) hits = FileIndex.Search(other, MaxFiles, cts.Token);
                return hits;
            }, cts.Token).ContinueWith(t =>
            {
                if (t.IsFaulted) { Journal.Debug("cmdbar", "поиск файлов: " + t.Exception.GetBaseException().GetType().Name); return; }
                if (t.Status != TaskStatus.RanToCompletion || cts.IsCancellationRequested) return;
                Dispatcher.BeginInvoke(new Action(() =>
                {
                    if (!IsVisible || _filesPending != q) return;
                    _files = t.Result; _filesQ = q;
                    Rebuild(true);
                }));
            }, TaskScheduler.Default);
        }

        private void OnCatalog() => Dispatcher.BeginInvoke(new Action(() => { if (IsVisible && _q != null) Rebuild(true); }));

        private static void OpenPath(string path, bool reveal)
        {
            try
            {
                if (reveal) Process.Start(new ProcessStartInfo("explorer.exe", "/select,\"" + path + "\"") { UseShellExecute = true });
                else Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
            }
            catch (Exception ex) { Journal.Error("cmdbar", "открытие файла: " + ex.GetType().Name); }
        }

        /// <summary>Запуск от имени администратора. Отказ в окне UAC — не ошибка.</summary>
        private static void RunAdmin(string path)
        {
            try { Process.Start(new ProcessStartInfo(path) { UseShellExecute = true, Verb = "runas" }); }
            catch (System.ComponentModel.Win32Exception) { }
            catch (Exception ex) { Journal.Error("cmdbar", "запуск от администратора: " + ex.GetType().Name); }
        }

        // ---------- одно окно на всё время работы: прогрето заранее, дальше только Show/Hide ----------
        private static CommandBarWindow _inst;
        private static bool _fresh;   // окно ещё не показывали по-настоящему

        /// <summary>Подгружаем список приложений и само окно заранее, чтобы первое открытие было мгновенным.</summary>
        public static void Warmup()
        {
            AppCatalog.Ensure(); FileIndex.Start();
            Application.Current?.Dispatcher.BeginInvoke(DispatcherPriority.ApplicationIdle, new Action(() =>
            {
                try { if (_inst == null) { _inst = new CommandBarWindow(); _fresh = true; _inst.Prewarm(); } }
                catch (Exception ex) { Journal.Error("cmdbar", ex); _inst = null; }
            }));
        }

        public static void Toggle()
        {
            try
            {
                if (_inst != null && !ReferenceEquals(_inst._paneRes, Application.Current?.TryFindResource("Pane")) && !_inst.IsVisible) { _inst.Dispose(); _inst = null; }
                _inst ??= new CommandBarWindow();
                if (_inst.IsVisible && !_inst._warming) _inst.HideBar(); else _inst.Open();
            }
            catch (Exception ex) { Journal.Error("cmdbar", ex); try { _inst?.Dispose(); } catch { } _inst = null; }
        }

        private void Dispose()
        {
            AppCatalog.Changed -= OnCatalog;
            _filesCts?.Cancel();
            foreach (var r in _rows) r.Gone = true;
            _allowClose = true;
            try { Close(); } catch { }
        }

        /// <summary>Невидимый показ за экраном: WPF строит визуальное дерево и JIT-компилирует всё нужное, потом прячем.</summary>
        private void Prewarm()
        {
            _warming = true;
            ShowActivated = false;
            Rebuild(false);
            _card.Opacity = 0;
            SetWindowPos(new WindowInteropHelper(this).EnsureHandle(), IntPtr.Zero, -32000, -32000, 0, 0, 0x0001 | 0x0004 | 0x0010);
            Show();
            var t = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromMilliseconds(250) };
            t.Tick += (_, __) => { t.Stop(); if (_warming) { _warming = false; Hide(); } };
            t.Start();
        }

        private static Brush Res(string key, Brush fallback) => Application.Current?.TryFindResource(key) as Brush ?? fallback;

        private static readonly Brush SelFallback = new SolidColorBrush(Color.FromRgb(0x2A, 0x2A, 0x31));

        internal CommandBarWindow()
        {
            WindowStyle = WindowStyle.None; AllowsTransparency = true; Background = Brushes.Transparent;
            ShowInTaskbar = false; Topmost = true; ResizeMode = ResizeMode.NoResize; ShowActivated = true;
            SizeToContent = SizeToContent.Height; Width = 560;
            FontFamily = Application.Current?.TryFindResource("UiFont") as FontFamily ?? new FontFamily("Segoe UI");
            TextOptions.SetTextFormattingMode(this, TextFormattingMode.Display);

            var field = BuildField(out _box);
            _box.TextChanged += (_, __) =>
            {
                if (_resetting || _box.Text.Trim() == _q) return;   // добавили пробел — искать заново нечего
                _touched = false; Rebuild(false);
            };

            var line = Res("CardBorder", new SolidColorBrush(Color.FromArgb(0x12, 255, 255, 255)));
            _list.Margin = new Thickness(6, 6, 6, 0);
            _foot = new TextBlock
            {
                FontSize = 11, Margin = new Thickness(16, 6, 16, 10), TextTrimming = TextTrimming.CharacterEllipsis,
                Foreground = Res("Muted", new SolidColorBrush(Color.FromArgb(0x99, 255, 255, 255))), IsHitTestVisible = false
            };
            var stack = new StackPanel();
            stack.Children.Add(field);
            stack.Children.Add(new Border { Height = 1, Background = line });
            stack.Children.Add(_list);
            stack.Children.Add(_foot);

            _card = new Border
            {
                Margin = new Thickness(18), CornerRadius = new CornerRadius(18),
                Background = Res("Pane", new SolidColorBrush(Color.FromRgb(0x0B, 0x0B, 0x0D))),
                BorderBrush = line, BorderThickness = new Thickness(1),
                Child = stack, RenderTransform = _slide,
                Effect = new System.Windows.Media.Effects.DropShadowEffect { BlurRadius = 24, ShadowDepth = 4, Opacity = 0.55, Color = Colors.Black }
            };
            Content = _card;

            Activated += (_, __) => { if (_warming) return; _seenActive = true; if (!_menuOpen) _box.Focus(); };
            Deactivated += (_, __) => { if (_seenActive && !_warming && !_menuOpen && IsVisible) HideBar(); };
            Closing += (_, e) => { if (!_allowClose) { e.Cancel = true; HideBar(); } };   // Alt+F4 только прячет окно
            PreviewKeyDown += OnKey;
            AppCatalog.Changed += OnCatalog;   // окно живёт всё время работы, подписка одна
            new WindowInteropHelper(this).EnsureHandle();
            AppCatalog.Ensure();
        }

        private bool _seenActive;

        /// <summary>Показать окно: сбросить состояние, поставить на монитор с курсором, плавно проявить, отдать фокус полю.</summary>
        private void Open()
        {
            var sw = Stopwatch.StartNew();
            _warming = false;
            // раскладка окна, из которого вызвали, — чтобы в поле не печаталось «не на том языке»
            IntPtr hkl = IntPtr.Zero;
            try
            {
                var fg = Win32.GetForegroundWindow();
                if (fg != IntPtr.Zero) { uint tid = Win32.GetWindowThreadProcessId(fg, out uint pid); if (pid != (uint)Environment.ProcessId) hkl = Win32.GetKeyboardLayout(tid); }
            }
            catch { }
            _seenActive = false; _retried = false; _menuOpen = false;
            _resetting = true; _box.Text = ""; _box.CaretIndex = 0; _resetting = false;
            _touched = false; _sel = 0; _peakRows = 0; _list.MinHeight = 0;
            _files = null; _filesQ = null; _filesPending = null; _filesCts?.Cancel();
            Win32.GetCursorPos(out _mouse);
            AppCatalog.Ensure();
            Rebuild(false);
            var hwnd = new WindowInteropHelper(this).EnsureHandle();
            Place(hwnd);
            _card.Opacity = 0; _slide.Y = -8;
            ShowActivated = true;
            Show();
            // короткое проявление и сдвиг на карточке (само окно не анимируем — оно полупрозрачное и дорогое)
            _card.BeginAnimation(OpacityProperty, new System.Windows.Media.Animation.DoubleAnimation(1, TimeSpan.FromMilliseconds(110)) { EasingFunction = new System.Windows.Media.Animation.CubicEase { EasingMode = System.Windows.Media.Animation.EasingMode.EaseOut } });
            _slide.BeginAnimation(TranslateTransform.YProperty, new System.Windows.Media.Animation.DoubleAnimation(0, TimeSpan.FromMilliseconds(130)) { EasingFunction = new System.Windows.Media.Animation.CubicEase { EasingMode = System.Windows.Media.Animation.EasingMode.EaseOut } });
            Win32.ForceForeground(hwnd); Activate(); _box.Focus(); Keyboard.Focus(_box);
            if (hkl != IntPtr.Zero) Win32.PostMessage(hwnd, 0x0050, IntPtr.Zero, hkl);   // WM_INPUTLANGCHANGEREQUEST
            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() => Place(hwnd)));   // если монитор с другим масштабом перестроил окно
            // Windows иногда не отдаёт фокус с первого раза — одна повторная попытка
            var t = new DispatcherTimer(DispatcherPriority.Normal) { Interval = TimeSpan.FromMilliseconds(120) };
            t.Tick += (_, __) =>
            {
                t.Stop();
                if (!IsVisible || _retried || IsActive) return;
                _retried = true; Win32.ForceForeground(hwnd); Activate(); _box.Focus();
            };
            t.Start();
            Journal.Debug("cmdbar", "открыто за " + sw.ElapsedMilliseconds + " мс, первое: " + _fresh);
            _fresh = false;
        }

        private void HideBar()
        {
            if (!IsVisible) return;
            _filesCts?.Cancel();
            _menuOpen = false;
            _card.BeginAnimation(OpacityProperty, null);
            _slide.BeginAnimation(TranslateTransform.YProperty, null);
            Hide();
        }

        // колонка значков строк: отступ списка 6 + отступ строки 8, плашка 30, до текста ещё 10
        private const double IconX = 14, ChipSize = 30, TextX = IconX + ChipSize + 10;

        /// <summary>
        /// Поле ввода со значком и подсказкой. Шаблон свой: в общем стиле TextBox отступ действует дважды (Padding самого поля
        /// и Margin внутри шаблона), и курсор уезжал на середину первого слова подсказки.
        /// </summary>
        internal static Grid BuildField(out TextBox box)
        {
            var host = new FrameworkElementFactory(typeof(ScrollViewer), "PART_ContentHost");
            host.SetValue(Control.PaddingProperty, new Thickness(0));
            host.SetValue(FocusableProperty, false);
            host.SetValue(ScrollViewer.HorizontalScrollBarVisibilityProperty, ScrollBarVisibility.Hidden);
            host.SetValue(ScrollViewer.VerticalScrollBarVisibilityProperty, ScrollBarVisibility.Hidden);
            host.SetValue(VerticalAlignmentProperty, VerticalAlignment.Center);
            var back = new FrameworkElementFactory(typeof(Border));
            back.SetValue(Border.BackgroundProperty, Brushes.Transparent);   // щелчок по полю выше и ниже текста тоже ставит курсор
            back.AppendChild(host);

            var b = box = new TextBox
            {
                Template = new ControlTemplate(typeof(TextBox)) { VisualTree = back },
                FontSize = 16, Padding = new Thickness(0), BorderThickness = new Thickness(0),
                // сам WPF отступает внутри поля ещё на 2 px — столько и вычитаем, чтобы текст начался ровно в TextX
                Margin = new Thickness(TextX - 2, 0, 16, 0),
                Foreground = Res("Fg", Brushes.White), CaretBrush = Res("Fg", Brushes.White)
            };
            // высота поля постоянная, подсказка прячется без перестройки разметки — при вводе и стирании ничего не прыгает
            var hint = new TextBlock
            {
                Text = "Найти программу, файл или действие…", FontSize = 16, IsHitTestVisible = false,
                Margin = new Thickness(TextX, 0, 16, 0), VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis,
                Foreground = Res("Muted", new SolidColorBrush(Color.FromArgb(0x80, 255, 255, 255)))
            };
            b.TextChanged += (_, __) => hint.Visibility = b.Text.Length == 0 ? Visibility.Visible : Visibility.Hidden;
            var glass = new Icon
            {
                Data = Icons.Search, Width = 18, Height = 18, StrokeWidth = 2, IsHitTestVisible = false,
                Margin = new Thickness(IconX + (ChipSize - 18) / 2, 0, 0, 0), HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Center,
                Foreground = Res("Muted", Brushes.Gray)
            };
            var field = new Grid { Height = 48 };
            field.Children.Add(hint);
            field.Children.Add(glass);
            field.Children.Add(b);
            return field;
        }

        [System.Runtime.InteropServices.DllImport("user32.dll")] private static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
        [System.Runtime.InteropServices.DllImport("user32.dll")] private static extern IntPtr MonitorFromPoint(Win32.POINT pt, uint flags);
        [System.Runtime.InteropServices.DllImport("shcore.dll")] private static extern int GetDpiForMonitor(IntPtr mon, int type, out uint x, out uint y);

        /// <summary>По центру рабочей области монитора, на котором сейчас курсор (иначе основного); позиция в пикселях, масштаб — этого монитора.</summary>
        private void Place(IntPtr hwnd)
        {
            try
            {
                Win32.GetCursorPos(out var pt);
                var mon = MonitorFromPoint(pt, 1);   // MONITOR_DEFAULTTOPRIMARY
                var mi = new Win32.MONITORINFO { cbSize = System.Runtime.InteropServices.Marshal.SizeOf<Win32.MONITORINFO>() };
                if (mon == IntPtr.Zero || !Win32.GetMonitorInfo(mon, ref mi)) return;
                double scale = 1;
                try { if (GetDpiForMonitor(mon, 0, out var dx, out _) == 0 && dx > 0) scale = dx / 96.0; } catch { }
                int w = (int)Math.Round(Width * scale);
                int x = mi.rcWork.Left + (mi.rcWork.Right - mi.rcWork.Left - w) / 2;
                int y = mi.rcWork.Top + (int)Math.Round(40 * scale);   // под чёлкой (тень занимает 18 px по краям окна)
                SetWindowPos(hwnd, IntPtr.Zero, x, y, 0, 0, 0x0001 | 0x0004 | 0x0010);   // NOSIZE | NOZORDER | NOACTIVATE
            }
            catch (Exception ex) { Journal.Warn("cmdbar", "позиция: " + ex.Message); }
        }

        private void OnKey(object s, KeyEventArgs e)
        {
            var mods = Keyboard.Modifiers;
            bool ctrl = (mods & ModifierKeys.Control) != 0, shift = (mods & ModifierKeys.Shift) != 0;
            switch (e.Key)
            {
                case Key.Escape:
                    // первый Esc чистит поле, второй закрывает
                    if (_box.Text.Length > 0) _box.Text = ""; else HideBar();
                    e.Handled = true; break;
                case Key.Down: Select(_sel + 1, true); e.Handled = true; break;
                case Key.Up: Select(_sel - 1, true); e.Handled = true; break;
                case Key.PageDown: Select(Math.Min(_sel + 4, _items.Count - 1), false); e.Handled = true; break;
                case Key.PageUp: Select(Math.Max(_sel - 4, 0), false); e.Handled = true; break;
                case Key.Home when ctrl || _box.Text.Length == 0: Select(0, false); e.Handled = true; break;
                case Key.End when ctrl || _box.Text.Length == 0: Select(_items.Count - 1, false); e.Handled = true; break;
                case Key.Tab:
                    // автодополнение: название выбранного пункта
                    if (_sel >= 0 && _sel < _items.Count && _items[_sel].Complete is { } full && !string.Equals(full, _box.Text, StringComparison.Ordinal))
                    { _box.Text = full; _box.CaretIndex = full.Length; }
                    e.Handled = true; break;
                case Key.Enter:
                    {
                        var it = _sel >= 0 && _sel < _items.Count ? _items[_sel] : null;
                        // Ctrl+Shift+Enter — сразу в интернет по тексту запроса, даже если выше есть программа с таким именем
                        if (ctrl && shift && _web != null) Run(_web);
                        // Ctrl+Enter — программа от имени администратора
                        else if (ctrl && it?.Admin != null) Run(it with { Run = it.Admin });
                        // Shift+Enter — показать файл, папку или программу в проводнике
                        else if (shift && it?.Reveal != null) Run(it with { Run = it.Reveal });
                        else if (it != null) Run(it);
                        e.Handled = true;
                        break;
                    }
            }
        }

        private void Select(int i, bool wrap)
        {
            if (_items.Count == 0) return;
            _sel = wrap ? (i + _items.Count) % _items.Count : Math.Clamp(i, 0, _items.Count - 1);
            _touched = true;
            Paint();
        }

        private static LaunchStat Stat(string key) => AppSettings.Current.LaunchStats.TryGetValue(key, out var s) ? s : null;

        /// <summary>Запомнить запуск: от счётчика зависит порядок выдачи и список на пустом запросе.</summary>
        private static void Record(string key)
        {
            try
            {
                var st = AppSettings.Current.LaunchStats;
                if (!st.TryGetValue(key, out var s)) st[key] = s = new LaunchStat();
                s.N++; s.Last = DateTime.UtcNow.Ticks;
                if (st.Count > 200)   // забытые пункты не копим
                    foreach (var k in st.OrderBy(kv => kv.Value.Last).Take(50).Select(kv => kv.Key).ToList()) st.Remove(k);
                AppSettings.Current.SaveSoon();
            }
            catch (Exception ex) { Journal.Debug("cmdbar", "счётчик запусков: " + ex.GetType().Name); }
        }

        private void Run(Item it)
        {
            if (it.Key.StartsWith("app:", StringComparison.Ordinal) || it.Key.StartsWith("act:", StringComparison.Ordinal)) Record(it.Key);
            HideBar();
            // экранным инструментам даём окну уйти с экрана — иначе оно попало бы в снимок
            var t = new DispatcherTimer(DispatcherPriority.Normal) { Interval = TimeSpan.FromMilliseconds(it.Delay ? 160 : 10) };
            t.Tick += (_, __) =>
            {
                t.Stop();
                try { it.Run(); } catch (Exception ex) { Journal.Error("cmdbar", ex); }
            };
            t.Start();
        }

        private static string Foot(Item it)
        {
            var s = "Enter — открыть";
            if (it == null) return s + "  ·  Esc — закрыть";
            if (it.Admin != null) s += "  ·  Ctrl+Enter — от администратора";
            if (it.Reveal != null) s += "  ·  Shift+Enter — в папке";
            if (it.Complete != null) s += "  ·  Tab — дополнить";
            return s + "  ·  Esc";
        }

        /// <summary>keep — запрос тот же, подоспели файлы или программы: выбранная пользователем строка остаётся выбранной.</summary>
        private void Rebuild(bool keep)
        {
            string chosen = keep && _touched && _sel >= 0 && _sel < _items.Count ? _items[_sel].Key : null;
            var q = (_box.Text ?? "").Trim();
            _q = q;
            string ql = AppSearch.Norm(q), other = AppSearch.OtherLayout(q);
            _items.Clear();
            bool any = q.Length > 0;
            int room = MaxRows - (any ? 1 : 0); // последняя строка — «Искать в интернете»
            KickFileSearch(q);
            // пока ищутся новые файлы, оставляем прежние, если они подходят и под новый запрос: список не схлопывается на каждой букве
            var files = _filesQ == q ? _files : _files?.Where(f =>
            {
                var n = AppSearch.Norm(f.Name);
                return n.Contains(ql, StringComparison.Ordinal) || (other != null && n.Contains(other, StringComparison.Ordinal));
            }).ToList();
            if (files != null && files.Count > 0) room += 2;   // с файлами строк чуть больше
            var now = DateTime.UtcNow;

            if (any && QuickCalc.TryEval(q, out var calc))
            {
                var expr = q;
                _items.Add(new Item("calc", "= " + calc, "Enter — скопировать результат", Icons.Check, null, () =>
                {
                    ClipboardService.SetText(calc);
                    ToastBus.Show(new Toast { Kind = ToastKind.Success, Title = expr + " = " + calc, Subtitle = "Результат скопирован", Icon = Icons.Check, Important = true });
                }, 1000, false));
            }

            var found = new List<Item>();
            var apps = AppCatalog.Apps;
            if (any)
            {
                foreach (var a in _acts)
                {
                    int s = Math.Max(AppSearch.Score(new[] { AppSearch.Norm(a.Title) }, ql, other), AppSearch.Score(new[] { AppSearch.Norm(a.Keys) }, ql, other) / 2);
                    if (s <= 0) continue;
                    var key = "act:" + a.Title;
                    var st = Stat(key);
                    found.Add(new Item(key, a.Title, a.Subtitle, a.Icon, null, a.Run, s + (st == null ? 0 : AppSearch.Boost(st.N, st.Last, now)), a.Delay, Hl: AppSearch.MatchRanges(a.Title, ql, other)));
                }
                if (apps != null)
                    foreach (var a in apps)
                    {
                        int s = AppSearch.Score(a.Names, ql, other);
                        if (s <= 0) continue;
                        found.Add(AppItem(a, s + 1 + AppBoost(a.Path, now), ql, other)); // при равной оценке приложение выше действия
                    }
            }
            else
            {
                // пустой ввод: недавние и частые приложения и действия, затем остальные действия
                var rec = new List<(Item It, int Rank)>();
                if (apps != null)
                    foreach (var a in apps)
                        if (Stat("app:" + a.Path) is { } st) rec.Add((AppItem(a, 1, "", null), AppSearch.Frecency(st.N, st.Last, now)));
                foreach (var a in _acts)
                {
                    var key = "act:" + a.Title;
                    rec.Add((new Item(key, a.Title, a.Subtitle, a.Icon, null, a.Run, 0, a.Delay), Stat(key) is { } st ? AppSearch.Frecency(st.N, st.Last, now) : 0));
                }
                found = rec.Select((x, i) => (x.It, x.Rank, i)).OrderByDescending(x => x.Rank).ThenBy(x => x.i).Select(x => x.It).ToList();
            }
            // программы и действия — сверху, но оставляем место под файлы и папки
            int fileRows = files == null ? 0 : Math.Min(files.Count, MaxFiles);
            int appRoom = Math.Max(room - fileRows, Math.Min(3, room));
            var best = (any ? found.OrderByDescending(i => i.Score).ThenBy(i => i.Title.Length) : found.AsEnumerable())
                .Take(Math.Max(0, appRoom - _items.Count)).ToList();
            // файлы заняли место — выбранная строка не должна пропасть из-под рук
            if (chosen != null && best.Count > 0 && best.All(i => i.Key != chosen) && found.FirstOrDefault(i => i.Key == chosen) is { } mine) best[^1] = mine;
            _items.AddRange(best);
            if (files != null)
                foreach (var f in files)
                {
                    if (_items.Count >= room) break;
                    var path = f.Path;
                    if (best.Any(i => string.Equals(i.Path, path, StringComparison.OrdinalIgnoreCase))) continue; // ярлык уже показан как программа
                    string where = Path.GetDirectoryName(path) ?? "";
                    // одинаковые имена в выдаче различаем по папке, где лежат: «dev — C:\», «dev — Documents»
                    bool twin = files.Count(x => string.Equals(x.Name, f.Name, StringComparison.OrdinalIgnoreCase)) > 1;
                    string parentName = Path.GetFileName(where.TrimEnd('\\'));
                    string title = twin ? f.Name + " — " + (string.IsNullOrEmpty(parentName) ? where : parentName) : f.Name;
                    _items.Add(new Item("file:" + path, title, (f.IsDir ? "Папка · " : "") + where, f.IsDir ? Icons.Folder : Icons.File, path,
                        () => OpenPath(path, false), 0, false, () => OpenPath(path, true), Complete: f.Name, Hl: AppSearch.MatchRanges(title, ql, other)));
                }

            _web = null;
            if (any)
            {
                var query = q;
                bool nothing = _items.Count == 0;
                _web = new Item("web", "Искать в интернете: " + (q.Length > 40 ? q.Substring(0, 40) + "…" : q),
                    nothing ? "Ничего не найдено · Enter — искать в интернете" : "Откроется в браузере · Ctrl+Shift+Enter — сразу", Icons.Search, null, () =>
                {
                    try { Process.Start(new ProcessStartInfo("https://www.google.com/search?q=" + Uri.EscapeDataString(query)) { UseShellExecute = true }); }
                    catch (Exception ex) { Journal.Error("cmdbar", "поиск в интернете: " + ex.GetType().Name); }
                }, 0, false);
                _items.Add(_web);
            }

            Sync();
            int at = chosen == null ? 0 : _items.FindIndex(i => i.Key == chosen);
            _sel = at >= 0 ? at : Math.Min(_sel, Math.Max(0, _items.Count - 1));
            _list.Visibility = _foot.Visibility = _items.Count == 0 ? Visibility.Collapsed : Visibility.Visible;
            // высота окна за один сеанс только растёт: при вводе и стирании оно не прыгает
            if (_rows.Count > _peakRows && IsVisible | _warming) { _peakRows = _rows.Count; _list.MinHeight = 0; _list.UpdateLayout(); _list.MinHeight = _list.ActualHeight; }
            Paint();
        }

        private static int AppBoost(string path, DateTime now) => Stat("app:" + path) is { } st ? AppSearch.Boost(st.N, st.Last, now) : 0;

        private static Item AppItem(AppCatalog.Entry a, int score, string ql, string other)
        {
            var path = a.Path;
            bool file = !path.StartsWith(AppCatalog.AppsPrefix, StringComparison.Ordinal) && !path.Contains("://");
            return new Item("app:" + path, a.Name, "Приложение", Icons.Layers, path, () => AppCatalog.Launch(path), score, false,
                file ? () => OpenPath(path, true) : null, file ? () => RunAdmin(path) : null, a.Name, string.IsNullOrEmpty(ql) ? null : AppSearch.MatchRanges(a.Name, ql, other));
        }

        private sealed class Row
        {
            public string Key, HlKey;
            public Border Root;
            public TextBlock Title, Subtitle;
            public volatile bool Gone;   // строки больше нет в списке — значок для неё не нужен
        }

        /// <summary>Подогнать строки под _items. Оставшиеся в выдаче строки не создаются заново — значки не мигают.</summary>
        private void Sync()
        {
            var old = new Dictionary<string, Row>();
            foreach (var r in _rows) old[r.Key] = r;
            _rows.Clear();
            foreach (var it in _items)
            {
                if (!old.Remove(it.Key, out var row)) row = NewRow(it);
                SetTitle(row, it.Title, it.Hl);
                if (row.Subtitle.Text != it.Subtitle) row.Subtitle.Text = it.Subtitle;
                _rows.Add(row);
            }
            foreach (var r in old.Values) { r.Gone = true; _list.Children.Remove(r.Root); }
            for (int i = 0; i < _rows.Count; i++)
            {
                var root = _rows[i].Root;
                if (i < _list.Children.Count && ReferenceEquals(_list.Children[i], root)) continue;
                _list.Children.Remove(root);
                _list.Children.Insert(i, root);
            }
        }

        /// <summary>Название с подсветкой совпавших символов; если ничего не изменилось — не трогаем.</summary>
        private static void SetTitle(Row r, string title, List<(int Start, int Len)> hl)
        {
            hl ??= new();
            var key = title + "\u0001" + string.Join(",", hl.Select(x => x.Start + ":" + x.Len));
            if (r.HlKey == key) return;
            r.HlKey = key;
            var tb = r.Title;
            if (hl.Count == 0) { tb.Text = title; return; }
            tb.Inlines.Clear();
            var accent = Res("Accent", Brushes.White);
            int pos = 0;
            foreach (var (s, l) in hl.OrderBy(x => x.Start))
            {
                if (s < pos || s + l > title.Length) continue;
                if (s > pos) tb.Inlines.Add(new System.Windows.Documents.Run(title[pos..s]));
                tb.Inlines.Add(new System.Windows.Documents.Run(title.Substring(s, l)) { FontWeight = FontWeights.ExtraBold, Foreground = accent });
                pos = s + l;
            }
            if (pos < title.Length) tb.Inlines.Add(new System.Windows.Documents.Run(title[pos..]));
        }

        private Row NewRow(Item it)
        {
            var row = new Row { Key = it.Key };
            var chip = new Border { Width = ChipSize, Height = ChipSize, CornerRadius = new CornerRadius(9), Background = Res("Plate", Brushes.DimGray) };
            if (it.Path == null) chip.Child = Vector(it.IconData);
            else if (AppCatalog.TryIcon(it.Path, out var ready)) chip.Child = Picture(ready, it.IconData);
            else
                // значок достаётся в фоне: первое извлечение бывает долгим и не должно тормозить ввод
                AppCatalog.LoadIcon(it.Path, () => !row.Gone, src => Dispatcher.BeginInvoke(new Action(() => { if (!row.Gone) chip.Child = Picture(src, it.IconData); })));
            row.Title = new TextBlock { Text = it.Title, FontSize = 13.5, FontWeight = FontWeights.SemiBold, Foreground = Res("Fg", Brushes.White), TextTrimming = TextTrimming.CharacterEllipsis };
            row.Subtitle = new TextBlock { Text = it.Subtitle, FontSize = 11, Foreground = Res("Muted", Brushes.Gray), TextTrimming = TextTrimming.CharacterEllipsis };
            var texts = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(10, 0, 0, 0) };
            texts.Children.Add(row.Title); texts.Children.Add(row.Subtitle);
            var dock = new DockPanel();
            DockPanel.SetDock(chip, Dock.Left);
            dock.Children.Add(chip); dock.Children.Add(texts);
            row.Root = new Border { CornerRadius = new CornerRadius(10), Padding = new Thickness(8, 6, 8, 6), Background = Brushes.Transparent, Cursor = Cursors.Hand, Child = dock };
            // не MouseEnter: он приходит и тогда, когда под неподвижным курсором просто сменились строки
            row.Root.MouseMove += (_, __) =>
            {
                if (!Win32.GetCursorPos(out var p) || (p.X == _mouse.X && p.Y == _mouse.Y)) return;
                _mouse = p;
                int i = _rows.IndexOf(row);
                if (i < 0) return;
                _touched = true;
                if (i != _sel) { _sel = i; Paint(); }
            };
            row.Root.MouseLeftButtonUp += (_, __) =>
            {
                int i = _rows.IndexOf(row);
                if (i >= 0 && i < _items.Count) Run(_items[i]);
            };
            row.Root.MouseRightButtonUp += (_, e) =>
            {
                int i = _rows.IndexOf(row);
                if (i < 0 || i >= _items.Count) return;
                e.Handled = true;
                _sel = i; _touched = true; Paint();
                ShowMenu(_items[i], row.Root);
            };
            return row;
        }

        /// <summary>Правый клик по строке: открыть, от администратора, расположение. Пока меню открыто, потеря фокуса окно не закрывает.</summary>
        private void ShowMenu(Item it, FrameworkElement target)
        {
            var menu = new ContextMenu { PlacementTarget = target, Placement = System.Windows.Controls.Primitives.PlacementMode.Bottom };
            void Add(string text, Action act) { var m = new MenuItem { Header = text }; m.Click += (_, __) => act(); menu.Items.Add(m); }
            Add("Открыть", () => Run(it));
            if (it.Admin != null) Add("Запустить от администратора", () => Run(it with { Run = it.Admin }));
            if (it.Reveal != null) Add("Показать в папке", () => Run(it with { Run = it.Reveal }));
            _menuOpen = true;
            menu.Closed += (_, __) =>
            {
                Dispatcher.BeginInvoke(new Action(() => { _menuOpen = false; if (IsVisible) { Activate(); _box.Focus(); } }));
            };
            menu.IsOpen = true;
        }

        private static Icon Vector(string data) => new() { Data = data, Width = 15, Height = 15, StrokeWidth = 2, Foreground = Brushes.White, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };

        /// <summary>Настоящий значок, а если его нет — векторный: пустой плашки не бывает.</summary>
        private static UIElement Picture(ImageSource src, string fallback) =>
            src == null ? Vector(fallback) : new Image { Source = src, Width = 18, Height = 18, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };

        private void Paint()
        {
            // запасная кисть — одна на все нажатия стрелок (раньше новая создавалась при каждом Paint, даже когда ресурс есть)
            var on = Res("SelBg", SelFallback);
            for (int i = 0; i < _rows.Count; i++) _rows[i].Root.Background = i == _sel ? on : Brushes.Transparent;
            var cur = _sel >= 0 && _sel < _items.Count ? _items[_sel] : null;
            var f = _web == cur && cur != null ? "Enter — искать в интернете  ·  Esc" : Foot(cur);
            if (_foot.Text != f) _foot.Text = f;
        }
    }
}
