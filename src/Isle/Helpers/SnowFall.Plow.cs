// Бульдозер, который сгребает снег с низа экрана (панели задач) и с верхних краёв окон.
// Идея и рисунок машинки — по мотивам Desktop Snow (Tony Aldo, GPL-3.0, https://github.com/TonyAldo/desktop-snow):
// отвал сдвигает снег, в глубоком снегу машина замедляется, за собой оставляет лёгкую пыль, перед отвалом растёт горка.
// У нас за рулём Клоди. Порядок: сначала низ экрана, потом окна (снизу вверх, как в оригинале), в конце уезжает за правый край.
// Едет и рисуется только по открытым участкам края (чужие окна сверху вырезают его из клипа), а снег убирает со всего края.
using System;
using System.Collections.Generic;
using System.Windows;
using System.Windows.Media;
using Isle.Services;

namespace Isle.Helpers
{
    public partial class SnowFall
    {
        private bool _plowing, _plowReq, _plowExit;
        private double _plowTravel, _plowMound, _plowWait = 60, _plowExitY, _plowExitVy;
        private bool _plowTipped; private double _plowTipY, _plowTipVy, _plowTipT;   // отвал прошёл правый край окна: машинка клюёт носом вниз и тает
        private int _plowIdx;
        // сгребание: _plowFrom — локальный x, с которого этот проезд начал убирать снег (0 — с начала края; на съезде — с места падения);
        // _plowClearX — до какого x (включительно, левый край ячейки) уже сгребли; _plowSnowT — «впереди был снег» (горка не тает)
        private double _plowFrom, _plowClearX = -1, _plowSnowT;
        // статистика проезда для журнала
        private int _plowCells; private double _plowRemoved, _plowSumBefore; private long _plowT0;
        private readonly List<WindowLedge> _plowRoute = new();
        private WindowLedge _plowTrack, _runway;      // _runway — «пустая» дорожка по низу экрана, когда намёта там ещё нет

        // кабина и цвета
        private const double PlowK = 1.4;             // общий масштаб машинки (4K и вообще крупнее)
        private static readonly Brush PlowOrange = Frozen(new SolidColorBrush(Color.FromRgb(223, 111, 48)));
        private static readonly Brush PlowAmber = Frozen(new SolidColorBrush(Color.FromRgb(255, 210, 94)));
        private static readonly Brush PlowTire = Frozen(new SolidColorBrush(Color.FromRgb(30, 43, 56)));
        private static readonly Brush PlowGlass = Frozen(new SolidColorBrush(Color.FromRgb(150, 208, 232)));
        private static readonly Brush PlowGlare = Frozen(new SolidColorBrush(Color.FromArgb(80, 255, 255, 255)));
        private static readonly Brush PlowIce = Frozen(new SolidColorBrush(Color.FromArgb(225, 168, 209, 234)));
        private static readonly Brush PlowSnow = Frozen(new SolidColorBrush(Color.FromArgb(240, 255, 255, 255)));
        private static readonly Brush PlowShadow = Frozen(new SolidColorBrush(Color.FromArgb(46, 20, 30, 50)));
        // Клоди — те же цвет и глазки, что у Character (оранжевый пиксельный дружок)
        private static readonly Brush ClaudeBody = Frozen(new SolidColorBrush(Color.FromRgb(0xE0, 0x7A, 0x5F)));
        private static readonly Brush ClaudeEye = Frozen(new SolidColorBrush(Color.FromRgb(40, 28, 24)));
        // тело — в координатах «отвал в нуле, кузов позади»: сдвиг на длину кузова
        private static readonly Transform PlowBodyShift = Frozen(new TranslateTransform(-56, 0));
        private static readonly Transform PlowScale = Frozen(new ScaleTransform(PlowK, PlowK));
        private static readonly Geometry PlowBody = MakePoly((4, -18), (10, -21), (11, -39), (33, -39), (39, -24), (47, -22), (49, -12), (4, -12));
        private static readonly Geometry PlowWindow = MakePoly((14, -36), (31, -36), (36, -25), (14, -25));
        private static readonly Geometry PlowGlareShape = MakePoly((15, -35), (21, -35), (17, -26), (15, -26));
        private static readonly Geometry PlowBlade = MakePoly((-9, -15), (-4, -16), (-2, -9), (1, -4), (4, -1), (-3, 0), (-7, -5));
        // горка перед отвалом: единичная фигура, растягивается ScaleTransform'ом (ширина × высота)
        private static readonly Geometry PlowMound = MakeMound();

