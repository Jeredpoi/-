using System;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.IO;
using System.Text;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using Isle.Services;

namespace Isle.Views
{
    public partial class NotesView : UserControl, IIslandView
    {
        private readonly NotesData _data = Storage.Load<NotesData>("notes.json");
        private Note _current;
        private bool _loading;
        private bool _xamlDirty; // правили, но форматированный текст ещё не собран (см. FlushXaml)
        private readonly DispatcherTimer _save = new() { Interval = TimeSpan.FromMilliseconds(600) };

        public NotesView()
        {
            InitializeComponent();
            RemInput.TextChanged += (_, __) => RemError.Text = ""; // ошибка уходит, как только начали исправлять
            if (_data.Notes.Count == 0) _data.Notes.Add(new Note());
            _save.Tick += (_, __) => { _save.Stop(); SaveNow(); };
            // выход из Isle сразу после набора — последние правки не теряем
            Application.Current.Exit += (_, __) => { if (_save.IsEnabled) { _save.Stop(); FlushXaml(); Storage.Save("notes.json", _data); } };

            foreach (var m in new[] { 5, 10, 15, 25, 45 })
            {
                var b = new Button { Content = m + " мин", Style = (Style)FindResource("Flat"), Margin = new Thickness(0, 0, 4, 0), Height = 28, Padding = new Thickness(0), ToolTip = "Запустить таймер на " + m + " мин" };
                // пресет сразу запускает таймер — раньше он только выставлял время и молча останавливал идущий
                b.Click += (_, __) => AppHost.Timer.StartNew(TimeSpan.FromMinutes(m));
                Presets.Children.Add(b);
            }

            RemList.ItemsSource = AppHost.Reminders.Items;
            AppHost.Reminders.Items.CollectionChanged += (_, __) => UpdateRemHint();
            // таймер тикает раз в 250 мс, пока идёт отсчёт; вкладка скрыта — не перерисовываем кольцо и текст зря,
            // OnShown обновит всё при показе
            AppHost.Timer.Changed += () => { if (IsVisible) UpdateTimer(); };
            UpdateRemHint();
            UpdateTimer();
            Open(_data.Notes[0]);
            PreviewKeyDown += (_, e) =>
            {
                if (e.Key == Key.N && Keyboard.Modifiers == ModifierKeys.Control) { OnAddNote(null, null); e.Handled = true; }
                else if (e.Key == Key.F && Keyboard.Modifiers == ModifierKeys.Control) { Search.Focus(); Search.SelectAll(); e.Handled = true; }
            };
            Editor.GotKeyboardFocus += (_, __) => EditorHint.Visibility = Visibility.Collapsed;
            Editor.LostKeyboardFocus += (_, __) => EditorHint.Visibility = PlainText().Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        }

        public void OnShown()
        {
            UpdateTimer(); BuildTabs();
            // «сегодня / завтра в …» считается при показе — после полуночи надписи должны обновиться
            System.Windows.Data.CollectionViewSource.GetDefaultView(RemList.ItemsSource)?.Refresh();
        }

        // ---------- Заметки ----------

        private void BuildTabs()
        {
            NoteTabs.Items.Clear();
            var q = Search.Text.Trim();
            foreach (var n in _data.Notes)
            {
                // поиск: показываем только заметки с этим текстом; открытая заметка остаётся вкладкой
                if (q.Length > 0 && n != _current && (n.Text ?? "").IndexOf(q, StringComparison.CurrentCultureIgnoreCase) < 0) continue;
                // название — первая непустая строка: заметка, начатая с пустой строки, давала вкладку без подписи
                var title = string.IsNullOrWhiteSpace(n.Text) ? "Заметка" : n.Text.Split('\n').Select(l => l.Trim()).First(l => l.Length > 0);
                title = Isle.Helpers.TextTools.Cut(title, 16);
                var t = new ToggleButton { Content = title, Style = (Style)FindResource("Chip"), Margin = new Thickness(0, 0, 6, 0), IsChecked = n == _current };
                var note = n;
                t.Click += (_, __) => { SaveNow(); Open(note); };
                NoteTabs.Items.Add(t);
            }
        }

