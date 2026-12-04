using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;

namespace Isle.Helpers
{
    /// <summary>Комок снега, сорвавшийся с окна: летит с инерцией окна (или курсора), падает и оседает на окне ниже.</summary>
    internal struct SnowClump
    {
        public double X, Y, Vx, Vy, R, Age;
        public IntPtr From; // с какого окна сорвался — на него же сразу обратно не оседает
    }

    /// <summary>
    /// Сугробы на верхних краях окон под чёлкой.
    ///  • Окна со снегом отслеживаются каждый кадр: снег едет вместе с окном, а не висит на старом месте.
    ///  • Быстрое движение, рывок или окно вниз — снег слетает комьями с инерцией окна и падает до низа экрана
    ///    (комья рисует отдельный прозрачный слой во всю высоту экрана), по пути оседая на окнах ниже.
    ///  • Окно закрыли, свернули или спрятали — весь снег с него осыпается.
    ///  • Курсор, проведённый по сугробу, сдувает снег облачком по направлению движения.
    ///  • Окно частично закрыто другим окном — снег на закрытой части не рисуется и туда не падает.
    ///  • Снегопад кончился — сугробы медленно тают (~10 мин), после чего снег перестаёт тратить кадры.
    /// Все координаты — в точках элемента SnowFall (он на всё окно острова).
    /// </summary>
    public partial class SnowFall
    {
        private sealed class WindowLedge
        {
            public IntPtr Hwnd;
            public double Left, Top, Width;       // верхний край окна в координатах элемента
            public double[] Depths;               // высота снега по ячейкам, точек
            public bool[] Visible;                // ячейка не закрыта окном сверху
            public Geometry Cap;                  // силуэт сугроба относительно (Left, Top)
            public readonly TranslateTransform At = new();
            public double Vx, Vy;                 // сглаженная скорость окна, точек/с
            public double JoltCooldown;
            public bool Dirty;                    // силуэт нужно перестроить
        }

        private const double CellW = 12, MaxDepth = 7, MeltPerSec = 0.012;
        private const int MaxClumps = 700;

        private readonly List<WindowLedge> _ledges = new();
        private readonly SnowClump[] _clumps = new SnowClump[MaxClumps];
        private int _nc;
        private FallingSnowOverlay _overlay;
        private double _scanIn, _meltAcc, _screenBottom = 2000;
        private Point _cursor; private bool _hasCursor; private double _cursorDt;

        [StructLayout(LayoutKind.Sequential)] private struct NativeRect { public int Left, Top, Right, Bottom; }
        [StructLayout(LayoutKind.Sequential)] private struct NativePoint { public int X, Y; }
        private delegate bool EnumWindowsProc(IntPtr hwnd, IntPtr lParam);
        [DllImport("user32.dll")] private static extern bool EnumWindows(EnumWindowsProc callback, IntPtr lParam);
        [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hwnd);
        [DllImport("user32.dll")] private static extern bool IsIconic(IntPtr hwnd);
        [DllImport("user32.dll")] private static extern bool GetCursorPos(out NativePoint point);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowTextLength(IntPtr hwnd);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr hwnd, System.Text.StringBuilder name, int max);
        [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hwnd, out NativeRect rect);
        [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int attr, out int value, int size);

        /// <summary>Окно «спрятано» системой (приостановленные приложения из Store, другие рабочие столы) — его как бы нет.</summary>
        private static bool IsCloaked(IntPtr hwnd)
        {
            try { return DwmGetWindowAttribute(hwnd, 14 /* DWMWA_CLOAKED */, out int v, 4) == 0 && v != 0; } catch { return false; }
        }

        private bool HasSnow
        {
            get
            {
                foreach (var l in _ledges) if (HasDepth(l.Depths)) return true;
                return false;
            }
        }

        private void ClearPiles()
        {
            _ledges.Clear();
            _nc = 0;
            _hasCursor = false;
            UpdateOverlay();
        }

        private void CloseOverlay()
        {
            var o = _overlay;
            _overlay = null;
            try { o?.Close(); } catch { }
        }