        // переиспользуемые трансформы — в кадре ничего не создаём
        private readonly TranslateTransform _plowPos = new();
        private readonly ScaleTransform _moundScale = new();
        private Action<DrawingContext> _plowDrawCb;

        // кэш клипа по открытым участкам края (пересобирается только когда участки поменялись)
        private WindowLedge _clipFor;
        private List<(double A, double B)> _clipSpans;
        private double _clipWidth = -1;
        private Geometry _clipGeo;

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

        private static Geometry MakeMound()
        {
            var g = new StreamGeometry();
            using (var c = g.Open())
            {
                c.BeginFigure(new Point(0, 0), true, true);
                c.BezierTo(new Point(.05, -1.5), new Point(.45, -1), new Point(1, 0), true, true);
            }
            g.Freeze();
            return g;
        }

        private static double Avg(double[] d) { double s = 0; foreach (var v in d) s += v; return d.Length > 0 ? s / d.Length : 0; }

        // ---------- вызовы снаружи и хуки снега ----------

        /// <summary>Вызвать бульдозер вручную: сгребёт снег с низа экрана и с окон и уедет. Работает и в режиме «на весь экран», и под островом.</summary>
        public void ClearSnow()
        {
            if (_plowing) return;
            _plowReq = true;
            Sync();
        }

        internal Action<DrawingContext> PlowDrawer => _plowing ? (_plowDrawCb ??= DrawPlow) : null;
        internal double PlowY => _plowing && _plowTrack != null ? _plowTrack.Top + (_plowExit ? _plowExitY : 0) : double.NaN;

        private bool IsFloorLeg(WindowLedge l) => l != null && (ReferenceEquals(l, _floor) || ReferenceEquals(l, _runway));
        /// <summary>По этому краю сейчас едет бульдозер — снег на него не ложится, не осыпается и силуэт не пересобирается каждый кадр.</summary>
        private bool PlowBlocks(WindowLedge l) => _plowing && !_plowExit && _plowTrack != null && (ReferenceEquals(l, _plowTrack) || (ReferenceEquals(l, _floor) && ReferenceEquals(_plowTrack, _runway)));
        private bool PlowOnFloor => _plowing && !_plowExit && IsFloorLeg(_plowTrack);

        private void PlowAbort()
        {
            _plowing = false; _plowReq = false; _plowExit = false; _plowTrack = null; _runway = null; _plowRoute.Clear(); _plowMound = 0;
        }

        // ---------- маршрут ----------

        private sealed class TopDesc : IComparer<WindowLedge>
        {
            public static readonly TopDesc I = new();
            public int Compare(WindowLedge a, WindowLedge b) => b.Top.CompareTo(a.Top);
        }

        private static bool NeedsPlow(WindowLedge l)
        {
            if (l?.Depths == null) return false;
            foreach (double d in l.Depths) if (d > .7) return true;   // выше «пыли», которую оставляет бульдозер
            return false;
        }

        private bool BuildRoute(bool manual)
        {
            _plowRoute.Clear();
            _runway = null;
            bool haveFloor = !double.IsNaN(_floorTop) && _spanR - _spanL >= 20;
            if (haveFloor)
            {
                if (_floor != null && (manual || NeedsPlow(_floor))) _plowRoute.Add(_floor);
                else if (_floor == null && manual)
                {
                    _runway = new WindowLedge { Hwnd = IntPtr.Zero, Max = FloorMax };
                    Place(_runway, new Rect(_spanL, _floorTop, _spanR - _spanL, 1));
                    _plowRoute.Add(_runway);
                }
            }
            int first = _plowRoute.Count;
            foreach (var l in _ledges) if (NeedsPlow(l)) _plowRoute.Add(l);
            // окна — снизу вверх, как в оригинале
            if (_plowRoute.Count - first > 1) _plowRoute.Sort(first, _plowRoute.Count - first, TopDesc.I);
            return _plowRoute.Count > 0;
        }

