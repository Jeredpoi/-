using System;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;
using Isle.Services;

namespace Isle.Overlays
{
    public enum CaptureMode { Region, Ocr, Qr, Pipette }

    /// <summary>Из снимка нажали «камеру»: эту область (пиксели экрана) записать на видео.</summary>
    public record VideoRegion(int X, int Y, int W, int H);

    /// <summary>Полноэкранный слой поверх «замороженного» снимка экрана: выделение области или пипетка.</summary>
    public partial class CaptureOverlay : Window
    {
        private readonly BitmapSource _shot;
        private readonly CaptureMode _mode;
        private readonly Int32Rect _vs;
        private readonly Canvas _canvas = new();
        private readonly Rectangle _sel = new() { Stroke = Brushes.White, StrokeThickness = 1.5, Fill = null, Visibility = Visibility.Collapsed }; // без заливки — снимок внутри не высветляется
        private readonly Path _dim = new() { Fill = new SolidColorBrush(Color.FromArgb(110, 0, 0, 0)) };
        private readonly Border _hint;
        private readonly TextBlock _hintText;
        private readonly Border _swatch = new() { Width = 22, Height = 22, CornerRadius = new CornerRadius(6), BorderBrush = Brushes.White, BorderThickness = new Thickness(1) };
        private bool _pxReady;          // пипетка берёт цвет прямо из снимка: копия всех пикселей (33 МБ на 4K) больше не нужна
        private readonly byte[] _px1 = new byte[4];
        private byte[] _pxFull;            // запасной путь для редкого формата снимка
        private int _pw, _ph;
        private Point? _start;
        private readonly TaskCompletionSource<object> _tcs = new();
        private readonly System.Windows.Threading.DispatcherTimer _escPoll = new() { Interval = TimeSpan.FromMilliseconds(30) };
        private bool _escWasDown = true, _escArmed;
        private long _escPressAt;
        /// <summary>Когда Esc последний раз пришёл обычным путём (KeyDown) — чтобы опрос клавиатуры не обработал то же нажатие второй раз.</summary>
        private long _escKeyAt = -10_000;