        /// <summary>Кадр сугробов. true — сугробы изменились и элемент надо перерисовать.</summary>
        private bool UpdateWindowPiles(double dt, double sourceBottom)
        {
            bool changed = false;
            bool snowing = Active && WindowPilesEnabled;

            // 1) раз в полсекунды — какие окна под чёлкой, что закрыто чем; новые окна, закрытые окна
            _scanIn -= dt;
            if ((snowing || _ledges.Count > 0) && _scanIn <= 0)
            {
                _scanIn = 0.5;
                changed |= Rescan(sourceBottom, snowing);
            }

            // 2) каждый кадр — окна со снегом: снег едет с окном, слетает при рывке
            if (_ledges.Count > 0) changed |= Track(dt);

            // 3) снегопад кончился — сугробы потихоньку тают (перестраиваем силуэт раз в секунду)
            if (!Active && _ledges.Count > 0)
            {
                _meltAcc += dt;
                if (_meltAcc >= 1)
                {
                    double melt = MeltPerSec * _meltAcc;
                    _meltAcc = 0;
                    foreach (var l in _ledges)
                    {
                        if (!HasDepth(l.Depths)) continue;
                        for (int i = 0; i < l.Depths.Length; i++) l.Depths[i] = Math.Max(0, l.Depths[i] - melt);
                        l.Dirty = true;
                    }
                }
            }

            // 4) курсор сдувает снег
            changed |= Blow(dt);

            // 5) комья летят и оседают
            if (_nc > 0) UpdateClumps(dt);

            foreach (var l in _ledges)
                if (l.Dirty) { l.Dirty = false; l.Cap = BuildSnowCap(l.Width, l.Depths, l.Visible); changed = true; }
            _ledges.RemoveAll(l => !HasDepth(l.Depths) && !snowing);
            UpdateOverlay();
            return changed;
        }

        // ---------- окна ----------

        private bool Rescan(double sourceBottom, bool snowing)
        {
            var host = Window.GetWindow(this);
            if (host == null) return false;
            IntPtr own;
            try { own = new WindowInteropHelper(host).Handle; } catch { return false; }
            _screenBottom = SystemParameters.VirtualScreenTop + SystemParameters.VirtualScreenHeight - host.Top;

            bool below = false, changed = false;
            var above = new List<Rect>();                 // окна выше по Z — закрывают тех, кто ниже
            var seen = new HashSet<IntPtr>();
            var cls = new System.Text.StringBuilder(64);
            try
            {
                EnumWindows((hwnd, _) =>
                {
                    if (hwnd == own) { below = true; return true; }
                    if (!below || !IsWindowVisible(hwnd) || IsIconic(hwnd) || IsCloaked(hwnd) || !GetWindowRect(hwnd, out var n)) return true;
                    if (n.Right - n.Left < 8 || n.Bottom - n.Top < 8) return true;
                    cls.Clear();
                    GetClassName(hwnd, cls, cls.Capacity);
                    string c = cls.ToString();
                    if (c is "Progman" or "WorkerW") return true;
                    Rect r;
                    try { r = ToLocal(n); } catch { return true; }

                    var ledge = _ledges.Find(x => x.Hwnd == hwnd);
                    bool candidate = c is not ("Shell_TrayWnd" or "Shell_SecondaryTrayWnd") && GetWindowTextLength(hwnd) > 0
                        && r.Width >= 120 && r.Height >= 90
                        && Math.Min(r.Right, ActualWidth) - Math.Max(r.Left, 0) >= 60
                        && (double.IsNaN(sourceBottom) || r.Top >= sourceBottom - 3) && r.Top < ActualHeight;
                    if (ledge == null && candidate && snowing)
                    {
                        ledge = new WindowLedge { Hwnd = hwnd };
                        Place(ledge, r);
                        _ledges.Add(ledge);
                    }
                    if (ledge != null)
                    {
                        seen.Add(hwnd);
                        // окна со снегом двигает Track каждый кадр (там же считается скорость и срыв снега);
                        // пустые — переставляем здесь, чтобы снежинки садились на окно там, где оно сейчас
                        if (!HasDepth(ledge.Depths) || Math.Abs(ledge.Width - r.Width) > 0.5) Place(ledge, r);
                        if (UpdateVisibility(ledge, above)) { ledge.Dirty = true; changed = true; }
                    }
                    above.Add(r);
                    return above.Count < 400;
                }, IntPtr.Zero);
            }
            catch { return false; }

            // окно со снегом пропало (закрыли, свернули, спрятали) — снег осыпается
            for (int i = _ledges.Count - 1; i >= 0; i--)
            {
                var l = _ledges[i];
                if (seen.Contains(l.Hwnd)) continue;
                ShedAll(l);
                _ledges.RemoveAt(i);
                changed = true;
            }
            return changed;
        }