        // ---------- кадр ----------

        /// <summary>
        /// Кадр бульдозера. Выезжает по запросу (ClearSnow) или сам — в режиме «на весь экран», когда снега набралось или он давно лежит.
        /// Сначала низ экрана, потом окна по очереди, потом уезжает за правый край.
        /// </summary>
        private void UpdatePlow(double dt)
        {
            if (!_plowing)
            {
                bool manual = _plowReq;
                if (!manual)
                {
                    if (!_full) return;
                    bool any = _floor != null && HasDepth(_floor.Depths) || _ledges.Exists(l => HasDepth(l.Depths));
                    if (!any) { _plowWait = Math.Min(_plowWait, 60); return; }
                    _plowWait -= dt;
                    bool deep = _floor != null && Avg(_floor.Depths) >= 9;   // средняя высота намёта ≥ 9 точек (потолок намёта — 36)
                    if (!deep && _plowWait > 0) return;
                }
                _plowReq = false;
                if (!BuildRoute(manual)) { _plowWait = 60; return; }
                _plowing = true; _plowExit = false; _plowIdx = -1; _plowTrack = null;
                NextTrack();
                Journal.Debug("snow", "бульдозер выехал" + (manual ? " (вручную)" : "") + ": пунктов " + _plowRoute.Count);
                if (!_plowing) return;
            }

            var fl = _plowTrack;
            // окно закрыли/убрали, пока ехали — к следующему
            if (fl == null || fl.Depths == null || (!IsFloorLeg(fl) && !_ledges.Contains(fl))) { NextTrack(); return; }
            _fullRedraw = true;
            if (ReferenceEquals(fl, _runway)) Place(_runway, new Rect(_spanL, _floorTop, _spanR - _spanL, 1));   // панель задач могла съехать

            double lo = Math.Max(0, _spanL - fl.Left), hi = Math.Min(fl.Width, _spanR - fl.Left);
            double end = Math.Max(0, hi - lo) + 6 + 90;     // отвал уехал за край, кузов и горка — тоже

            if (_plowExit)
            {
                // съехал с последнего окна, упал на низ экрана и уезжает за правый край — по пути сгребает и низ экрана
                _plowExitVy += 1500 * dt;
                _plowExitY = Math.Min(0, _plowExitY + _plowExitVy * dt);
                _plowTravel += 190 * dt;
                if (_plowExitY >= -4) PlowPass(fl, lo - 6 + _plowTravel, dt);
                if (_plowTravel >= end) { PlowFinish(fl, "съезд по низу экрана"); NextTrack(); }
                return;
            }

            double blade = lo - 6 + _plowTravel;           // локальный x отвала на крае
            int n = fl.Depths.Length;
            double step = fl.Width / n;
            int ahead = Math.Clamp((int)(blade / step) + 2, 0, n - 1);
            double res = Math.Min(1, (fl.Depths[ahead] + _plowMound * .25) / Math.Max(4, fl.Max * 0.8));
            // в глубоком снегу — медленнее; сквозь закрытые чужим окном участки пролетает быстро (там всё равно не видно)
            double speed = 190 - 100 * res;
            if (_plowTipped) speed = 150;                  // за краем окна — по инерции, пока падает
            else if (!InSpans(fl, blade)) speed *= 4;
            _plowTravel += speed * dt;
            blade = lo - 6 + _plowTravel;

            // всё, что позади отвала (и под его кромкой), сгребаем — с видимых и скрытых частей края одинаково; остаётся лёгкая пыль
            PlowPass(fl, blade, dt);

            // отвал дошёл до правого края окна: горка сразу ссыпается вниз комьями (а не «из пустоты», когда машинки уже не видно);
            // после последнего окна машинка тут же съезжает на низ экрана, иначе клюёт носом за край, падает и тает
            if (!IsFloorLeg(fl) && blade + 6 >= hi)
            {
                if (!_plowTipped)
                {
                    _plowTipped = true; _plowTipY = 0; _plowTipVy = 0; _plowTipT = 0;
                    DropMound(fl);   // горка падает вместе с ним
                    if (WillExitAfter(fl)) { PlowFinish(fl, null); NextTrack(); return; }
                }
                // съезжает с края и падает с ускорением, клюя носом; к концу падения тает (дальше — следующее окно)
                _plowTipT += dt;
                _plowTipVy += 1500 * dt; _plowTipY += _plowTipVy * dt;
                if (_plowTipT >= 0.8) { PlowFinish(fl, null); NextTrack(); }
                return;
            }

            if (_plowTravel >= end)
            {
                // доехали: ничего не должно остаться (в том числе за краем экрана и под чужими окнами)
                PlowFinish(fl, null);
                NextTrack();
            }
        }

