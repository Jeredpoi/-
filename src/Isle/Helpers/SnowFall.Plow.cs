// Бульдозер, который сгребает намёт с низа экрана (панели задач).
// Идея и рисунок машинки — по мотивам Desktop Snow (Tony Aldo, GPL-3.0, https://github.com/TonyAldo/desktop-snow):
// отвал сдвигает снег, в глубоком снегу машина замедляется, за собой оставляет тонкий слой, перед отвалом растёт горка.
// У нас за рулём Клоди, и, дочистив, бульдозер уезжает за правый край экрана вместе с горкой.
using System;
using System.Windows;
using System.Windows.Media;
using Isle.Services;

namespace Isle.Helpers
{
    public partial class SnowFall
    {
        private bool _plowing;
        private double _plowTravel, _plowMound, _plowLeft, _plowRight, _plowY, _plowWait = 60;
        private int _plowCleared;

        private static readonly Brush PlowOrange = Frozen(new SolidColorBrush(Color.FromRgb(223, 111, 48)));
        private static readonly Brush PlowAmber = Frozen(new SolidColorBrush(Color.FromRgb(255, 210, 94)));
        private static readonly Brush PlowTire = Frozen(new SolidColorBrush(Color.FromRgb(30, 43, 56)));
        private static readonly Brush PlowGlass = Frozen(new SolidColorBrush(Color.FromRgb(115, 190, 222)));
        private static readonly Brush PlowIce = Frozen(new SolidColorBrush(Color.FromArgb(225, 168, 209, 234)));
        private static readonly Brush PlowSnow = Frozen(new SolidColorBrush(Color.FromArgb(240, 255, 255, 255)));
        private static readonly Brush PlowShadow = Frozen(new SolidColorBrush(Color.FromArgb(46, 20, 30, 50)));
        private static readonly Brush ClaudeBody = Frozen(new SolidColorBrush(Color.FromRgb(217, 119, 87)));
        private static readonly Brush ClaudeEye = Frozen(new SolidColorBrush(Color.FromRgb(40, 28, 24)));
        private static readonly Geometry PlowBody = MakePoly((4, -18), (12, -21), (13, -30), (31, -30), (36, -20), (47, -19), (49, -12), (4, -12));
        private static readonly Geometry PlowWindow = MakePoly((16, -27), (29, -27), (33, -20), (16, -20));
        private static readonly Geometry PlowBlade = MakePoly((-9, -15), (-4, -16), (-2, -9), (1, -4), (4, -1), (-3, 0), (-7, -5));

        private static Geometry MakePoly(params (double X, double Y)[] p)
        {
            var g = new StreamGeometry();
            using (var c = g.Open())
            {
                c.BeginFigure(new Point(p[0].X, p[0].Y), true, true);
                for (int i = 1; i < p.Length; i++) c.LineTo(new Point(p[i].X, p[i].Y), false, true);
            }
            g.Freeze();
            return g;
        }

        /// <summary>Кадр бульдозера. Выезжает, когда намёт внизу набрался (или давно лежит), едет слева направо и уезжает за экран.</summary>
        private void UpdatePlow(double dt)
        {
            if (!_full) { _plowing = false; return; }
            var fl = _floor;
            if (!_plowing)
            {
                if (fl == null || fl.Depths == null) { _plowWait = Math.Min(_plowWait, 60); return; }
                double sum = 0;
                foreach (var d in fl.Depths) sum += d;
                double avg = sum / fl.Depths.Length;
                _plowWait -= dt;
                // глубоко намело — едем сразу; немного — раз в пару минут
                if (avg < fl.Max * 0.55 && (_plowWait > 0 || avg < 0.6)) return;
                _plowing = true; _plowTravel = 0; _plowMound = 0; _plowCleared = 0;
                _plowLeft = Math.Max(fl.Left, _spanL); _plowRight = Math.Min(fl.Left + fl.Width, _spanR); _plowY = _floorTop;
                Journal.Debug("snow", "бульдозер выехал (намёт в среднем " + avg.ToString("0.0") + " из " + fl.Max.ToString("0") + ")");
            }

            double width = _plowRight - _plowLeft;
            double blade = _plowLeft - 6 + _plowTravel;
            double res = 0;
            if (fl != null && fl.Depths != null)
            {
                double step = fl.Width / fl.Depths.Length;
                int ahead = Math.Clamp((int)((blade - fl.Left) / step) + 2, 0, fl.Depths.Length - 1);
                res = Math.Min(1, (fl.Depths[ahead] + _plowMound * .25) / 6.0);
                double removed = 0;
                // всё, что позади отвала, сгребаем: остаётся тонкая «пыль»
                while (_plowCleared < fl.Depths.Length && fl.Left + _plowCleared * step <= blade)
                {
                    double h = fl.Depths[_plowCleared];
                    double dust = Math.Min(h, .15 + .1 * (_plowCleared % 7) / 6.0);
                    fl.Depths[_plowCleared++] = dust;
                    removed += h - dust;
                }
                if (removed > 0) { fl.Dirty = true; fl.Settling = false; }
                _plowMound = Math.Min(22, _plowMound * Math.Exp(-dt * 1.2) + removed * .35);
                _plowY = _floorTop;
            }
            // в глубоком снегу — медленнее; за экраном горка уезжает вместе с ним
            _plowTravel += (170 - 90 * res) * dt;
            _fullRedraw = true;
            if (_plowTravel >= width + 90)
            {
                _plowing = false;
                _plowWait = 150 + _rnd.NextDouble() * 60;
                Journal.Debug("snow", "бульдозер уехал за экран");
            }
        }