        private Rect ToLocal(NativeRect n)
        {
            Point a = PointFromScreen(new Point(n.Left, n.Top));
            Point b = PointFromScreen(new Point(n.Right, n.Bottom));
            return new Rect(a, b);
        }

        /// <summary>Поставить сугроб на новый верх окна; при смене ширины снег перераспределяется по ячейкам.</summary>
        private static void Place(WindowLedge l, Rect r)
        {
            int cells = Math.Clamp((int)Math.Ceiling(r.Width / CellW), 4, 320);
            if (l.Depths == null || l.Depths.Length != cells)
            {
                l.Depths = ResizeDepths(l.Depths, cells);
                var vis = new bool[cells];
                Array.Fill(vis, true);
                l.Visible = vis;
                l.Dirty = true;
            }
            l.Left = r.Left; l.Top = r.Top; l.Width = r.Width;
            l.At.X = l.Left; l.At.Y = l.Top;
        }

        /// <summary>Какие ячейки края закрыты окнами выше по Z. true — что-то поменялось.</summary>
        private static bool UpdateVisibility(WindowLedge l, List<Rect> above)
        {
            bool changed = false;
            double step = l.Width / l.Depths.Length, y = l.Top + 1;
            for (int i = 0; i < l.Depths.Length; i++)
            {
                double x = l.Left + (i + .5) * step;
                bool vis = true;
                foreach (var r in above)
                    if (x >= r.Left && x <= r.Right && y >= r.Top && y <= r.Bottom) { vis = false; break; }
                if (vis != l.Visible[i]) { l.Visible[i] = vis; changed = true; }
            }
            return changed;
        }

        /// <summary>Окна со снегом — каждый кадр: едут вместе со снегом; быстро, рывком или вниз — снег слетает.</summary>
        private bool Track(double dt)
        {
            bool changed = false;
            for (int k = _ledges.Count - 1; k >= 0; k--)
            {
                var l = _ledges[k];
                if (!HasDepth(l.Depths)) continue;
                if (!GetWindowRect(l.Hwnd, out var n) || IsIconic(l.Hwnd) || !IsWindowVisible(l.Hwnd))
                {
                    ShedAll(l); _ledges.RemoveAt(k); changed = true; continue;
                }
                Rect r;
                try { r = ToLocal(n); } catch { continue; }
                double dx = r.Left - l.Left, dy = r.Top - l.Top;
                double vx = 0, vy = 0;
                if (dt > 0.001) { vx = dx / dt; vy = dy / dt; }
                // скорость сглаживаем (мышь дёргает окно неровно), рывок считаем по резкой смене скорости
                double jolt = Math.Sqrt((vx - l.Vx) * (vx - l.Vx) + (vy - l.Vy) * (vy - l.Vy));
                l.Vx += (vx - l.Vx) * 0.5; l.Vy += (vy - l.Vy) * 0.5;
                if (dx != 0 || dy != 0 || Math.Abs(l.Width - r.Width) > 0.5)
                {
                    Place(l, r);
                    changed = true;
                }

                // сколько снега слетает за этот кадр (доля): быстро в сторону, вниз (снег «отрывается»), рывок
                double speed = Math.Sqrt(l.Vx * l.Vx + l.Vy * l.Vy);
                double rate = 0;
                // аккуратно (до ~200 точек/с) — снег лежит и едет с окном; обычное перетаскивание сбрасывает его
                // примерно за секунду; окно вниз — снег «отрывается» быстрее (окно уходит из-под него)
                if (speed > 200) rate += (speed - 200) / 260;
                if (l.Vy > 120) rate += (l.Vy - 120) / 200;
                double frac = Math.Min(1, rate * dt);
                l.JoltCooldown -= dt;
                if (jolt > 2000 && l.JoltCooldown <= 0 && (dx != 0 || dy != 0 || speed > 100))
                {
                    // рывок (резкий старт, остановка, смена направления) — разом слетает заметная часть
                    frac = Math.Min(1, frac + Math.Min(0.7, jolt / 6000));
                    l.JoltCooldown = 0.15;
                }
                if (frac > 0.002) { Shed(l, frac); changed = true; }
            }
            return changed;
        }

