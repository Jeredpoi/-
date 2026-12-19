using System;
using System.Collections.Generic;
using System.Data;
using System.Globalization;
using System.Linq;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;
using System.Windows.Threading;
using System.Threading.Tasks;
using Isle.Services;

namespace Isle.Views
{
    public class LauncherItem
    {
        public string Path { get; set; }
        public string Name => System.IO.Path.GetFileNameWithoutExtension(Path.TrimEnd('\\')) is { Length: > 0 } n ? n : Path;
        public System.Windows.Media.ImageSource Icon => Isle.Native.Win32.ShellIcon(Path);
    }

    public partial class HomeView : UserControl, IIslandView
    {
        private readonly System.Collections.ObjectModel.ObservableCollection<LauncherItem> _launch = new();
        private readonly DispatcherTimer _tick = new() { Interval = TimeSpan.FromMilliseconds(100) };
        private List<LyricLine> _lyrics;
        private string _lyricsKey = "";
        private bool _fillingDevices;
        private bool _settingVolume;
        private ContextMenu _sourceMenu;
        private bool _sourceMenuLoading;
        private readonly Ellipse[] _glowBlobs = new Ellipse[3];
        private readonly TranslateTransform[] _glowDrift = new TranslateTransform[3];
        private readonly ScaleTransform[] _glowScale = new ScaleTransform[3];
        private readonly RadialGradientBrush[] _glowBrushes = new RadialGradientBrush[3];
        private readonly GradientStop[][] _glowStops = new GradientStop[3][];
        private Color[] _glowColors = { Color.FromRgb(0xE8, 0x54, 0xBC), Color.FromRgb(0x5D, 0x7B, 0xFF), Color.FromRgb(0xFF, 0x9B, 0x5E) };
        private string _glowKey = "";
        private BitmapSource _glowCover;
        private double _glowPhase, _glowFrame;
        private static readonly Regex MathRx = new(@"^[\d\s+\-*/().,%]+$", RegexOptions.Compiled);

        /// <summary>Скруглённая обрезка содержимого карточки плеера: отступ 14 минус рамка 1, радиус 16 − 1.</summary>
        private void OnPlayerCardSize(object sender, SizeChangedEventArgs e)
        {
            if (sender is not FrameworkElement g) return;
            const double inset = 13;
            g.Clip = new System.Windows.Media.RectangleGeometry(new Rect(-inset, -inset, g.ActualWidth + inset * 2, g.ActualHeight + inset * 2), 15, 15);
        }

        public HomeView()
        {
            InitializeComponent();
            InitializeGlow();
            InitNewYear();
            InitQuickActions();
            AppHost.Media.Changed += Refresh;
            AppHost.Lyrics.Changed += OnLyricsChanged;
            // щелчок по строке текста — перемотка тем же путём, что и ползунок (через Spotify Web API, где он рулит)
            LyricsList.LineClicked += t => { if (AppHost.Media.Current.HasSession) AppHost.Media.Seek(t); };
            AppHost.Audio.VolumeChanged += (_, __) => SyncVolume();
            AppHost.Audio.DeviceChanged += () => { SyncVolume(); FillDevices(); };
            _tick.Tick += (_, __) =>
            {
                TickPosition();
                if (++_appVolTicks % 10 != 0) return;
                SyncAppVolume();
                // раз в 5 с — повтор, перемешивание и громкость самого Spotify (их меняют и в приложении Spotify)
                if (_appVolTicks % 50 == 0 && SpotifyControl.Handles(AppHost.Media.Current)) _ = SpotifyControl.RefreshStateAsync();
                // раз в секунду: пауза затянулась — пора спрятать плеер (событий от плеера в это время нет)
                bool idleNow = _pausedSince.HasValue && DateTime.Now - _pausedSince.Value > PlayerIdleTimeout;
                if (idleNow != _shownIdle) Refresh();
            };
            AppVol.ValueChanged += OnAppVolume;
            Mixer.BackRequested += () => ShowMixer(false);
            SpotifyControl.StateChanged += () => { UpdateRepeat(); UpdateShuffle(); SyncAppVolume(); };
            Command.TextChanged += (_, __) => CommandResult.Text = TryCalc(Command.Text, out var r) ? "= " + r : "";
            IsVisibleChanged += (_, __) =>
            {
                // OnShown зовётся ещё до того, как вкладка стала видимой, — SyncAppVolume там ничего не делал,
                // и крутилка ждала секундного тика; синхронизируем сразу, как только видно
                if (IsVisible) { _tick.Start(); Helpers.FrameClock.Tick += LyricsFrame; Helpers.FrameClock.Tick += PlayerFrame; SyncAppVolume(); }
                else { _tick.Stop(); Helpers.FrameClock.Tick -= LyricsFrame; Helpers.FrameClock.Tick -= PlayerFrame; if (MixerCard.Visibility == Visibility.Visible) ShowMixer(false, true); }
            };
            foreach (var p in AppSettings.Current.Launcher) _launch.Add(new LauncherItem { Path = p });
            Launcher.ItemsSource = _launch;
            _launch.CollectionChanged += (_, __) => UpdateLauncherHint();
            UpdateLauncherHint();
            AppHost.Clipboard.Items.CollectionChanged += (_, __) => RefreshRecent();
            RefreshRecent();
            Refresh();
            SyncVolume();
            FillDevices();
            ApplyPlayerStyle();
        }

        // ---------- Недавно скопировано ----------

        private void RefreshRecent()
        {
            var top = AppHost.Clipboard.Items.Take(4).ToList();
            Recent.ItemsSource = top;
            RecentEmpty.Visibility = RecentEmptyBtn.Visibility = top.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        }

        private void OnRecentClick(object sender, MouseButtonEventArgs e)
        {
            if ((sender as FrameworkElement)?.Tag is not ClipItem item) return;
            bool copyOnly = Keyboard.Modifiers.HasFlag(ModifierKeys.Shift);
            var target = AppHost.Window.PreviousForeground;
            AppHost.Window.Collapse();
            AppHost.Clipboard.Paste(item, target, !copyOnly);
            ToastBus.Show(new Toast
            {
                Kind = ToastKind.Success, Title = copyOnly ? "Скопировано" : "Вставлено",
                Subtitle = item.IsImage ? item.Text : item.Preview, Private = true, Image = item.IsImage ? item.ThumbNow() : null,
                Icon = Icons.Copy, Duration = TimeSpan.FromSeconds(1.6)
            });
        }

        /// <summary>Диктовка: остров сворачивается, фокус возвращается в прошлое окно, текст вставится туда.</summary>
        private void OnVoice(object s, RoutedEventArgs e)
        {
            var target = AppHost.Window.PreviousForeground;
            AppHost.Window.Collapse();
            if (target != IntPtr.Zero) Isle.Native.Win32.SetForegroundWindow(target);
            AppHost.Voice.Toggle();
        }

