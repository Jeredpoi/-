using System;
using System.Globalization;
using System.Windows;
using System.Linq;
using System.Threading.Tasks;
using System.Collections.Generic;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Shapes;
using Isle.Services;

namespace Isle.Views
{
    public partial class WeatherView : UserControl, IIslandView
    {
        private readonly Random _weatherRandom = new();
        // Пока панель раскрывается, размер меняется каждый кадр — раньше фон (облака, дождь) пересоздавался
        // на каждом шаге, и анимации дёргались. Теперь перерисовываем, когда размер устоялся, и только если что-то изменилось.
        private readonly System.Windows.Threading.DispatcherTimer _fxRedraw = new() { Interval = TimeSpan.FromMilliseconds(180) };
        private string _fxKey;

        public WeatherView()
        {
            InitializeComponent();
            // клавиши: ←/→ — соседний город, F5 или R — обновить; колесо над чипами городов листает города
            Focusable = true; FocusVisualStyle = null;
            MouseLeftButtonDown += (_, __) => { if (!IsKeyboardFocusWithin) Focus(); };
            PreviewKeyDown += (_, e) =>
            {
                if (_adding || Keyboard.Modifiers != ModifierKeys.None || Keyboard.FocusedElement is TextBox) return;
                int n = Saved().Count;
                if (e.Key == Key.Left && n > 1) { SelectCity((_sel - 1 + n) % n); e.Handled = true; }
                else if (e.Key == Key.Right && n > 1) { SelectCity((_sel + 1) % n); e.Handled = true; }
                else if (e.Key == Key.F5 || e.Key == Key.R) { OnRefresh(null, null); e.Handled = true; }
            };
            Chips.PreviewMouseWheel += (_, e) =>
            {
                int n = Saved().Count;
                if (_adding || n < 2) return;
                SelectCity((_sel + (e.Delta < 0 ? 1 : n - 1)) % n);
                e.Handled = true;
            };
            _fxRedraw.Tick += (_, __) =>
            {
                _fxRedraw.Stop();
                var w = Shown();
                if (IsVisible && w != null) DrawWeatherBackdrop(w);
            };
            _countTimer.Tick += (_, __) => StepNumbers();
            AppHost.WeatherChanged += Render;
            // бесконечные анимации снега/дождя крутятся, даже когда вкладка закрыта, и держат отрисовку окна —
            // убираем их, пока погоду не видно, и рисуем заново при показе
            IsVisibleChanged += (_, __) =>
            {
                if (!IsVisible)
                {
                    WeatherFx.Children.Clear(); _fxKey = null; _fxRedraw.Stop();
                    FinishNumbers(); // закрыли посреди перехода — сразу итог, таймер не тикает вхолостую
                }
                else
                {
                    _fxRedraw.Stop(); _fxRedraw.Start();
                    // появление — только отсюда, до первого кадра: OnShown бывает и раньше показа, и позже
                    if (_shownCity != null) { PopGlyph(); RiseBeforeFrame(); }
                }
            };
            Render();
        }

        public void OnShown()
        {
            Render();
            // вернулись к другому городу через час-другой — его погода в кэше уже старая, обновляем (основной обновляет MainWindow)
            if (_sel > 0 && !HasFresh(SelectedCity())) _ = LoadSelectedAsync();
        }

        private void OnPickCity(object s, RoutedEventArgs e) => AppHost.Window?.OpenSettings("general");