        /// <summary>
        /// Сгрести всё до кромки отвала. Ячейка, которую отвал уже задел (её левый край ≤ кромки), убирается сразу.
        /// Индексы считаем по x, а не по счётчику: ширина края (и число ячеек) может поменяться на ходу — окно потянули, панель съехала.
        /// Каждый кадр заново «досыпаем пылью» всё позади отвала — всё, что туда насыпали осадка, оседание или комья, тут же убирается.
        /// Снег из свежих ячеек идёт в горку перед отвалом: она растёт, пока впереди есть снег, и только на пустом участке очень медленно тает.
        /// </summary>
        private void PlowPass(WindowLedge fl, double blade, double dt)
        {
            var d = fl.Depths; int n = d.Length;
            double step = fl.Width / n;
            double front = blade + 6;                       // кромка отвала (с лёгким запасом — под самим отвалом снег уже сдвинут)
            double removed = 0; bool any = false;
            if (front >= 0)
            {
                int first = Math.Clamp((int)Math.Floor(_plowFrom / step), 0, n);
                int last = Math.Min(n - 1, (int)Math.Floor(front / step) + 1); // +1 ячейка: под отвалом и интерполяция силуэта между центрами ячеек не оставляют островков; диапазон абсолютный (от старта до кромки), большой шаг за кадр ячейки не перепрыгивает
                for (int i = first; i <= last; i++)
                {
                    double h = d[i];
                    if (h <= 0) continue;
                    d[i] = 0; any = true; // до нуля, без «пыли»: после отвала остаётся чистый край
                    if (i * step > _plowClearX) { removed += h; _plowCells++; }
                }
                if (front > _plowClearX) _plowClearX = front;
            }
            if (any) { fl.Dirty = true; fl.Settling = false; }
            _plowRemoved += removed;
            if (removed > .01) _plowSnowT = .6;
            _plowMound = Math.Min(40, _plowMound + removed * .15);
            if (_plowSnowT > 0) _plowSnowT -= dt;
            else _plowMound *= Math.Exp(-dt * .08);          // пустой участок — горка едва-едва оседает
        }