        /// <summary>
        /// «+»: список ярлыков с рабочего стола (свой и общий) со значками — отмечаешь нужные.
        /// Меню не закрывается после клика, можно выбрать несколько. «Другой файл…» — обычный выбор файла.
        /// </summary>
        private void OnLauncherAdd(object s, RoutedEventArgs e)
        {
            var menu = new ContextMenu { PlacementTarget = LauncherAddBtn, Placement = System.Windows.Controls.Primitives.PlacementMode.Top, MaxHeight = 440, MinWidth = 260 };
            var desk = DesktopShortcuts();
            if (desk.Count == 0) menu.Items.Add(new MenuItem { Header = "На рабочем столе нет ярлыков", IsEnabled = false });
            foreach (var path in desk)
            {
                var item = new MenuItem { StaysOpenOnClick = true };
                // галочка справа — строки не прыгают, как со стандартной галочкой слева
                var row = new Grid { MinWidth = 240 };
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(28) });
                row.Children.Add(new System.Windows.Controls.Image { Source = Isle.Native.Win32.ShellIcon(path), Width = 20, Height = 20, Margin = new Thickness(0, 0, 10, 0) });
                var name = new TextBlock { Text = System.IO.Path.GetFileNameWithoutExtension(path), VerticalAlignment = VerticalAlignment.Center, MaxWidth = 300, TextTrimming = TextTrimming.CharacterEllipsis };
                Grid.SetColumn(name, 1); row.Children.Add(name);
                var mark = new TextBlock { Text = "✓", FontSize = 13, FontWeight = FontWeights.SemiBold, HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center, Visibility = Has(path) ? Visibility.Visible : Visibility.Hidden };
                Grid.SetColumn(mark, 2); row.Children.Add(mark);
                item.Header = row;
                var p = path;
                item.Click += (_, __) =>
                {
                    if (Has(p)) _launch.Remove(_launch.First(l => string.Equals(l.Path, p, StringComparison.OrdinalIgnoreCase)));
                    else if (_launch.Count < 16) _launch.Add(new LauncherItem { Path = p });
                    mark.Visibility = Has(p) ? Visibility.Visible : Visibility.Hidden;
                    SaveLauncher();
                };
                menu.Items.Add(item);
            }
            menu.Items.Add(new Separator());
            var other = new MenuItem { Header = "Другой файл или программа…" };
            other.Click += (_, __) => PickFile();
            menu.Items.Add(other);
            menu.IsOpen = true;
        }

        private bool Has(string path) => _launch.Any(l => string.Equals(l.Path, path, StringComparison.OrdinalIgnoreCase));

        /// <summary>Ярлыки и программы с рабочего стола пользователя и общего (как их видно на экране), по алфавиту.</summary>
        private static List<string> DesktopShortcuts()
        {
            var list = new List<string>();
            foreach (var dir in new[] { Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), Environment.GetFolderPath(Environment.SpecialFolder.CommonDesktopDirectory) })
            {
                try
                {
                    if (string.IsNullOrEmpty(dir) || !System.IO.Directory.Exists(dir)) continue;
                    list.AddRange(System.IO.Directory.EnumerateFiles(dir).Where(f =>
                    {
                        var ext = System.IO.Path.GetExtension(f).ToLowerInvariant();
                        return ext is ".lnk" or ".url" or ".exe" or ".appref-ms";
                    }));
                }
                catch { }
            }
            return list.GroupBy(f => System.IO.Path.GetFileNameWithoutExtension(f), StringComparer.CurrentCultureIgnoreCase).Select(g => g.First())
                .OrderBy(f => System.IO.Path.GetFileNameWithoutExtension(f), StringComparer.CurrentCultureIgnoreCase).ToList();
        }

        private void PickFile()
        {
            AppHost.Window.SuppressAutoCollapse = true;
            try
            {
                var dlg = new Microsoft.Win32.OpenFileDialog { Title = "Добавить ярлык в остров", Multiselect = true, Filter = "Программы и ярлыки|*.exe;*.lnk;*.url;*.bat;*.cmd|Все файлы|*.*" };
                if (dlg.ShowDialog() == true)
                {
                    foreach (var f in dlg.FileNames)
                        if (!Has(f) && _launch.Count < 16)
                            _launch.Add(new LauncherItem { Path = f });
                    SaveLauncher();
                }
            }
            finally { AppHost.Window.SuppressAutoCollapse = false; }
        }

        private void OnMusicSettings(object s, RoutedEventArgs e) => AppHost.Window?.OpenSettings("music");

        private void OnOpenClipboard(object s, RoutedEventArgs e) => AppHost.Window.SelectTab("clip");

        // ---------- Ярлыки ----------

        private void UpdateLauncherHint() => LauncherHint.Visibility = _launch.Count == 0 ? Visibility.Visible : Visibility.Collapsed;

        private void SaveLauncher()
        {
            AppSettings.Current.Launcher = _launch.Select(l => l.Path).ToList();
            AppSettings.Current.Save();
        }

        private void OnLauncherDrop(object s, DragEventArgs e)
        {
            e.Handled = true;
            if (e.Data.GetData(DataFormats.FileDrop) is not string[] files) return;
            foreach (var f in files)
                if (_launch.All(l => !string.Equals(l.Path, f, StringComparison.OrdinalIgnoreCase)) && _launch.Count < 16)
                    _launch.Add(new LauncherItem { Path = f });
            SaveLauncher();
        }

        private void OnLaunch(object s, RoutedEventArgs e)
        {
            if ((s as FrameworkElement)?.Tag is string path)
            {
                AppHost.Window.Collapse();
                SystemControls.Shell(path);
            }
        }

        private void OnLaunchRemove(object s, MouseButtonEventArgs e)
        {
            if ((s as FrameworkElement)?.Tag is not string path) return;
            var item = _launch.FirstOrDefault(l => l.Path == path);
            if (item != null) { _launch.Remove(item); SaveLauncher(); }
            e.Handled = true;
        }

        public void OnShown()
        {
            SyncAppVolume();
            ApplyPlayerStyle();
            Refresh();
            SyncVolume();
        }

        public void FocusCommand()
        {
            CommandBox.Visibility = Visibility.Visible;
            LauncherBox.Visibility = Visibility.Collapsed;
            Dispatcher.InvokeAsync(() => { Command.Focus(); Command.SelectAll(); }, DispatcherPriority.Input);
        }

        public void HideCommand()
        {
            Command.Text = "";
            CommandBox.Visibility = Visibility.Collapsed;
            LauncherBox.Visibility = Visibility.Visible;
        }

        private void OnCommandLostFocus(object s, KeyboardFocusChangedEventArgs e)
        {
            if (Command.Text.Trim().Length == 0) HideCommand();
        }

        // ---------- Медиа ----------

        private static readonly TimeSpan PlayerIdleTimeout = TimeSpan.FromMinutes(3);
        private DateTime? _pausedSince;
        private bool _shownIdle;

        private void Refresh()
        {
            var m = AppHost.Media.Current;
            UpdateRepeat();
            UpdateShuffle();
            // новый трек или переключились на Spotify — перечитать его повтор/перемешивание/громкость
            var stateKey = m.SourceAppId + "|" + m.Title;
            if (stateKey != _spotifyStateKey && SpotifyControl.Handles(m)) { _spotifyStateKey = stateKey; _ = SpotifyControl.RefreshStateAsync(force: true); }
            // музыка на паузе дольше 3 минут — вместо плеера показываем «Недавно скопировано»
            if (m.HasSession && m.IsPlaying) _pausedSince = null;
            else if (_pausedSince == null) _pausedSince = DateTime.Now;
            bool idle = _pausedSince.HasValue && DateTime.Now - _pausedSince.Value > PlayerIdleTimeout;
            bool nothing = !m.HasSession || string.IsNullOrEmpty(m.Title) || idle;
            _shownIdle = idle;
            RecentPanel.Visibility = nothing ? Visibility.Visible : Visibility.Collapsed;
            PlayerPanel.Visibility = nothing ? Visibility.Collapsed : Visibility.Visible;
            SourceCount.Text = Math.Max(1, AppHost.Media.SourceCount).ToString();
            if (nothing)
            {
                Source.Text = "";
                Title.Text = "Включи музыку в любом плеере";
                Artist.Text = "Spotify, браузер, Яндекс Музыка…";
                Cover.Source = null;
                CoverGlow.Source = null;
                PlayIcon.Kind = "Play";
                AppVol.Visibility = Visibility.Collapsed;
                _shownLyricsKey = null; // колонку очистили — при возвращении трека текст надо построить заново
                SetLyrics(null);
                return;
            }
            Source.Text = (m.SourceApp ?? "").ToUpperInvariant();
            SyncAppVolume();
            Title.Text = m.Title;
            Artist.Text = m.Artist;
            Cover.Source = m.Cover;
            CoverGlow.Source = m.Cover;
            Aurora.Playing = m.IsPlaying; // на паузе живой фон замирает
            UpdateGlowPalette(m);
            PlayIcon.Kind = m.IsPlaying ? "Pause" : "Play";
            DurText.Text = Fmt(m.Duration);
            TickPosition();
            // Раньше здесь сравнивался только ключ трека. Плеер на миг присылал пустое название (смена трека, Spotify),
            // мы шли в ветку «ничего не играет» и чистили колонку (SetLyrics(null)), а ключ оставался прежним; затем
            // LyricsState видел тот же трек с уже загруженным текстом и Changed не поднимал — колонка пустовала до
            // следующего трека, хотя пилюля (она читает Lines каждый кадр) текст показывала. Теперь сверяем и сами строки.
            OnLyricsChanged();
        }

        private async void OnSources(object s, RoutedEventArgs e)
        {
            if (_sourceMenu?.IsOpen == true) { _sourceMenu.IsOpen = false; return; }
            if (_sourceMenuLoading) return;
            _sourceMenuLoading = true;
            var menu = new ContextMenu { PlacementTarget = SourceBtn, Placement = System.Windows.Controls.Primitives.PlacementMode.Bottom };
            _sourceMenu = menu;
            AppHost.Window.SuppressAutoCollapse = true;
            menu.Closed += (_, __) =>
            {
                AppHost.Window.SuppressAutoCollapse = false;
                if (ReferenceEquals(_sourceMenu, menu)) _sourceMenu = null;
            };
            menu.Items.Add(new MenuItem { Header = "Загружаю источники…", IsEnabled = false });
            menu.IsOpen = true;
            try
            {
                var cur = AppHost.Media.Current;
                bool spotifyNow = cur != null && cur.HasSession && SpotifyAuth.IsLinked && SpotifyAuth.IsSpotifyApp(cur.SourceAppId);
                var queueTask = spotifyNow ? SpotifyControl.QueueAsync(10) : Task.FromResult<List<SpotifyControl.QueueItem>>(null);
                var sources = await AppHost.Media.SourcesAsync();
                var queue = await queueTask;
                if (!menu.IsOpen) return; // меню закрыли, пока источники загружались
                menu.Items.Clear();
                var auto = new MenuItem { Header = "Автоматически — что играет", IsCheckable = true, IsChecked = AppHost.Media.PreferredSource == null };
                auto.Click += (_, __) => AppHost.Media.ChooseSource(null);
                menu.Items.Add(auto);
                menu.Items.Add(new Separator());
                foreach (var src in sources)
                {
                    var item = new MenuItem
                    {
                        Header = (src.Playing ? "▶ " : "") + src.Name + (string.IsNullOrEmpty(src.Title) ? "" : "  ·  " + src.Title),
                        IsCheckable = true, IsChecked = AppHost.Media.PreferredSource == src.Id
                    };
                    var id = src.Id;
                    item.Click += (_, __) => AppHost.Media.ChooseSource(id);
                    menu.Items.Add(item);
                }
                if (queue != null && queue.Count > 0) AddQueue(menu, queue);
            }
            catch (Exception ex)
            {
                Journal.Debug("media", "список источников: " + ex.GetType().Name);
                if (menu.IsOpen) { menu.Items.Clear(); menu.Items.Add(new MenuItem { Header = "Не удалось загрузить источники", IsEnabled = false }); }
            }
            finally { _sourceMenuLoading = false; }
        }

        private static readonly System.Net.Http.HttpClient CoverHttp = Helpers.Net.Client(TimeSpan.FromSeconds(6));

        /// <summary>«Дальше в Spotify»: очередь с обложками; щелчок — перейти к этому треку.</summary>
        private static void AddQueue(ContextMenu menu, List<SpotifyControl.QueueItem> queue)
        {
            menu.Items.Add(new Separator());
            menu.Items.Add(new MenuItem { Header = "ДАЛЬШЕ В SPOTIFY · нажми, чтобы включить", IsEnabled = false, FontSize = 10, FontWeight = FontWeights.SemiBold });
            for (int i = 0; i < queue.Count; i++)
            {
                var q = queue[i];
                var row = new Grid { HorizontalAlignment = HorizontalAlignment.Left };
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                var cover = new Border { Width = 32, Height = 32, CornerRadius = new CornerRadius(6), Margin = new Thickness(0, 0, 10, 0) };
                cover.SetResourceReference(Border.BackgroundProperty, "Plate");
                row.Children.Add(cover);
                var text = new StackPanel { MaxWidth = 280, HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Center };
                text.Children.Add(new TextBlock { Text = q.Title, FontSize = 12, TextTrimming = TextTrimming.CharacterEllipsis });
                if (!string.IsNullOrEmpty(q.Artist))
                    text.Children.Add(new TextBlock { Text = q.Artist, FontSize = 10, Opacity = 0.6, TextTrimming = TextTrimming.CharacterEllipsis });
                Grid.SetColumn(text, 1);
                row.Children.Add(text);
                if (!string.IsNullOrEmpty(q.Cover)) _ = LoadCoverAsync(cover, q.Cover);
                var item = new MenuItem { Header = row, ToolTip = "Включить" };
                int n = i + 1;
                item.Click += async (_, __) =>
                {
                    // Spotify не умеет прыгать к треку очереди — жмём «дальше» n раз (через Web API или через Windows)
                    for (int k = 0; k < n; k++) { AppHost.Media.Next(); if (k < n - 1) await Task.Delay(350); }
                };
                menu.Items.Add(item);
            }
        }

        private static async Task LoadCoverAsync(Border target, string url)
        {
            try
            {
                var bytes = await CoverHttp.GetByteArrayAsync(url);
                // декодирование — на пуле потоков, UI не ждёт (картинка 64 px, но их до 10 в очереди)
                var bmp = await Task.Run(() =>
                {
                    var b = new BitmapImage();
                    using var ms = new System.IO.MemoryStream(bytes);
                    b.BeginInit(); b.CacheOption = BitmapCacheOption.OnLoad; b.DecodePixelWidth = 64; b.StreamSource = ms; b.EndInit();
                    b.Freeze();
                    return b;
                });
                target.Background = new ImageBrush(bmp) { Stretch = Stretch.UniformToFill };
            }
            catch (Exception ex) { Journal.Debug("spotify", "обложка очереди: " + ex.GetType().Name); }
        }

        private string _shownLyricsKey;

        /// <summary>У текущей песни есть текст (или он ещё ищется после песни, у которой текст был).</summary>
        private bool _lyricsShown = true;

        /// <summary>
        /// Колонка текста справа — только когда текст есть. Текста нет — колонки нет совсем, и плеер занимает
        /// всю карточку (раньше оставалась пустая колонка с «Текст песни не найден»).
        /// </summary>
        private void UpdateLyricsColumn()
        {
            var st = AppSettings.Current;
            bool col = st.LyricsEnabled && st.LyricsOnHome && _lyricsShown;
            var w = col ? new GridLength(210) : new GridLength(0);
            if (LyricsColumn.Width != w) LyricsColumn.Width = w;
            var v = col ? Visibility.Visible : Visibility.Collapsed;
            if (LyricsBorder.Visibility != v) LyricsBorder.Visibility = v;
        }

        /// <summary>Вид плеера из настроек: мягкое зеркало, заливка или компактный; текст песни справа — по желанию.</summary>
        public void ApplyPlayerStyle()
        {
            var st = AppSettings.Current;
            string mode = st.HomePlayer ?? "glow";
            UpdateLyricsColumn();
            switch (mode)
            {
                case "glow":
                    Grid.SetColumnSpan(CoverGlow, 2);
                    Grid.SetColumnSpan(GlowField, 2);
                    Grid.SetColumnSpan(FillShade, 2);
                    CoverGlow.Visibility = Visibility.Collapsed;
                    GlowField.Visibility = Visibility.Collapsed; // вместо пятен — живой фон из обложки
                    Grid.SetColumnSpan(Aurora, 2);
                    Aurora.Visibility = Visibility.Visible;
                    CoverGlow.Opacity = 0.55;
                    CoverGlow.Margin = new Thickness(-30, -40, -10, -40);
                    CoverGlow.ClearValue(UIElement.OpacityMaskProperty);
                    LyricsBorder.Background = System.Windows.Media.Brushes.Transparent;
                    FillShade.Background = new SolidColorBrush(Color.FromArgb(0x30, 0, 0, 0));
                    FillShade.Visibility = Visibility.Visible;
                    break;
                case "fill":
                    Aurora.Visibility = Visibility.Collapsed;
                    Grid.SetColumnSpan(CoverGlow, 2);
                    Grid.SetColumnSpan(GlowField, 2);
                    Grid.SetColumnSpan(FillShade, 2);
                    GlowField.Visibility = Visibility.Collapsed;
                    CoverGlow.Visibility = Visibility.Visible;
                    FillShade.Background = new SolidColorBrush(Color.FromArgb(0x59, 0, 0, 0));
                    LyricsBorder.Background = System.Windows.Media.Brushes.Transparent;
                    CoverGlow.Margin = new Thickness(-60);
                    CoverGlow.Opacity = 0.85;
                    CoverGlow.OpacityMask = null;
                    FillShade.Visibility = Visibility.Visible;
                    break;
                case "compact":
                    Aurora.Visibility = Visibility.Collapsed;
                    GlowField.Visibility = Visibility.Collapsed;
                    CoverGlow.Visibility = Visibility.Collapsed;
                    LyricsBorder.Background = System.Windows.Media.Brushes.Transparent;
                    CoverGlow.Opacity = 0;
                    FillShade.Visibility = Visibility.Collapsed;
                    break;
                default:
                    Aurora.Visibility = Visibility.Collapsed;
                    GlowField.Visibility = Visibility.Collapsed;
                    CoverGlow.Visibility = Visibility.Visible;
                    Grid.SetColumnSpan(CoverGlow, 1);
                    Grid.SetColumnSpan(GlowField, 1);
                    Grid.SetColumnSpan(FillShade, 1);
                    LyricsBorder.SetResourceReference(System.Windows.Controls.Border.BackgroundProperty, "Card"); // ровный фон под текстом, следует за темой
                    CoverGlow.Margin = new Thickness(-30, -40, -10, -40);
                    CoverGlow.Opacity = 0.55;
                    CoverGlow.ClearValue(UIElement.OpacityMaskProperty);
                    CoverGlow.OpacityMask = new System.Windows.Media.RadialGradientBrush(
                        System.Windows.Media.Color.FromArgb(255, 0, 0, 0), System.Windows.Media.Color.FromArgb(0, 0, 0, 0))
                    { RadiusX = 0.55, RadiusY = 0.6, Center = new Point(0.5, 0.45), GradientOrigin = new Point(0.5, 0.45) };
                    FillShade.Visibility = Visibility.Collapsed;
                    break;
            }
            bool compact = mode == "compact";
            CoverHeader.Orientation = compact ? Orientation.Horizontal : Orientation.Vertical;
            CoverHeader.HorizontalAlignment = compact ? HorizontalAlignment.Left : HorizontalAlignment.Center;
            CoverBox.Width = CoverBox.Height = compact ? 72 : 84;
            TitleStack.Margin = compact ? new Thickness(14, 0, 0, 0) : new Thickness(0, 10, 0, 0);
            var align = compact ? HorizontalAlignment.Left : HorizontalAlignment.Center;
            Title.HorizontalAlignment = Artist.HorizontalAlignment = Source.HorizontalAlignment = align;
            TitleStack.VerticalAlignment = VerticalAlignment.Center;
        }

        /// <summary>
        /// Текст берётся из общего состояния (его же показывает пилюля «С текстом»). Сравниваем с тем, что реально
        /// построено в колонке (_lyrics), а не только с ключом трека: иначе после «пустого» обновления плеера
        /// колонка оставалась пустой до следующего трека (см. Refresh).
        /// </summary>
        private void OnLyricsChanged()
        {
            var st = AppHost.Lyrics;
            if (st == null) return;
            if (st.Loading)
            {
                if (_shownLyricsKey == null && _lyrics == null && LyrStatus.Visibility == Visibility.Visible && LyrStatus.Text == "Ищу текст песни…") return;
                _lyrics = null; LyricsList.SetLines(null);
                LyrStatus.Text = "Ищу текст песни…";
                LyrStatus.Visibility = Visibility.Visible;
                LyrSource.Visibility = Visibility.Collapsed;
                _shownLyricsKey = null;
                return;
            }
            if (_shownLyricsKey == st.Key && ReferenceEquals(_lyrics, st.Lines) && (_lyrics != null || LyrStatus.Visibility == Visibility.Visible)) return;
            _shownLyricsKey = st.Key;
            SetLyrics(st.Lines);
        }

        private void SetLyrics(List<LyricLine> lyr)
        {
            _lyrics = lyr;
            bool has = lyr != null && lyr.Count > 0;
            LyricsList.SetLines(has ? lyr : null);
            ShowLyricsSource(has && AppHost.Lyrics?.Source == LyricsState.SourceSpicy);
            LyrSource.Visibility = has ? Visibility.Visible : Visibility.Collapsed;
            // текста нет — убираем колонку, плеер на всю карточку; нашёлся — колонка возвращается
            _lyricsShown = has;
            UpdateLyricsColumn();
            LyrStatus.Visibility = Visibility.Collapsed;
            if (!has) return;
            // сразу ставим текущую строку на место, без «въезда» всего списка
            var m = AppHost.Media.Current;
            if (m.HasSession) LyricsList.Render(m.LivePosition, snap: true);
        }

        /// <summary>
        /// Источник текста — всегда рядом с текстом (условие Spicy Lyrics: не в подсказке), даже когда подпись
        /// в конце списка не видна. Полная подпись («Written by …», кто загрузил и кто сделал синхронизацию
        /// со ссылками) — последним элементом самого списка (<see cref="LyricsScroller.SetCredit"/>).
        /// Здесь — коротко: LRCLIB или «Spicy Lyrics» со ссылкой и провайдером синхронизации.
        /// </summary>
        private void ShowLyricsSource(bool spicy)
        {
            LyrSource.Inlines.Clear();
            var c = spicy ? AppHost.Lyrics?.Credit : null;
            LyricsList.SetCredit(c);
            if (c == null) { LyrSource.Text = "LRCLIB"; LyrSource.FontSize = 9; return; }
            LyrSource.FontSize = 10;
            LyrSource.Inlines.Add(Link("Spicy Lyrics", SpicyLyrics.SiteUrl));
            if (c.Community) LyrSource.Inlines.Add(new System.Windows.Documents.Run(" · сообщество"));
            else if (!string.IsNullOrEmpty(c.Provider) && c.Provider != "Spicy Lyrics") LyrSource.Inlines.Add(new System.Windows.Documents.Run(" · " + c.Provider));
        }

        private static System.Windows.Documents.Inline Link(string text, string url)
        {
            if (string.IsNullOrEmpty(url)) return new System.Windows.Documents.Run(text);
            var h = new System.Windows.Documents.Hyperlink(new System.Windows.Documents.Run(text))
            {
                Foreground = (System.Windows.Media.Brush)Application.Current.TryFindResource("Muted") ?? System.Windows.Media.Brushes.Gray,
                TextDecorations = null, Cursor = Cursors.Hand, ToolTip = url,
            };
            h.Click += (_, e) =>
            {
                // ShellExecute может заметно задумываться (браузер запускается) — не держим на нём UI
                _ = Task.Run(() => { try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(url) { UseShellExecute = true }); } catch { } });
            };
            return h;
        }

        private void TickPosition()
        {
            var m = AppHost.Media.Current;
            if (!m.HasSession) return;
            var pos = m.LivePosition;
            if (!Progress.IsMouseCaptureWithin)
            {
                Progress.Maximum = Math.Max(1, m.Duration.TotalSeconds);
                Progress.Value = Math.Min(Progress.Maximum, pos.TotalSeconds);
            }
            PosText.Text = Fmt(pos);
        }

        /// <summary>Текст песни — каждый кадр (общий FrameClock), только пока «Главная» и колонка видны.</summary>
        private void LyricsFrame(double dt)
        {
            if (_lyrics == null || !LyricsList.HasLines || LyricsBorder.Visibility != Visibility.Visible || PlayerPanel.Visibility != Visibility.Visible) return;
            var m = AppHost.Media.Current;
            if (!m.HasSession) return;
            var pos = m.LivePosition;
            // Пауза и позиция не меняется: строки уже осели, рисовать то же самое каждый кадр незачем.
            // Через 1,5 с тишины пропускаем кадры; будим при смене позиции, текста, размера или когда курсор над текстом (листание колесом).
            double lw = LyricsList.ActualWidth, lh = LyricsList.ActualHeight;
            if (pos != _lyrPos || m.IsPlaying || !ReferenceEquals(_lyrKeyLines, _lyrics) || lw != _lyrW || lh != _lyrH || LyricsList.IsMouseOver)
            {
                _lyrPos = pos; _lyrKeyLines = _lyrics; _lyrW = lw; _lyrH = lh; _lyrQuiet = 0;
            }
            else if ((_lyrQuiet += dt) > 1.5) return;
            LyricsList.Render(pos, dt);
        }

        private TimeSpan _lyrPos = TimeSpan.MinValue; private List<LyricLine> _lyrKeyLines; private double _lyrW, _lyrH, _lyrQuiet;

        // Не запускаем WASAPI спектр ради оформления: 3 мягких градиента обновляются максимум 24 раза/с.
        private void PlayerFrame(double dt)
        {
            if (PlayerPanel.Visibility != Visibility.Visible || GlowField.Visibility != Visibility.Visible || !AppHost.Media.Current.IsPlaying) return;
            _glowFrame += dt;
            if (_glowFrame < 1.0 / 24) return;
            _glowPhase += _glowFrame;
            _glowFrame = 0;
            for (int i = 0; i < _glowBlobs.Length; i++)
            {
                double phase = _glowPhase * (0.32 + i * 0.045) + i * 2.094;
                _glowDrift[i].X = Math.Sin(phase) * 46;
                _glowDrift[i].Y = Math.Cos(phase * 0.82) * 28;
                double wave = 0.5 + 0.5 * Math.Sin(phase + 0.8);
                _glowScale[i].ScaleX = 0.94 + wave * 0.30;
                _glowScale[i].ScaleY = 1.02 - wave * 0.16;
                _glowBlobs[i].Opacity = 0.48 + wave * 0.26;
            }
        }

        private void InitializeGlow()
        {
            for (int i = 0; i < _glowBlobs.Length; i++)
            {
                var transforms = new TransformGroup();
                transforms.Children.Add(_glowScale[i] = new ScaleTransform(1, 1));
                transforms.Children.Add(_glowDrift[i] = new TranslateTransform());
                var blob = _glowBlobs[i] = new Ellipse { RenderTransform = transforms, RenderTransformOrigin = new Point(0.5, 0.5), Opacity = 0.7, IsHitTestVisible = false };
                GlowField.Children.Add(blob);
            }
            GlowField.SizeChanged += (_, __) => PositionGlow();
            SetGlowPalette(_glowColors);
        }

        private void PositionGlow()
        {
            double width = GlowField.ActualWidth, height = GlowField.ActualHeight;
            if (width < 10 || height < 10) return;
            double blobWidth = Math.Max(380, width * 1.18), blobHeight = Math.Max(290, height * 1.65);
            double[] x = { 0.14, 0.48, 0.82 }, y = { 0.62, 0.38, 0.60 };
            for (int i = 0; i < _glowBlobs.Length; i++)
            {
                _glowBlobs[i].Width = blobWidth; _glowBlobs[i].Height = blobHeight;
                Canvas.SetLeft(_glowBlobs[i], width * x[i] - blobWidth / 2);
                Canvas.SetTop(_glowBlobs[i], height * y[i] - blobHeight / 2);
            }
        }

        private void UpdateGlowPalette(MediaInfo media)
        {
            string key = media.SourceAppId + "|" + media.Title + "|" + media.Artist;
            // обложка приходит позже названия (MediaService грузит её отдельно) — сравниваем и сам объект обложки
            if (key == _glowKey && ReferenceEquals(media.Cover, _glowCover)) return;
            _glowKey = key;
            _glowCover = media.Cover;
            Aurora.SetCover(media.Cover);
            // пятна сейчас спрятаны во всех видах плеера (вместо них Aurora) — не разбираем обложку на цвета зря
            if (GlowField.Visibility == Visibility.Visible) SetGlowPalette(ExtractGlowPalette(media.Cover));
        }

        private void SetGlowPalette(Color[] colors)
        {
            _glowColors = colors;
            for (int i = 0; i < _glowBlobs.Length; i++)
            {
                Color c = colors[i];
                Color[] target = { Color.FromArgb(220, c.R, c.G, c.B), Color.FromArgb(95, c.R, c.G, c.B), Color.FromArgb(0, c.R, c.G, c.B) };
                if (_glowBrushes[i] == null)
                {
                    var brush = _glowBrushes[i] = new RadialGradientBrush { Center = new Point(0.5, 0.5), GradientOrigin = new Point(0.38, 0.36), RadiusX = 0.5, RadiusY = 0.5 };
                    _glowStops[i] = new[] { new GradientStop(target[0], 0), new GradientStop(target[1], 0.48), new GradientStop(target[2], 1) };
                    foreach (var stop in _glowStops[i]) brush.GradientStops.Add(stop);
                    _glowBlobs[i].Fill = brush;
                }
                else
                {
                    var transition = new Duration(TimeSpan.FromMilliseconds(850));
                    for (int stop = 0; stop < target.Length; stop++)
                        _glowStops[i][stop].BeginAnimation(GradientStop.ColorProperty,
                            new System.Windows.Media.Animation.ColorAnimation(target[stop], transition)
                            { EasingFunction = new System.Windows.Media.Animation.QuadraticEase { EasingMode = System.Windows.Media.Animation.EasingMode.EaseInOut } });
                }
            }
        }

        private static Color[] ExtractGlowPalette(BitmapSource cover)
        {
            var fallback = new[] { Color.FromRgb(0xE8, 0x54, 0xBC), Color.FromRgb(0x5D, 0x7B, 0xFF), Color.FromRgb(0xFF, 0x9B, 0x5E) };
            try
            {
                if (cover == null || cover.PixelWidth < 1 || cover.PixelHeight < 1) return fallback;
                var small = new TransformedBitmap(cover, new ScaleTransform(8.0 / cover.PixelWidth, 8.0 / cover.PixelHeight));
                var px = ScreenTools.Bgra(small, out _, out _);
                var samples = new List<(double R, double G, double B, double Weight)>(64);
                for (int i = 0; i < px.Length; i += 4)
                {
                    double blue = px[i], green = px[i + 1], red = px[i + 2];
                    double chroma = Math.Max(red, Math.Max(green, blue)) - Math.Min(red, Math.Min(green, blue));
                    samples.Add((red, green, blue, 0.35 + chroma / 255.0));
                }
                if (samples.Count == 0) return fallback;

                // Три кластера из пикселей обложки сохраняют её реальные оттенки; не вращаем средний тон в искусственные цвета.
                static double Distance((double R, double G, double B, double Weight) a, (double R, double G, double B, double Weight) b)
                {
                    double dr = a.R - b.R, dg = a.G - b.G, db = a.B - b.B;
                    return dr * dr + dg * dg + db * db;
                }

                var centers = new (double R, double G, double B, double Weight)[3];
                centers[0] = samples.OrderByDescending(p => p.Weight).First();
                centers[1] = samples.OrderByDescending(p => Distance(p, centers[0])).First();
                centers[2] = samples.OrderByDescending(p => Math.Min(Distance(p, centers[0]), Distance(p, centers[1]))).First();
                for (int pass = 0; pass < 5; pass++)
                {
                    var sums = new double[3, 4];
                    foreach (var sample in samples)
                    {
                        int best = 0;
                        for (int c = 1; c < 3; c++) if (Distance(sample, centers[c]) < Distance(sample, centers[best])) best = c;
                        double weight = sample.Weight;
                        sums[best, 0] += sample.R * weight; sums[best, 1] += sample.G * weight;
                        sums[best, 2] += sample.B * weight; sums[best, 3] += weight;
                    }
                    for (int c = 0; c < 3; c++)
                        if (sums[c, 3] > 0) centers[c] = (sums[c, 0] / sums[c, 3], sums[c, 1] / sums[c, 3], sums[c, 2] / sums[c, 3], centers[c].Weight);
                }

                var palette = new Color[3];
                for (int i = 0; i < palette.Length; i++)
                {
                    // Приглушаем только яркость, чтобы получились фоновые тона, сохраняя исходные цвета обложки.
                    const double shade = 0.78;
                    palette[i] = Color.FromRgb((byte)Math.Clamp(centers[i].R * shade, 0, 255),
                        (byte)Math.Clamp(centers[i].G * shade, 0, 255), (byte)Math.Clamp(centers[i].B * shade, 0, 255));
                }
                return palette;
            }
            catch { return fallback; }
        }

        private static string Fmt(TimeSpan t) => t.TotalHours >= 1 ? t.ToString(@"h\:mm\:ss") : ((int)t.TotalMinutes) + ":" + t.Seconds.ToString("00");

        private int _appVolTicks;
        private DateTime _appVolSetAt;
        private string _spotifyStateKey = "";
        /// <summary>Последняя известная громкость каждого плеера (по AUMID) — показываем её, пока звуковой сессии ещё нет.</summary>
        private readonly Dictionary<string, double> _appVolKnown = new();
        /// <summary>Громкость, которую выставили крутилкой, когда звуковой сессии плеера ещё не было, — применим, как появится.</summary>
        private readonly Dictionary<string, double> _appVolPending = new();

        /// <summary>
        /// Громкость плеера — та же, что в самом приложении и в «Микшере громкости» Windows:
        /// в Spotify стоит 30 % — крутилка показывает 30 %, переключился на браузер со 100 % — покажет 100 %.
        /// Spotify привязан с правом управления — крутилка управляет громкостью самого Spotify (Web API).
        /// Крутилка видна сразу, как есть плеер: звуковая сессия у плеера появляется только когда он начал
        /// выводить звук (через секунду-другую после смены трека), до этого — последнее известное значение.
        /// </summary>
        private bool _appVolBusy;
        /// <summary>Чья громкость сейчас на крутилке (AUMID): у другого плеера своя, чужое число не показываем.</summary>
        private string _appVolShown;
        /// <summary>Плеер, который не дал менять громкость извне, — об этом говорит подсказка, пока крутилку не тронут снова.</summary>
        private string _appVolRefused;
        private int _appVolTurn; // номер поворота крутилки: проверяем только последний

        private async void SyncAppVolume()
        {
            if (!IsVisible) return; // вкладка скрыта — не опрашиваем звуковые сессии зря (обновится при показе)
            var m = AppHost.Media.Current;
            if (!m.HasSession || string.IsNullOrEmpty(m.SourceAppId)) { AppVol.Visibility = Visibility.Collapsed; return; }
            var id = m.SourceAppId;
            // первый показ или другой плеер: ставим его последнюю известную громкость, а не знаем её — крутилки не видно,
            // пока не ответит опрос (раньше мелькал 0 или громкость прошлого плеера)
            if (id != _appVolShown && (_appVolPending.TryGetValue(id, out var last) || _appVolKnown.TryGetValue(id, out last)))
            {
                AppVol.Value = last;
                _appVolShown = id;
            }
            AppVol.Visibility = id == _appVolShown ? Visibility.Visible : Visibility.Hidden;
            if (AppVolTouched(id)) return; // крутят сейчас — не перебиваем
            if (SpotifyControl.Handles(m) && SpotifyControl.VolumePercent is int sp)
            {
                AppVol.Value = sp / 100.0;
                _appVolShown = id;
                AppVol.Visibility = Visibility.Visible;
                AppVol.ToolTip = "Громкость Spotify · крути колесиком";
                return;
            }
            if (_appVolBusy) return; // прошлый опрос ещё идёт
            _appVolBusy = true;
            float? v;
            try { v = await AudioService.AppVolumeAsync(id); }
            finally { _appVolBusy = false; }
            // пока опрашивали, крутилку могли взять, вкладку — закрыть, плеер — сменить
            if (!IsVisible || AppVolTouched(id)) return;
            if (AppHost.Media.Current.SourceAppId != id) { SyncAppVolume(); return; } // сразу спрашиваем новый плеер, не ждём секундного тика
            if (v.HasValue)
            {
                if (_appVolPending.Remove(id, out var want) && Math.Abs(want - v.Value) > 0.005)
                {
                    AppHost.Audio.SetAppVolume(id, (float)want); // крутили, пока сессии не было
                    v = (float)want;
                }
                _appVolKnown[id] = v.Value;
                AppVol.Value = v.Value;
            }
            else AppVol.Value = _appVolPending.TryGetValue(id, out var p) ? p : _appVolKnown.TryGetValue(id, out var k) ? k : 1.0;
            _appVolShown = id;
            AppVol.Visibility = Visibility.Visible;
            AppVol.ToolTip = id == _appVolRefused ? "Плеер не дал изменить громкость извне — поменяй её в самом приложении"
                : "Громкость " + (string.IsNullOrEmpty(m.SourceApp) ? "плеера" : m.SourceApp) + " · крути колесиком";
        }

        /// <summary>Крутилку этого плеера держат или только что повернули.</summary>
        private bool AppVolTouched(string id) => id == _appVolShown && (AppVol.IsMouseCaptured || DateTime.Now - _appVolSetAt < TimeSpan.FromSeconds(1));

        private async void OnAppVolume(double v)
        {
            _appVolSetAt = DateTime.Now;
            _appVolRefused = null;
            int turn = ++_appVolTurn;
            var m = AppHost.Media.Current;
            var id = m.SourceAppId;
            if (string.IsNullOrEmpty(id)) return;
            if (SpotifyControl.Handles(m))
            {
                // громкость самого Spotify; запросы прореживаются, отказ — громкость в микшере Windows
                SpotifyControl.SetVolume(v, x => SetWindowsAppVolume(id, x));
                return;
            }
            if (!SetWindowsAppVolume(id, v)) return;
            // некоторые плееры сразу возвращают свою громкость обратно — проверим и скажем честно
            await System.Threading.Tasks.Task.Delay(600);
            if (turn != _appVolTurn) return; // крутят дальше — громкость уже законно другая, проверит последний поворот
            var now = await AudioService.AppVolumeAsync(id);
            if (turn != _appVolTurn || AppHost.Media.Current.SourceAppId != id) return;
            if (now.HasValue && Math.Abs(now.Value - v) > 0.04)
            {
                AppVol.ToolTip = "Плеер не дал изменить громкость извне — поменяй её в самом приложении";
                _appVolRefused = id; // секундный опрос не должен тут же вернуть обычную подсказку
            }
        }

        /// <summary>Громкость плеера в микшере Windows. false — звуковой сессии пока нет (применим, когда появится).</summary>
        private bool SetWindowsAppVolume(string id, double v)
        {
            if (!AppHost.Audio.SetAppVolume(id, (float)v)) { _appVolPending[id] = v; return false; }
            _appVolPending.Remove(id);
            _appVolKnown[id] = v;
            return true;
        }

        /// <summary>Клик по обложке/названию — открыть приложение-источник музыки (окно плеера на передний план).</summary>
        private void OnOpenPlayerApp(object s, MouseButtonEventArgs e)
        {
            var id = AppHost.Media.Current.SourceAppId;
            if (string.IsNullOrEmpty(id)) return;
            e.Handled = true;
            if (NotificationApps.Activate(id)) AppHost.Window.Collapse();
        }

        /// <summary>Быстрые действия плеера: правый клик по обложке — скопировать «исполнитель — трек», средний — пауза/играть, пробел и стрелки — управление, когда не печатаем.</summary>
        private void InitQuickActions()
        {
            CoverHeader.MouseRightButtonUp += (_, e) =>
            {
                var t = Title.Text; var a = Artist.Text;
                if (string.IsNullOrWhiteSpace(t) || t.StartsWith("Включи музыку", StringComparison.Ordinal)) return;
                ClipboardService.SetText(string.IsNullOrWhiteSpace(a) ? t : a + " — " + t);
                ToastBus.Show(new Toast { Kind = ToastKind.Success, Title = "Название трека скопировано", Icon = Icons.Copy, Important = true, Duration = TimeSpan.FromSeconds(1.2) });
                e.Handled = true;
            };
            CoverHeader.MouseDown += (_, e) => { if (e.ChangedButton == MouseButton.Middle) { AppHost.Media.PlayPause(); e.Handled = true; } };
            PreviewKeyDown += (_, e) =>
            {
                if (Keyboard.Modifiers != ModifierKeys.None || Keyboard.FocusedElement is System.Windows.Controls.Primitives.TextBoxBase or TextBox or Button or Slider) return;
                if (e.Key == Key.Space) { AppHost.Media.PlayPause(); e.Handled = true; }
            };
        }

        private void OnPrev(object s, RoutedEventArgs e) => AppHost.Media.Previous();

        private async void OnRepeat(object s, RoutedEventArgs e)
        {
            if (!await AppHost.Media.ToggleRepeatAsync())
            {
                var app = AppHost.Media.Current?.SourceApp ?? "";
                ToastBus.Show(new Toast
                {
                    Kind = ToastKind.Info, Title = "Повтор переключается только в самом плеере", Icon = Icons.Repeat, Important = true, Duration = TimeSpan.FromSeconds(3.5),
                    Subtitle = app.Contains("spotify", StringComparison.OrdinalIgnoreCase) ? "Spotify не даёт включать его снаружи — в Spotify: Ctrl+R" : "Этот плеер не даёт включать повтор снаружи",
                });
            }
            await System.Threading.Tasks.Task.Delay(300);
            UpdateRepeat();
        }

        /// <summary>Вид кнопки-переключателя: включено — подложка, яркая иконка и точка; выключено — приглушено.</summary>
        private static void PaintToggle(Helpers.Icon icon, FrameworkElement bg, FrameworkElement dot, bool on, bool supported)
        {
            icon.SetResourceReference(Helpers.Icon.ForegroundProperty, on ? "Accent" : "Muted");
            icon.Opacity = on ? 1 : supported ? 0.6 : 0.35;
            bg.Visibility = on ? Visibility.Visible : Visibility.Collapsed;
            dot.Visibility = on ? Visibility.Visible : Visibility.Collapsed;
        }

        private void UpdateRepeat()
        {
            var (supported, mode) = AppHost.Media.RepeatInfo;
            bool on = mode != MediaService.RepeatMode.Off, one = mode == MediaService.RepeatMode.One;
            PaintToggle(RepeatIcon, RepeatBg, RepeatDot, on, supported);
            RepeatOne.Visibility = one ? Visibility.Visible : Visibility.Collapsed;
            bool spotify = SpotifyControl.Handles(AppHost.Media.Current);
            RepeatBtn.ToolTip = !supported ? "Повтор — этот плеер не даёт включать его снаружи"
                : one ? "Повтор трека включён — нажми, чтобы выключить"
                : on ? (spotify ? "Повтор плейлиста включён — нажми: повтор трека" : "Повтор включён — нажми, чтобы выключить")
                : spotify ? "Повтор выключен — нажми: повтор плейлиста" : "Повторять трек";
        }

        private void UpdateShuffle()
        {
            var (supported, on) = AppHost.Media.ShuffleInfo;
            PaintToggle(ShuffleIcon, ShuffleBg, ShuffleDot, on, supported);
            ShuffleBtn.ToolTip = !supported ? "Перемешивание — этот плеер не даёт включать его снаружи"
                : on ? "Перемешивание включено — нажми, чтобы выключить" : "Перемешивать";
        }

        private async void OnShuffle(object s, RoutedEventArgs e)
        {
            if (!await AppHost.Media.ToggleShuffleAsync())
            {
                var app = AppHost.Media.Current?.SourceApp ?? "";
                ToastBus.Show(new Toast
                {
                    Kind = ToastKind.Info, Title = "Перемешивание переключается только в самом плеере", Icon = Icons.Shuffle, Important = true, Duration = TimeSpan.FromSeconds(3.5),
                    Subtitle = app.Contains("spotify", StringComparison.OrdinalIgnoreCase) ? "Spotify не даёт включать его снаружи — в Spotify: Ctrl+S" : "Этот плеер не даёт включать перемешивание снаружи",
                });
            }
            await System.Threading.Tasks.Task.Delay(300);
            UpdateShuffle();
        }
        private void OnNext(object s, RoutedEventArgs e) => AppHost.Media.Next();
        private void OnPlay(object s, RoutedEventArgs e) => AppHost.Media.PlayPause();
        private void OnSeek(object s, MouseButtonEventArgs e) => AppHost.Media.Seek(TimeSpan.FromSeconds(Progress.Value));

        // ---------- Звук ----------

        private void SyncVolume()
        {
            _settingVolume = true;
            // ползунок тянут — не двигаем его под рукой: устройства с грубым шагом громкости возвращают округлённое значение
            var v = Volume.IsMouseCaptureWithin ? Volume.Value : AppHost.Audio.Volume * 100;
            Volume.Value = v;
            VolText.Text = ((int)Math.Round(v)).ToString() + "\u00A0%";
            bool muted = AppHost.Audio.Muted;
            VolIcon.Kind = muted || v < 0.5 ? "Mute" : "Volume"; // как на «Управлении»: на нуле — перечёркнутый
            MuteBtn.ToolTip = muted ? "Включить звук" : "Выключить звук";
            _settingVolume = false;
        }

        private void OnVolume(object s, RoutedPropertyChangedEventArgs<double> e)
        {
            if (VolText == null) return;
            VolText.Text = ((int)Math.Round(e.NewValue)).ToString() + "\u00A0%";
            if (_settingVolume) return;
            AppHost.Audio.Volume = (float)(e.NewValue / 100.0);
            if (AppHost.Audio.Muted && e.NewValue > 0) { AppHost.Audio.Muted = false; VolIcon.Kind = "Volume"; }
        }

        // ---------- Микшер громкости программ ----------

        private void OnOpenMixer(object s, RoutedEventArgs e) => ShowMixer(MixerCard.Visibility != Visibility.Visible);

        /// <summary>Плавно показать/спрятать микшер поверх карточки плеера. Опрос сессий идёт, только пока он на виду.</summary>
        public void ShowMixer(bool on, bool instant = false)
        {
            var fade = (double to, Action done) =>
            {
                if (instant) { MixerCard.BeginAnimation(OpacityProperty, null); MixerCard.Opacity = to; done?.Invoke(); return; }
                var a = new System.Windows.Media.Animation.DoubleAnimation(to, TimeSpan.FromMilliseconds(180))
                    { EasingFunction = new System.Windows.Media.Animation.QuadraticEase() };
                if (done != null) a.Completed += (_, __) => done();
                MixerCard.BeginAnimation(OpacityProperty, a);
            };
            if (on)
            {
                MixerCard.Visibility = Visibility.Visible;
                Mixer.Start();
                fade(1, null);
            }
            else
            {
                Mixer.Stop();
                fade(0, () => { if (MixerCard.Opacity < 0.01) MixerCard.Visibility = Visibility.Collapsed; });
            }
        }

        private void OnMute(object s, RoutedEventArgs e)
        {
            AppHost.Audio.Muted = !AppHost.Audio.Muted;
            // та же логика значка и подсказки, что и при обычной синхронизации (на нулевой громкости значок не «включён»)
            SyncVolume();
        }

        private void FillDevices()
        {
            _fillingDevices = true;
            var list = AppHost.Audio.OutputDevices();
            Devices.ItemsSource = list;
            var cur = AppHost.Audio.DeviceId;
            Devices.SelectedItem = list.FirstOrDefault(d => d.Id == cur);
            DevicesHint.Visibility = Devices.SelectedItem is AudioDevice { Name: { Length: > 0 } } ? Visibility.Collapsed : Visibility.Visible; // плейсхолдер вместо пустого поля
            _fillingDevices = false;
        }

        private void OnDevicesOpen(object s, EventArgs e) { AppHost.Window.SuppressAutoCollapse = true; FillDevices(); }
        // снимаем при закрытии списка, а не при выборе: закрыли без выбора — остров оставался раскрытым, а заполнение
        // списка само меняет выбор и снимало запрет, пока список ещё открыт
        private void OnDevicesClosed(object s, EventArgs e) => AppHost.Window.SuppressAutoCollapse = false;

        private void OnDevice(object s, SelectionChangedEventArgs e)
        {
            if (_fillingDevices || Devices.SelectedItem is not AudioDevice d) return;
            if (d.Id != AppHost.Audio.DeviceId) AppHost.Audio.SetDefault(d.Id);
        }

        // ---------- Инструменты ----------

        private void OnRegion(object s, RoutedEventArgs e) => _ = Tools.RegionShot();
        private void OnFull(object s, RoutedEventArgs e) => _ = Tools.FullShot();
        private void OnOcr(object s, RoutedEventArgs e) => _ = Tools.OcrShot();
        private void OnQr(object s, RoutedEventArgs e) => _ = Tools.QrShot();
        private void OnPipette(object s, RoutedEventArgs e) => _ = Tools.Pipette();
        private void OnClean(object s, RoutedEventArgs e) => Tools.CleanText();
        private void OnRecord(object s, RoutedEventArgs e) => Tools.Record();
        private void OnCommandBtn(object s, RoutedEventArgs e) { AppHost.Window.FocusIsland(); FocusCommand(); }

        // ---------- Командная строка ----------

        private void OnCommandKey(object s, KeyEventArgs e)
        {
            if (e.Key == Key.Escape) { HideCommand(); e.Handled = true; return; }
            if (e.Key != Key.Enter) return;
            e.Handled = true;
            var line = Command.Text.Trim();
            if (line.Length == 0) return;

            if (TryCalc(line, out var result))
            {
                ClipboardService.SetText(result);
                ToastBus.Show(new Toast { Kind = ToastKind.Success, Title = line + " = " + result, Subtitle = "Результат скопирован", Icon = Icons.Check, Important = true });
                HideCommand();
                AppHost.Window.Collapse();
                return;
            }

            var timer = Regex.Match(line, @"^(таймер|timer)\s+(?:на\s+)?(\d+(?:[.,]\d+)?)\s*(с|сек\w*|s|sec\w*|м|мин\w*|m|min\w*|ч|час\w*|h|hour\w*)?$", RegexOptions.IgnoreCase);
            if (timer.Success)
            {
                double n = double.Parse(timer.Groups[2].Value.Replace(',', '.'), CultureInfo.InvariantCulture);
                var u = timer.Groups[3].Value.ToLowerInvariant();
                double sec = n * (u.StartsWith("с") || u.StartsWith("s") ? 1 : u.StartsWith("ч") || u.StartsWith("h") ? 3600 : 60);
                if (!(sec >= 1 && sec <= 100 * 3600)) { ToastBus.Show(new Toast { Kind = ToastKind.Info, Title = "Таймер", Subtitle = "Можно от 1 секунды до 100 часов", Icon = Icons.Timer }); return; } // огромное число роняло TimeSpan
                var span = TimeSpan.FromSeconds(sec);
                AppHost.Timer.StartNew(span);
                HideCommand();
                AppHost.Window.Collapse();
                return;
            }

            var rem = Regex.Match(line, @"^(напомни(?:ть)?|remind)\s+(.+)$", RegexOptions.IgnoreCase);
            if (rem.Success)
            {
                var r = AppHost.Reminders.Add(rem.Groups[2].Value);
                ToastBus.Show(r == null
                    ? new Toast { Title = "Не понял, когда напомнить", Subtitle = "Например: «напомни позвонить маме завтра в 9»", Icon = Icons.Bell, Important = true, Duration = TimeSpan.FromSeconds(4) }
                    : new Toast { Kind = ToastKind.Success, Title = "Напомню " + r.WhenText, Subtitle = r.Text, Icon = Icons.Bell, Accent = System.Windows.Media.Color.FromRgb(0xFF, 0xB5, 0x47), Important = true });
                HideCommand();
                AppHost.Window.Collapse();
                return;
            }

            if (SystemControls.RunCommand(line))
            {
                HideCommand();
                AppHost.Window.Collapse();
            }
        }

        public static bool TryCalc(string expr, out string result)
        {
            result = null;
            expr = expr.Trim();
            if (expr.Length < 3 || !MathRx.IsMatch(expr) || !expr.Any(c => "+-*/%".Contains(c)) || !expr.Any(char.IsDigit)) return false;
            try
            {
                var prepared = Regex.Replace(expr.Replace(',', '.'), @"(\d+(?:\.\d+)?)\s*%", "($1/100)");
                // целые числа → дробные, иначе 7/2 посчиталось бы как целочисленное деление
                prepared = Regex.Replace(prepared, @"(?<![\d.])(\d+)(?![\d.])", "$1.0");
                var val = new DataTable().Compute(prepared, null);
                double d = Convert.ToDouble(val, CultureInfo.InvariantCulture);
                if (double.IsNaN(d) || double.IsInfinity(d)) return false;
                result = Math.Round(d, 10).ToString("0.##########", CultureInfo.CurrentCulture);
                return true;
            }
            catch { return false; }
        }
    }
}