        private void Render()
        {
            if (!_adding) BuildChips();
            var w = Shown();
            if (w == null)
            {
                City.Text = SelectedCity().Name;
                string err = _sel > 0 ? _loadError : AppHost.Window?.WeatherError;
                Desc.Text = err == null ? "Загружаю погоду…"
                    : "Не удалось загрузить погоду. Проверь интернет";
                Desc.ToolTip = err;
                ErrActions.Visibility = err == null ? Visibility.Collapsed : Visibility.Visible;
                // пока грузится другой город, прежние числа остаются приглушёнными — от них и пойдёт переход; не загрузился — чужие числа убираем
                bool foreign = _shownCity != null && _shownCity != CityKey(SelectedCity());
                if (_shownCity == null || (foreign && err != null)) ClearValues();
                SetStale(_shownCity != null && foreign);
                FitSunRow();
                return;
            }
            ErrActions.Visibility = Visibility.Collapsed;
            Desc.ToolTip = null;
            bool first = _shownCity == null; // до этого были прочерки
            _shownCity = CityKey(SelectedCity());
            SetStale(false);
            var c = CultureInfo.CurrentCulture;
            City.Text = w.City;
            GlyphAnim.Kind = Helpers.WeatherGlyph.KindFor(w.Code, w.IsDay, w.Temp, w.Wind); // живой значок: солнце, облака, дождь, гроза…
            SetNumber(Temp, w.Temp, v => WeatherService.Deg(v) + "°");
            Desc.Text = w.Description;
            Snow.Text = w.NextAlert == null && !string.IsNullOrEmpty(w.RainSummary) ? w.RainSummary : w.AlertForecast; // ближайшее явление: гроза, дождь, снег, туман, ветер, мороз, жара
            SetNumber(Feels, w.Feels, v => "По ощущениям ≈ " + WeatherService.Deg(v) + "°");
            Feels.ToolTip = "Примерная температура с учётом ветра и влажности";
            PressureText.Text = w.Pressure > 0 ? Math.Round(w.Pressure).ToString("0", CultureInfo.CurrentCulture) + " гПа" : "—";
            CloudText.Text = w.CloudCover < 0 ? "—" : Math.Clamp((int)Math.Round(w.CloudCover), 0, 100) + "\u00A0%";
            GustText.Text = w.WindGust < 0 ? "—" : w.WindGust.ToString("0.#", CultureInfo.CurrentCulture) + " м/с";
            TodayRange.Text = "Сегодня: " + WeatherService.Deg(w.TodayMin) + "° … " + WeatherService.Deg(w.TodayMax) + "°";
            SetNumber(Wind, w.Wind, v => v.ToString("0.#", c) + " м/с");
            WindLabel.Text = "Ветер " + w.WindFrom; // направление — в подписи: рядом с числом не помещалось и обрезалось
            SetNumber(Hum, w.Humidity, v => Math.Round(v) + "\u00A0%");
            SetNumber(Prec, w.Precip, v => v.ToString("0.#", c) + " мм");
            _hasSun = w.Sunrise != default || w.Sunset != default;
            SunriseText.Text = w.Sunrise == default ? "—" : Isle.Helpers.TextTools.Time(w.Sunrise);
            SunsetText.Text = w.Sunset == default ? "—" : Isle.Helpers.TextTools.Time(w.Sunset);
            FitSunRow();
            SunRow.ToolTip = w.UvIndex >= 0 ? "УФ-индекс: " + w.UvText : null;
            if (!ReferenceEquals(w, _listsFor)) // та же погода — строки уже стоят, заново их не создаём
            {
                _listsFor = w;
                Hours.ItemsSource = w.Hours;
                var days = new System.Collections.Generic.List<DayRow>();
                for (int i = 0; i < w.Days.Count; i++)
                {
                    var day = w.Days[i];
                    days.Add(new DayRow
                    {
                        Name = day.Name,
                        DateText = w.ForecastNow.Date.AddDays(i).ToString("dd.MM", CultureInfo.GetCultureInfo("ru-RU")),
                        Kind = day.Kind, MinText = day.MinText, MaxText = day.MaxText,
                        PrecipText = day.PrecipText, PrecipProbabilityText = day.PrecipProbability > 0 ? "· " + day.PrecipProbability + "\u00A0%" : "",
                        BarLeft = day.BarLeft, BarWidth = day.BarWidth
                    });
                }
                Days.ItemsSource = days;
            }
            PaintHero(w);
            if (!IsVisible) return;
            if (!_fxRedraw.IsEnabled) DrawWeatherBackdrop(w); // только что открыли или размер меняется — нарисует таймер, один раз
            if (first) RiseBeforeFrame();
        }

        /// <summary>Чей город сейчас в числах (null — прочерки). По нему видно, что на экране остались данные другого города.</summary>
        private string _shownCity;
        private WeatherNow _listsFor;
        private bool _hasSun, _stale;

        /// <summary>Погоды нет совсем: прочерки вместо пустых плашек и чужих чисел.</summary>
        private void ClearValues()
        {
            _numbers.Clear();
            _countTimer.Stop();
            foreach (var t in new[] { Temp, Wind, Hum, Prec, PressureText, CloudText, GustText }) t.Text = "—";
            Snow.Text = Feels.Text = TodayRange.Text = "";
            WindLabel.Text = "Ветер";
            GlyphAnim.Kind = "cloud";
            Hours.ItemsSource = null;
            Days.ItemsSource = null;
            _listsFor = null;
            _shownCity = null;
            _hasSun = false;
        }

        /// <summary>Приглушить числа прежнего города, пока грузится новый. С задержкой: при быстрой загрузке ничего не мигнёт.</summary>
        private void SetStale(bool stale)
        {
            if (_stale == stale) return;
            _stale = stale;
            foreach (var el in new UIElement[] { GlyphAnim, Temp, Snow, Feels, TodayRange, SunRow, NowTiles, WindTiles, Hours, Days })
                el.BeginAnimation(OpacityProperty, new DoubleAnimation(stale ? 0.35 : 1, TimeSpan.FromMilliseconds(220)) { BeginTime = TimeSpan.FromMilliseconds(stale ? 200 : 0) });
        }

        // ===================== плавная смена чисел =====================

        private const double CountMs = 450;

        private sealed class Number
        {
            public double From, To, Now;
            public bool Running;
            public long Began;
            public Func<double, string> Format;
        }

        private readonly Dictionary<TextBlock, Number> _numbers = new();
        private readonly System.Windows.Threading.DispatcherTimer _countTimer = new(System.Windows.Threading.DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(16) };

        /// <summary>
        /// С какого числа идти к target: с последнего показанного. Если показывать нечего (данных не было, вкладка скрыта,
        /// на экране то же самое) — возвращает target, и число просто стоит.
        /// </summary>
        internal static double CountFrom(double? shown, double target, bool visible, Func<double, string> format) =>
            visible && shown is double s && format(s) != format(target) ? s : target;

        /// <summary>Промежуточное число через ms миллисекунд после начала (замедляется к концу).</summary>
        internal static double CountAt(double from, double to, double ms)
        {
            double k = Math.Clamp(ms / CountMs, 0, 1);
            return k >= 1 ? to : from + (to - from) * (1 - Math.Pow(1 - k, 3));
        }