        /// <summary>Доехали до конца края: подчищаем всё, что осталось (за краем экрана, под окнами), и пишем итог проезда в журнал.</summary>
        private void PlowFinish(WindowLedge fl, string kindOverride)
        {
            var d = fl.Depths; int n = d.Length;
            double step = fl.Width / n;
            int first = Math.Clamp((int)Math.Floor(_plowFrom / step), 0, n);
            for (int i = first; i < n; i++)
            {
                double h = d[i];
                if (h <= 0) continue;
                d[i] = 0;
                if (i * step > _plowClearX) { _plowRemoved += h; _plowCells++; }
            }
            _plowClearX = double.MaxValue;
            fl.Dirty = true; fl.Settling = false; _capIn = 0;
            _floorRedraw = true; _pilesPending = true; // итог проезда — сразу в перерисовку слоёв
            double rest = 0, mx = 0;
            foreach (double h in d) { rest += h; if (h > mx) mx = h; }
            double sec = (System.Diagnostics.Stopwatch.GetTimestamp() - _plowT0) / (double)System.Diagnostics.Stopwatch.Frequency;
            Journal.Debug("snow", $"бульдозер: {kindOverride ?? PlowKind(fl)} — проезд закончен за {sec:0.0} с, ячеек убрано {_plowCells} из {n}, снято {_plowRemoved:0.#}, "
                + $"осталось: сумма высот {rest:0.#}, макс {mx:0.00}");
        }

        private string PlowKind(WindowLedge l) => ReferenceEquals(l, _runway) ? "низ экрана (пустая дорожка)" : ReferenceEquals(l, _floor) ? "низ экрана" : "окно 0x" + l.Hwnd.ToString("X");

        private void PlowLogStart(WindowLedge l, string kind)
        {
            if (l.Depths == null) return;
            _plowCells = 0; _plowRemoved = 0; _plowT0 = System.Diagnostics.Stopwatch.GetTimestamp();
            double sum = 0, mx = 0;
            foreach (double h in l.Depths) { sum += h; if (h > mx) mx = h; }
            _plowSumBefore = sum;
            Journal.Debug("snow", $"бульдозер: заезд — {kind ?? PlowKind(l)}, ширина {l.Width:0} т., ячеек {l.Depths.Length}, сумма высот {sum:0.#}, макс {mx:0.0}");
        }


        private static bool InSpans(WindowLedge l, double x)
        {
            if (l.Spans == null) return true;
            foreach (var (a, b) in l.Spans) if (x >= a - 8 && x <= b + 8) return true;
            return false;
        }

        private void NextTrack()
        {
            var prev = _plowTrack;
            bool wasExit = _plowExit;
            // горка не пропадает на краю окна — скатывается вниз комьями (на съезде за экран уезжает вместе с бульдозером)
            if (prev != null && !wasExit && !IsFloorLeg(prev)) DropMound(prev);
            _plowTipped = false; _plowTipY = 0; _plowTipVy = 0; _plowTipT = 0;
            _plowTravel = 0; _plowFrom = 0; _plowClearX = -1; _plowSnowT = 0; _plowMound = 0;
            _plowIdx++;
            // пока чистил окна, низ экрана снова присыпало — проходим его целиком, а не только правее места съезда с окна
            if (!wasExit && _plowIdx >= _plowRoute.Count && prev != null && !IsFloorLeg(prev) && _floor != null && NeedsPlow(_floor))
                _plowRoute.Add(_floor);
            if (!wasExit && _plowIdx >= _plowRoute.Count)
            {
                if (prev != null && !IsFloorLeg(prev) && TryStartExit(prev)) return;
                EndPlow();
                return;
            }
            if (wasExit) { EndPlow(); return; }
            _plowTrack = _plowRoute[_plowIdx];
            PlowLogStart(_plowTrack, null);
        }

        /// <summary>Горка перед отвалом на краю окна ссыпается вниз комьями.</summary>
        private void DropMound(WindowLedge win)
        {
            if (_plowMound > .55)
            {
                double right = win.Left + Math.Min(win.Width, Math.Max(0, _spanR - win.Left));
                SpawnClumps(right, win.Top - 4, 6, Math.Clamp(_plowMound * .2, .4, 5), 80, -25, win.Hwnd, 1.2, 2.6);
            }
            _plowMound = 0;
        }

        /// <summary>Это окно — последнее в маршруте, и после него бульдозер съедет на низ экрана (а не начнёт низ заново слева).</summary>
        private bool WillExitAfter(WindowLedge win)
        {
            if (_plowIdx + 1 < _plowRoute.Count) return false;
            if (_floor != null && NeedsPlow(_floor)) return false;   // низ снова засыпало — его пройдут целиком
            var floor = _floor ?? _runway;
            if (double.IsNaN(_floorTop) || floor == null) return false;
            double winRight = win.Left + Math.Min(win.Width, Math.Max(0, _spanR - win.Left));
            return winRight <= _spanR - 150;
        }