        private CaptureOverlay(BitmapSource shot, Int32Rect vs, CaptureMode mode)
        {
            _shot = shot; _vs = vs; _mode = mode;
            Journal.Info("capture", mode + ": слой открыт, экран " + vs.X + "," + vs.Y + " " + vs.Width + "×" + vs.Height + ", снимок " + shot.PixelWidth + "×" + shot.PixelHeight + " " + shot.Format);
            WindowStyle = WindowStyle.None;
            ResizeMode = ResizeMode.NoResize;
            ShowInTaskbar = false;
            Topmost = true;
            AllowsTransparency = false;
            Background = Brushes.Black;
            Cursor = Cursors.Cross;
            Left = 0; Top = 0; Width = 100; Height = 100;

            var img = _shotImage = new Image { Source = shot, Stretch = Stretch.Fill };
            // снимок лежит пиксель в пиксель с экраном: без сглаживания процессору при перерисовке остаётся простое копирование
            RenderOptions.SetBitmapScalingMode(img, BitmapScalingMode.NearestNeighbor);
            var root = _root = new Grid { HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Top };
            root.Children.Add(img);
            root.Children.Add(_canvas);
            _canvas.Children.Add(_dim);
            _canvas.Children.Add(_sel);

            _hintText = new TextBlock { Foreground = Brushes.White, FontSize = 13, FontWeight = FontWeights.SemiBold, VerticalAlignment = VerticalAlignment.Center };
            var hintRow = new StackPanel { Orientation = Orientation.Horizontal };
            if (mode == CaptureMode.Pipette) { hintRow.Children.Add(_swatch); _hintText.Margin = new Thickness(10, 0, 0, 0); }
            hintRow.Children.Add(_hintText);
            _hint = new Border
            {
                Background = new SolidColorBrush(Color.FromRgb(8, 8, 10)),
                CornerRadius = new CornerRadius(0, 0, 16, 16),
                Padding = new Thickness(18, 10, 18, 10),
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Top,
                Child = hintRow,
                IsHitTestVisible = false
            };
            root.Children.Add(_hint);
            Content = root;
            // снимок, затемнение и мозаику — на графический слой Windows (окно под этим), если он доступен
            if (mode != CaptureMode.Pipette) TryEnableComp(img);

            _hintText.Text = mode switch
            {
                CaptureMode.Region => "Выдели область — дальше можно скрыть текст и порисовать · Esc — отмена",
                CaptureMode.Ocr => "Выдели текст для распознавания · Esc — отмена",
                CaptureMode.Qr => "Выдели QR-код · Esc — отмена",
                _ => "Наведи и кликни, чтобы скопировать цвет · Esc — отмена"
            };

            Loaded += (_, __) =>
            {
                var h = new WindowInteropHelper(this).Handle;
                // Выделение рисует видеокарта (там всё перерисовывается целиком — артефактов нет). Пометки — процессор
                // (см. EnterMarkup): видеокарта на части ПК оставляет чёрные прямоугольники при частичной перерисовке.
                SetWindowPos(h, new IntPtr(-1), _vs.X, _vs.Y, _vs.Width, _vs.Height, 0x0040);
                var dev = PresentationSource.FromVisual(this)?.CompositionTarget?.TransformFromDevice ?? Matrix.Identity;
                _root.Width = _vs.Width * dev.M11;
                _root.Height = _vs.Height * dev.M22;
                Journal.Info("capture", "слой: окно " + _vs.Width + "×" + _vs.Height + " px, " + Math.Round(_root.Width) + "×" + Math.Round(_root.Height)
                    + " точек, tier " + (RenderCapability.Tier >> 16) + ", открыт через " + _openedFor.ElapsedMilliseconds + " мс");
                // Windows не даёт фоновой программе забрать фокус обычным Activate() — без фокуса не доходил Esc
                Isle.Native.Win32.ForceForeground(h);
                Activate();
                Focus();
                Keyboard.Focus(this);
                // прозрачное окно поверх графического слоя: процессор перерисовывает только изменившиеся кусочки
                // (видеокарте пришлось бы каждый кадр возвращать картинку всего окна в память)
                if (_comp)
                    try { if (PresentationSource.FromVisual(this) is HwndSource hs && hs.CompositionTarget != null) hs.CompositionTarget.RenderMode = RenderMode.SoftwareOnly; } catch { }
                UpdateDim(Rect.Empty);
                var fg = Isle.Native.Win32.GetForegroundWindow();
                Journal.Info("capture", fg == h ? "слой впереди, Esc придёт клавишей" : "слой не стал передним окном (Windows не дала) — Esc ловим опросом клавиатуры");
            };
            KeyDown += (_, e) =>
            {
                if (e.Key == Key.Escape) { _escKeyAt = Environment.TickCount64; OnEscape("клавиша"); e.Handled = true; }
                else OnMarkupKey(e);
            };
            // Подстраховка: Esc ловим напрямую с клавиатуры. Раньше она молчала, если окно «думало», что фокус у него
            // (IsKeyboardFocusWithin), — а при открытии по PrintScreen Windows иногда не делает слой передним окном:
            // фокус у слоя есть, но нажатия уходят в прошлую программу, и Esc срабатывал только после клика.
            // Теперь: если это же нажатие не пришло обычным путём за 120 мс — закрываем по опросу.
            _escPoll.Tick += (_, __) =>
            {
                bool down = (Isle.Native.Win32.GetAsyncKeyState(0x1B) & 0x8000) != 0;
                if (down && !_escWasDown && _escArmed) _escPressAt = Environment.TickCount64;
                if (_escPressAt > 0 && Environment.TickCount64 - _escPressAt >= 120)
                {
                    long at = _escPressAt; _escPressAt = 0;
                    if (_escKeyAt < at - 40) OnEscape("опрос клавиатуры");
                }
                _escWasDown = down;
                _escArmed = true; // Esc, зажатый ещё до открытия слоя, не считается
            };
            _escPoll.Start(); // сразу, а не после загрузки: Esc в первые мгновения тоже должен сработать
            // окно закрыли не через Finish (Alt+F4 и т. п.) — всё равно завершаем, иначе чёлка останется скрытой, а снимки — заблокированы
            Closed += (_, __) => { _escPoll.Stop(); _meter.Stop(); UnhookMosaicFrame(); _tcs.TrySetResult(null); Helpers.MemoryTrim.Soon("слой снимка"); }; // замер кадров не должен пережить слой
            MouseLeftButtonDown += OnDown;
            MouseMove += OnMove;
            MouseLeftButtonUp += OnUp;
            MouseRightButtonDown += (_, __) => { if (!_markup) Finish(null); };
            if (mode == CaptureMode.Pipette)
            {
                // цвет читаем одним пикселем прямо из замороженного снимка — отдельная копия массива на 4K (≈33 МБ) не нужна
                _pw = shot.PixelWidth; _ph = shot.PixelHeight;
                _pxReady = shot.IsFrozen && shot.Format is { } f && (f == PixelFormats.Bgr32 || f == PixelFormats.Bgra32 || f == PixelFormats.Pbgra32);
                if (!_pxReady) System.Threading.Tasks.Task.Run(() =>
                {
                    var px = ScreenTools.Bgra(shot, out int w, out int h);
                    Dispatcher.InvokeAsync(() => { _pw = w; _ph = h; _pxFull = px; _pxReady = true; });
                });
            }
        }

