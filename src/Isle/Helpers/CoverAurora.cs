using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>
    /// Живой фон плеера: обложка, сильно увеличенная и размытая, в три слоя медленно вращается вокруг разных центров —
    /// цвета обложки плавно перетекают друг в друга (как фон текста в Spicy Lyrics). Считается на процессоре в маленькой
    /// картинке (96×54) и растягивается — размытие получается само, без BlurEffect. ~24 к/с, только пока виден и играет.
    /// </summary>
    public sealed class CoverAurora : Image
    {
        private const int W = 96, H = 54, S = 24;    // выход и размер сэмпла обложки
        private readonly WriteableBitmap _bmp = new(W, H, 96, 96, PixelFormats.Bgr32, null);
        private readonly int[] _px = new int[W * H];
        private float[] _src = new float[S * S * 3], _old;   // обложка (RGB 0..1) и прошлая — для плавной смены трека
        private double _t, _acc, _fade = 1, _ref, _lvl, _energy;
        private bool _subscribed;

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
            Unloaded += (_, __) => { if (_subscribed) { FrameClock.Tick -= OnFrame; _subscribed = false; } };
            Render();
        }

        /// <summary>Новая обложка — фон за ~1 с перетекает в её цвета.</summary>
        public void SetCover(BitmapSource cover)
        {
            var next = new float[S * S * 3];
            Fill(next, cover);
            _old = Mix();
            _src = next;
            _fade = 0;
            Sync();
            if (!_subscribed) Render();
        }

        private float[] Mix()
        {
            if (_old == null || _fade >= 1) return (float[])_src.Clone();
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
                    const int N = 5;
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
            bool want = IsVisible && (Playing || _fade < 1);
            if (want && !_subscribed) { FrameClock.Tick += OnFrame; _subscribed = true; }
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
            _t += dt * (0.7 + 2.2 * _energy + 0.8 * _lvl);
            if (_fade < 1) _fade = Math.Min(1, _fade + dt / 1.1);
            _acc += dt;
            if (_acc < 1 / 24.0) return;
            _acc = 0;
            Render();
            if (!Playing && _fade >= 1) Sync();
        }

        /// <summary>Билинейная выборка обложки с зеркальным повтором.</summary>
        private static void Sample(float[] s, double u, double v, out double r, out double g, out double b)
        {
            double x = Mirror(u) * (S - 1), y = Mirror(v) * (S - 1);
            int x0 = (int)x, y0 = (int)y, x1 = Math.Min(S - 1, x0 + 1), y1 = Math.Min(S - 1, y0 + 1);
            double fx = x - x0, fy = y - y0;
            int a = (y0 * S + x0) * 3, bb = (y0 * S + x1) * 3, c = (y1 * S + x0) * 3, d = (y1 * S + x1) * 3;
            double w00 = (1 - fx) * (1 - fy), w10 = fx * (1 - fy), w01 = (1 - fx) * fy, w11 = fx * fy;
            r = s[a] * w00 + s[bb] * w10 + s[c] * w01 + s[d] * w11;
            g = s[a + 1] * w00 + s[bb + 1] * w10 + s[c + 1] * w01 + s[d + 1] * w11;
            b = s[a + 2] * w00 + s[bb + 2] * w10 + s[c + 2] * w01 + s[d + 2] * w11;
        }

        private static double Mirror(double t)
        {
            t = Math.Abs(t) % 2;
            return t > 1 ? 2 - t : t;
        }

        // три слоя: центр вращения, масштаб (во сколько раз обложка больше кадра), скорость (рад/с), вклад
        private static readonly (double Cx, double Cy, double Scale, double Speed, double Weight)[] Layers =
        {
            (0.35, 0.40, 0.42, 0.09, 1.00),
            (0.70, 0.62, 0.36, -0.07, 0.55),
            (0.50, 0.30, 0.50, 0.05, 0.35),
        };

        private void Render()
        {
            var s = _fade < 1 && _old != null ? Mix() : _src;
            double aspect = (double)W / H;
            for (int y = 0; y < H; y++)
            {
                double v = (y + .5) / H;
                for (int x = 0; x < W; x++)
                {
                    double u = (x + .5) / W;
                    double R = 0, G = 0, B = 0;
                    for (int l = 0; l < Layers.Length; l++)
                    {
                        var L = Layers[l];
                        double dx = (u - L.Cx) * aspect, dy = v - L.Cy;
                        // CoverWarp: обложка закручена воронкой — ближе к центру слоя поворот сильнее
                        double rr = Math.Sqrt(dx * dx + dy * dy);
                        double twist = (1.1 + 0.9 * _energy) * Math.Exp(-rr * 1.6) * Math.Sin(_t * 0.13 + l);
                        double ang = _t * L.Speed + l * 2.1 + twist;
                        double ca = Math.Cos(ang), sa = Math.Sin(ang);
                        double zoom = 1 - 0.06 * _lvl;   // удар — кадр чуть приближается
                        // кадр «вырезан» из повёрнутой и увеличенной обложки + лёгкая волна, чтобы пятна текли, а не просто крутились
                        double su = .5 + (dx * ca - dy * sa) * L.Scale * zoom + .06 * Math.Sin(v * 3 + _t * .25 + l);
                        double sv = .5 + (dx * sa + dy * ca) * L.Scale * zoom + .06 * Math.Cos(u * 2.5 - _t * .2 + l);
                        Sample(s, su, sv, out double r, out double g, out double b);
                        if (l == 0) { R = r; G = g; B = b; continue; }
                        // следующий слой ложится поверх мягким плывущим пятном
                        double m = (.5 + .5 * Math.Sin(u * 3.1 + v * 2.3 + _t * .15 * (l + 1) + l * 1.7)) * L.Weight;
                        R += (r - R) * m; G += (g - G) * m; B += (b - B) * m;
                    }
                    // насыщенность чуть вверх, яркость вниз — чтобы белый текст читался на любом фоне
                    double lum = .3 * R + .59 * G + .11 * B;
                    R = lum + (R - lum) * 1.6; G = lum + (G - lum) * 1.6; B = lum + (B - lum) * 1.6;
                    const double k = .85;
                    int ri = (int)Math.Clamp(R * k * 255, 0, 255), gi = (int)Math.Clamp(G * k * 255, 0, 255), bi = (int)Math.Clamp(B * k * 255, 0, 255);
                    _px[y * W + x] = (ri << 16) | (gi << 8) | bi;
                }
            }
            _bmp.WritePixels(new Int32Rect(0, 0, W, H), _px, W * 4, 0);
        }
    }
}