        /// <summary>После последнего окна: съезжает с его правого края, падает на низ экрана и уезжает вправо.</summary>
        private bool TryStartExit(WindowLedge win)
        {
            var floor = _floor ?? _runway;
            if (double.IsNaN(_floorTop) || floor == null) return false;
            double winRight = win.Left + Math.Min(win.Width, Math.Max(0, _spanR - win.Left));
            if (winRight > _spanR - 150) return false;      // и так у самого края — просто уехал
            _plowExit = true;
            _plowTrack = floor;
            _plowTravel = Math.Max(0, winRight + 6 - floor.Left - Math.Max(0, _spanL - floor.Left));
            _plowExitY = win.Top - _floorTop;
            _plowExitVy = 0;
            _plowFrom = Math.Max(0, winRight - floor.Left);   // низ экрана левее места съезда не трогаем — его уже сгребали в начале
            _plowClearX = _plowFrom - 1;
            PlowLogStart(floor, "съезд по низу экрана");
            return true;
        }

        private void EndPlow()
        {
            _plowing = false; _plowExit = false; _plowTrack = null; _runway = null; _plowRoute.Clear(); _plowMound = 0;
            _plowWait = 150 + _rnd.NextDouble() * 60;
            _fullRedraw = true;
            Journal.Debug("snow", "бульдозер уехал за экран");
        }

        // ---------- рисунок ----------

        /// <summary>Клип «только открытые участки края» — в локальных координатах края; пересобирается, когда участки поменялись.</summary>
        private Geometry ClipFor(WindowLedge l)
        {
            if (ReferenceEquals(_clipFor, l) && Math.Abs(_clipWidth - l.Width) < .4 && SameSpans(_clipSpans, l.Spans) && _clipGeo != null) return _clipGeo;
            var g = new StreamGeometry();
            using (var c = g.Open())
            {
                void Box(double a, double b)
                {
                    if (b - a < .5) return;
                    c.BeginFigure(new Point(a, -120), true, true);
                    c.LineTo(new Point(b, -120), false, false);
                    c.LineTo(new Point(b, 8), false, false);
                    c.LineTo(new Point(a, 8), false, false);
                }
                if (l.Spans == null) Box(0, l.Width);
                else foreach (var (a, b) in l.Spans) Box(Math.Max(0, a), Math.Min(l.Width, b));
            }
            g.Freeze();
            _clipFor = l; _clipWidth = l.Width;
            _clipSpans = l.Spans == null ? null : new List<(double A, double B)>(l.Spans);
            _clipGeo = g;
            return g;
        }