        private static CaptureOverlay _open;
        private static int _openCount;

        public static Task<object> Run(CaptureMode mode, BitmapSource shot = null)
        {
            // прошлый слой почему-то остался на экране — закрываем, иначе он попадёт в новый снимок второй панелью
            if (_open != null) { try { _open.Finish(null); } catch { } _open = null; }
            ClipboardService.NoteShotApp(); // что снимаем — чтобы снимок попал в папку этого приложения
            var vs = ScreenTools.VirtualScreen();
            shot ??= ScreenTools.Capture(vs);
            var w = new CaptureOverlay(shot, vs, mode);
            _open = w; _openCount++;
            w.Closed += (_, __) => { _openCount--; if (ReferenceEquals(_open, w)) _open = null; };
            w.Show();
            return w._tcs.Task;
        }

        private readonly System.Diagnostics.Stopwatch _openedFor = System.Diagnostics.Stopwatch.StartNew();

        private void Finish(object result)
        {
            if (_tcs.Task.IsCompleted) return;
            Journal.Info("capture", _mode + ": " + (result switch
            {
                null => "отменено",
                BitmapSource b => "готово " + b.PixelWidth + "×" + b.PixelHeight,
                Color c => "цвет " + Hex(c),
                _ => result.GetType().Name
            }) + " через " + _openedFor.ElapsedMilliseconds + " мс");
            // приложение снимка — только настоящему снимку области; отмена, текст с экрана, пипетка, QR — забываем
            if (result is BitmapSource && _mode == CaptureMode.Region) ClipboardService.ShotTaken();
            else ClipboardService.ForgetShotApp();
            _tcs.TrySetResult(result);
            Close();
        }

        private Grid _root;
        private Image _shotImage;
        private int _cropX, _cropY; // начало области в пикселях экрана (для мозаики на графическом слое)
        /// <summary>Размер экрана в точках слоя (окно на 1 px выше — лишняя строка не в счёт).</summary>
        private double ScreenW => _root != null && _root.ActualWidth > 0 ? _root.ActualWidth : ActualWidth;
        private double ScreenH => _root != null && _root.ActualHeight > 0 ? _root.ActualHeight : ActualHeight;
        private double Kx => _shot.PixelWidth / Math.Max(1, ScreenW);
        private double Ky => _shot.PixelHeight / Math.Max(1, ScreenH);

        private void OnDown(object s, MouseButtonEventArgs e)
        {
            if (_markup) { CommitMarkText(); return; }
            if (_mode == CaptureMode.Pipette)
            {
                if (!_pxReady) return; // пиксели ещё готовятся (4K, несколько мониторов) — иначе скопировался бы чёрный
                var c = ColorAt(e.GetPosition(this));
                Finish(c);
                return;
            }
            _start = e.GetPosition(_canvas);
            if (_comp) CompSel(new Rect(_start.Value, _start.Value)); else _sel.Visibility = Visibility.Visible;
            CaptureMouse();
        }

        private void OnMove(object s, MouseEventArgs e)
        {
            if (_markup) return;
            var p = e.GetPosition(_canvas);
            if (_mode == CaptureMode.Pipette)
            {
                // пиксели ещё готовятся (4K, несколько мониторов) — не показываем чёрный как настоящий цвет
                if (!_pxReady) { _hintText.Text = "Готовлю цвета экрана… · Esc — отмена"; return; }
                var c = ColorAt(p);
                _swatch.Background = new SolidColorBrush(c);
                _hintText.Text = Hex(c) + "  ·  rgb(" + c.R + ", " + c.G + ", " + c.B + ")  ·  клик — скопировать";
                return;
            }
            if (_start == null) return;
            var r = new Rect(_start.Value, p);
            if (_comp) CompSel(r);
            else { Canvas.SetLeft(_sel, r.X); Canvas.SetTop(_sel, r.Y); _sel.Width = r.Width; _sel.Height = r.Height; }
            UpdateDim(r);
            // подсказка с размером — в окне на весь 4K-экран, которое рисует процессор: не чаще ~15 раз в секунду,
            // иначе на каждое движение мыши перерисовывалось и выталкивалось окно (выделение лагало)
            long now = Environment.TickCount64;
            if (now - _hintAt >= 66) { _hintAt = now; var px = PixelRect(r); _hintText.Text = px.Width + " × " + px.Height; }
        }
        private long _hintAt;