        private void DrawPlow(DrawingContext dc)
        {
            if (!_plowing || double.IsNaN(_plowY)) return;
            double blade = _plowLeft - 6 + _plowTravel, y = _plowY;
            double x = blade - 56;
            dc.PushTransform(new TranslateTransform(x, y));
            dc.DrawEllipse(PlowShadow, null, new Point(30, -0.5), 28, 2.5);
            dc.DrawRectangle(PlowTire, null, new Rect(6, -14, 42, 5));
            dc.DrawGeometry(PlowOrange, null, PlowBody);
            dc.DrawGeometry(PlowGlass, null, PlowWindow);
            // Клоди за рулём: оранжевая голова с глазками в окне кабины, чуть покачивается на ходу
            double bob = Math.Sin(_plowTravel * 0.25) * 0.6;
            dc.DrawRoundedRectangle(ClaudeBody, null, new Rect(19, -26.5 + bob, 9, 7), 2.5, 2.5);
            dc.DrawRectangle(ClaudeEye, null, new Rect(21.5, -24.5 + bob, 1.2, 2));
            dc.DrawRectangle(ClaudeEye, null, new Rect(25, -24.5 + bob, 1.2, 2));
            dc.DrawRectangle(PlowTire, null, new Rect(11, -32, 22, 2));
            dc.DrawRectangle(PlowTire, null, new Rect(39, -25, 2, 7));
            // мигалка
            bool on = ((int)(_plowTravel / 14) & 1) == 0;
            dc.DrawRectangle(on ? PlowAmber : PlowOrange, null, new Rect(22, -34, 5, 2));
            dc.DrawRectangle(PlowSnow, null, new Rect(45, -18, 3, 2));
            DrawWheel(dc, 15, -8, 8, _plowTravel);
            DrawWheel(dc, 39, -6, 6, _plowTravel);
            dc.Pop();

            // отвал и горка снега перед ним
            dc.PushTransform(new TranslateTransform(blade, y));
            dc.DrawRectangle(PlowTire, null, new Rect(-11, -8, 7, 3));
            dc.DrawGeometry(PlowIce, null, PlowBlade);
            if (_plowMound >= .55)
            {
                double h = 2 + _plowMound * .65, wd = 5 + _plowMound * .94;
                var g = new StreamGeometry();
                using (var c = g.Open())
                {
                    c.BeginFigure(new Point(-1, 0), true, true);
                    c.BezierTo(new Point(1, -h * 1.5), new Point(wd * .45, -h), new Point(wd, 0), true, true);
                }
                g.Freeze();
                dc.DrawGeometry(PileFill, PileEdge, g);
                for (int i = 0; i < 5; i++)
                {
                    double ph = (_plowTravel * .031 + i * .23) % 1;
                    dc.DrawEllipse(PlowSnow, null, new Point(ph * (12 + i * 2), -5 - Math.Sin(ph * Math.PI) * h), .8, .8);
                }
            }
            dc.Pop();
        }

        private static void DrawWheel(DrawingContext dc, double x, double y, double r, double dist)
        {
            dc.DrawEllipse(PlowTire, null, new Point(x, y), r, r);
            dc.DrawEllipse(PlowIce, null, new Point(x, y), r * .53, r * .53);
            for (int i = 0; i < 4; i++)
            {
                double a = dist / r + i * Math.PI / 2;
                dc.DrawEllipse(PlowTire, null, new Point(x + r * .34 * Math.Cos(a), y + r * .34 * Math.Sin(a)), .7, .7);
            }
        }
    }
}