        /// <summary>Часть снега (доля frac) срывается с окна комьями — с его скоростью.</summary>
        private void Shed(WindowLedge l, double frac)
        {
            double step = l.Width / l.Depths.Length;
            for (int i = 0; i < l.Depths.Length; i++)
            {
                double d = l.Depths[i];
                if (d <= .05) continue;
                double take = Math.Min(d, d * frac * Lerp(.6, 1.4, Rnd()));
                if (take <= .02) continue;
                l.Depths[i] = d - take;
                if (l.Visible[i])
                    SpawnClumps(l.Left + (i + .5) * step, l.Top - d * .5, step, take, l.Vx * .85, l.Vy * .6 - Lerp(10, 70, Rnd()), l.Hwnd, 1.1, 2.4);
            }
            l.Dirty = true;
        }

        private void ShedAll(WindowLedge l) { if (HasDepth(l.Depths)) Shed(l, 1); }

        private bool TryLandOnWindow(ref Flake flake, double oldY)
        {
            for (int i = 0; i < _ledges.Count; i++)
            {
                var l = _ledges[i];
                if (flake.X < l.Left || flake.X > l.Left + l.Width || oldY > l.Top + 2 || flake.Y < l.Top - 2) continue;
                int cell = Math.Clamp((int)((flake.X - l.Left) / l.Width * l.Depths.Length), 0, l.Depths.Length - 1);
                if (!l.Visible[cell]) continue; // эта часть края закрыта другим окном — снежинка летит дальше
                l.Depths[cell] = Math.Min(MaxDepth, l.Depths[cell] + 0.48 + flake.R * 0.08);
                l.Dirty = true;
                return true;
            }
            return false;
        }

        // ---------- курсор сдувает снег ----------

        private bool Blow(double dt)
        {
            _cursorDt += dt;
            if (_ledges.Count == 0) { _hasCursor = false; return false; }
            if (!GetCursorPos(out var native)) { _hasCursor = false; return false; }
            Point now;
            try { now = PointFromScreen(new Point(native.X, native.Y)); } catch { _hasCursor = false; return false; }
            if (!_hasCursor) { _cursor = now; _hasCursor = true; _cursorDt = 0; return false; }
            Point from = _cursor;
            double ddx = now.X - from.X, ddy = now.Y - from.Y;
            if (ddx * ddx + ddy * ddy < 2.25) return false;
            double cdt = Math.Max(_cursorDt, 1 / 240.0);
            double cvx = ddx / cdt, cvy = ddy / cdt;
            _cursor = now; _cursorDt = 0;

            bool changed = false;
            foreach (var l in _ledges)
            {
                if (Math.Max(from.Y, now.Y) < l.Top - 16 || Math.Min(from.Y, now.Y) > l.Top + 12) continue;
                double step = l.Width / l.Depths.Length;
                int first = Math.Clamp((int)Math.Floor((Math.Min(from.X, now.X) - 16 - l.Left) / step), 0, l.Depths.Length - 1);
                int last = Math.Clamp((int)Math.Floor((Math.Max(from.X, now.X) + 16 - l.Left) / step), 0, l.Depths.Length - 1);
                for (int i = first; i <= last; i++)
                {
                    double d = l.Depths[i];
                    if (d <= .05 || !l.Visible[i]) continue;
                    double x = l.Left + (i + .5) * step, y = l.Top - d * .5;
                    if (DistanceToSegmentSquared(new Point(x, y), from, now) > 15 * 15) continue;
                    double take = Math.Min(d, 0.9);
                    l.Depths[i] = d - take;
                    // облачко: по ходу курсора и чуть вверх, мелкими хлопьями
                    SpawnClumps(x, y, step, take, Math.Clamp(cvx * .35, -500, 500), Math.Clamp(cvy * .2, -200, 200) - Lerp(60, 160, Rnd()), l.Hwnd, .7, 1.6);
                    l.Dirty = true;
                    changed = true;
                }
            }
            return changed;
        }

