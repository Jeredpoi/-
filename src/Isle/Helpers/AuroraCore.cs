using System;

namespace Isle.Helpers
{
    /// <summary>
    /// Чистый расчёт кадра живого фона (без WPF — считается в фоновом потоке). Всё, что не меняется от кадра к кадру
    /// (координаты пикселя, вес центра), посчитано один раз; буфер смешивания переиспользуется — аллокаций на кадр нет.
    /// </summary>
    internal sealed class AuroraCore
    {
        private readonly int W, H, S;
        private readonly double[] _u, _v, _cw;
        private readonly float[] _mix;
        public readonly int[] Px;

        public AuroraCore(int w, int h, int s)
        {
            W = w; H = h; S = s;
            Px = new int[w * h];
            _mix = new float[s * s * 3];
            _u = new double[w * h]; _v = new double[w * h]; _cw = new double[w * h];
            for (int y = 0; y < h; y++)
                for (int x = 0; x < w; x++)
                {
                    int i = y * w + x;
                    double u = (x + .5) / w, v = (y + .5) / h;
                    double cx = u - .5, cy = v - .5;
                    double cl = Math.Sqrt(cx * cx + cy * cy) / 0.7;
                    _u[i] = u; _v[i] = v;
                    _cw[i] = 1 - (cl >= 1 ? 1 : cl * cl * (3 - 2 * cl));      // в центре искажение сильнее
                }
        }

        /// <summary>Билинейная выборка обложки с зеркальным повтором.</summary>
        private void Sample(float[] s, double u, double v, out double r, out double g, out double b)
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

        // ---- Kawarp (better-lyrics/kawarp, MIT): размытая обложка + «domain warping» шумом симплекса ----

        private static double Mod289(double x) => x - Math.Floor(x / 289.0) * 289.0;
        private static double Permute(double x) => Mod289((x * 34.0 + 1.0) * x);

        /// <summary>2D-шум симплекса (как snoise в шейдере Kawarp), −1..1.</summary>
        private static double Snoise(double vx, double vy)
        {
            const double Cx = 0.211324865405187, Cy = 0.366025403784439, Cz = -0.577350269189626, Cw = 0.024390243902439;
            double s = (vx + vy) * Cy;
            double ix = Math.Floor(vx + s), iy = Math.Floor(vy + s);
            double t = (ix + iy) * Cx;
            double x0 = vx - ix + t, y0 = vy - iy + t;
            double i1x = x0 > y0 ? 1 : 0, i1y = x0 > y0 ? 0 : 1;
            double x1 = x0 + Cx - i1x, y1 = y0 + Cx - i1y;
            double x2 = x0 + Cz, y2 = y0 + Cz;
            ix = Mod289(ix); iy = Mod289(iy);
            double p0 = Permute(Permute(iy) + ix), p1 = Permute(Permute(iy + i1y) + ix + i1x), p2 = Permute(Permute(iy + 1) + ix + 1);
            double m0 = Math.Max(0.5 - (x0 * x0 + y0 * y0), 0), m1 = Math.Max(0.5 - (x1 * x1 + y1 * y1), 0), m2 = Math.Max(0.5 - (x2 * x2 + y2 * y2), 0);
            m0 *= m0; m0 *= m0; m1 *= m1; m1 *= m1; m2 *= m2; m2 *= m2;
            double G(double p, double m, double x, double y)
            {
                double fx = 2.0 * (p * Cw - Math.Floor(p * Cw)) - 1.0;
                double h = Math.Abs(fx) - 0.5, a0 = fx - Math.Floor(fx + 0.5);
                m *= 1.79284291400159 - 0.85373472095314 * (a0 * a0 + h * h);
                return m * (a0 * x + h * y);
            }
            return 130.0 * (G(p0, m0, x0, y0) + G(p1, m1, x1, y1) + G(p2, m2, x2, y2));
        }

        public void Render(float[] src, float[] old, double fade, double tt, double warp)
        {
            var s = src;
            if (fade < 1 && old != null)
            {
                float k0 = (float)fade;
                for (int i = 0; i < _mix.Length; i++) _mix[i] = old[i] + (src[i] - old[i]) * k0;
                s = _mix;
            }
            double t = tt * 0.05;
            double t7 = t * .7, t8 = t * .8, t5 = t * .5, t12 = t * 1.2, t11 = t * 1.1;
            for (int i = 0; i < Px.Length; i++)
            {
                double u = _u[i], v = _v[i];
                // крупные медленные пятна + средние детали — два слоя шума, как у Kawarp
                double n1 = Snoise(u * .35 + t, v * .35 + t7);
                double n2 = Snoise(u * .35 - t8 + 50, v * .35 + t5 + 50);
                double n3 = Snoise(u * .9 + t12 + 100, v * .9 - t);
                double n4 = Snoise(u * .9 - t, v * .9 + t11 + 100);
                double k = _cw[i] * warp;
                double su = Math.Clamp(u + (n1 * .65 + n3 * .35) * k, 0, 1);
                double sv = Math.Clamp(v + (n2 * .65 + n4 * .35) * k, 0, 1);
                Sample(s, su, sv, out double R, out double G, out double B);
                // насыщенность ×1.5 (как в Kawarp) и лёгкое затемнение под белый текст
                double lum = .299 * R + .587 * G + .114 * B;
                R = lum + (R - lum) * 1.5; G = lum + (G - lum) * 1.5; B = lum + (B - lum) * 1.5;
                const double dim = .88;
                int ri = (int)Math.Clamp(R * dim * 255, 0, 255), gi = (int)Math.Clamp(G * dim * 255, 0, 255), bi = (int)Math.Clamp(B * dim * 255, 0, 255);
                Px[i] = (ri << 16) | (gi << 8) | bi;
            }
        }
    }
}
