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
        private sealed record Item(string Key, string Title, string Subtitle, string IconData, string Path, Action Run, int Score, bool Delay, Action Reveal = null);

        private const int MaxRows = 7;
        private static CommandBarWindow _open;

        /// <summary>Подгружаем список приложений заранее, чтобы первое открытие было мгновенным.</summary>
        public static void Warmup() { AppCatalog.Ensure(); FileIndex.Start(); }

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
        private readonly List<Item> _items = new();
        private readonly List<Row> _rows = new();
        private readonly List<Act> _acts = Actions();
        private int _sel;
        private bool _touched;      // строку выбрали стрелками или мышью — при догрузке файлов и программ выбор остаётся на ней
        private string _q;          // запрос, для которого построен список
        private Win32.POINT _mouse; // где курсор был в прошлый раз: строки, выехавшие под неподвижный курсор, выбор не перехватывают
        private Item _web; // строка «Искать в интернете» — Ctrl+Enter открывает её сразу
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
                    if (_closing || _filesPending != q) return;
                    _files = t.Result; _filesQ = q;
                    Rebuild(true);
                }));
            }, TaskScheduler.Default);
        }

        private void OnCatalog() => Dispatcher.BeginInvoke(new Action(() => { if (!_closing && _q != null) Rebuild(true); }));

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

        internal CommandBarWindow()
        {
            WindowStyle = WindowStyle.None; AllowsTransparency = true; Background = Brushes.Transparent;
            ShowInTaskbar = false; Topmost = true; ResizeMode = ResizeMode.NoResize; ShowActivated = true;
            SizeToContent = SizeToContent.Height; Width = 560;
            FontFamily = Application.Current?.TryFindResource("UiFont") as FontFamily ?? new FontFamily("Segoe UI");

            var field = BuildField(out _box);
            _box.TextChanged += (_, __) =>
            {
                if (_box.Text.Trim() == _q) return;   // добавили пробел — искать заново нечего
                _touched = false; Rebuild(false);
            };

            var line = Res("CardBorder", new SolidColorBrush(Color.FromArgb(0x12, 255, 255, 255)));
            _list.Margin = new Thickness(6);
            var stack = new StackPanel();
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
                Win32.GetCursorPos(out _mouse);
                AppCatalog.Changed += OnCatalog;
                Place(); Rebuild(false);
                Win32.ForceForeground(new WindowInteropHelper(this).Handle); Activate(); _box.Focus(); Keyboard.Focus(_box);
            };
            Activated += (_, __) => { _seenActive = true; _box.Focus(); };
            Deactivated += (_, __) => { if (_seenActive) CloseBar(); };
            Closed += (_, __) => { AppCatalog.Changed -= OnCatalog; _filesCts?.Cancel(); foreach (var r in _rows) r.Gone = true; if (_open == this) _open = null; };
            PreviewKeyDown += OnKey;
            AppCatalog.Ensure();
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
                Text = "Найти программу, файл или действие…  ↑↓ выбрать · Enter открыть · Esc закрыть", FontSize = 16, IsHitTestVisible = false,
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
            _touched = true;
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

            if (any && HomeView.TryCalc(q, out var calc))
            {
                var expr = q;
                _items.Add(new Item("calc", "= " + calc, "Enter — скопировать результат", Icons.Check, null, () =>
                {
                    ClipboardService.SetText(calc);
                    ToastBus.Show(new Toast { Kind = ToastKind.Success, Title = expr + " = " + calc, Subtitle = "Результат скопирован", Icon = Icons.Check, Important = true });
                }, 1000, false));
            }

            var found = new List<Item>();
            foreach (var a in _acts)
            {
                int s = Math.Max(AppSearch.Score(new[] { AppSearch.Norm(a.Title) }, ql, other), AppSearch.Score(new[] { AppSearch.Norm(a.Keys) }, ql, other) / 2);
                if (s > 0) found.Add(new Item("act:" + a.Title, a.Title, a.Subtitle, a.Icon, null, a.Run, s, a.Delay));
            }
            var apps = AppCatalog.Apps;
            if (any && apps != null)
                foreach (var a in apps)
                {
                    int s = AppSearch.Score(a.Names, ql, other);
                    if (s <= 0) continue;
                    var path = a.Path;
                    found.Add(new Item("app:" + path, a.Name, "Приложение", Icons.Layers, path, () => AppCatalog.Launch(path), s + 1, false)); // при равной оценке приложение выше действия
                }
            // программы и действия — сверху, но оставляем место под файлы и папки
            int fileRows = files == null ? 0 : Math.Min(files.Count, MaxFiles);
            int appRoom = Math.Max(room - fileRows, Math.Min(3, room));
            var best = found.OrderByDescending(i => i.Score).ThenBy(i => i.Title.Length).Take(Math.Max(0, appRoom - _items.Count)).ToList();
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
                    _items.Add(new Item("file:" + path, title, (f.IsDir ? "Папка · " : "") + where + " · Shift+Enter — в проводнике", f.IsDir ? Icons.Folder : Icons.File, path,
                        () => OpenPath(path, false), 0, false, () => OpenPath(path, true)));
                }

            _web = null;
            if (any)
            {
                var query = q;
                _web = new Item("web", "Искать в интернете: " + (q.Length > 40 ? q.Substring(0, 40) + "…" : q), "Откроется в браузере · Ctrl+Enter — сразу", Icons.Search, null, () =>
                {
                    try { Process.Start(new ProcessStartInfo("https://www.google.com/search?q=" + Uri.EscapeDataString(query)) { UseShellExecute = true }); }
                    catch (Exception ex) { Journal.Error("cmdbar", "поиск в интернете: " + ex.GetType().Name); }
                }, 0, false);
                _items.Add(_web);
            }

            Sync();
            int at = chosen == null ? 0 : _items.FindIndex(i => i.Key == chosen);
            _sel = at >= 0 ? at : Math.Min(_sel, Math.Max(0, _items.Count - 1));
            _list.Visibility = _items.Count == 0 ? Visibility.Collapsed : Visibility.Visible;
            Paint();
        }

        private sealed class Row
        {
            public string Key;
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
                if (row.Title.Text != it.Title) row.Title.Text = it.Title;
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
            return row;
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
        }
    }
}
