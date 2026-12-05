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
        public double Sx, Sy, Sq; // «неровность» кома: смещение второго бугорка и сплюснутость (-1..1)
        public IntPtr From; // с какого окна сорвался — на него же сразу обратно не оседает
    }

    /// <summary>Пылинка снежной пудры: короткое облачко там, где ком разбился о окно или сугроб.</summary>
    internal struct SnowPuff
    {
        public double X, Y, Vx, Vy, R, Age, Life;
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
            public bool[] Visible;                // ячейка не закрыта окном сверху (грубо — для посадки снега и курсора)
            public List<(double A, double B)> Spans; // точные открытые участки края в локальных x (null — весь край); отрез ровно по краю чужого окна
            public readonly List<Rect> Occ = new();  // окна выше по Z, перекрывающие строку верха этого окна (абсолютные координаты элемента)
            public Geometry Cap;                  // силуэт сугроба относительно (Left, Top)
            public readonly TranslateTransform At = new();
            public double Vx, Vy;                 // сглаженная скорость окна, точек/с
            public double JoltCooldown;
            public bool Dirty;                    // силуэт нужно перестроить
            public bool Settling;                 // снег ещё оседает (осыпается к естественному откосу)
            public double[] Thr;                  // у каждой ячейки свой порог перепада высот до осыпания
            public double Max = MaxDepth;         // потолок высоты сугроба
            public double Slope = 2;              // средний допустимый перепад между соседями (угол естественного откоса)
            public double CapIn;                  // через сколько перестраивать силуэт, пока по краю едет бульдозер (не чаще ~20 Гц)
            public double[] Room;                 // своя «вместимость» у каждой ячейки — сугроб бугристый, а не ровная полоса
        }

        private const double CellW = 12, MaxDepth = 15, MeltPerSec = 0.02, DustPerSec = 0.45;
        private const int FloorId = -1;
        private const int MaxClumps = 700, MaxPuffs = 400;

        private readonly List<WindowLedge> _ledges = new();
        private readonly SnowClump[] _clumps = new SnowClump[MaxClumps];
        private int _nc, _np;
        private readonly SnowPuff[] _puffs = new SnowPuff[MaxPuffs];
        private WindowLedge _floor;               // тонкий намёт на кромке панели задач (рисует оверлей)
        private double _floorTop = double.NaN, _floorIn;
        private bool _floorRedraw, _slumpFlip;
        private FallingSnowOverlay _overlay;
        private double _scanIn, _meltAcc, _dustAcc, _screenBottom = 2000;
        private IntPtr _tray; private double _trayIn;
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
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern IntPtr FindWindow(string cls, string title);
        [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int attr, out int value, int size);
        [DllImport("dwmapi.dll", EntryPoint = "DwmGetWindowAttribute")] private static extern int DwmGetWindowRect(IntPtr hwnd, int attr, out NativeRect value, int size);
        [DllImport("user32.dll")] private static extern bool IsZoomed(IntPtr hwnd);

        /// <summary>
        /// Видимая рамка окна (DWMWA_EXTENDED_FRAME_BOUNDS). GetWindowRect на Win10/11 включает невидимые границы
        /// изменения размера (~7 px слева, справа и снизу) — по ним сугроб выезжал за окно.
        /// </summary>
        private static bool GetFrame(IntPtr hwnd, out NativeRect r)
        {
            try
            {
                if (DwmGetWindowRect(hwnd, 9 /* DWMWA_EXTENDED_FRAME_BOUNDS */, out r, 16) == 0 && r.Right > r.Left && r.Bottom > r.Top) return true;
            }
            catch { }
            return GetWindowRect(hwnd, out r);
        }

        /// <summary>Окно «спрятано» системой (приостановленные приложения из Store, другие рабочие столы) — его как бы нет.</summary>
        private static bool IsCloaked(IntPtr hwnd)
        {
            try { return DwmGetWindowAttribute(hwnd, 14 /* DWMWA_CLOAKED */, out int v, 4) == 0 && v != 0; } catch { return false; }
        }

        private bool HasSnow
        {
            get
            {
                if (_floor != null && HasDepth(_floor.Depths)) return true;
                foreach (var l in _ledges) if (HasDepth(l.Depths)) return true;
                return false;
            }
        }

        private void ClearPiles()
        {
            PlowAbort();
            _ledges.Clear();
            _nc = 0; _np = 0;
            _floor = null; _floorRedraw = true;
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
                changed |= Rescan(_full ? double.NaN : sourceBottom, snowing); // на весь экран снег ложится на все окна, не только под островом
            }

            _floorIn -= dt;
            if (_floorIn <= 0) { _floorIn = 0.5; RefreshFloor(); }
            else if (_floor != null) FollowTaskbar(dt);

            // 2) каждый кадр — окна со снегом: снег едет с окном, слетает при рывке
            if (_ledges.Count > 0) changed |= Track(dt);

            // 2б) снег идёт — открытые края окон понемногу присыпает (раз в секунду)
            // (крупы «из ниоткуда» больше нет: сугроб растёт только от упавших снежинок — убрал, значит убрал)

            // 3) снегопад кончился — сугробы потихоньку тают (перестраиваем силуэт раз в секунду)
            if (!Active && (_ledges.Count > 0 || _floor != null))
            {
                _meltAcc += dt;
                if (_meltAcc >= 1)
                {
                    double melt = MeltPerSec * _meltAcc;
                    _meltAcc = 0;
                    foreach (var l in _ledges) Melt(l, melt);
                    if (_floor != null) Melt(_floor, melt);
                }
            }

            // 4) курсор сдувает снег
            changed |= Blow(dt);

            // 5) комья летят и оседают
            if (_nc > 0) UpdateClumps(dt);
            if (_np > 0) UpdatePuffs(dt);

            // 6) сугробы оседают: слишком крутые перепады между ячейками сползают к естественному откосу
            foreach (var l in _ledges)
                if ((l.Dirty || l.Settling) && !PlowBlocks(l)) { l.Settling = Slump(l, dt); if (l.Settling) l.Dirty = true; }
            if (_floor != null && (_floor.Dirty || _floor.Settling) && !PlowBlocks(_floor)) { _floor.Settling = Slump(_floor, dt); if (_floor.Settling) _floor.Dirty = true; }

            foreach (var l in _ledges)
                if (l.Dirty && (!PlowBlocks(l) || (l.CapIn -= dt) <= 0)) { l.Dirty = false; l.CapIn = .05; l.Cap = BuildSnowCap(l.Width, l.Depths, l.Spans, true); changed = true; }
            if (_floor != null)
            {
                if (_floor.Dirty && (!PlowBlocks(_floor) || (_floor.CapIn -= dt) <= 0)) { _floor.Dirty = false; _floor.CapIn = .05; _floor.Cap = BuildSnowCap(_floor.Width, _floor.Depths, null, false); _floorRedraw = true; }
                if (!HasDepth(_floor.Depths)) { _floor = null; _floorRedraw = true; }
            }
            _ledges.RemoveAll(l => !HasDepth(l.Depths) && !snowing);
            if (changed) _fullRedraw |= _full;   // сугробы поменялись — слой на весь экран надо перерисовать
            UpdateOverlay();
            return changed;
        }

        private static double RoomAt(WindowLedge l, int cell) => l.Room != null && cell < l.Room.Length ? l.Room[cell] : l.Max;

        /// <summary>Пока идёт снег, на открытые края окон понемногу оседает мелкая крупа — сугроб растёт и без «попаданий».</summary>
        private static void Dust(WindowLedge l, double amount)
        {
            for (int i = 0; i < l.Depths.Length; i++)
            {
                if (!l.Visible[i]) continue;
                double room = RoomAt(l, i);
                // где «вместимость» больше, там и копится быстрее — сразу видны бугры, а не ровная полоска
                double k = room / l.Max; k *= k;
                if (l.Depths[i] < room) l.Depths[i] = Math.Min(room, l.Depths[i] + amount * k * (0.6 + 0.8 * Random.Shared.NextDouble()));
            }
            l.Dirty = true;
        }

        private static void Melt(WindowLedge l, double melt)
        {
            if (!HasDepth(l.Depths)) return;
            for (int i = 0; i < l.Depths.Length; i++) l.Depths[i] = Math.Max(0, l.Depths[i] - melt);
            l.Dirty = true;
        }

        /// <summary>
        /// Естественный откос: если соседние ячейки отличаются больше порога, излишек сползает вниз по склону.
        /// У краёв окна «соседом» считается пустота — там снег сходит на нет, и концы сугроба получаются покатыми.
        /// Направление обхода чередуется, иначе сугроб перекашивало бы в одну сторону. true — снег ещё двигался.
        /// </summary>
        private bool Slump(WindowLedge l, double dt)
        {
            var d = l.Depths; var th = l.Thr;
            int n = d.Length;
            if (th == null || th.Length != n || n < 2) return false;
            double k = Math.Min(0.5, 5 * dt) * 0.5, moved = 0;
            _slumpFlip = !_slumpFlip;
            for (int s = 0; s < n - 1; s++)
            {
                int i = _slumpFlip ? s : n - 2 - s;
                double diff = d[i] - d[i + 1], ex = Math.Abs(diff) - th[i];
                if (ex <= 0) continue;
                double m = ex * k;
                if (diff > 0) { d[i] -= m; d[i + 1] += m; } else { d[i] += m; d[i + 1] -= m; }
                moved += m;
            }
            double e0 = d[0] - th[0] * 0.9, e1 = d[n - 1] - th[n - 2] * 0.9;
            if (e0 > 0) { d[0] -= e0 * k; moved += e0 * k; }
            if (e1 > 0) { d[n - 1] -= e1 * k; moved += e1 * k; }
            return moved > 0.004;
        }

        /// <summary>Положение намёта на кромке панели задач (если остров на основном мониторе) и низ экрана.</summary>
        private void RefreshFloor()
        {
            _floorTop = double.NaN;
            var host = Window.GetWindow(this);
            if (host == null) return;
            _screenBottom = SystemParameters.VirtualScreenTop + SystemParameters.VirtualScreenHeight - host.Top;
            if (!WindowPilesEnabled || _spanR - _spanL < 20) return;
            var wa = SystemParameters.WorkArea;
            if (host.Left < 0 || host.Left >= SystemParameters.PrimaryScreenWidth || host.Top >= wa.Bottom) return;
            _floorTop = wa.Bottom - host.Top;
            _trayIn = 0;
            FollowTaskbar(0);
            if (_floor != null) Place(_floor, new Rect(_spanL, _floorTop, _spanR - _spanL, 1));
        }

        /// <summary>
        /// Намёт лежит на верхней кромке панели задач. Панель «автоскрытия» выезжает снизу — снег едет вместе с ней,
        /// прячется — опускается к низу экрана.
        /// </summary>
        private void FollowTaskbar(double dt)
        {
            if (double.IsNaN(_floorTop)) return;
            _trayIn -= dt;
            if (_tray == IntPtr.Zero || _trayIn <= 0) { _tray = FindWindow("Shell_TrayWnd", null); _trayIn = 2; }
            if (_tray == IntPtr.Zero || !GetWindowRect(_tray, out var n)) return;
            if (n.Right - n.Left < n.Bottom - n.Top) return; // панель сбоку — намёт остаётся на краю рабочей области
            double top;
            try { top = PointFromScreen(new Point(n.Left, n.Top)).Y; } catch { return; }
            top = Math.Min(top, _screenBottom - 1);
            if (top < 0 || Math.Abs(top - _floorTop) < 0.3) return;
            _floorTop = top;
            if (_floor != null) { Place(_floor, new Rect(_spanL, _floorTop, _spanR - _spanL, 1)); _floorRedraw = true; }
        }

        // ---------- окна ----------

        private static readonly uint _ownPid = (uint)Environment.ProcessId;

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
                    // свои окна (слой падающих комьев, всплывашки острова) не закрывают чужие и снег не держат
                    Isle.Native.Win32.GetWindowThreadProcessId(hwnd, out uint pid);
                    if (pid == _ownPid) return true;
                    if (!below || !IsWindowVisible(hwnd) || IsIconic(hwnd) || IsCloaked(hwnd) || !GetFrame(hwnd, out var n)) return true;
                    if (n.Right - n.Left < 8 || n.Bottom - n.Top < 8) return true;
                    cls.Clear();
                    GetClassName(hwnd, cls, cls.Capacity);
                    string c = cls.ToString();
                    if (c is "Progman" or "WorkerW") return true;
                    Rect r;
                    try { r = ToLocal(n); } catch { return true; }

                    var ledge = _ledges.Find(x => x.Hwnd == hwnd);
                    // развёрнутое окно упирается в верх экрана — сугробу там не место
                    bool candidate = c is not ("Shell_TrayWnd" or "Shell_SecondaryTrayWnd") && GetWindowTextLength(hwnd) > 0
                        && r.Width >= 120 && r.Height >= 90 && r.Top >= _spanT + 4 && !IsZoomed(hwnd)
                        && Math.Min(r.Right, _spanR) - Math.Max(r.Left, _spanL) >= 60
                        && (double.IsNaN(sourceBottom) || r.Top >= sourceBottom - 3) && r.Top < _spanB;
                    if (ledge == null && candidate && snowing)
                    {
                        ledge = new WindowLedge { Hwnd = hwnd, Max = MaxDepth * (0.8 + 0.3 * Random.Shared.NextDouble()) };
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
                var thr = new double[cells];
                for (int i = 0; i < cells; i++) thr[i] = l.Slope * (0.7 + 0.6 * Random.Shared.NextDouble());
                l.Thr = thr;
                // плавный шум вместимости: пара бугров и ложбин по длине окна
                var room = new double[cells];
                double ph1 = Random.Shared.NextDouble() * 6.3, ph2 = Random.Shared.NextDouble() * 6.3, f1 = 0.18 + 0.12 * Random.Shared.NextDouble();
                for (int i = 0; i < cells; i++)
                    room[i] = l.Max * Math.Clamp(0.72 + 0.18 * Math.Sin(i * f1 + ph1) + 0.10 * Math.Sin(i * f1 * 2.7 + ph2), 0.4, 1);
                l.Room = room;
                l.Dirty = true;
            }
            l.Left = r.Left; l.Top = r.Top; l.Width = r.Width;
            l.At.X = l.Left; l.At.Y = l.Top;
        }

        /// <summary>Какие участки края закрыты окнами выше по Z. true — что-то поменялось.</summary>
        private static bool UpdateVisibility(WindowLedge l, List<Rect> above)
        {
            l.Occ.Clear();
            double y = l.Top + 1;
            foreach (var r in above)
                if (y >= r.Top && y <= r.Bottom && r.Right > l.Left && r.Left < l.Left + l.Width) l.Occ.Add(r);
            return RecomputeVisibility(l);
        }

        /// <summary>Точные открытые участки (вычитаем перекрывающие окна по их настоящим краям) и грубая маска по ячейкам.</summary>
        private static bool RecomputeVisibility(WindowLedge l)
        {
            List<(double A, double B)> spans = null;
            double y = l.Top + 1;
            if (l.Occ.Count > 0)
            {
                spans = new List<(double A, double B)> { (0, l.Width) };
                foreach (var r in l.Occ)
                {
                    if (y < r.Top || y > r.Bottom) continue;
                    double a = r.Left - l.Left, b = r.Right - l.Left;
                    var next = new List<(double A, double B)>();
                    foreach (var (sa, sb) in spans)
                    {
                        if (b <= sa || a >= sb) { next.Add((sa, sb)); continue; }
                        if (a > sa) next.Add((sa, a));
                        if (b < sb) next.Add((b, sb));
                    }
                    spans = next;
                }
            }
            bool changed = !SameSpans(l.Spans, spans);
            l.Spans = spans;

            double step = l.Width / l.Depths.Length;
            for (int i = 0; i < l.Depths.Length; i++)
            {
                double x = (i + .5) * step;
                bool vis = true;
                if (spans != null)
                {
                    vis = false;
                    foreach (var (sa, sb) in spans) if (x >= sa && x <= sb) { vis = true; break; }
                }
                if (vis != l.Visible[i]) { l.Visible[i] = vis; changed = true; }
            }
            return changed;
        }

        private static bool SameSpans(List<(double A, double B)> x, List<(double A, double B)> y)
        {
            if (x == null || y == null) return x == y;
            if (x.Count != y.Count) return false;
            for (int i = 0; i < x.Count; i++)
                if (Math.Abs(x[i].A - y[i].A) > 0.4 || Math.Abs(x[i].B - y[i].B) > 0.4) return false;
            return true;
        }

        /// <summary>Окна со снегом — каждый кадр: едут вместе со снегом; быстро, рывком или вниз — снег слетает.</summary>
        private bool Track(double dt)
        {
            bool changed = false;
            for (int k = _ledges.Count - 1; k >= 0; k--)
            {
                var l = _ledges[k];
                if (!HasDepth(l.Depths)) continue;
                if (!GetFrame(l.Hwnd, out var n) || IsIconic(l.Hwnd) || !IsWindowVisible(l.Hwnd) || IsZoomed(l.Hwnd))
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
                    if (RecomputeVisibility(l)) l.Dirty = true; // окно съехало относительно перекрывающих — отрезы пересчитать сразу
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

        /// <summary>Подсыпать намёт на панель задач в точке x; возвращает высоту (y) верха снега там — для пудры.</summary>
        private double FeedFloor(double x, double amount)
        {
            if (_floor == null)
            {
                _floor = new WindowLedge { Hwnd = IntPtr.Zero, Max = 5, Slope = 1.2 };
                Place(_floor, new Rect(_spanL, _floorTop, _spanR - _spanL, 1));
            }
            int cell = Math.Clamp((int)((x - _floor.Left) / Math.Max(1, _floor.Width) * _floor.Depths.Length), 0, _floor.Depths.Length - 1);
            _floor.Depths[cell] = Math.Min(_floor.Max, _floor.Depths[cell] + amount);
            _floor.Dirty = true;
            return _floorTop - _floor.Depths[cell] * .6;
        }

        /// <summary>Снежинка (полноэкранный режим) долетела до кромки панели задач — кормит намёт.</summary>
        private bool TryLandOnFloor(ref Flake flake, double oldY)
        {
            if (PlowOnFloor || double.IsNaN(_floorTop) || oldY > _floorTop + 1 || flake.Y < _floorTop - 1 || flake.X < _spanL || flake.X > _spanR) return false;
            FeedFloor(flake.X, (0.25 + flake.R * 0.05) * Lerp(.7, 1.3, Rnd()));
            return true;
        }

        private bool TryLandOnWindow(ref Flake flake, double oldY)
        {
            for (int i = 0; i < _ledges.Count; i++)
            {
                var l = _ledges[i];
                if (PlowBlocks(l)) continue; // пока по краю едет бульдозер, снег на него не ложится
                if (flake.X < l.Left || flake.X > l.Left + l.Width || oldY > l.Top + 2 || flake.Y < l.Top - 2) continue;
                int cell = Math.Clamp((int)((flake.X - l.Left) / l.Width * l.Depths.Length), 0, l.Depths.Length - 1);
                if (!l.Visible[cell]) continue; // эта часть края закрыта другим окном — снежинка летит дальше
                l.Depths[cell] = Math.Min(RoomAt(l, cell), l.Depths[cell] + (0.9 + flake.R * 0.12) * Lerp(.7, 1.3, Rnd()));
                l.Dirty = true;
                return true;
            }
            return false;
        }

        // ---------- курсор сдувает снег ----------

        private bool Blow(double dt)
        {
            _cursorDt += dt;
            if (_ledges.Count == 0 && _floor == null) { _hasCursor = false; return false; }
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
            for (int li = 0; li <= _ledges.Count; li++)
            {
                var l = li < _ledges.Count ? _ledges[li] : _floor;
                if (l == null || l.Depths == null) continue;
                bool floor = l == _floor;
                if (Math.Max(from.Y, now.Y) < l.Top - 16 || Math.Min(from.Y, now.Y) > l.Top + (floor ? 24 : 12)) continue;
                double step = l.Width / l.Depths.Length;
                int first = Math.Clamp((int)Math.Floor((Math.Min(from.X, now.X) - 16 - l.Left) / step), 0, l.Depths.Length - 1);
                int last = Math.Clamp((int)Math.Floor((Math.Max(from.X, now.X) + 16 - l.Left) / step), 0, l.Depths.Length - 1);
                for (int i = first; i <= last; i++)
                {
                    double d = l.Depths[i];
                    if (d <= .05 || !l.Visible[i]) continue;
                    double x = l.Left + (i + .5) * step, y = l.Top - d * .5;
                    if (DistanceToSegmentSquared(new Point(x, y), from, now) > 15 * 15) continue;
                    // чем быстрее взмах, тем больше снега сметает: медленно — снимает слой, быстро — почти до окна
                    double sweep = Math.Clamp(0.3 + Math.Sqrt(cvx * cvx + cvy * cvy) / 2000, 0.3, 1);
                    double take = Math.Min(d, Math.Max(0.9, d * sweep));
                    l.Depths[i] = d - take;
                    // облачко: по ходу курсора и чуть вверх, мелкими хлопьями
                    SpawnClumps(x, y, step, take, Math.Clamp(cvx * .35, -500, 500), Math.Clamp(cvy * .2, -200, 200) - Lerp(60, 160, Rnd()), floor ? (IntPtr)FloorId : l.Hwnd, .35, .95);
                    l.Dirty = true;
                    if (floor) _floorRedraw = true;
                    changed = true;
                }
            }
            return changed;
        }

        // ---------- комья ----------

        private void SpawnClumps(double x, double y, double spread, double amount, double vx, double vy, IntPtr from, double rMin, double rMax)
        {
            // rMax < 1.7 — мелкие брызги (курсор): много тонких частиц; иначе — комья, чуть неровные
            bool spray = rMax < 1.7;
            int count = spray ? Math.Clamp((int)Math.Ceiling(amount * 5), 2, 10) : Math.Clamp((int)Math.Ceiling(amount * 1.3), 1, 6);
            double jv = spray ? 140 : 60;
            for (int k = 0; k < count && _nc < MaxClumps; k++)
            {
                ref var c = ref _clumps[_nc++];
                c.X = x + (Rnd() - .5) * spread;
                c.Y = y - Rnd() * 2;
                c.Vx = vx + (Rnd() - .5) * jv;
                c.Vy = vy - Rnd() * (spray ? 60 : 30) + (spray ? (Rnd() - .5) * jv : 0);
                c.R = Lerp(rMin, rMax, Rnd()) * (!spray && amount > 2 ? 1.15 : 1);
                c.Sx = Rnd() * 2 - 1; c.Sy = Rnd() * 2 - 1; c.Sq = Rnd() * 2 - 1;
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
                double puffY = 0;
                if (c.Vy > 0)
                    foreach (var l in _ledges)
                    {
                        if (l.Hwnd == c.From && c.Age < 0.6 || PlowBlocks(l)) continue;
                        if (c.X < l.Left || c.X > l.Left + l.Width || oldY > l.Top + 1 || c.Y < l.Top - 1) continue;
                        int cell = Math.Clamp((int)((c.X - l.Left) / l.Width * l.Depths.Length), 0, l.Depths.Length - 1);
                        if (!l.Visible[cell]) continue;
                        l.Depths[cell] = Math.Min(RoomAt(l, cell), l.Depths[cell] + c.R * .35);
                        l.Dirty = true;
                        landed = true;
                        puffY = l.Top - l.Depths[cell] * .6;
                        break;
                    }
                // долетел до кромки панели задач — тонкий намёт
                if (!landed && c.Vy > 0 && !PlowOnFloor && c.From != (IntPtr)FloorId && !double.IsNaN(_floorTop) && oldY <= _floorTop + 1 && c.Y >= _floorTop - 1 && c.X >= _spanL && c.X <= _spanR)
                {
                    puffY = FeedFloor(c.X, c.R * .18);
                    landed = true;
                }
                if (landed) SpawnPuffs(c.X, puffY, c.R, c.Vx);
                if (landed || c.Y > _screenBottom + 10 || c.X < _spanL - 40 || c.X > _spanR + 40 || c.Age > 8)
                    _clumps[i] = _clumps[--_nc];
            }
        }

        /// <summary>Пудра на месте падения: крупный ком даёт облачко пылинок, мелкая крошка — почти ничего.</summary>
        private void SpawnPuffs(double x, double y, double r, double vx)
        {
            int n = r >= 1.4 ? 5 + (int)(r * 2) : r >= .95 ? 2 : 0;
            for (int k = 0; k < n && _np < MaxPuffs; k++)
            {
                ref var p = ref _puffs[_np++];
                p.X = x + (Rnd() - .5) * r * 2;
                p.Y = y - Rnd() * 1.5;
                p.Vx = vx * .25 + (Rnd() * 2 - 1) * (50 + r * 18);
                p.Vy = -Lerp(25, 110, Rnd());
                p.R = Lerp(.45, 1.05, Rnd());
                p.Age = 0;
                p.Life = Lerp(.35, .7, Rnd());
            }
        }

        private void UpdatePuffs(double dt)
        {
            double kx = Math.Exp(-dt * 3.2), ky = Math.Exp(-dt * 1.5);
            for (int i = _np - 1; i >= 0; i--)
            {
                ref var p = ref _puffs[i];
                p.Age += dt;
                if (p.Age >= p.Life) { _puffs[i] = _puffs[--_np]; continue; }
                p.Vx *= kx;
                p.Vy = p.Vy * ky + 380 * dt;
                p.X += p.Vx * dt; p.Y += p.Vy * dt;
            }
        }

        private void UpdateOverlay()
        {
            var floorCap = _floor?.Cap;
            bool full = _full && (_n > 0 || HasSnow || _plowing);
            if (_nc == 0 && _np == 0 && floorCap == null && !full && !_plowing) { if (_overlay != null) CloseOverlay(); _floorRedraw = false; _fullRedraw = false; return; }
            var host = Window.GetWindow(this);
            if (host == null) return;
            try
            {
                _overlay ??= new FallingSnowOverlay();
                bool redraw = _nc > 0 || _np > 0 || _floorRedraw || _plowing;
                if (_full)
                    _overlay.PresentFull(host, _clumps, _nc, _puffs, _np, floorCap, _floorTop, _floor?.Left ?? 0,
                                         _drawFull ??= DrawFullLayer, redraw || _fullRedraw, PlowDrawer);
                else
                    _overlay.Present(host, _clumps, _nc, _puffs, _np, floorCap, _floorTop, _screenBottom, redraw, PlowDrawer, PlowY);
                _floorRedraw = false; _fullRedraw = false;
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

        internal static readonly TranslateTransform PileShadowShift = Frozen(new TranslateTransform(0, 1.2));
        internal static readonly Brush PileShadow = Frozen(new SolidColorBrush(Color.FromArgb(46, 20, 30, 50)));
        internal static readonly Brush PileFill = MakePileFill();
        internal static readonly Pen PileEdge = Frozen(new Pen(new SolidColorBrush(Color.FromArgb(70, 120, 150, 190)), 0.8));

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

        /// <summary>
        /// Мягкий силуэт сугроба относительно (0, 0) — верха окна. Высота — гладкая функция от x (не ступеньки ячеек);
        /// концы сходят на нет строго в [0, width] (у закруглённых углов окна), открытые участки (spans) режутся
        /// ровно по краю чужого окна. taperEnds=false — для намёта на панели (концы там упираются в край экрана).
        /// </summary>
        private static Geometry BuildSnowCap(double width, double[] depths, List<(double A, double B)> spans, bool taperEnds)
        {
            if (!HasDepth(depths) || width < 1) return null;
            var prof = (double[])depths.Clone();
            // снежинки оседают в ячейках, а силуэт должен читаться как мягкий сугроб — сглаживаем соседей
            for (int pass = 0; pass < 2; pass++)
            {
                var soft = new double[prof.Length];
                for (int j = 0; j < prof.Length; j++)
                    soft[j] = prof[Math.Max(0, j - 1)] * 0.22 + prof[j] * 0.56 + prof[Math.Min(prof.Length - 1, j + 1)] * 0.22;
                prof = soft;
            }
            int n = prof.Length;
            double cell = width / n;
            double edge = taperEnds ? Math.Min(14, width * 0.3) : 0;   // у Win11 радиус угла ~8 px — к краю снег сходит на нет заранее

            double H(double x)
            {
                double t = x / cell - 0.5;
                int i = (int)Math.Floor(t);
                double f = t - i;
                double a = prof[Math.Clamp(i, 0, n - 1)], b = prof[Math.Clamp(i + 1, 0, n - 1)];
                double h = a + (b - a) * (f * f * (3 - 2 * f));   // плавный переход между ячейками
                if (edge > 0)
                {
                    double u = Math.Clamp(Math.Min(x, width - x) / edge, 0, 1);
                    h *= u * u * (3 - 2 * u);
                }
                return h;
            }

            var geo = new StreamGeometry();
            using (var ctx = geo.Open())
            {
                var pts = new List<Point>(256);
                void Run(double a, double b)
                {
                    // участок [a, b] режем на куски, где снег реально есть (высота > порога) — без плоских полосок
                    const double step = 2.5;
                    bool open = false;
                    pts.Clear();
                    for (int k = 0; ; k++)
                    {
                        double x = Math.Min(b, a + k * step);
                        double h = H(x);
                        bool has = h > 0.35;
                        if (has) { open = true; pts.Add(new Point(x, -h)); }
                        if (open && (!has || x >= b))
                        {
                            if (!has) pts.Add(new Point(x, 0));
                            Emit(ctx, pts);
                            open = false; pts.Clear();
                        }
                        if (x >= b) break;
                    }
                }
                if (spans == null) Run(0, width);
                else foreach (var (sa, sb) in spans)
                {
                    double a = Math.Max(0, sa), b = Math.Min(width, sb);
                    if (b - a > 0.5) Run(a, b);
                }
            }
            geo.Freeze();
            return geo;
        }

        private static void Emit(StreamGeometryContext ctx, List<Point> top)
        {
            if (top.Count < 2) return;
            Point first = top[0], last = top[top.Count - 1];
            ctx.BeginFigure(new Point(first.X, 2), true, true);
            ctx.PolyLineTo(top, true, true);
            ctx.LineTo(new Point(last.X, 2), true, false);
        }
    }
}