        private void DrawPlow(DrawingContext dc)
        {
            var fl = _plowTrack;
            if (!_plowing || fl == null) return;
            double lo = Math.Max(0, _spanL - fl.Left);
            double blade = lo - 6 + _plowTravel, y = _plowExit ? _plowExitY : 0;
            // на окне машинку видно только над открытыми участками его края (въезжает и съезжает «из-за угла», прячется за окнами выше)
            bool clip = !IsFloorLeg(fl) && !_plowExit && !_plowTipped;
            dc.PushTransform(fl.At);
            if (clip) dc.PushClip(ClipFor(fl));
            bool tip = _plowTipped && !_plowExit;
            if (tip)
            {
                // за краем окна: нос вниз, падает и тает
                double hi = Math.Min(fl.Width, _spanR - fl.Left);
                dc.PushOpacity(Math.Clamp(1 - (_plowTipT - .4) / .4, 0, 1));
                dc.PushTransform(new RotateTransform(Math.Min(55, _plowTipT * 110), hi, 0));
                y += _plowTipY;
            }
            _plowPos.X = blade; _plowPos.Y = y;
            dc.PushTransform(_plowPos);
            dc.PushTransform(PlowScale);

            // кузов (позади отвала)
            dc.PushTransform(PlowBodyShift);
            dc.DrawEllipse(PlowShadow, null, new Point(30, -0.5), 28, 2.5);
            dc.DrawRectangle(PlowTire, null, new Rect(6, -14, 42, 5));
            dc.DrawGeometry(PlowOrange, null, PlowBody);
            // большая кабина: стекло, внутри — Клоди (пиксельный оранжевый дружок с глазками), руки на панели
            dc.DrawGeometry(PlowGlass, null, PlowWindow);
            double bob = Math.Sin(_plowTravel * 0.12) * 0.6, u = 1.2, x0 = 14.8, y0 = -34.2 + bob;
            dc.DrawRectangle(ClaudeBody, null, new Rect(x0 + 2 * u, y0, 9 * u, 6 * u));          // голова-тело
            dc.DrawRectangle(ClaudeBody, null, new Rect(x0, y0 + 4 * u, 13 * u, 2 * u));         // ручки по бокам
            dc.DrawRectangle(ClaudeEye, null, new Rect(x0 + 4 * u, y0 + 2 * u, 1.6, 2.6));       // глазки 1×2
            dc.DrawRectangle(ClaudeEye, null, new Rect(x0 + 8 * u, y0 + 2 * u, 1.6, 2.6));
            dc.DrawRectangle(PlowTire, null, new Rect(13, -27.2, 24, 2.6));                       // приборная панель закрывает низ
            dc.DrawGeometry(PlowGlare, null, PlowGlareShape);                                    // блик на стекле
            dc.DrawRectangle(PlowTire, null, new Rect(9, -41, 28, 2.2));                          // крыша
            dc.DrawRectangle(PlowTire, null, new Rect(41, -31, 2, 9));                            // труба
            bool on = ((int)(_plowTravel / 14) & 1) == 0;
            dc.DrawRectangle(on ? PlowAmber : PlowOrange, null, new Rect(21, -44, 6, 2.6));       // мигалка
            dc.DrawRectangle(PlowSnow, null, new Rect(45, -18, 3, 2));
            DrawWheel(dc, 15, -8, 8, _plowTravel);
            DrawWheel(dc, 39, -6, 6, _plowTravel);
            dc.Pop();

            // отвал и снежный ком перед ним
            dc.DrawRectangle(PlowTire, null, new Rect(-11, -8, 7, 3));
            dc.DrawGeometry(PlowIce, null, PlowBlade);
            if (_plowMound >= .55)
            {
                double h = 2 + _plowMound * .65, wd = 5 + _plowMound * .94;
                _moundScale.ScaleX = wd; _moundScale.ScaleY = h;
                dc.PushTransform(_moundScale);
                dc.DrawGeometry(PileFill, null, PlowMound);
                dc.Pop();
                // ком катится: белый шар растёт вместе с грудой, на нём крутятся вмятинки
                double r = 2.5 + _plowMound * .34, cx = 2 + r * .7, cy = -r;
                dc.DrawEllipse(PlowSnow, PileEdge, new Point(cx, cy), r, r);
                double ang = _plowTravel * PlowK / r;
                for (int i = 0; i < 3; i++)
                {
                    double a = ang + i * 2.1;
                    dc.DrawEllipse(PlowIce, null, new Point(cx + r * .5 * Math.Cos(a), cy + r * .5 * Math.Sin(a)), r * .16, r * .16);
                }
                for (int i = 0; i < 5; i++)
                {
                    double ph = (_plowTravel * .031 + i * .23) % 1;
                    dc.DrawEllipse(PlowSnow, null, new Point(ph * (12 + i * 2), -5 - Math.Sin(ph * Math.PI) * h), .8, .8);
                }
            }
            dc.Pop(); dc.Pop();                       // масштаб, позиция
            if (tip) { dc.Pop(); dc.Pop(); }          // наклон, прозрачность
            if (clip) dc.Pop();                       // клип
            dc.Pop();                                 // край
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