        /// <summary>Показать число: плавно от того, что сейчас на экране, или сразу, если идти неоткуда.</summary>
        private void SetNumber(TextBlock tb, double target, Func<double, string> format)
        {
            if (!_numbers.TryGetValue(tb, out var n)) n = null;
            if (n is { Running: true } && n.To == target && IsVisible) { n.Format = format; return; } // уже едет туда же
            double from = CountFrom(n?.Now, target, IsVisible, format);
            _numbers[tb] = n = new Number
            {
                From = from, To = target, Now = from, Running = from != target,
                Began = System.Diagnostics.Stopwatch.GetTimestamp(), Format = format
            };
            tb.Text = format(from);
            if (n.Running) _countTimer.Start();
        }

        private void StepNumbers()
        {
            bool any = false;
            foreach (var (tb, n) in _numbers)
            {
                if (!n.Running) continue;
                double ms = System.Diagnostics.Stopwatch.GetElapsedTime(n.Began).TotalMilliseconds;
                n.Now = CountAt(n.From, n.To, ms);
                n.Running = ms < CountMs;
                tb.Text = n.Format(n.Now);
                any |= n.Running;
            }
            if (!any) _countTimer.Stop();
        }

        private void FinishNumbers()
        {
            _countTimer.Stop();
            foreach (var (tb, n) in _numbers)
                if (n.Running) { n.Running = false; n.Now = n.To; tb.Text = n.Format(n.To); }
        }

        // ===================== оживление при открытии вкладки =====================

