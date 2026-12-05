using System;
using System.Diagnostics;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>
    /// Живой фон плеера (алгоритм Kawarp — better-lyrics/kawarp, MIT): обложка, сильно увеличенная и размытая, в три слоя медленно вращается вокруг разных центров —
    /// цвета обложки плавно перетекают друг в друга (как фон текста в Spicy Lyrics). Считается на процессоре в маленькой
    /// картинке (64×36) в фоновом потоке и растягивается — размытие получается само, без BlurEffect. 20 к/с, только пока виден и играет;
    /// UI-поток лишь копирует готовые пиксели (WritePixels).
    /// </summary>
    public sealed class CoverAurora : Image
    {
        private const int W = 64, H = 36, S = 24;    // выход и размер сэмпла обложки
        private readonly WriteableBitmap _bmp = new(W, H, 96, 96, PixelFormats.Bgr32, null);
        private readonly AuroraCore _core = new(W, H, S);   // расчёт кадра (фоновый поток)
        private const double Step = 1 / 20.0;               // период кадров фона, с
        private float[] _src = new float[S * S * 3], _old;   // обложка (RGB 0..1) и прошлая — для плавной смены трека
        private double _t, _acc, _fade = 1, _ref, _lvl, _energy, _warp = 1;
        private bool _subscribed;
        private int _busy;                                   // 1 — кадр считается/ждёт записи, новый не запускаем
        private double _msSum; private int _msN; private long _logAt;   // статистика для журнала

        /// <summary>Играет ли музыка: на паузе фон замирает (не тратим кадры).</summary>
        public bool Playing
        {
            get => _playing;
            set { if (_playing == value) return; _playing = value; Sync(); }
        }
        private bool _playing = true;

        public CoverAurora()
        {
            Source = _bmp;
            Stretch = Stretch.Fill;
            IsHitTestVisible = false;
            RenderOptions.SetBitmapScalingMode(this, BitmapScalingMode.Linear);
            Fill(_src, null);
            IsVisibleChanged += (_, __) => Sync();
            Loaded += (_, __) => Sync();
            Unloaded += (_, __) => Sync();   // IsLoaded уже false — отпишется от общего такта, ссылок на себя не оставит
            _core.Render(_src, null, 1, 0, 1);
            _bmp.WritePixels(new Int32Rect(0, 0, W, H), _core.Px, W * 4, 0);
        }

        /// <summary>Новая обложка — фон за ~1 с перетекает в её цвета.</summary>
        public void SetCover(BitmapSource cover)
        {
            var next = new float[S * S * 3];
            Fill(next, cover);
            _old = _fade < 1 && _old != null ? Mixed() : _src;   // прошлая обложка неизменна — копировать не нужно
            _src = next;
            _fade = 0;
            Sync();
            if (!_subscribed) Kick(true);
        }

        /// <summary>Смесь прошлой и текущей обложки на момент смены (редко — только при смене трека посреди перетекания).</summary>
        private float[] Mixed()
        {
            var m = new float[_src.Length];
            float k = (float)_fade;
            for (int i = 0; i < m.Length; i++) m[i] = _old[i] + (_src[i] - _old[i]) * k;
            return m;
        }

        private static void Fill(float[] dst, BitmapSource cover)
        {
            try
            {
                if (cover != null && cover.PixelWidth > 0 && cover.PixelHeight > 0)
                {
                    // сначала 5×5 (остаются только крупные цветовые пятна), потом плавно растягиваем до S×S
                    const int N = 8;
                    var small = new TransformedBitmap(cover, new ScaleTransform((double)N / cover.PixelWidth, (double)N / cover.PixelHeight));
                    var px = ScreenTools.Bgra(small, out int w, out int h);
                    if (w >= N && h >= N)
                    {
                        for (int y = 0; y < S; y++)
                            for (int x = 0; x < S; x++)
                            {
                                double fx = x / (double)(S - 1) * (N - 1), fy = y / (double)(S - 1) * (N - 1);
                                int x0 = Math.Min(N - 2, (int)fx), y0 = Math.Min(N - 2, (int)fy);
                                double kx = fx - x0, ky = fy - y0;
                                kx = kx * kx * (3 - 2 * kx); ky = ky * ky * (3 - 2 * ky);
                                int o = (y * S + x) * 3;
                                for (int c = 0; c < 3; c++)
                                {
                                    int ch = 2 - c; // BGRA → RGB
                                    double a = px[(y0 * w + x0) * 4 + ch], b = px[(y0 * w + x0 + 1) * 4 + ch];
                                    double cc = px[((y0 + 1) * w + x0) * 4 + ch], d = px[((y0 + 1) * w + x0 + 1) * 4 + ch];
                                    dst[o + c] = (float)(((a * (1 - kx) + b * kx) * (1 - ky) + (cc * (1 - kx) + d * kx) * ky) / 255.0);
                                }
                                // тёмные места чуть подтягиваем к сине-серому (tint Kawarp) — без чёрных провалов
                                double l = .299 * dst[o] + .587 * dst[o + 1] + .114 * dst[o + 2];
                                double dm = 1 - Math.Clamp(l / .5, 0, 1); dm = dm * dm * (3 - 2 * dm);
                                double ti = dm * .15;
                                dst[o] += (float)((.157 - dst[o]) * ti); dst[o + 1] += (float)((.157 - dst[o + 1]) * ti); dst[o + 2] += (float)((.235 - dst[o + 2]) * ti);
                            }
                        return;
                    }
                }
            }
            catch { }
            // нет обложки — фирменные розовый, синий и оранжевый пятнами
            for (int y = 0; y < S; y++)
                for (int x = 0; x < S; x++)
                {
                    int o = (y * S + x) * 3;
                    double u = x / (double)S, v = y / (double)S;
                    double a = Math.Exp(-((u - .25) * (u - .25) + (v - .3) * (v - .3)) * 6), b = Math.Exp(-((u - .75) * (u - .75) + (v - .7) * (v - .7)) * 6), c = Math.Exp(-((u - .8) * (u - .8) + (v - .2) * (v - .2)) * 8);
                    double sum = a + b + c + .05;
                    dst[o] = (float)((a * .91 + b * .36 + c * 1.0) / sum);
                    dst[o + 1] = (float)((a * .33 + b * .48 + c * .61) / sum);
                    dst[o + 2] = (float)((a * .74 + b * 1.0 + c * .37) / sum);
                }
        }

        private void Sync()
        {
            bool want = IsLoaded && IsVisible && (Playing || _fade < 1);
            if (want && !_subscribed) { FrameClock.Tick += OnFrame; _subscribed = true; _acc = Step; _msSum = 0; _msN = 0; _logAt = Stopwatch.GetTimestamp(); }
            else if (!want && _subscribed) { FrameClock.Tick -= OnFrame; _subscribed = false; }
        }

        private void OnFrame(double dt)
        {
            if (FrameClock.Hidden) return;
            dt = Math.Min(dt, 0.1);
            // в такт музыке: громче — крутится быстрее и сильнее закручивается, на ударе чуть «вздыхает»
            double pk = Playing ? AppHost.Audio?.Peak ?? 0 : 0;
            _ref = Math.Max(pk, _ref * 0.99);
            double lvl = pk < 0.003 ? 0 : Math.Clamp(pk / Math.Max(_ref, 0.02), 0, 1);
            _lvl += (lvl - _lvl) * (1 - Math.Exp(-dt / (lvl > _lvl ? 0.06 : 0.35)));
            _energy += (_lvl - _energy) * (1 - Math.Exp(-dt / 2.5));
            _t += dt * (1 + 1.2 * _energy + 0.6 * _lvl);
            _warp = 1 + 0.15 * _lvl;
            if (_fade < 1) _fade = Math.Min(1, _fade + dt / 1.1);
            _acc += dt;
            if (_acc < Step) return;
            _acc = 0;
            Kick(false);
            if (!Playing && _fade >= 1) Sync();
        }

        /// <summary>Запускает расчёт кадра в пуле потоков; готовые пиксели UI-поток только копирует в картинку.</summary>
        private void Kick(bool sync)
        {
            if (System.Threading.Interlocked.Exchange(ref _busy, 1) == 1) return;   // прошлый кадр ещё не готов — пропускаем
            var src = _src; var old = _fade < 1 ? _old : null; double fade = _fade, t = _t, warp = _warp;
            void Calc()
            {
                long t0 = Stopwatch.GetTimestamp();
                try { _core.Render(src, old, fade, t, warp); }
                catch { _busy = 0; return; }
                double ms = (Stopwatch.GetTimestamp() - t0) * 1000.0 / Stopwatch.Frequency;
                Dispatcher.BeginInvoke(new Action(() =>
                {
                    try { _bmp.WritePixels(new Int32Rect(0, 0, W, H), _core.Px, W * 4, 0); }
                    finally { _busy = 0; }
                    if (!_subscribed) return;
                    _msSum += ms; _msN++;
                    if (Stopwatch.GetTimestamp() - _logAt > 10 * Stopwatch.Frequency)
                    {
                        Journal.Debug("render", "живой фон: " + Math.Round(_msSum / Math.Max(1, _msN), 2) + " мс на кадр (расчёт), " + _msN + " кадров за 10 с");
                        _msSum = 0; _msN = 0; _logAt = Stopwatch.GetTimestamp();
                    }
                }), System.Windows.Threading.DispatcherPriority.Render);
            }
            if (sync) Calc(); else Task.Run(Calc);
        }
    }
}