        private void OnSearchChanged(object s, TextChangedEventArgs e) => BuildTabs();

        private void OnSearchKey(object s, KeyEventArgs e)
        {
            if (e.Key == Key.Escape) { Search.Text = ""; Editor.Focus(); e.Handled = true; }
            else if (e.Key == Key.Enter)
            {
                // Enter — открыть первую найденную заметку
                var q = Search.Text.Trim();
                var hit = _data.Notes.FirstOrDefault(n => q.Length > 0 && (n.Text ?? "").IndexOf(q, StringComparison.CurrentCultureIgnoreCase) >= 0);
                if (hit != null) { SaveNow(); Open(hit); Editor.Focus(); }
                e.Handled = true;
            }
        }

        private void Open(Note n)
        {
            _current = n;
            _xamlDirty = false;
            _loading = true;
            var doc = new FlowDocument { PagePadding = new Thickness(0), FontFamily = (FontFamily)FindResource("UiFont"), FontSize = 13 };
            Editor.Document = doc;
            var range = new TextRange(doc.ContentStart, doc.ContentEnd);
            bool loaded = false;
            if (!string.IsNullOrEmpty(n.Xaml))
            {
                try { range.Load(new MemoryStream(Encoding.UTF8.GetBytes(n.Xaml)), DataFormats.Xaml); loaded = true; }
                catch { }
            }
            if (!loaded) range.Text = n.Text ?? "";
            _loading = false;
            EditorHint.Visibility = PlainText().Length == 0 ? Visibility.Visible : Visibility.Collapsed;
            BuildTabs();
        }

        private string PlainText() => new TextRange(Editor.Document.ContentStart, Editor.Document.ContentEnd).Text.TrimEnd('\r', '\n');

        private string DocXaml()
        {
            var range = new TextRange(Editor.Document.ContentStart, Editor.Document.ContentEnd);
            using var ms = new MemoryStream();
            range.Save(ms, DataFormats.Xaml);
            return Encoding.UTF8.GetString(ms.ToArray());
        }

        private void OnEdit(object s, TextChangedEventArgs e)
        {
            if (_loading || _current == null) return;
            var plain = PlainText();
            EditorHint.Visibility = plain.Length == 0 && !Editor.IsKeyboardFocusWithin ? Visibility.Visible : Visibility.Collapsed;
            _current.Text = plain;
            _xamlDirty = true; // весь документ в XAML собираем при сохранении, а не на каждую букву: на длинной заметке это тормозило набор
            _current.Updated = DateTime.Now;
            Saved.Text = "Сохраняю…";
            _save.Stop(); _save.Start();
        }

        /// <summary>Форматированный текст открытой заметки — в данные. Вызывать перед записью файла и сменой заметки.</summary>
        private void FlushXaml()
        {
            if (!_xamlDirty || _current == null) return;
            _xamlDirty = false;
            _current.Xaml = DocXaml();
        }

        private void SaveNow()
        {
            FlushXaml();
            Storage.Save("notes.json", _data);
            Saved.Text = "Сохранено " + Isle.Helpers.TextTools.Time(DateTime.Now);
            BuildTabs();
        }

        private void OnAddNote(object s, RoutedEventArgs e)
        {
            // уже открыта пустая заметка — не плодим новые пустые вкладки, а ставим курсор в неё
            if (_current != null && string.IsNullOrWhiteSpace(_current.Text))
            {
                Editor.Focus();
                return;
            }
            SaveNow();
            var n = new Note();
            _data.Notes.Add(n);
            Open(n);
            SaveNow();
        }