        /// <summary>Открыли «Погоду» — значок «выпрыгивает».</summary>
        private void PopGlyph()
        {
            if (GlyphAnim.RenderTransform is not ScaleTransform gs)
            {
                GlyphAnim.RenderTransform = gs = new ScaleTransform(1, 1);
                GlyphAnim.RenderTransformOrigin = new Point(0.5, 0.5);
            }
            var pop = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromMilliseconds(820) };
            pop.KeyFrames.Add(new EasingDoubleKeyFrame(0.55, KeyTime.FromTimeSpan(TimeSpan.Zero)));
            pop.KeyFrames.Add(new EasingDoubleKeyFrame(1.1, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(500)), new QuinticEase { EasingMode = EasingMode.EaseOut }));
            pop.KeyFrames.Add(new EasingDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(820)), new SineEase { EasingMode = EasingMode.EaseInOut }));
            // и основа — маленькая: иначе в самом первом кадре значок мелькнул бы в полный размер
            gs.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            gs.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            gs.ScaleX = gs.ScaleY = 0.55;
            gs.BeginAnimation(ScaleTransform.ScaleXProperty, pop);
            gs.BeginAnimation(ScaleTransform.ScaleYProperty, pop);
        }

        /// <summary>
        /// Часы и дни поднимаются по очереди. Запускаем сразу после раскладки: строки уже созданы, но кадр ещё не нарисован,
        /// поэтому они не успевают показаться, пропасть и появиться снова.
        /// </summary>
        private void RiseBeforeFrame()
        {
            LayoutUpdated -= OnLayoutForRise;
            LayoutUpdated += OnLayoutForRise;
            InvalidateArrange(); // раскладка нужна, даже если размеры не изменились
        }

        private void OnLayoutForRise(object sender, EventArgs e)
        {
            LayoutUpdated -= OnLayoutForRise;
            if (!IsVisible) return;
            var ease = new QuinticEase { EasingMode = EasingMode.EaseOut };
            Rise(Hours, 10, 60, ease); // медленнее — чтобы успеть заметить, как «встают» часы
            Rise(Days, 12, 90, ease);
            // полоски «от мин. до макс.» у дней вырастают слева направо
            for (int i = 0; i < Days.Items.Count; i++)
                if (Days.ItemContainerGenerator.ContainerFromIndex(i) is DependencyObject row && FindBar(row) is Border bar)
                {
                    if (bar.RenderTransform is not ScaleTransform bs) { bar.RenderTransform = bs = new ScaleTransform(1, 1); bar.RenderTransformOrigin = new Point(0, 0.5); }
                    bs.BeginAnimation(ScaleTransform.ScaleXProperty, null);
                    bs.ScaleX = 0; // до своей очереди полоски нет, иначе она мелькала целиком и вырастала заново
                    bs.BeginAnimation(ScaleTransform.ScaleXProperty,
                        new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(950)) { BeginTime = TimeSpan.FromMilliseconds(180 + i * 90), EasingFunction = ease });
                }
        }

        private sealed class DayRow
        {
            public string Name { get; set; }
            public string DateText { get; set; }
            public string Kind { get; set; }
            public string MinText { get; set; }
            public string MaxText { get; set; }
            public string PrecipText { get; set; }
            public string PrecipProbabilityText { get; set; }
            public double BarLeft { get; set; }
            public double BarWidth { get; set; }
        }

        /// <summary>Элементы списка поднимаются на offset пикселей и проявляются по очереди (шаг stepMs).</summary>
        private static void Rise(ItemsControl list, double offset, int stepMs, IEasingFunction ease)
        {
            for (int i = 0; i < list.Items.Count; i++)
            {
                if (list.ItemContainerGenerator.ContainerFromIndex(i) is not UIElement el) continue;
                var begin = TimeSpan.FromMilliseconds(60 + i * stepMs);
                if (el.RenderTransform is not TranslateTransform tt) el.RenderTransform = tt = new TranslateTransform();
                // прошлая анимация держит «видно» до начала новой — снимаем её, иначе строка мелькнёт и пропадёт
                tt.BeginAnimation(TranslateTransform.YProperty, null);
                el.BeginAnimation(OpacityProperty, null);
                tt.Y = offset; el.Opacity = 0; // до своей очереди — внизу и прозрачный
                tt.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(offset, 0, TimeSpan.FromMilliseconds(760)) { BeginTime = begin, EasingFunction = ease });
                el.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(560)) { BeginTime = begin });
            }
        }

        /// <summary>Полоска температур дня: Border внутри Canvas в шаблоне строки.</summary>
        private static Border FindBar(DependencyObject root)
        {
            int n = VisualTreeHelper.GetChildrenCount(root);
            for (int i = 0; i < n; i++)
            {
                var child = VisualTreeHelper.GetChild(root, i);
                if (child is Border b && VisualTreeHelper.GetParent(b) is Canvas) return b;
                if (FindBar(child) is Border found) return found;
            }
            return null;
        }

        private void OnWeatherFxSizeChanged(object sender, SizeChangedEventArgs e)
        {
            WeatherFx.Clip = new RectangleGeometry(new Rect(0, 0, WeatherFx.ActualWidth, WeatherFx.ActualHeight), 17, 17);
            _fxRedraw.Stop(); _fxRedraw.Start(); // дождёмся, пока размер устоится
        }

        private void DrawWeatherBackdrop(WeatherNow weather)
        {
            double width = WeatherFx.ActualWidth;
            double height = WeatherFx.ActualHeight;
            if (width < 30 || height < 60) return;
            // та же погода и почти тот же размер — анимации уже идут, не перезапускаем их (иначе рывок)
            string key = weather.Code + "|" + weather.IsDay + "|" + Isle.Helpers.SunsetTheme.On + "|" + (weather.Wind >= 8) + "|" + Math.Round(width / 12) + "|" + Math.Round(height / 12);
            if (key == _fxKey && WeatherFx.Children.Count > 0) return;
            _fxKey = key;

            bool empty = WeatherFx.Children.Count == 0;
            WeatherFx.Children.Clear();

            bool snow = IsSnow(weather.Code);
            bool rain = IsRain(weather.Code) || IsThunder(weather.Code);
            bool cloudy = IsCloudy(weather.Code) || snow || rain;

            // Open-Meteo uses the same cloud codes for day and night. Only draw
            // the sun when the forecast explicitly says this is daytime.
            if (weather.IsDay && (weather.Code == 0 || weather.Code is 1 or 2))
                AddSun(width, cloudy ? 0.72 : 1.0);
            if (!weather.IsDay && weather.Code is 0 or 1 or 2) AddStars(width, height);
            Rect cloudSource = default;
            if (cloudy) cloudSource = AddCloud(width, weather.Code);
            if (weather.Code == 3 || rain || snow || IsThunder(weather.Code)) AddCloud(width - 64, weather.Code, 0.55, 4, 0.72);
            if (snow) AddSnow(width, height, cloudSource);
            else if (rain) AddRain(width, height);
            else if (weather.Code is 45 or 48) AddMist(width, height);
            if (IsThunder(weather.Code)) AddLightning(width, height);
            if (weather.Wind >= 8) AddWind(width, height);
            // фон рисуется чуть позже открытия — проявляем мягко, а не рывком
            if (empty) WeatherFx.BeginAnimation(OpacityProperty, new DoubleAnimation(0, 0.6, TimeSpan.FromMilliseconds(300)));
        }

        /// <summary>Цвет карточки от размера не зависит — ставим сразу, не дожидаясь облаков и осадков.</summary>
        private void PaintHero(WeatherNow weather)
        {
            var (top, bottom) = Palette(weather.Code, weather.IsDay);
            // в «Закате» — сумеречный лилово-розовый, чтобы карточка не спорила с фиолетовым небом темы
            if (Isle.Helpers.SunsetTheme.On) { top = Color.FromRgb(0x24, 0x1C, 0x2C); bottom = Color.FromRgb(0x4A, 0x2A, 0x34); }
            HeroBackground.Background = Frozen(new LinearGradientBrush(top, bottom, 90));
        }

        // Кисти для фона погоды: создаём один раз и замораживаем — дождь/туман/порывы рисуют десятки элементов,
        // и раньше на каждый элемент создавалась новая незамороженная кисть.
        private static T Frozen<T>(T f) where T : System.Windows.Freezable { f.Freeze(); return f; }
        private static readonly Brush RainDropBrush = Frozen(new SolidColorBrush(Color.FromArgb(205, 0xC8, 0xE8, 0xFF)));
        private static readonly Brush HazeBrush = Frozen(new SolidColorBrush(Color.FromArgb(45, 0xE1, 0xE9, 0xF0)));
        private static readonly Brush GustBrush = Frozen(new SolidColorBrush(Color.FromArgb(90, 0xFF, 0xFF, 0xFF)));

        private void AddSun(double width, double opacity)
        {
            var sun = new Ellipse
            {
                Width = 84, Height = 84, Opacity = opacity,
                Fill = Frozen(new RadialGradientBrush(Color.FromArgb(230, 0xFF, 0xD8, 0x8A), Color.FromArgb(0, 0xFF, 0xD8, 0x8A)))
            };
            Canvas.SetLeft(sun, width - 115);
            Canvas.SetTop(sun, -30); // свечение из угла, над градусами, а не за ними
            WeatherFx.Children.Add(sun);
            var pulse = new DoubleAnimation(0.86, 1, TimeSpan.FromSeconds(3.2)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever };
            sun.BeginAnimation(OpacityProperty, pulse);
        }

        // Облака и солнце — только в верхней полосе карточки (над строкой «значок + градусы», она начинается ~с 48 px):
        // карточка всего 240 px, и «правая половина» (x ≥ 120) приходится прямо на цифры — «−3°» налезал на облако.
        private Rect AddCloud(double width, int code) => AddCloud(width, code, 0.82, -16, 0.96);

        /// <summary>Облако, которое медленно плывёт туда-сюда.</summary>
        private Rect AddCloud(double width, int code, double scale, double top, double opacity)
        {
            var color = code >= 95 ? Color.FromRgb(0xE2, 0xE2, 0xFF) : code is >= 51 and <= 67 or >= 80 and <= 82
                ? Color.FromRgb(0xD1, 0xED, 0xFF) : Color.FromRgb(0xF5, 0xFA, 0xFF);
            double left = Math.Max(WeatherFx.ActualWidth * 0.48, width - 142 * scale);
            double cloudWidth = 130 * scale, cloudHeight = 64 * scale;
            // мягкое облако без углов: скруглённое основание и несколько перекрывающихся кругов, края слегка размыты
            var shape = new GeometryGroup { FillRule = FillRule.Nonzero };
            shape.Children.Add(new RectangleGeometry(new Rect(8, 36, 114, 24), 12, 12));
            shape.Children.Add(new EllipseGeometry(new Point(36, 38), 19, 17));
            shape.Children.Add(new EllipseGeometry(new Point(60, 28), 24, 22));
            shape.Children.Add(new EllipseGeometry(new Point(88, 33), 21, 19));
            shape.Children.Add(new EllipseGeometry(new Point(106, 44), 15, 14));
            var cloud = new System.Windows.Shapes.Path
            {
                Width = cloudWidth, Height = cloudHeight, Opacity = opacity, RenderTransform = new TranslateTransform(),
                Stretch = Stretch.Fill,
                Fill = Frozen(new LinearGradientBrush(color, Color.FromArgb(235, (byte)(color.R * 0.86), (byte)(color.G * 0.88), (byte)(color.B * 0.95)), 90)),
                Data = shape,
                Effect = new System.Windows.Media.Effects.BlurEffect { Radius = 3.5 * Math.Max(scale, 0.7), KernelType = System.Windows.Media.Effects.KernelType.Gaussian }
            };
            Canvas.SetLeft(cloud, left); Canvas.SetTop(cloud, top);
            cloud.CacheMode = new BitmapCache(); // облако рисуется один раз, дальше только сдвигается — плавно и без нагрузки
            WeatherFx.Children.Add(cloud);
            var drift = new DoubleAnimation(-14, 10, TimeSpan.FromSeconds(7 + _weatherRandom.NextDouble() * 4))
            { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever, EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut } };
            ((TranslateTransform)cloud.RenderTransform).BeginAnimation(TranslateTransform.XProperty, drift);
            return new Rect(left, top, cloudWidth, cloudHeight);
        }

        private void AddSnow(double width, double height, Rect cloud)
        {
            int count = (int)Math.Clamp(width / 9, 14, 24);
            double left = cloud.IsEmpty ? width * 0.54 : cloud.Left + cloud.Width * 0.18;
            double span = cloud.IsEmpty ? width * 0.34 : cloud.Width * 0.64;
            double cloudBottom = cloud.IsEmpty ? 30 : cloud.Bottom - 3;
            for (int i = 0; i < count; i++)
            {
                double size = 2 + _weatherRandom.NextDouble() * 2.8;
                var flake = new Ellipse { Width = size, Height = size, Fill = Brushes.White, Opacity = 0.68 + _weatherRandom.NextDouble() * 0.30, RenderTransform = new TranslateTransform() };
                Canvas.SetLeft(flake, left + _weatherRandom.NextDouble() * span);
                Canvas.SetTop(flake, cloudBottom + _weatherRandom.NextDouble() * 22);
                WeatherFx.Children.Add(flake);
                var fall = new DoubleAnimation(-2, Math.Max(15, height - cloudBottom + 10), TimeSpan.FromSeconds(3.2 + _weatherRandom.NextDouble() * 3.5))
                {
                    BeginTime = TimeSpan.FromSeconds(_weatherRandom.NextDouble() * 2.5), RepeatBehavior = RepeatBehavior.Forever
                };
                var drift = new DoubleAnimation(-7, 7, TimeSpan.FromSeconds(2.4 + _weatherRandom.NextDouble() * 1.6)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever };
                ((TranslateTransform)flake.RenderTransform).BeginAnimation(TranslateTransform.YProperty, fall);
                ((TranslateTransform)flake.RenderTransform).BeginAnimation(TranslateTransform.XProperty, drift);
            }
        }

        private void AddRain(double width, double height)
        {
            int count = (int)Math.Clamp(width / 6, 20, 32);
            for (int i = 0; i < count; i++)
            {
                var drop = new Border { Width = 1.5, Height = 10 + _weatherRandom.NextDouble() * 7, CornerRadius = new CornerRadius(1), Background = RainDropBrush, Opacity = 0.35 + _weatherRandom.NextDouble() * 0.35, RenderTransform = new TranslateTransform() };
                Canvas.SetLeft(drop, _weatherRandom.NextDouble() * width);
                Canvas.SetTop(drop, -_weatherRandom.NextDouble() * height);
                WeatherFx.Children.Add(drop);
                var fall = new DoubleAnimation(-16, height + 16, TimeSpan.FromSeconds(0.72 + _weatherRandom.NextDouble() * 0.72))
                {
                    BeginTime = TimeSpan.FromSeconds(_weatherRandom.NextDouble() * 1.8), RepeatBehavior = RepeatBehavior.Forever
                };
                // туда-обратно: без AutoReverse капля каждый цикл резко «прыгала» назад на 12 px
                var drift = new DoubleAnimation(0, 12, TimeSpan.FromSeconds(0.72 + _weatherRandom.NextDouble() * 0.72)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever };
                ((TranslateTransform)drop.RenderTransform).BeginAnimation(TranslateTransform.YProperty, fall);
                ((TranslateTransform)drop.RenderTransform).BeginAnimation(TranslateTransform.XProperty, drift);
            }
        }

        private void AddMist(double width, double height)
        {
            for (int i = 0; i < 4; i++)
            {
                var haze = new Border { Width = width * 0.72, Height = 12, CornerRadius = new CornerRadius(8), Background = HazeBrush, RenderTransform = new TranslateTransform() };
                Canvas.SetLeft(haze, (i % 2 == 0) ? 8 : width * 0.24);
                Canvas.SetTop(haze, height * (0.35 + i * 0.11));
                WeatherFx.Children.Add(haze);
                var drift = new DoubleAnimation(-8, 10, TimeSpan.FromSeconds(5 + i)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever };
                ((TranslateTransform)haze.RenderTransform).BeginAnimation(TranslateTransform.XProperty, drift);
            }
        }

        /// <summary>Ночью в ясную погоду — мерцающие звёзды.</summary>
        private void AddStars(double width, double height)
        {
            for (int i = 0; i < 14; i++)
            {
                double size = 1.2 + _weatherRandom.NextDouble() * 1.6;
                var star = new Ellipse { Width = size, Height = size, Fill = Brushes.White, Opacity = 0.2 };
                Canvas.SetLeft(star, _weatherRandom.NextDouble() * width);
                Canvas.SetTop(star, _weatherRandom.NextDouble() * height * 0.55);
                WeatherFx.Children.Add(star);
                star.BeginAnimation(OpacityProperty, new DoubleAnimation(0.15, 0.85, TimeSpan.FromSeconds(1.2 + _weatherRandom.NextDouble() * 2))
                { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever, BeginTime = TimeSpan.FromSeconds(_weatherRandom.NextDouble() * 2) });
            }
        }

        /// <summary>Гроза: всё небо коротко вспыхивает, раз в несколько секунд двойной вспышкой.</summary>
        private void AddLightning(double width, double height)
        {
            var flash = new Rectangle { Width = width, Height = height, Fill = Brushes.White, Opacity = 0 };
            WeatherFx.Children.Add(flash);
            var keys = new DoubleAnimationUsingKeyFrames { Duration = TimeSpan.FromSeconds(5.5), RepeatBehavior = RepeatBehavior.Forever };
            keys.KeyFrames.Add(new DiscreteDoubleKeyFrame(0, KeyTime.FromTimeSpan(TimeSpan.Zero)));
            keys.KeyFrames.Add(new DiscreteDoubleKeyFrame(0.35, KeyTime.FromTimeSpan(TimeSpan.FromSeconds(3.0))));
            keys.KeyFrames.Add(new DiscreteDoubleKeyFrame(0.05, KeyTime.FromTimeSpan(TimeSpan.FromSeconds(3.08))));
            keys.KeyFrames.Add(new DiscreteDoubleKeyFrame(0.45, KeyTime.FromTimeSpan(TimeSpan.FromSeconds(3.16))));
            keys.KeyFrames.Add(new LinearDoubleKeyFrame(0, KeyTime.FromTimeSpan(TimeSpan.FromSeconds(3.6))));
            flash.BeginAnimation(OpacityProperty, keys);
        }

        /// <summary>Сильный ветер: по карточке проносятся светлые штрихи.</summary>
        private void AddWind(double width, double height)
        {
            for (int i = 0; i < 5; i++)
            {
                var gust = new Border { Width = 26 + _weatherRandom.NextDouble() * 30, Height = 1.6, CornerRadius = new CornerRadius(1), Background = GustBrush, RenderTransform = new TranslateTransform() };
                Canvas.SetLeft(gust, -60);
                Canvas.SetTop(gust, height * (0.2 + _weatherRandom.NextDouble() * 0.6));
                WeatherFx.Children.Add(gust);
                ((TranslateTransform)gust.RenderTransform).BeginAnimation(TranslateTransform.XProperty,
                    new DoubleAnimation(0, width + 120, TimeSpan.FromSeconds(1.1 + _weatherRandom.NextDouble() * 0.8))
                    { BeginTime = TimeSpan.FromSeconds(_weatherRandom.NextDouble() * 2.5), RepeatBehavior = RepeatBehavior.Forever });
            }
        }

        private static bool IsSnow(int c) => c is >= 71 and <= 77 or 85 or 86;
        private static bool IsRain(int c) => c is >= 51 and <= 67 or >= 80 and <= 82;
        private static bool IsThunder(int c) => c >= 95;
        private static bool IsCloudy(int c) => c is 1 or 2 or 3 or 45 or 48;

        private static (Color top, Color bottom) Palette(int code, bool day) => code switch
        {
            0 when day => (Color.FromRgb(0x16, 0x70, 0xB8), Color.FromRgb(0xF0, 0x8C, 0x5C)),
            0 => (Color.FromRgb(0x1C, 0x25, 0x5B), Color.FromRgb(0x68, 0x42, 0x88)),
            >= 71 and <= 77 or 85 or 86 => (Color.FromRgb(0x35, 0x76, 0xA8), Color.FromRgb(0x83, 0xBD, 0xCF)),
            >= 95 => (Color.FromRgb(0x3D, 0x38, 0x7D), Color.FromRgb(0xC2, 0x5C, 0x82)),
            >= 51 and <= 67 or >= 80 and <= 82 => (Color.FromRgb(0x16, 0x56, 0x80), Color.FromRgb(0x43, 0xA0, 0xAC)),
            45 or 48 => (Color.FromRgb(0x4A, 0x61, 0x75), Color.FromRgb(0x88, 0xA2, 0xA8)),
            1 or 2 or 3 => (Color.FromRgb(0x3B, 0x5A, 0x91), Color.FromRgb(0x80, 0x78, 0xA7)),
            _ => (Color.FromRgb(0x2D, 0x55, 0x7E), Color.FromRgb(0x62, 0x94, 0xA6))
        };

        /// <summary>Клик по температуре — подробный прогноз в системном приложении «Погода» (если оно есть).</summary>
        private void OnOpenWeatherApp(object s, MouseButtonEventArgs e)
        {
            e.Handled = true;
            try
            {
                using var p = System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo("bingweather:") { UseShellExecute = true });
                AppHost.Window.Collapse();
            }
            catch (Exception ex) { Journal.Debug("weather", "приложение «Погода» не открылось: " + ex.GetType().Name); }
        }

        private async void OnRefresh(object s, RoutedEventArgs e)
        {
            Desc.Text = "Обновляю…";
            _loadError = null;
            _cities.Clear();
            // окна ещё нет (старт, стенд) — не падаем: async void без обработки уронил бы приложение
            if (_sel == 0 && TestLoader == null)
            {
                if (AppHost.Window != null) await AppHost.Window.RefreshWeather();
            }
            else await LoadSelectedAsync();
            Render();
        }

        // ===================== несколько городов =====================

        /// <summary>Для стенда: подменяет загрузку погоды выдуманными данными.</summary>
        internal static Func<SavedCity, Task<WeatherNow>> TestLoader;
        /// <summary>Для стенда: погода основного города (иначе — AppHost.Weather).</summary>
        internal static WeatherNow TestPrimary;

        private static readonly TimeSpan CityCacheTtl = TimeSpan.FromMinutes(15);
        private readonly Dictionary<string, (WeatherNow w, DateTime at)> _cities = new();
        private int _sel;
        private bool _adding;
        private string _addStatus, _loadError;
        /// <summary>Текст в поле «добавить город» — сохраняется между перестройками панели.</summary>
        private string _addQuery;

        private static List<SavedCity> Saved() => AppSettings.Current.SyncCities();
        private SavedCity SelectedCity() { var l = Saved(); return l[Math.Clamp(_sel, 0, l.Count - 1)]; }
        private static string CityKey(SavedCity c) => c.Latitude.ToString("0.###", CultureInfo.InvariantCulture) + "," + c.Longitude.ToString("0.###", CultureInfo.InvariantCulture);

        /// <summary>Погода выбранного города: основной — общая (она же в острове), остальные — из кэша на 15 минут.</summary>
        private WeatherNow Shown()
        {
            if (_sel <= 0) return TestPrimary ?? AppHost.Weather;
            return _cities.TryGetValue(CityKey(SelectedCity()), out var c) ? c.w : null;
        }

        private bool HasFresh(SavedCity city) => _cities.TryGetValue(CityKey(city), out var c) && DateTime.UtcNow - c.at < CityCacheTtl;

        private async Task LoadSelectedAsync()
        {
            var city = SelectedCity();
            int sel = _sel;
            try
            {
                var w = TestLoader != null ? await TestLoader(city) : await WeatherService.LoadAsync(city.Latitude, city.Longitude, city.Name);
                _cities[CityKey(city)] = (w, DateTime.UtcNow);
                if (sel == _sel) _loadError = null;
            }
            // ошибку показываем только для того города, который сейчас выбран: иначе ошибка одного города
            // появлялась на экране другого, пока он ещё грузится
            catch (Exception ex) { if (sel == _sel) _loadError = Isle.Helpers.ErrorText.Short(ex); }
            if (sel == _sel) Render();
        }

        public void SelectCity(int index)
        {
            var list = Saved();
            if (index < 0 || index >= list.Count) return;
            _sel = index; _adding = false; _addStatus = null; _loadError = null;
            Render(); // есть в кэше — сразу его погода, нет — «Загружаю…»
            if (index > 0 && !HasFresh(list[index])) _ = LoadSelectedAsync();
        }

        /// <summary>Город в шапке в приоритете: если восход/закат не помещаются рядом, прячем их целиком.</summary>
        private void OnHeaderSizeChanged(object sender, SizeChangedEventArgs e) => FitSunRow();

        private void FitSunRow()
        {
            if (!_hasSun) { SunRow.Visibility = Visibility.Collapsed; return; }
            if (HeaderRow.ActualWidth <= 0) return; // ещё не разложено — решит OnHeaderSizeChanged
            SunRow.Visibility = Visibility.Visible;
            SunRow.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            City.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            double refresh = 28;
            double need = City.DesiredSize.Width + SunRow.DesiredSize.Width + SunRow.Margin.Left + SunRow.Margin.Right + refresh;
            SunRow.Visibility = need <= HeaderRow.ActualWidth ? Visibility.Visible : Visibility.Collapsed;
        }

        private void BuildChips()
        {
            var list = Saved();
            if (_sel >= list.Count) _sel = 0;
            Chips.Children.Clear();
            for (int i = 0; i < list.Count; i++)
            {
                int index = i;
                var name = new TextBlock { Text = list[i].Name, VerticalAlignment = VerticalAlignment.Center, MaxWidth = 110, TextTrimming = TextTrimming.CharacterEllipsis };
                var row = new StackPanel { Orientation = Orientation.Horizontal };
                row.Children.Add(name);
                if (i == _sel && list.Count > 1)
                {
                    var x = new TextBlock { Text = "×", Margin = new Thickness(6, -1, 0, 0), FontSize = 13, Cursor = Cursors.Hand, ToolTip = "Убрать город", VerticalAlignment = VerticalAlignment.Center };
                    x.MouseLeftButtonUp += (_, e) => { e.Handled = true; RemoveCity(index); };
                    row.Children.Add(x);
                }
                var chip = new System.Windows.Controls.Primitives.ToggleButton { Style = (Style)FindResource("Chip"), Content = row, IsChecked = i == _sel, Margin = new Thickness(0, 0, 6, 4) };
                if (i == 0) chip.ToolTip = "Основной город: его температура — в острове";
                chip.Click += (_, __) => SelectCity(index);
                if (list.Count > 1)
                {
                    var menu = new ContextMenu();
                    var del = new MenuItem { Header = "Убрать город" };
                    del.Click += (_, __) => RemoveCity(index);
                    menu.Items.Add(del);
                    chip.ContextMenu = menu;
                }
                Chips.Children.Add(chip);
            }
            if (_adding)
            {
                // текст запоминаем: при «Город не найден» или ошибке сети поле перестраивается, и опечатку приходилось писать заново
                var box = new TextBox { Width = 150, Height = 26, Padding = new Thickness(9, 3, 9, 3), FontSize = 11, Margin = new Thickness(0, 0, 6, 4), VerticalContentAlignment = VerticalAlignment.Center, ToolTip = "Город и Enter · Esc — отмена", Text = _addQuery ?? "" };
                box.TextChanged += (_, __) => _addQuery = box.Text;
                box.KeyDown += async (_, e) =>
                {
                    if (e.Key == Key.Escape) { _adding = false; _addStatus = null; _addQuery = null; BuildChips(); }
                    else if (e.Key == Key.Enter) { e.Handled = true; await AddCityAsync(box.Text.Trim()); }
                };
                Chips.Children.Add(box);
                if (_addStatus != null)
                    Chips.Children.Add(new TextBlock { Text = _addStatus, FontSize = 11, Foreground = (Brush)FindResource("Muted"), VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 6, 4) });
                box.Loaded += (_, __) => box.Focus();
            }
            else if (list.Count < AppSettings.MaxCities)
            {
                var add = new System.Windows.Controls.Primitives.ToggleButton { Style = (Style)FindResource("Chip"), Content = "+", ToolTip = "Добавить город", Margin = new Thickness(0, 0, 6, 4), Padding = new Thickness(11, 0, 11, 0) };
                add.Click += (_, __) => { _adding = true; _addStatus = null; BuildChips(); };
                Chips.Children.Add(add);
            }
        }

        private async Task AddCityAsync(string query)
        {
            if (query.Length == 0) return;
            _addStatus = "Ищу…"; _addQuery = query; BuildChips();
            try
            {
                var r = await WeatherService.GeocodeAsync(query);
                if (r == null) { _addStatus = "Город не найден — попробуй написать по-другому"; BuildChips(); return; }
                var list = Saved();
                int existing = list.FindIndex(c => string.Equals(c.Name, r.Value.name, StringComparison.CurrentCultureIgnoreCase));
                if (existing < 0)
                {
                    if (list.Count >= AppSettings.MaxCities) { _addStatus = "Максимум " + AppSettings.MaxCities; BuildChips(); return; }
                    list.Add(new SavedCity { Name = r.Value.name, Latitude = r.Value.lat, Longitude = r.Value.lon });
                    AppSettings.Current.Save();
                    existing = list.Count - 1;
                }
                _adding = false; _addStatus = null; _addQuery = null;
                SelectCity(existing);
            }
            catch (Exception ex) { _addStatus = "Не получилось: " + Isle.Helpers.ErrorText.Short(ex); BuildChips(); }
        }

        private async void RemoveCity(int index)
        {
            var s = AppSettings.Current;
            var list = Saved();
            if (list.Count <= 1 || index < 0 || index >= list.Count) return;
            bool primaryChanged = index == 0;
            if (primaryChanged) { var next = list[1]; s.City = next.Name; s.Latitude = next.Latitude; s.Longitude = next.Longitude; }
            list.RemoveAt(index);
            s.SyncCities();
            s.Save();
            if (_sel == index) _sel = Math.Max(0, index - 1); else if (_sel > index) _sel--;
            if (primaryChanged && AppHost.Window != null && TestLoader == null) { Render(); await AppHost.Window.RefreshWeather(); }
            SelectCity(_sel);
        }
    }
}
