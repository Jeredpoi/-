using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>
    /// Снег из-под чёлки. Три слоя глубины (дальние — мелкие и медленные, ближние — крупные, часть — звёздочки),
    /// общий ветер с порывами, инерция, снежинки «набухают» на кромке острова и срываются, тают каждая на своей высоте.
    /// Снежинки — заранее запечённые картинки с мягкой тенью (видно и на белом), рисуются без новых кистей в кадре.
    /// Элемент — на всё окно; снежинки живут в его координатах и не ездят вместе с островом.
    /// </summary>
    public partial class SnowFall : FrameworkElement
    {
        private struct Flake
        {
            public double X, Y, Vx, Vy, VTerm, R, Alpha0, Kick, Phase, PhaseW, Sway, Rot, RotW, Tilt, TiltW, Y0, Fall, Hang, HangT;
            public double Z, WindK, TauX;   // глубина 0..1: от неё зависят размер, скорость, качание, прозрачность и снос ветром
            public bool Star, Top;
        }

        private const int MaxFlakes = 2100;  // запас под 300% (остров + весь экран) + порции «стряхивания»
        private readonly Flake[] _f = new Flake[MaxFlakes];
        private int _amount = 100;
        private bool _full, _fullRedraw;
        private double _spanL, _spanR, _spanT, _spanB;   // видимая область снега в координатах элемента: остров или весь основной экран
        private int _n, _stars;
        private int _fullN = 450;   // сколько снежинок держим в воздухе на весь экран: площадь (DIP) / 9000 × количество, не меньше 450
        private readonly Random _rnd = new();
        private double _next = 0.3, _acc, _t, _rampIn, _nextTop = 0.3, _accTop;
        private bool _subscribed;
        private bool _windowPilesEnabled = true;

        /// <summary>Остров, из-под нижнего края которого сыплется снег.</summary>
        public FrameworkElement Source { get; set; }
        /// <summary>Сколько точек снежинка пролетает (в среднем) до того, как растает.</summary>
        public double Fall { get; set; } = 190;
        /// <summary>Идёт ли снег сейчас. Выключили — уже летящие снежинки долетают и тают.</summary>
        public bool Active { get; set; }
        /// <summary>Сила снегопада, мм/ч осадков из прогноза (0 — снег «по сезону»).</summary>
        public double Intensity { get; set; }
        /// <summary>Снег из-под острова (иначе — только сверху экрана, если включён «на весь экран»).</summary>
        public bool IslandSnow { get; set; } = true;
        /// <summary>
        /// Сугробы на окнах — экспериментальная функция, отдельно от обычного снегопада. Работают только в режиме
        /// «снег на весь экран»: снег из-под острова на окна не копится (иначе под чёлкой растёт серая полоса).
        /// </summary>
        public bool WindowPilesEnabled
        {
            get => _windowPilesEnabled && _full;
            set
            {
                if (_windowPilesEnabled == value) return;
                _windowPilesEnabled = value;
                if (!value) ClearWindowPiles(); else Sync();
            }
        }

        /// <summary>Скорость роста сугробов, % (50–300).</summary>
        public int PileSpeed { get => (int)(_pileSpeed * 100); set => _pileSpeed = Math.Clamp(value, 50, 300) / 100.0; }
        private double _pileSpeed = 1;

        /// <summary>Количество снега, % (100–300): множитель частоты снежинок, их потолка и крупы на окнах.</summary>
        public int Amount
        {
            get => _amount;
            set => _amount = Math.Clamp(value, 100, 300);
        }

        /// <summary>Снег по всему экрану до низа (рисует прозрачный слой во весь экран). Переключение — всё начинается заново.</summary>
        public bool FullScreen
        {
            get => _full;
            set
            {
                if (_full == value) return;
                _full = value;
                _n = 0; _stars = 0;
                ClearPiles();
                _scanIn = 0; _floorIn = 0;
                InvalidateVisual();
                Sync();
            }
        }

        private double AmountK => _amount / 100.0;
        /// <summary>Потолок числа летящих снежинок: ~200 под островом (× количество) + по площади экрана на весь экран.</summary>
        private int MaxN => Math.Min(MaxFlakes - 60, (int)((IslandSnow ? 200 : 0) * AmountK) + (_full ? _fullN : 0));
        
        /// <summary>Границы снега: весь основной экран (в координатах элемента) или само окно острова.</summary>
        private void UpdateSpan(double w, double h)
        {
            if (_full && Window.GetWindow(this) is { } host)
            {
                _spanL = -host.Left;
                _spanR = SystemParameters.PrimaryScreenWidth - host.Left;
                _spanT = -host.Top;
                _spanB = SystemParameters.PrimaryScreenHeight - host.Top;
                // число снежинок — по площади экрана в DIP: ширина·высота / 9000 · количество, но не реже прежних 450 (в пределах массива)
                _fullN = Math.Clamp((int)Math.Max(SystemParameters.PrimaryScreenWidth * SystemParameters.PrimaryScreenHeight / 9000.0 * AmountK, 450 * AmountK), 20, MaxFlakes - 260);
                return;
            }
            _spanL = 0; _spanR = w; _spanT = 0; _spanB = h;
        }

        public SnowFall()
        {
            IsHitTestVisible = false;
            SnapsToDevicePixels = false;
            RenderOptions.SetBitmapScalingMode(this, BitmapScalingMode.Linear);
            IsVisibleChanged += (_, __) => Sync();
            Loaded += (_, __) => Sync();
            Unloaded += (_, __) =>
            {
                if (_subscribed) { FrameClock.Tick -= OnFrame; _subscribed = false; }
                CloseOverlay();
            };
        }

        /// <summary>Подписка на кадры — только пока есть что рисовать.</summary>
        public void Sync()
        {
            bool want = IsVisible && (Active || _n > 0 || _nc > 0 || _np > 0 || HasSnow || _plowing || _plowReq);
            if (want && !_subscribed) { FrameClock.Tick += OnFrame; _subscribed = true; }
            else if (!want && _subscribed) { FrameClock.Tick -= OnFrame; _subscribed = false; InvalidateVisual(); }
            if (!Active) _rampIn = 0;
        }

        /// <summary>Убрать все снежинки сразу (остров спрятался — снег не должен висеть в воздухе).</summary>
        public void Clear()
        {
            if (_n == 0 && _ledges.Count == 0 && _nc == 0 && _np == 0 && _floor == null) return;
            _n = 0; _stars = 0;
            ClearPiles();
            InvalidateVisual();
            Sync();
        }

        /// <summary>Выключает только сугробы и комья, не трогая летящие снежинки.</summary>
        private void ClearWindowPiles()
        {
            ClearPiles();
            InvalidateVisual();
            Sync();
        }

        /// <summary>Остров раскрылся или свернулся — с его нового края «стряхивается» горсть снега.</summary>
        private DateTime _lastBurst;
        public void Burst(bool big)
        {
            if (!Active || DateTime.Now - _lastBurst < TimeSpan.FromSeconds(1.5) || !TryEdge(out var edge, out double cr)) return;
            _lastBurst = DateTime.Now;
            int count = big ? (int)(20 + 8 * I) : 7;
            for (int i = 0; i < count; i++) Spawn(edge, cr, burst: true);
            Sync();
        }

        private double I => Math.Clamp(Intensity, 0.15, 4);

        // ---------- ветер: медленные волны + порывы ----------
        private static readonly double[] Noise = MakeNoise();
        private static double[] MakeNoise() { var r = new Random(7); var a = new double[256]; for (int i = 0; i < a.Length; i++) a[i] = r.NextDouble() * 2 - 1; return a; }

        private static double VN(double x)
        {
            int i = (int)Math.Floor(x);
            double f = x - i, s = f * f * (3 - 2 * f);
            double a = Noise[i & 255], b = Noise[(i + 1) & 255];
            return a + (b - a) * s;
        }

        private int _gustSign = 1; // порывы — по очереди в обе стороны, иначе один край подолгу пустел
        private double _gustAmp, _gustT = -1, _gustHold, _nextGust = 8;

        private double Wind(double dt)
        {
            // порыв: нарастание 0,7 с, удержание, спад 2,5 с
            double gust = 0;
            if (_gustT < 0)
            {
                _nextGust -= dt;
                if (_nextGust <= 0) { _gustT = 0; _gustHold = 0.5 + _rnd.NextDouble(); _gustSign = -_gustSign; _gustAmp = _gustSign * (12 + _rnd.NextDouble() * 18) * (0.6 + I / 4); }
            }
            else
            {
                _gustT += dt;
                if (_gustT < 0.7) { double s = _gustT / 0.7; gust = _gustAmp * s * s * (3 - 2 * s); }
                else if (_gustT < 0.7 + _gustHold) gust = _gustAmp;
                else
                {
                    gust = _gustAmp * Math.Exp(-(_gustT - 0.7 - _gustHold) / 0.9);
                    if (_gustT > 0.7 + _gustHold + 2.5)
                    {
                        _gustT = -1;
                        double mean = I > 2 ? 7 : 11;
                        _nextGust = -Math.Log(1 - _rnd.NextDouble()) * mean;
                    }
                }
            }
            // основа — две медленные волны (точек/с), поверх них порывы; на снежинку действует пропорционально её глубине
            return _full ? 14 * Math.Sin(0.07 * _t) + 6 * Math.Sin(0.23 * _t + 1.3) + gust : IslandBreeze(_t) + gust * 0.35;
        }

        /// <summary>
        /// Ветерок под островом: полоска снега узкая, и прежняя волна (45 с в одну сторону) сдувала её набок —
        /// с одной стороны чёлки снега было заметно меньше. Качаем слабее и чаще: за жизнь снежинки снос почти гасит сам себя.
        /// </summary>
        internal static double IslandBreeze(double t) => 5 * Math.Sin(0.9 * t) + 2.5 * Math.Sin(2.1 * t + 1.3);

        // ---------- кадры ----------
        private double _wind;
        private int _frameSkip;

        private bool TryEdge(out Rect edge, out double cr)
        {
            edge = default; cr = 0;
            var src = Source;
            if (src == null || !src.IsVisible || src.ActualWidth < 20 || src.Opacity < 0.5) return false;
            Point p;
            try { p = src.TranslatePoint(new Point(0, src.ActualHeight), this); } catch { return false; }
            if (p.Y < 0 || p.Y > ActualHeight - 20) return false;
            edge = new Rect(p.X, p.Y - 1, src.ActualWidth, 1);
            cr = src is System.Windows.Controls.Border b ? Math.Min(b.CornerRadius.BottomLeft, src.ActualWidth / 3) : 10;
            return true;
        }

        private long _holdUntil;
        /// <summary>Пауза снега на время тяжёлой анимации (раскрытие острова): снежинки замирают, кадр не тратится.</summary>
        // на весь экран снег рисуется отдельным GPU-окном за доли миллисекунды — не замираем, иначе при открытии/закрытии острова он «спотыкается»
        public void Hold(int ms) { if (!_full) _holdUntil = Environment.TickCount64 + ms; }

        // ---------- строка производительности в журнал (раз в ~10 с) ----------
        private long _perfT0;
        private double _perfSum, _perfMax;
        private int _perfFrames;

        private void OnFrame(double dt)
        {
            long t0 = System.Diagnostics.Stopwatch.GetTimestamp();
            OnFrameCore(dt);
            long t1 = System.Diagnostics.Stopwatch.GetTimestamp();
            double ms = (t1 - t0) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;
            _perfSum += ms; _perfFrames++;
            if (ms > _perfMax) _perfMax = ms;
            if (_perfT0 == 0) _perfT0 = t1;
            else if ((t1 - _perfT0) >= 10 * System.Diagnostics.Stopwatch.Frequency)
            {
                double secs = (t1 - _perfT0) / (double)System.Diagnostics.Stopwatch.Frequency;
                Journal.Debug("snow", $"perf: кадров {_perfFrames} ({_perfFrames / secs:0}/с), кадр среднее {_perfSum / Math.Max(1, _perfFrames):0.00} мс, макс {_perfMax:0.0} мс; "
                    + $"снежинок {_n}, окон {_ledges.Count}, комьев {_nc}, пылинок {_np} (пик {_statPuffPeak}); Blow {_msBlow:0.0} мс, пересборка силуэтов {_msCap:0.0} мс; перерисовок за 10 с: сугробы {_statRedrawP}, снежинки {_statRedrawF}, комья {_statRedrawC}; "
                    + $"силуэтов пересобрано {_statCaps}, сканов окон {_statScans}");
                _perfT0 = t1; _perfSum = 0; _perfMax = 0; _perfFrames = 0;
                _statRedrawP = _statRedrawF = _statRedrawC = _statCaps = _statScans = 0;
                _msBlow = _msCap = 0; _statPuffPeak = _np;
            }
        }

        private void OnFrameCore(double dt)
        {
            if (Environment.TickCount64 < _holdUntil) return;
            // кадры остановлены (остров спрятан) — снежинки не замирают в воздухе, а исчезают
            if (FrameClock.Hidden && !_full) { Clear(); return; } // на весь экран снег идёт и при спрятанной чёлке
            double w = ActualWidth, h = ActualHeight;
            if (w <= 0 || h <= 0) return;
            UpdateSpan(w, h);
            dt = Math.Min(dt, 0.1);
            _t += dt;
            _wind = Wind(dt);
            bool hasEdge = TryEdge(out var edge, out double cr);

            int max = MaxN;
            if (Active && ((hasEdge && IslandSnow) || _full))
            {
                _rampIn = Math.Min(1, _rampIn + dt / 2);
                double free = _n > 0.8 * max ? Math.Max(0, (max - _n) / (0.2 * max)) : 1;
                // из-под острова — как раньше, и в режиме «на весь экран» тоже
                if (hasEdge && IslandSnow)
                {
                    double widthK = Math.Pow(Math.Clamp(edge.Width / 220, 1, 4.5), 0.6);
                    _acc += (2.5 + 6 * Math.Sqrt(I)) * widthK * _rampIn * AmountK * free * dt;
                    int guard = 0;
                    while (_acc >= _next && guard++ < 10) { _acc -= _next; Spawn(edge, cr, burst: false); _next = -Math.Log(1 - _rnd.NextDouble()); }
                }
                // на весь экран: поток сверху подбираем так, чтобы к низу экрана в воздухе было около _fullN (пролёт ~24 т/с)
                if (_full)
                {
                    double topMax = _fullN;
                    // ровно по ширине экрана: улетевшую за край снежинку ветер возвращает с другой стороны (см. ниже), поэтому края не пустеют.
                    // Запас за краями здесь лишний: такие снежинки сразу переносились внутрь, и у краёв снега выходило вдвое больше
                    double spanW = Math.Max(1, _spanR - _spanL);
                    _accTop += topMax * 0.95 / Math.Max(12, (_spanB - _spanT) / 24) * ((2.5 + 6 * Math.Sqrt(I)) / 4.8) * _rampIn * free * dt;
                    int guard = 0;
                    while (_accTop >= _nextTop && guard++ < 40)
                    {
                        _accTop -= _nextTop;
                        Spawn(new Rect(_spanL, _spanT - 1, spanW, 1), 0, burst: false, top: true);
                        _nextTop = -Math.Log(1 - _rnd.NextDouble());
                    }
                }
            }

            double edgeY = hasEdge ? edge.Bottom : -1;
            for (int i = _n - 1; i >= 0; i--)
            {
                ref var f = ref _f[i];
                if (f.HangT < f.Hang)
                {
                    // «набухает» на кромке и едет вместе с ней
                    f.HangT += dt;
                    if (edgeY > 0) { f.Y = edgeY - 1; f.Y0 = edgeY; }
                    continue;
                }
                f.Kick *= Math.Exp(-dt / 1.5);
                f.Vx += (_wind * f.WindK + f.Kick - f.Vx) * (1 - Math.Exp(-dt / f.TauX));
                f.Vy += (f.VTerm * (1 + .12 * Math.Sin(2 * f.Phase + 1.3)) - f.Vy) * (1 - Math.Exp(-dt / .35));
                double oldY = f.Y;
                f.X += f.Vx * dt; f.Y += f.Vy * dt;
                f.Phase += f.PhaseW * (1 + .2 * VN(f.Phase * .3 + i)) * dt;
                f.Rot += f.RotW * dt; f.Tilt += f.TiltW * dt;
                if (Active && WindowPilesEnabled && (TryLandOnWindow(ref f, oldY) || _full && TryLandOnFloor(ref f, oldY))) { Remove(i); continue; }
                if (_full)
                {
                    // на весь экран ветер переносит снежинку через край на другую сторону, а не теряет её
                    double span = _spanR - _spanL;
                    if (span > 50) { if (f.X < _spanL) f.X += span; else if (f.X > _spanR) f.X -= span; }
                    if (f.Y - f.Y0 > f.Fall || f.Y > _spanB) Remove(i);
                }
                else if (f.Y - f.Y0 > f.Fall || f.Y > _spanB || f.X < _spanL - 20 || f.X > _spanR + 20) Remove(i);
            }

            // выше 75 Гц перерисовываем через кадр: глаз разницы не видит, процессору легче
            bool fast = dt < 1 / 80.0;
            bool moving = Active || _n > 0;
            bool tick = moving && (!fast || (++_frameSkip & 1) == 0);
            // на весь экран частоту перерисовки слоёв держит UpdateOverlay (по шагам 40/60 Гц)

            // сугробы на окнах: едут с окнами, слетают при рывке, сдуваются курсором, тают без снегопада
            UpdatePlow(dt); // бульдозер — до сугробов: убранный им снег попадает в силуэт этого же кадра
            bool piles = UpdateWindowPiles(dt, hasEdge ? edge.Bottom : double.NaN);

            // на весь экран рисует слой-оверлей (перерисовка только если что-то сдвинулось); элемент острова молчит
            if (!_full && (piles || tick)) InvalidateVisual();
            // снегопад кончился и всё улеглось/растаяло в воздухе — полноэкранный слой прячем, не держим
            if (_full && !Active && _n == 0 && _nc == 0 && _np == 0 && !_plowing && (_overlay != null || _ledges.Count > 0 || _floor != null)) ClearPiles();
            if (!Active && _n == 0 && _nc == 0 && _np == 0 && !HasSnow && !_plowing && !_plowReq && _subscribed)
            {
                FrameClock.Tick -= OnFrame;
                _subscribed = false;
            }
        }

        private void Remove(int i)
        {
            if (_f[i].Star) _stars--;
            _f[i] = _f[--_n];
        }

        private double Rnd() => _rnd.NextDouble();
        private double _spread = 0.5;
        private int _cornerSide = 1;
        internal static double NextSpread(double x) { x += 0.6180339887498949; return x >= 1 ? x - 1 : x; }
        private static double Lerp(double a, double b, double t) => a + (b - a) * t;

        private void Spawn(Rect edge, double cr, bool burst, bool top = false)
        {
            if (_n >= MaxN + (burst ? 40 : 0) || _n >= _f.Length) return;
            // глубина: z = rnd^1.6 (мелких, дальних больше); при сильном снеге чуть больше ближних
            double z = Math.Pow(Rnd(), I > 2 ? 1.4 : 1.6);
            if (burst) z = Math.Max(z, Lerp(.3, .7, Rnd()));
            ref var f = ref _f[_n++];
            f = default;
            f.Z = z;
            f.Star = z > .8 && Rnd() < .3 && _stars < 12;
            if (f.Star) _stars++;
            f.R = f.Star ? Lerp(3.5, 5.5, Rnd()) : .8 + z * 2.4;
            double cx = edge.Left + edge.Width / 2, half = Math.Max(4, edge.Width / 2 - cr);
            // место на кромке — не чистый случай (он сбивает снежинки в кучки), а равномерный обход: шаг «золотого сечения» плюс стороны углов по очереди
            if (top) f.X = edge.Left + Rnd() * edge.Width;
            else if (Rnd() < .1) f.X = cx + (_cornerSide = -_cornerSide) * (half + Rnd() * cr * .7);
            else { _spread = NextSpread(_spread); f.X = cx + (_spread * 2 - 1) * half; }
            f.Y0 = edge.Bottom; f.Y = f.Y0 - 2;
            f.VTerm = (18 + z * 52) * Lerp(.9, 1.1, Rnd()) * (I > 2 ? 1.15 : 1);
            f.WindK = 1.2 * z;                // снос ветром пропорционален глубине
            f.TauX = Lerp(.9, .5, z);         // ближние подхватывают ветер быстрее, дальние инертнее
            f.Vy = burst ? Rnd() * 10 : 0;
            f.Vx = _wind * f.WindK;
            f.Kick = top ? 0 : (f.X - cx) / half * (burst ? Lerp(8, 25, Rnd()) : 6);
            f.Alpha0 = Math.Min(1, (.35 + z * .6) * Lerp(.92, 1.0, Rnd()));
            f.Sway = 5 + z * 16;
            f.Phase = Rnd() * Math.PI * 2; f.PhaseW = Lerp(.5, 1.3, Rnd());
            f.RotW = (Rnd() < .5 ? -1 : 1) * Lerp(15, 45, Rnd());
            f.TiltW = Lerp(.8, 1.6, Rnd());
            // на весь экран снежинка не тает в полёте — долетает до низа, окна или панели задач
            f.Top = top;
            f.Fall = top ? Math.Max(600, (_spanB - _spanT) * 3) : Fall * Lerp(.55 + .35 * z, .8 + .45 * z, Rnd());
            f.Hang = !top && !burst && z > .3 && Rnd() < .3 ? Lerp(.25, .6, Rnd()) : 0;
        }

        // ---------- отрисовка ----------
        protected override void OnRender(DrawingContext dc)
        {
            // в полноэкранном режиме сугробы и снежинки рисует оверлей (DrawFullLayer)
            if (_full) return;
            DrawPiles(dc);
            DrawFlakes(dc);
        }

        private void DrawFlakes(DrawingContext dc)
        {
            if (_n == 0) return;
            EnsureStarSprites();
            // на весь экран без сугробов снежинка у низа не обрывается, а гаснет на последних 12% высоты
            bool fadeBottom = _full && !(Active && WindowPilesEnabled);
            double fadeH = Math.Max(1, (_spanB - _spanT) * .12);
            double islandFadeH = Math.Max(1, Math.Min(60, (_spanB - _spanT) * .35));
            for (int i = 0; i < _n; i++)
            {
                ref var f = ref _f[i];
                double s = (f.Y - f.Y0) / Math.Max(1, f.Fall);
                double life = 1 - SmoothStep(.65, 1, s);
                bool hanging = f.HangT < f.Hang;
                double grow = f.Hang > 0 && hanging ? Lerp(.3, 1, f.HangT / f.Hang) : 1;
                double appear = f.Hang > 0 ? grow : Math.Clamp((f.Y - f.Y0 + 2) / 6, 0, 1);
                double fade = fadeBottom ? SmoothStep(0, 1, (_spanB - f.Y) / fadeH)
                    : !_full ? SmoothStep(0, 1, (_spanB - f.Y) / islandFadeH) : 1; // окно острова ужато под пилюлю — снежинки гаснут у его низа, а не обрезаются
                int ai = (int)(f.Alpha0 * life * appear * fade * 15 + .5);
                if (ai <= 0) continue;
                ai = Math.Min(15, ai);
                double r = f.R * (.55 + .45 * life) * grow;
                double x = f.X + f.Sway * Math.Sin(f.Phase) + (hanging ? .5 * Math.Sin(f.HangT * 40) : 0);
                if (f.Star)
                {
                    double sz = r * StarK;
                    var m = Matrix.Identity;
                    m.Scale(.7 + .3 * Math.Cos(f.Tilt), 1);
                    m.Rotate(f.Rot);
                    m.Translate(x, f.Y);
                    dc.PushTransform(new MatrixTransform(m));
                    dc.DrawImage(StarSprites[ai], new Rect(-sz / 2, -sz / 2, sz, sz));
                    dc.Pop();
                }
                else
                {
                    // радиус округляем до 0,25 px — под каждый запечён свой спрайт (кеш), размер на экране в точности равен спрайту
                    int ri = Math.Max(2, (int)(r * 4 + .5));
                    var spr = DiscSprite(ri, ai, out double half);
                    dc.DrawImage(spr, new Rect(x - half, f.Y - half, half * 2, half * 2));
                }
            }
        }

        private static double SmoothStep(double a, double b, double x)
        {
            double t = Math.Clamp((x - a) / (b - a), 0, 1);
            return t * t * (3 - 2 * t);
        }

        // ---------- спрайты: диск с тенью на каждый радиус (шаг 0,25 px) × 16 уровней прозрачности, плюс звёздочка ----------
        private static readonly Dictionary<int, BitmapSource> DiscCache = new();
        private static BitmapSource[] StarSprites;
        private const double StarBaseR = 4.5, StarK = 2 * (StarBaseR + 1.6) / StarBaseR;

        /// <summary>Замороженная картинка диска радиуса ri/4 px с прозрачностью ai/15; half — половина стороны картинки в DIP.</summary>
        private static BitmapSource DiscSprite(int ri, int ai, out double half)
        {
            double r = ri / 4.0;
            half = r + 1.5 + .25 * r;
            int key = ri * 16 + ai;
            if (DiscCache.TryGetValue(key, out var bmp)) return bmp;
            const double scale = 3; // запекаем крупнее — края мягкие и без «лесенки»
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen())
            {
                dc.PushOpacity(ai / 15.0);
                // тёмное мягкое пятно: центр смещён вниз на 0,25 r, радиус r + 1,5, прозрачность .22 → 0
                var sh = new RadialGradientBrush(Color.FromArgb(56, 0, 0, 0), Color.FromArgb(0, 0, 0, 0));
                sh.Freeze();
                dc.DrawEllipse(sh, null, new Point(half, half + .25 * r), r + 1.5, r + 1.5);
                // сверху белый: 1 → .92 (на 0,55) → 0
                var g = new RadialGradientBrush();
                g.GradientStops.Add(new GradientStop(Color.FromArgb(255, 255, 255, 255), 0));
                g.GradientStops.Add(new GradientStop(Color.FromArgb(235, 255, 255, 255), 0.55));
                g.GradientStops.Add(new GradientStop(Color.FromArgb(0, 255, 255, 255), 1));
                g.Freeze();
                dc.DrawEllipse(g, null, new Point(half, half), r, r);
                dc.Pop();
            }
            int px = (int)Math.Ceiling(half * 2 * scale);
            var rt = new RenderTargetBitmap(px, px, 96 * scale, 96 * scale, PixelFormats.Pbgra32);
            rt.Render(dv);
            rt.Freeze();
            DiscCache[key] = rt;
            return rt;
        }

        private static void EnsureStarSprites()
        {
            if (StarSprites != null) return;
            var arr = new BitmapSource[16];
            double size = StarK * StarBaseR;
            const double scale = 3;
            for (int a = 0; a < 16; a++)
            {
                var dv = new DrawingVisual();
                using (var dc = dv.RenderOpen())
                {
                    dc.PushOpacity(a / 15.0);
                    DrawStar(dc, size / 2, StarBaseR);
                    dc.Pop();
                }
                int px = (int)Math.Ceiling(size * scale);
                var bmp = new RenderTargetBitmap(px, px, 96 * scale, 96 * scale, PixelFormats.Pbgra32);
                bmp.Render(dv);
                bmp.Freeze();
                arr[a] = bmp;
            }
            StarSprites = arr;
        }

        /// <summary>Шестилучевая звёздочка с веточками; под ней такая же тень.</summary>
        private static void DrawStar(DrawingContext dc, double c, double r)
        {
            var geo = new StreamGeometry();
            using (var ctx = geo.Open())
            {
                for (int i = 0; i < 6; i++)
                {
                    double a = i * Math.PI / 3;
                    var tip = new Point(c + r * Math.Cos(a), c + r * Math.Sin(a));
                    ctx.BeginFigure(new Point(c, c), false, false); ctx.LineTo(tip, true, false);
                    var mid = new Point(c + .55 * r * Math.Cos(a), c + .55 * r * Math.Sin(a));
                    foreach (var off in new[] { Math.PI / 3, -Math.PI / 3 })
                    {
                        ctx.BeginFigure(mid, false, false);
                        ctx.LineTo(new Point(mid.X + .3 * r * Math.Cos(a + off), mid.Y + .3 * r * Math.Sin(a + off)), true, false);
                    }
                }
            }
            geo.Freeze();
            var shadow = new Pen(new SolidColorBrush(Color.FromArgb(46, 0, 0, 0)), 2.4) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round };
            shadow.Freeze();
            dc.PushTransform(new TranslateTransform(0, 0.6));
            dc.DrawGeometry(null, shadow, geo);
            dc.Pop();
            var pen = new Pen(Brushes.White, 1.0) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round };
            pen.Freeze();
            dc.DrawGeometry(null, pen, geo);
            dc.DrawEllipse(Brushes.White, null, new Point(c, c), .8, .8);
        }
    }
}