        private void OnDeleteNote(object s, RoutedEventArgs e)
        {
            if (_current == null) return;
            // вместо «нажми ещё раз» — удаляем сразу, но на несколько секунд даём вернуть заметку кликом по плашке
            FlushXaml();
            var gone = _current;
            int idx = _data.Notes.IndexOf(gone);
            bool hadText = !string.IsNullOrWhiteSpace(gone.Text);
            _data.Notes.Remove(gone);
            if (_data.Notes.Count == 0) _data.Notes.Add(new Note());
            Open(_data.Notes[Math.Min(Math.Max(idx, 0), _data.Notes.Count - 1)]);
            SaveNow();
            if (!hadText) return;
            ToastBus.Show(new Toast
            {
                Kind = ToastKind.Info, Title = "Заметка удалена", Subtitle = "Нажми, чтобы вернуть", Icon = Icons.Info, Important = true,
                Duration = TimeSpan.FromSeconds(6),
                OnClick = () =>
                {
                    SaveNow();
                    // пустую заметку, оставшуюся вместо удалённой, убираем, чтобы не плодить вкладки
                    if (_data.Notes.Count == 1 && string.IsNullOrWhiteSpace(_data.Notes[0].Text)) _data.Notes.Clear();
                    _data.Notes.Insert(Math.Min(Math.Max(idx, 0), _data.Notes.Count), gone);
                    Open(gone);
                    SaveNow();
                }
            });
        }

        private void OnCopy(object s, RoutedEventArgs e)
        {
            var t = PlainText();
            if (t.Length == 0) return;
            ClipboardService.SetText(t);
            ToastBus.Show(new Toast { Kind = ToastKind.Success, Title = "Заметка скопирована", Subtitle = t.Length + " симв.", Icon = Icons.Copy, Important = true, Duration = TimeSpan.FromSeconds(1.6) });
        }

        private void OnRemindLine(object s, RoutedEventArgs e)
        {
            var p = Editor.CaretPosition.Paragraph;
            var text = p == null ? "" : new TextRange(p.ContentStart, p.ContentEnd).Text.Trim().TrimStart('☐', '☑').Trim();
            if (text.Length == 0)
            {
                // раньше кнопка молча ничего не делала — теперь говорим, почему
                RemError.Text = "В этой строке пусто. Поставь курсор на строку с текстом и нажми «Напомнить»";
                return;
            }
            RemInput.Text = text;
            AddReminder();
        }

        // ---------- Форматирование ----------

        private void OnBold(object s, RoutedEventArgs e) { EditingCommands.ToggleBold.Execute(null, Editor); Editor.Focus(); }
        private void OnItalic(object s, RoutedEventArgs e) { EditingCommands.ToggleItalic.Execute(null, Editor); Editor.Focus(); }
        private void OnBullets(object s, RoutedEventArgs e) { EditingCommands.ToggleBullets.Execute(null, Editor); Editor.Focus(); }
        private void OnNumbers(object s, RoutedEventArgs e) { EditingCommands.ToggleNumbering.Execute(null, Editor); Editor.Focus(); }

        private void OnStrike(object s, RoutedEventArgs e)
        {
            var sel = Editor.Selection;
            var cur = sel.GetPropertyValue(Inline.TextDecorationsProperty);
            bool has = cur is TextDecorationCollection c && c.Count > 0;
            sel.ApplyPropertyValue(Inline.TextDecorationsProperty, has ? new TextDecorationCollection() : TextDecorations.Strikethrough);
            Editor.Focus();
        }

        /// <summary>Ставит или убирает «☐ » в начале текущей строки.</summary>
        private void OnCheck(object s, RoutedEventArgs e)
        {
            var p = Editor.CaretPosition.Paragraph;
            if (p == null) { Editor.CaretPosition.InsertTextInRun("☐ "); return; }
            var start = p.ContentStart.GetInsertionPosition(LogicalDirection.Forward);
            var two = start.GetPositionAtOffset(2);
            var head = two == null ? "" : new TextRange(start, two).Text;
            if (head == "☐ " || head == "☑ ") new TextRange(start, two).Text = "";
            else start.InsertTextInRun("☐ ");
            Editor.Focus();
        }

        /// <summary>Клик по ☐ / ☑ в начале строки переключает галочку.</summary>
        private void OnEditorClick(object s, MouseButtonEventArgs e)
        {
            var pos = Editor.GetPositionFromPoint(e.GetPosition(Editor), false);
            var p = pos?.Paragraph;
            if (p == null) return;
            var start = p.ContentStart.GetInsertionPosition(LogicalDirection.Forward);
            var one = start.GetPositionAtOffset(1);
            if (one == null || pos.CompareTo(start.GetPositionAtOffset(2) ?? one) > 0) return;
            var r = new TextRange(start, one);
            if (r.Text == "☐") r.Text = "☑";
            else if (r.Text == "☑") r.Text = "☐";
        }