        /// <summary>
        /// Область в точках → пиксели снимка, по краям, а не «начало + ширина». Курсор не может встать за последний
        /// пиксель экрана: при масштабе 125 % правый край выделения — 3839-й пиксель, и снимок всего экрана выходил
        /// 3839×2159. Край в пределах пикселя от края экрана — это сам край.
        /// </summary>
        private Int32Rect PixelRect(Rect r)
        {
            int W = _shot.PixelWidth, H = _shot.PixelHeight;
            int x0 = (int)Math.Round(r.X * Kx), y0 = (int)Math.Round(r.Y * Ky);
            int x1 = (int)Math.Round(r.Right * Kx), y1 = (int)Math.Round(r.Bottom * Ky);
            if (x0 <= 1) x0 = 0;
            if (y0 <= 1) y0 = 0;
            if (x1 >= W - 1) x1 = W;
            if (y1 >= H - 1) y1 = H;
            x0 = Math.Clamp(x0, 0, W - 1); y0 = Math.Clamp(y0, 0, H - 1);
            x1 = Math.Clamp(x1, x0 + 1, W); y1 = Math.Clamp(y1, y0 + 1, H);
            return new Int32Rect(x0, y0, x1 - x0, y1 - y0);
        }

        private void OnUp(object s, MouseButtonEventArgs e)
        {
            if (_markup || _mode == CaptureMode.Pipette || _start == null) return;
            ReleaseMouseCapture();
            var r = new Rect(_start.Value, e.GetPosition(_canvas));
            r.Intersect(new Rect(0, 0, ScreenW, ScreenH));
            _start = null;
            if (r.IsEmpty) { Finish(null); return; }
            if (r.Width < 4 || r.Height < 4) { Finish(null); return; }
            var crop = PixelRect(r);
            var cb = new CroppedBitmap(_shot, crop);
            cb.Freeze();
            _cropX = crop.X; _cropY = crop.Y;
            // обычный снимок области — сначала пометки прямо на месте (мозаика, стрелки…), «Сохранить» — в чёлку
            if (_mode == CaptureMode.Region) { EnterMarkup(r, cb); return; }
            Finish(cb);
        }

        // Затемнение вокруг выделения: два прямоугольника с правилом EvenOdd — внутренний вырезает «окно».
        // Раньше на каждое движение мыши строилась CombinedGeometry на весь 4K-экран: это булева операция на CPU,
        // курсор при выделении «шёл» заметно медленнее частоты монитора.
        private readonly RectangleGeometry _dimOuter = new(), _dimHole = new();
        private GeometryGroup _dimGroup;

        private void UpdateDim(Rect hole)
        {
            if (_dimGroup == null)
            {
                _dimGroup = new GeometryGroup { FillRule = FillRule.EvenOdd };
                _dimGroup.Children.Add(_dimOuter);
                _dimGroup.Children.Add(_dimHole);
                _dim.Data = _dimGroup;
            }
            _dimOuter.Rect = new Rect(0, 0, Math.Max(1, ScreenW), Math.Max(1, ScreenH));
            _dimHole.Rect = hole.IsEmpty ? Rect.Empty : hole;
            CompDim(hole);
        }

        private Color ColorAt(Point p)
        {
            if (!_pxReady) return Colors.Black;
            int x = Math.Clamp((int)(p.X * Kx), 0, _pw - 1);
            int y = Math.Clamp((int)(p.Y * Ky), 0, _ph - 1);
            if (_pxFull != null) { int i = (y * _pw + x) * 4; return Color.FromRgb(_pxFull[i + 2], _pxFull[i + 1], _pxFull[i]); }
            _shot.CopyPixels(new Int32Rect(x, y, 1, 1), _px1, 4, 0);
            return Color.FromRgb(_px1[2], _px1[1], _px1[0]);
        }

        public static string Hex(Color c) => "#" + c.R.ToString("X2") + c.G.ToString("X2") + c.B.ToString("X2");

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    }
}
