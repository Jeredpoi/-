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

        private readonly System.Collections.Generic.List<WindowLedge> _plowRoute = new();
        private int _plowIdx;
        private WindowLedge _plowTrack;

        private static double Avg(double[] d) { double s = 0; foreach (var v in d) s += v; return d.Length > 0 ? s / d.Length : 0; }

        /// <summary>
        /// Кадр бульдозера. Выезжает, когда снега набралось (или он давно лежит): объезжает по очереди окна со снегом
        /// (сверху вниз), потом низ экрана — и уезжает за правый край.
        /// </summary>
        private void UpdatePlow(double dt)
        {
            if (!_full) { _plowing = false; _plowTrack = null; return; }
            if (!_plowing)
            {
                bool any = _floor != null && HasDepth(_floor.Depths) || _ledges.Exists(l => HasDepth(l.Depths));
                if (!any) { _plowWait = Math.Min(_plowWait, 60); return; }
                _plowWait -= dt;
                bool deep = _floor != null && Avg(_floor.Depths) >= _floor.Max * 0.55;
                if (!deep && _plowWait > 0) return;
                _plowRoute.Clear();
                foreach (var l in _ledges) if (Avg(l.Depths) > 0.4) _plowRoute.Add(l);
                _plowRoute.Sort((x, y) => x.Top.CompareTo(y.Top));
                if (_floor != null) _plowRoute.Add(_floor);
                if (_plowRoute.Count == 0) { _plowWait = 60; return; }
                _plowing = true; _plowIdx = -1; NextTrack();
                Journal.Debug("snow", "бульдозер выехал: окон " + (_plowRoute.Count - (_floor != null ? 1 : 0)) + (_floor != null ? " + низ экрана" : ""));
            }
            var fl = _plowTrack;
            // окно закрыли/убрали, пока ехали — к следующему
            if (fl == null || fl.Depths == null || (fl != _floor && !_ledges.Contains(fl))) { NextTrack(); return; }
            bool last = _plowIdx == _plowRoute.Count - 1;
            _plowLeft = fl == _floor ? Math.Max(fl.Left, _spanL) : fl.Left;
            _plowRight = fl == _floor ? Math.Min(fl.Left + fl.Width, _spanR) : fl.Left + fl.Width;
            _plowY = fl == _floor ? _floorTop : fl.Top;
            double width = _plowRight - _plowLeft;
            double blade = _plowLeft - 6 + _plowTravel;
            double step = fl.Width / fl.Depths.Length;
            int ahead = Math.Clamp((int)((blade - fl.Left) / step) + 2, 0, fl.Depths.Length - 1);
            double res = Math.Min(1, (fl.Depths[ahead] + _plowMound * .25) / Math.Max(4, fl.Max * 0.8));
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
            // в глубоком снегу — медленнее
            _plowTravel += (170 - 90 * res) * dt;
            _fullRedraw = true;
            // на окне — доехал до края и к следующему; с низа экрана уезжает за правый край вместе с горкой
            if (_plowTravel >= width + (last && fl == _floor ? 90 : 60)) NextTrack();
        }

        private void NextTrack()
        {
            _plowIdx++;
            _plowTravel = 0; _plowMound = 0; _plowCleared = 0;
            if (_plowIdx >= _plowRoute.Count)
            {
                _plowing = false; _plowTrack = null; _plowRoute.Clear();
                _plowWait = 150 + _rnd.NextDouble() * 60;
                _fullRedraw = true;
                Journal.Debug("snow", "бульдозер уехал за экран");
                return;
            }
            _plowTrack = _plowRoute[_plowIdx];
        }

        private void DrawPlow(DrawingContext dc)
        {
            if (!_plowing || _plowTrack == null || double.IsNaN(_plowY)) return;
            double blade = _plowLeft - 6 + _plowTravel, y = _plowY;
            // на окне машинку видно только над его краем (въезжает и съезжает «из-за угла»)
            bool clip = _plowTrack != _floor;
            if (clip) dc.PushClip(new RectangleGeometry(new Rect(_plowLeft, y - 40, Math.Max(0, _plowRight - _plowLeft), 44)));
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
            if (clip) dc.Pop();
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