        // ---------- комья ----------

        private void SpawnClumps(double x, double y, double spread, double amount, double vx, double vy, IntPtr from, double rMin, double rMax)
        {
            int count = Math.Clamp((int)Math.Ceiling(amount * 1.3), 1, 6);
            for (int k = 0; k < count && _nc < MaxClumps; k++)
            {
                ref var c = ref _clumps[_nc++];
                c.X = x + (Rnd() - .5) * spread;
                c.Y = y - Rnd() * 2;
                c.Vx = vx + (Rnd() - .5) * 60;
                c.Vy = vy - Rnd() * 30;
                c.R = Lerp(rMin, rMax, Rnd()) * (amount > 2 ? 1.15 : 1);
                c.Age = 0;
                c.From = from;
            }
        }

        private void UpdateClumps(double dt)
        {
            for (int i = _nc - 1; i >= 0; i--)
            {
                ref var c = ref _clumps[i];
                c.Age += dt;
                // мелкие хлопья сильнее тормозит воздух и сносит ветром, крупные комья падают почти камнем
                double drag = c.R < 1.4 ? 2.2 : 0.9;
                c.Vx += (_wind * (c.R < 1.4 ? .8 : .3) - c.Vx) * (1 - Math.Exp(-dt * drag));
                c.Vy = Math.Min(c.R < 1.4 ? 260 : 900, c.Vy + 1100 * dt);
                double oldY = c.Y;
                c.X += c.Vx * dt; c.Y += c.Vy * dt;

                // долетел до окна ниже — оседает на нём
                bool landed = false;
                if (c.Vy > 0)
                    foreach (var l in _ledges)
                    {
                        if (l.Hwnd == c.From && c.Age < 0.6) continue;
                        if (c.X < l.Left || c.X > l.Left + l.Width || oldY > l.Top + 1 || c.Y < l.Top - 1) continue;
                        int cell = Math.Clamp((int)((c.X - l.Left) / l.Width * l.Depths.Length), 0, l.Depths.Length - 1);
                        if (!l.Visible[cell]) continue;
                        l.Depths[cell] = Math.Min(MaxDepth, l.Depths[cell] + c.R * .35);
                        l.Dirty = true;
                        landed = true;
                        break;
                    }
                if (landed || c.Y > _screenBottom + 10 || c.X < -40 || c.X > ActualWidth + 40 || c.Age > 8)
                    _clumps[i] = _clumps[--_nc];
            }
        }

        private void UpdateOverlay()
        {
            if (_nc == 0) { if (_overlay != null) CloseOverlay(); return; }
            var host = Window.GetWindow(this);
            if (host == null) return;
            try
            {
                _overlay ??= new FallingSnowOverlay();
                _overlay.Present(host, _clumps, _nc, _screenBottom);
            }
            catch { CloseOverlay(); }
        }

        // ---------- отрисовка сугробов ----------

        private void DrawPiles(DrawingContext dc)
        {
            foreach (var l in _ledges)
            {
                if (l.Cap == null) continue;
                dc.PushTransform(l.At);
                // тень и тонкий голубоватый контур — снег видно и на белом заголовке окна
                dc.PushTransform(PileShadowShift);
                dc.DrawGeometry(PileShadow, null, l.Cap);
                dc.Pop();
                dc.DrawGeometry(PileFill, PileEdge, l.Cap);
                dc.Pop();
            }
        }

        private static readonly TranslateTransform PileShadowShift = Frozen(new TranslateTransform(0, 1.2));
        private static readonly Brush PileShadow = Frozen(new SolidColorBrush(Color.FromArgb(46, 20, 30, 50)));
        private static readonly Brush PileFill = MakePileFill();
        private static readonly Pen PileEdge = Frozen(new Pen(new SolidColorBrush(Color.FromArgb(70, 120, 150, 190)), 0.8));