        // ---------- Таймер ----------

        private void UpdateTimer()
        {
            var t = AppHost.Timer;
            TimeText.Text = TimerService.Format(t.Left);
            TimeText.FontSize = t.Left.TotalHours >= 1 ? 14 : 18; // «1:20:00» не вылезает за кольцо
            StartIcon.Kind = t.Running ? "Pause" : "Play";
            StartText.Text = t.Running ? "Пауза" : (t.Paused ? "Дальше" : "Старт");
            ResetBtn.Visibility = t.Running || t.Paused ? Visibility.Visible : Visibility.Collapsed;
            DrawRing(t.Fraction);
        }

        private void DrawRing(double f)
        {
            const double r = 39.5, c = 42;
            f = Math.Clamp(f, 0, 0.9999);
            if (f <= 0.0001) { Ring.Data = null; return; }
            double a = f * 2 * Math.PI;
            var start = new Point(c, c - r);
            var end = new Point(c + r * Math.Sin(a), c - r * Math.Cos(a));
            var fig = new PathFigure { StartPoint = start, IsClosed = false };
            fig.Segments.Add(new ArcSegment(end, new Size(r, r), 0, f > 0.5, SweepDirection.Clockwise, true));
            Ring.Data = new PathGeometry(new[] { fig });
        }

        private void OnTimerReset(object s, RoutedEventArgs e) { AlarmService.Stop(); AppHost.Timer.Reset(); }

        private void OnStart(object s, RoutedEventArgs e)
        {
            var t = AppHost.Timer;
            AlarmService.Stop();
            if (t.Running) { t.Pause(); return; }
            // ввели своё время и нажали «Старт» — запускаем его, а не прошлые 5 минут
            if (Custom.Text.Trim().Length > 0) { StartCustom(); return; }
            t.Start();
        }

        private void OnCustomKey(object s, KeyEventArgs e)
        {
            if (e.Key != Key.Enter) return;
            // Enter в пустом поле ничего не задаёт: не показываем «Не понял время» на пустоту
            if (Custom.Text.Trim().Length == 0) return;
            StartCustom();
            e.Handled = true;
        }

        private void OnCustomChanged(object s, TextChangedEventArgs e)
        {
            if (Custom.ToolTip == null) return;
            Custom.ClearValue(BorderBrushProperty);
            Custom.ToolTip = null;
        }

        private void StartCustom()
        {
            var d = TimerService.ParseDuration(Custom.Text);
            if (d != null)
            {
                AppHost.Timer.StartNew(d.Value);
                Custom.Text = "";
                Custom.ClearValue(BorderBrushProperty);
                Custom.ToolTip = null;
            }
            else
            {
                // не поняли — подсвечиваем поле и подсказываем формат, а не молчим
                Custom.BorderBrush = new SolidColorBrush(Color.FromRgb(0xF8, 0x71, 0x71));
                Custom.ToolTip = "Не понял время. Примеры: 5 (минут), 30с, 1:30, 1ч 20м";
                Custom.SelectAll();
            }
        }

        // ---------- Напоминания ----------

        private void UpdateRemHint() => RemHint.Visibility = AppHost.Reminders.Items.Count == 0 ? Visibility.Visible : Visibility.Collapsed;

        private void OnRemKey(object s, KeyEventArgs e)
        {
            if (e.Key != Key.Enter) return;
            e.Handled = true;
            AddReminder();
        }

        private void AddReminder()
        {
            RemError.Text = "";
            var r = AppHost.Reminders.Add(RemInput.Text);
            if (r == null) { RemError.Text = "Не понял, когда. Пример: «через 20 минут», «завтра в 9», «в 18:30»"; return; }
            RemInput.Text = "";
        }

        private void OnRemDelete(object s, RoutedEventArgs e)
        {
            if ((s as FrameworkElement)?.Tag is Reminder r) AppHost.Reminders.Remove(r);
        }
    }
}
