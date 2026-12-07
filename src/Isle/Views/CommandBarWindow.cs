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
    /// Командная строка по Alt+Пробел: приложения из меню «Пуск», файлы и папки со всех дисков (FileIndex), действия острова, калькулятор, поиск в интернете.
    /// Текст запроса нигде не пишется в журнал (приватность) — в журнал попадают только ошибки.
    /// </summary>
    public sealed class CommandBarWindow : Window
    {
        private sealed record Item(string Title, string Subtitle, string IconData, string Path, Action Run, int Score, bool Delay, Action Reveal = null);

        private const int MaxRows = 7;
        private static CommandBarWindow _open;

        // ---------- каталог приложений (кэш скана меню «Пуск») ----------
        private sealed record AppEntry(string Name, string Path, string Lower);
        private static List<AppEntry> _apps;
        private static DateTime _appsAt;
        private static Task _scan;

        private static void EnsureApps()
        {
            if (_scan != null && !_scan.IsCompleted) return;
            if (_apps != null && DateTime.UtcNow - _appsAt < TimeSpan.FromMinutes(10)) return;
            _scan = Task.Run(() =>
            {
                try
                {
                    var roots = new[]
                    {
                        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData), @"Microsoft\Windows\Start Menu\Programs"),
                        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), @"Microsoft\Windows\Start Menu\Programs"),
                    };
                    var map = new Dictionary<string, AppEntry>(StringComparer.OrdinalIgnoreCase);
                    foreach (var root in roots)
                    {
                        if (!Directory.Exists(root)) continue;
                        try
                        {
                            foreach (var f in Directory.EnumerateFiles(root, "*.lnk", SearchOption.AllDirectories))
                            {
                                var name = Path.GetFileNameWithoutExtension(f);
                                if (name.Contains("uninstall", StringComparison.OrdinalIgnoreCase) || name.Contains("удалить", StringComparison.OrdinalIgnoreCase)) continue;
                                if (!map.ContainsKey(name)) map[name] = new AppEntry(name, f, name.ToLowerInvariant());
                            }
                        }
                        catch (Exception ex) { Journal.Warn("cmdbar", "скан «Пуск»: " + ex.Message); }
                    }
                    _apps = map.Values.OrderBy(a => a.Name, StringComparer.CurrentCultureIgnoreCase).ToList();
                    _appsAt = DateTime.UtcNow;
                }
                catch (Exception ex) { Journal.Error("cmdbar", ex); }
            });
        }

        /// <summary>Подгружаем список приложений заранее, чтобы первое открытие было мгновенным.</summary>
        public static void Warmup() { EnsureApps(); FileIndex.Start(); }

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

        // ---------- поиск ----------
        /// <summary>Совпадение: 0 — нет; больше — лучше. Начало строки, начало слова, подстрока, затем подпоследовательность.</summary>
        private static int Score(string hay, string q)
        {
            if (q.Length == 0) return 1;
            int i = hay.IndexOf(q, StringComparison.Ordinal);
            if (i == 0) return 100;
            if (i > 0) return hay[i - 1] is ' ' or '-' or '_' or '.' or ':' ? 80 : 60;
            if (q.Length < 2) return 0;
            int p = 0;
            foreach (var c in hay) if (p < q.Length && c == q[p]) p++;
            return p == q.Length ? 25 : 0;
        }

        // ---------- окно ----------
        private readonly TextBox _box = new();
        private readonly StackPanel _list = new();
        private readonly List<Item> _items = new();
        private readonly List<Border> _rows = new();
        private readonly List<Act> _acts = Actions();
        private int _sel;
        private Item _web; // строка «Искать в интернете» — Ctrl+Enter открывает её сразу
        // файлы и папки: ищем в фоне, результат подставляем, только если запрос в поле не поменялся
        private List<FileIndex.Hit> _files;
        private string _filesQ;
        private System.Threading.CancellationTokenSource _filesCts;
        private const int MaxFiles = 5;

        private void KickFileSearch(string q)
        {
            _filesCts?.Cancel();
            if (q.Length < 2 || !FileIndex.Ready) { _files = null; _filesQ = null; return; }
            var cts = _filesCts = new System.Threading.CancellationTokenSource();
            _ = Task.Run(async () =>
            {
                await Task.Delay(60, cts.Token);   // пока печатают — не ищем на каждую букву
                return FileIndex.Search(q, MaxFiles, cts.Token);
            }, cts.Token).ContinueWith(t =>
            {
                if (t.Status != TaskStatus.RanToCompletion || cts.IsCancellationRequested) return;
                Dispatcher.BeginInvoke(new Action(() =>
                {
                    if (_closing || (_box.Text ?? "").Trim() != q) return;
                    _files = t.Result; _filesQ = q;
                    Rebuild();
                }));
            }, TaskScheduler.Default);
        }

        private static void OpenPath(string path, bool reveal)
        {
            try
            {
                if (reveal) Process.Start(new ProcessStartInfo("explorer.exe", "/select,\"" + path + "\"") { UseShellExecute = true });
                else Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
            }
            catch (Exception ex) { Journal.Error("cmdbar", "открытие файла: " + ex.GetType().Name); }
        }
        private bool _seenActive, _closing;

        public static void Toggle()
        {
            if (_open != null) { _open.CloseBar(); return; }
            try { _open = new CommandBarWindow(); _open.Show(); }
            catch (Exception ex) { Journal.Error("cmdbar", ex); _open = null; }
        }

        private static Brush Res(string key, Brush fallback) => Application.Current?.TryFindResource(key) as Brush ?? fallback;

        private static readonly Brush SelFallback = new SolidColorBrush(Color.FromRgb(0x2A, 0x2A, 0x31));

        private CommandBarWindow()
        {
            WindowStyle = WindowStyle.None; AllowsTransparency = true; Background = Brushes.Transparent;
            ShowInTaskbar = false; Topmost = true; ResizeMode = ResizeMode.NoResize; ShowActivated = true;
            SizeToContent = SizeToContent.Height; Width = 560;
            FontFamily = Application.Current?.TryFindResource("UiFont") as FontFamily ?? new FontFamily("Segoe UI");

            _box.FontSize = 16; _box.Padding = new Thickness(14, 12, 14, 12);
            _box.Background = Brushes.Transparent; _box.BorderBrush = Brushes.Transparent;
            _box.BorderThickness = new Thickness(0);
            _box.TextChanged += (_, __) => { _sel = 0; Rebuild(); };

            var line = Res("CardBorder", new SolidColorBrush(Color.FromArgb(0x12, 255, 255, 255)));
            _list.Margin = new Thickness(6);
            var stack = new StackPanel();
            // подсказка в пустом поле (Tag у TextBox сам не рисуется)
            var hint = new TextBlock
            {
                Text = "Программа, файл, папка, действие, 2+2*3 или запрос…", FontSize = 16, IsHitTestVisible = false,
                Margin = new Thickness(16, 12, 14, 12), VerticalAlignment = VerticalAlignment.Center,
                Foreground = Res("Muted", new SolidColorBrush(Color.FromArgb(0x80, 255, 255, 255)))
            };
            _box.TextChanged += (_, __) => hint.Visibility = _box.Text.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
            var field = new Grid();
            field.Children.Add(hint);
            field.Children.Add(_box);
            stack.Children.Add(field);
            stack.Children.Add(new Border { Height = 1, Background = line });
            stack.Children.Add(_list);

            Content = new Border
            {
                Margin = new Thickness(18), CornerRadius = new CornerRadius(18),
                Background = Res("Pane", new SolidColorBrush(Color.FromRgb(0x0B, 0x0B, 0x0D))),
                BorderBrush = line, BorderThickness = new Thickness(1),
                Child = stack,
                Effect = new System.Windows.Media.Effects.DropShadowEffect { BlurRadius = 24, ShadowDepth = 4, Opacity = 0.55, Color = Colors.Black }
            };

            Loaded += (_, __) =>
            {
                Place(); Rebuild();
                Win32.ForceForeground(new WindowInteropHelper(this).Handle); Activate(); _box.Focus(); Keyboard.Focus(_box);
            };
            Activated += (_, __) => { _seenActive = true; _box.Focus(); };
            Deactivated += (_, __) => { if (_seenActive) CloseBar(); };
            Closed += (_, __) => { _filesCts?.Cancel(); if (_open == this) _open = null; };
            PreviewKeyDown += OnKey;
            EnsureApps();
        }

        private void Place()
        {
            try
            {
                var host = AppHost.Window;
                var wa = SystemParameters.WorkArea;
                double cx = host != null && host.ActualWidth > 0 ? host.Left + host.ActualWidth / 2 : wa.Left + wa.Width / 2;
                Left = Math.Max(wa.Left, Math.Min(cx - Width / 2, wa.Right - Width));
                Top = wa.Top + 40; // под чёлкой (тень занимает 18 px по краям окна)
            }
            catch (Exception ex) { Journal.Warn("cmdbar", "позиция: " + ex.Message); }
        }

        private void CloseBar()
        {
            if (_closing) return;
            _closing = true;
            try { Close(); } catch { }
        }

        private void OnKey(object s, KeyEventArgs e)
        {
            switch (e.Key)
            {
                case Key.Escape: CloseBar(); e.Handled = true; break;
                case Key.Down: Select(_sel + 1); e.Handled = true; break;
                case Key.Up: Select(_sel - 1); e.Handled = true; break;
                case Key.Enter:
                    // Ctrl+Enter — сразу в интернет по тексту запроса, даже если выше есть программа с таким именем
                    if ((Keyboard.Modifiers & ModifierKeys.Control) != 0 && _web != null) Run(_web);
                    // Shift+Enter у файла или папки — показать в проводнике
                    else if ((Keyboard.Modifiers & ModifierKeys.Shift) != 0 && _sel >= 0 && _sel < _items.Count && _items[_sel].Reveal != null)
                        Run(_items[_sel] with { Run = _items[_sel].Reveal });
                    else if (_sel >= 0 && _sel < _items.Count) Run(_items[_sel]);
                    e.Handled = true;
                    break;
            }
        }

        private void Select(int i)
        {
            if (_items.Count == 0) return;
            _sel = (i + _items.Count) % _items.Count;
            Paint();
        }

        private void Run(Item it)
        {
            CloseBar();
            // экранным инструментам даём окну уйти с экрана — иначе оно попало бы в снимок
            var t = new DispatcherTimer(DispatcherPriority.Normal) { Interval = TimeSpan.FromMilliseconds(it.Delay ? 160 : 10) };
            t.Tick += (_, __) =>
            {
                t.Stop();
                try { it.Run(); } catch (Exception ex) { Journal.Error("cmdbar", ex); }
            };
            t.Start();
        }

        private void Rebuild()
        {
            var q = (_box.Text ?? "").Trim();
            var ql = q.ToLowerInvariant();
            _items.Clear();
            bool any = q.Length > 0;
            int room = MaxRows - (any ? 1 : 0); // последняя строка — «Искать в интернете»
            if (any && _filesQ != q) KickFileSearch(q);
            var files = any && _filesQ == q ? _files : null;
            if (files != null && files.Count > 0) room += 2;   // с файлами строк чуть больше

            if (any && HomeView.TryCalc(q, out var calc))
            {
                var expr = q;
                _items.Add(new Item("= " + calc, "Enter — скопировать результат", Icons.Check, null, () =>
                {
                    ClipboardService.SetText(calc);
                    ToastBus.Show(new Toast { Kind = ToastKind.Success, Title = expr + " = " + calc, Subtitle = "Результат скопирован", Icon = Icons.Check, Important = true });
                }, 1000, false));
            }

            var found = new List<Item>();
            foreach (var a in _acts)
            {
                int s = Math.Max(Score(a.Title.ToLowerInvariant(), ql), Score(a.Keys.ToLowerInvariant(), ql) / 2);
                if (s > 0) found.Add(new Item(a.Title, a.Subtitle, a.Icon, null, a.Run, s, a.Delay));
            }
            var apps = _apps;
            if (any && apps != null)
                foreach (var a in apps)
                {
                    int s = Score(a.Lower, ql);
                    if (s <= 0) continue;
                    var path = a.Path;
                    found.Add(new Item(a.Name, "Приложение", null, path, () =>
                    {
                        try { Process.Start(new ProcessStartInfo(path) { UseShellExecute = true }); }
                        catch (Exception ex) { Journal.Error("cmdbar", "запуск приложения: " + ex.Message); }
                    }, s + 1, false)); // при равной оценке приложение выше действия
                }
            // программы и действия — сверху, но оставляем место под файлы и папки
            int fileRows = files == null ? 0 : Math.Min(files.Count, MaxFiles);
            int appRoom = Math.Max(room - fileRows, Math.Min(3, room));
            foreach (var it in found.OrderByDescending(i => i.Score).ThenBy(i => i.Title.Length))
            {
                if (_items.Count >= appRoom) break;
                _items.Add(it);
            }
            if (files != null)
                foreach (var f in files)
                {
                    if (_items.Count >= room) break;
                    var path = f.Path;
                    string where = Path.GetDirectoryName(path) ?? "";
                    // одинаковые имена в выдаче различаем по папке, где лежат: «dev — C:\», «dev — Documents»
                    bool twin = files.Count(x => string.Equals(x.Name, f.Name, StringComparison.OrdinalIgnoreCase)) > 1;
                    string parentName = Path.GetFileName(where.TrimEnd('\\'));
                    string title = twin ? f.Name + " — " + (string.IsNullOrEmpty(parentName) ? where : parentName) : f.Name;
                    _items.Add(new Item(title, (f.IsDir ? "Папка · " : "") + where + " · Shift+Enter — в проводнике", null, path,
                        () => OpenPath(path, false), 0, false, () => OpenPath(path, true)));
                }

            _web = null;
            if (any)
            {
                var query = q;
                _web = new Item("Искать в интернете: " + (q.Length > 40 ? q.Substring(0, 40) + "…" : q), "Откроется в браузере · Ctrl+Enter — сразу", Icons.Search, null, () =>
                {
                    try { Process.Start(new ProcessStartInfo("https://www.google.com/search?q=" + Uri.EscapeDataString(query)) { UseShellExecute = true }); }
                    catch (Exception ex) { Journal.Error("cmdbar", "поиск в интернете: " + ex.Message); }
                }, 0, false);
                _items.Add(_web);
            }

            _rows.Clear(); _list.Children.Clear();
            for (int i = 0; i < _items.Count; i++)
            {
                int idx = i; var it = _items[i];
                var chip = new Border
                {
                    Width = 30, Height = 30, CornerRadius = new CornerRadius(9), Background = Res("Plate", Brushes.DimGray),
                    Child = it.Path != null
                        ? IconLater(it.Path)
                        : new Icon { Data = it.IconData, Width = 15, Height = 15, StrokeWidth = 2, Foreground = Brushes.White, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center }
                };
                var texts = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(10, 0, 0, 0) };
                texts.Children.Add(new TextBlock { Text = it.Title, FontSize = 13.5, FontWeight = FontWeights.SemiBold, Foreground = Res("Fg", Brushes.White), TextTrimming = TextTrimming.CharacterEllipsis });
                texts.Children.Add(new TextBlock { Text = it.Subtitle, FontSize = 11, Foreground = Res("Muted", Brushes.Gray), TextTrimming = TextTrimming.CharacterEllipsis });
                var dock = new DockPanel();
                DockPanel.SetDock(chip, Dock.Left);
                dock.Children.Add(chip); dock.Children.Add(texts);
                var row = new Border { CornerRadius = new CornerRadius(10), Padding = new Thickness(8, 6, 8, 6), Background = Brushes.Transparent, Cursor = Cursors.Hand, Child = dock };
                row.MouseEnter += (_, __) => { _sel = idx; Paint(); };
                row.MouseLeftButtonUp += (_, __) => Run(it);
                _rows.Add(row); _list.Children.Add(row);
            }
            _list.Visibility = _items.Count == 0 ? Visibility.Collapsed : Visibility.Visible;
            Paint();
        }

        /// <summary>
        /// Значок программы берём с диска уже после обработки клавиши (фоновый приоритет):
        /// первое извлечение иконки из ярлыка может занимать заметное время и не должно тормозить ввод.
        /// Повторно значок берётся из кэша Win32.ShellIcon мгновенно.
        /// </summary>
        private Image IconLater(string path)
        {
            var img = new Image { Width = 18, Height = 18, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
            Dispatcher.BeginInvoke(new Action(() => img.Source = Win32.ShellIcon(path)), DispatcherPriority.Background);
            return img;
        }

        private void Paint()
        {
            // запасная кисть — одна на все нажатия стрелок (раньше новая создавалась при каждом Paint, даже когда ресурс есть)
            var on = Res("SelBg", SelFallback);
            for (int i = 0; i < _rows.Count; i++) _rows[i].Background = i == _sel ? on : Brushes.Transparent;
        }
    }
}