        private static T Frozen<T>(T f) where T : Freezable { f.Freeze(); return f; }

        /// <summary>Снег сверху белый, книзу чуть голубоватый — объём, а не плоская белая полоса.</summary>
        private static Brush MakePileFill()
        {
            var b = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(0, 1) };
            b.GradientStops.Add(new GradientStop(Color.FromRgb(255, 255, 255), 0));
            b.GradientStops.Add(new GradientStop(Color.FromRgb(232, 240, 250), 1));
            b.Freeze();
            return b;
        }

        private static double DistanceToSegmentSquared(Point p, Point a, Point b)
        {
            double dx = b.X - a.X, dy = b.Y - a.Y;
            double length = dx * dx + dy * dy;
            double t = length <= 0.001 ? 0 : Math.Clamp(((p.X - a.X) * dx + (p.Y - a.Y) * dy) / length, 0, 1);
            double x = a.X + dx * t, y = a.Y + dy * t;
            double ex = p.X - x, ey = p.Y - y;
            return ex * ex + ey * ey;
        }

        private static double[] ResizeDepths(double[] old, int count)
        {
            var result = new double[count];
            if (old == null || old.Length == 0) return result;
            for (int i = 0; i < count; i++)
            {
                int from = Math.Clamp((int)Math.Round(i * (old.Length - 1.0) / Math.Max(1, count - 1)), 0, old.Length - 1);
                result[i] = old[from];
            }
            return result;
        }

        private static bool HasDepth(double[] depths)
        {
            if (depths == null) return false;
            foreach (double depth in depths) if (depth > 0.05) return true;
            return false;
        }

        /// <summary>Мягкий силуэт сугроба относительно (0, 0) — верха окна; закрытые другими окнами ячейки не рисуются.</summary>
        private static Geometry BuildSnowCap(double width, double[] depths, bool[] visible)
        {
            if (!HasDepth(depths)) return null;
            var profile = new double[depths.Length];
            for (int j = 0; j < depths.Length; j++) profile[j] = visible == null || visible[j] ? depths[j] : 0;
            // снежинки оседают в ячейках, а силуэт должен читаться как мягкий сугроб — сглаживаем соседей
            for (int pass = 0; pass < 2; pass++)
            {
                var softened = new double[profile.Length];
                for (int j = 0; j < profile.Length; j++)
                {
                    double before = profile[Math.Max(0, j - 1)], after = profile[Math.Min(profile.Length - 1, j + 1)];
                    softened[j] = before * 0.22 + profile[j] * 0.56 + after * 0.22;
                    if (visible != null && !visible[j]) softened[j] = 0; // у края чужого окна снег обрывается ровно
                }
                profile = softened;
            }
            var geo = new StreamGeometry();
            using (var ctx = geo.Open())
            {
                double step = width / profile.Length;
                int i = 0;
                while (i < profile.Length)
                {
                    while (i < profile.Length && profile[i] <= 0.05) i++;
                    if (i >= profile.Length) break;
                    int start = i;
                    while (i + 1 < profile.Length && profile[i + 1] > 0.05) i++;
                    int end = i;
                    double x0 = start * step, x1 = (end + 1) * step;
                    ctx.BeginFigure(new Point(x0, 2), true, true);
                    ctx.QuadraticBezierTo(new Point(x0, -profile[start] * 0.55), new Point((start + 0.5) * step, -profile[start]), true, false);
                    for (int cell = start + 1; cell <= end; cell++)
                    {
                        double x = (cell + 0.5) * step;
                        ctx.QuadraticBezierTo(new Point(x - step / 2, -(profile[cell - 1] + profile[cell]) * 0.5), new Point(x, -profile[cell]), true, false);
                    }
                    ctx.QuadraticBezierTo(new Point(x1, -profile[end] * 0.55), new Point(x1, 2), true, false);
                    i++;
                }
            }
            geo.Freeze();
            return geo;
        }
    }
}
