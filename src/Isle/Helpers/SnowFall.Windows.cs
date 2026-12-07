using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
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
        public double Drag, G;   // сопротивление воздуха и «вес»: пудра от удара оседает быстро, облачко от курсора плывёт и тает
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
            public bool Grabbed;                  // окно схвачено мышью и тащится — снег с него осыпается
            public double JoltCooldown;
            public bool Dirty;                    // силуэт нужно перестроить
            public bool Settling;                 // снег ещё оседает (осыпается к естественному откосу)
            public double[] Thr;                  // у каждой ячейки свой порог перепада высот до осыпания
            public double Max = MaxDepth;         // потолок высоты сугроба
            public double Slope = 1.4;              // средний допустимый перепад между соседями (угол естественного откоса)
            public double[] Room;                 // своя «вместимость» у каждой ячейки — сугроб бугристый, а не ровная полоса
        }

        private const double CellW = 12, MaxDepth = 26, FloorMax = 36, MeltPerSec = 0.02, DustPerSec = 0.45, PileGain = 1.75; // PileGain — штатное ускорение роста сугроба от упавшей снежинки (× настройка PileSpeed)
        private const int FloorId = -1;
        private const int MaxClumps = 1000, MaxPuffs = 250;   // пылинок не больше 250 на весь экран — рисуются каждая отдельно

        private readonly List<WindowLedge> _ledges = new();
        private readonly SnowClump[] _clumps = new SnowClump[MaxClumps];
        private int _nc, _np;
        private readonly SnowPuff[] _puffs = new SnowPuff[MaxPuffs];
        private WindowLedge _floor;               // тонкий намёт на кромке панели задач (рисует оверлей)
        private double _floorTop = double.NaN, _floorIn;
        private bool _floorRedraw, _slumpFlip;
        private FallingSnowOverlay _overlay;
        private double _scanIn, _meltAcc, _screenBottom = 2000;
        private IntPtr _tray; private double _trayIn, _trayPoll;
        private double _floorTarget = double.NaN, _trayMoving;   // куда едет кромка панели задач; > 0 — панель сейчас двигается
        private double _capIn, _pilesAcc, _flakeAcc, _clumpAcc;   // троттлинг: пересборка силуэтов и перерисовка слоёв
        private double _blowHot;   // > 0 — курсор только что сдувал снег: сугробы без троттлинга
        private bool _pilesPending, _flakeWas, _clumpWas;
        private double _msBlow, _msCap; private int _statPuffPeak;   // время в Blow и пересборке силуэтов за 10 с, пик числа пылинок
        private int _statCaps, _statScans, _statRedrawP, _statRedrawF, _statRedrawC;   // счётчики для строки производительности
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
        [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int key);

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
            UpdateOverlay(0);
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
            // (перечисление окон — в фоновом потоке, здесь только забираем готовый снимок и применяем)
            _scanIn -= dt;
            if ((snowing || _ledges.Count > 0) && _scanIn <= 0)
            {
                _scanIn = 0.6;
                KickScan();
            }
            var snap = Interlocked.Exchange(ref _scanResult, null);
            if (snap != null)
                changed |= ApplyScan(snap, _full ? double.NaN : sourceBottom, snowing); // на весь экран снег ложится на все окна, не только под островом

            _floorIn -= dt;
            if (_floorIn <= 0) { _floorIn = 0.5; RefreshFloor(); }
            else FollowTaskbar(dt);   // и без намёта: снежинки садятся на кромку там, где панель сейчас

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
            long tb = System.Diagnostics.Stopwatch.GetTimestamp();
            // сдувание видно сразу: пока курсор метёт снег, силуэт пересобирается и слой сугробов рисуется каждый кадр (в частоту монитора)
            if (Blow(dt)) { _capIn = 0; _blowHot = 0.25; }
            else if (_blowHot > 0) _blowHot -= dt;
            _msBlow += (System.Diagnostics.Stopwatch.GetTimestamp() - tb) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;

            // 5) комья летят и оседают
            if (_nc > 0) UpdateClumps(dt);
            if (_np > 0) UpdatePuffs(dt);
            if (_np > _statPuffPeak) _statPuffPeak = _np;

            // 6) сугробы оседают: слишком крутые перепады между ячейками сползают к естественному откосу
            foreach (var l in _ledges)
                if ((l.Dirty || l.Settling) && !PlowBlocks(l)) { l.Settling = Slump(l, dt); if (l.Settling) l.Dirty = true; }
            if (_floor != null && (_floor.Dirty || _floor.Settling) && !PlowBlocks(_floor)) { _floor.Settling = Slump(_floor, dt); if (_floor.Settling) _floor.Dirty = true; }

            // силуэты пересобираем не чаще ~20 раз в секунду (это самое дорогое в сугробах), а не каждый кадр
            _capIn -= dt;
            if (_capIn <= 0)
            {
                _capIn = 0.05;
                long tc = System.Diagnostics.Stopwatch.GetTimestamp();
                foreach (var l in _ledges)
                    if (l.Dirty) { l.Dirty = false; l.Cap = BuildSnowCap(l.Width, l.Depths, l.Spans, true); changed = true; _statCaps++; }
                if (_floor != null && _floor.Dirty) { _floor.Dirty = false; _floor.Cap = BuildSnowCap(_floor.Width, _floor.Depths, null, false); _floorRedraw = true; _statCaps++; }
                _msCap += (System.Diagnostics.Stopwatch.GetTimestamp() - tc) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;
            }
            // пока бульдозер едет по низу экрана, край не убираем — иначе проезд обрывается, не доехав до конца
            if (_floor != null && !HasDepth(_floor.Depths) && !(_plowing && ReferenceEquals(_plowTrack, _floor))) { _floor = null; _floorRedraw = true; }
            for (int i = _ledges.Count - 1; i >= 0; i--)
                if (!snowing && !HasDepth(_ledges[i].Depths)) _ledges.RemoveAt(i);
            if (changed) _pilesPending = true;   // сугробы поменялись — слой сугробов надо перерисовать
            UpdateOverlay(dt);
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
            double prev = _floorTop;
            _floorTop = double.NaN;
            var host = Window.GetWindow(this);
            if (host == null) return;
            _screenBottom = SystemParameters.VirtualScreenTop + SystemParameters.VirtualScreenHeight - host.Top;
            if (!WindowPilesEnabled || _spanR - _spanL < 20) return;
            var wa = SystemParameters.WorkArea;
            if (host.Left < 0 || host.Left >= SystemParameters.PrimaryScreenWidth || host.Top >= wa.Bottom) return;
            // намёт стоит там, где он сейчас (плавно догоняет кромку панели), а не прыгает к краю рабочей области
            _floorTarget = wa.Bottom - host.Top;
            _floorTop = double.IsNaN(prev) ? _floorTarget : prev;
            _trayIn = 0;
            FollowTaskbar(0);
            if (double.IsNaN(prev)) _floorTop = _floorTarget;
            if (_floor != null) Place(_floor, new Rect(_spanL, _floorTop, _spanR - _spanL, 1));
        }

        /// <summary>
        /// Намёт лежит на верхней кромке панели задач. Панель «автоскрытия» выезжает снизу — снег едет вместе с ней,
        /// прячется — опускается к низу экрана.
        /// </summary>
        private void FollowTaskbar(double dt)
        {
            if (double.IsNaN(_floorTop)) return;
            if (double.IsNaN(_floorTarget)) _floorTarget = _floorTop;
            // положение панели: в покое ~10 раз в секунду, пока она выезжает или прячется — каждый кадр (dt == 0 — принудительно)
            bool poll = dt <= 0 || _trayMoving > 0;
            if (!poll) { _trayPoll -= dt; poll = _trayPoll <= 0; }
            if (poll)
            {
                _trayPoll = 0.1;
                _trayIn -= dt > 0 ? Math.Max(dt, 0.1) : 0;
                if (_tray == IntPtr.Zero || _trayIn <= 0) { _tray = FindWindow("Shell_TrayWnd", null); _trayIn = 2; }
                if (_tray != IntPtr.Zero && GetWindowRect(_tray, out var n) && n.Right - n.Left >= n.Bottom - n.Top) // панель сбоку — намёт на краю рабочей области
                {
                    double top = double.NaN;
                    try { top = PointFromScreen(new Point(n.Left, n.Top)).Y; } catch { }
                    if (!double.IsNaN(top))
                    {
                        top = Math.Min(top, _screenBottom - 1);
                        if (top >= 0 && Math.Abs(top - _floorTarget) >= 0.3) { _floorTarget = top; _trayMoving = 0.4; }
                    }
                }
            }
            if (dt > 0 && _trayMoving > 0) _trayMoving -= dt;
            // намёт едет за кромкой плавно (быстрое сглаживание), а не телепортируется скачками опроса
            if (dt > 0 && Math.Abs(_floorTop - _floorTarget) > 0.05)
            {
                _floorTop += (_floorTarget - _floorTop) * (1 - Math.Exp(-dt * 24));
                if (Math.Abs(_floorTop - _floorTarget) <= 0.05) _floorTop = _floorTarget;
                _trayMoving = Math.Max(_trayMoving, 0.05);
                if (_floor != null) { Place(_floor, new Rect(_spanL, _floorTop, _spanR - _spanL, 1)); _floorRedraw = true; }
            }
        }

        // ---------- окна ----------

        private static readonly uint _ownPid = (uint)Environment.ProcessId;

        /// <summary>Снимок одного окна от фонового перечисления: всё, что можно узнать без WPF.</summary>
        private sealed class WinSnap
        {
            public IntPtr Hwnd; public NativeRect Frame; public bool Titled, Zoomed, Tray;
        }

        private List<WinSnap> _scanResult;
        private int _scanBusy;
        private readonly List<Rect> _aboveBuf = new();
        private readonly HashSet<IntPtr> _seenBuf = new();

        /// <summary>
        /// Свои окна, которые считаются обычными окнами со снегом: сейчас это окно настроек.
        /// Остров, оверлеи и всплывашки в список не попадают — они снег не держат и другие окна не закрывают.
        /// </summary>
        private static HashSet<IntPtr> OwnLedgeWindows()
        {
            var set = new HashSet<IntPtr>();
            try
            {
                var app = Application.Current;
                if (app == null) return set;
                foreach (Window w in app.Windows)
                    if (w is Isle.Views.SettingsWindow && w.IsVisible && w.WindowState != WindowState.Minimized)
                    {
                        var h = new WindowInteropHelper(w).Handle;
                        if (h != IntPtr.Zero) set.Add(h);
                    }
            }
            catch { }
            return set;
        }

        /// <summary>Запустить перечисление окон в фоне (EnumWindows + DWM — не на потоке кадров). Один за раз.</summary>
        private void KickScan()
        {
            var host = Window.GetWindow(this);
            if (host == null) return;
            IntPtr own;
            try { own = new WindowInteropHelper(host).Handle; } catch { return; }
            if (own == IntPtr.Zero || Interlocked.Exchange(ref _scanBusy, 1) == 1) return;
            var allowed = OwnLedgeWindows();
            _statScans++;
            Task.Run(() =>
            {
                try { Volatile.Write(ref _scanResult, Snapshot(own, allowed)); }
                catch { }
                finally { Volatile.Write(ref _scanBusy, 0); }
            });
        }

        /// <summary>Окна ниже острова по Z (сверху вниз): видимые, не свёрнутые, не «спрятанные», свои — только из белого списка.</summary>
        private static List<WinSnap> Snapshot(IntPtr own, HashSet<IntPtr> allowedOwn)
        {
            var res = new List<WinSnap>(64);
            bool below = false;
            var cls = new System.Text.StringBuilder(64);
            EnumWindows((hwnd, _) =>
            {
                if (hwnd == own) { below = true; return true; }
                if (!below || !IsWindowVisible(hwnd) || IsIconic(hwnd)) return true;
                // свои окна (слой падающих комьев, всплывашки острова) не закрывают чужие и снег не держат
                Isle.Native.Win32.GetWindowThreadProcessId(hwnd, out uint pid);
                if (pid == _ownPid && !allowedOwn.Contains(hwnd)) return true;
                if (IsCloaked(hwnd) || !GetFrame(hwnd, out var n)) return true;
                if (n.Right - n.Left < 8 || n.Bottom - n.Top < 8) return true;
                cls.Clear();
                GetClassName(hwnd, cls, cls.Capacity);
                string c = cls.ToString();
                if (c is "Progman" or "WorkerW") return true;
                res.Add(new WinSnap
                {
                    Hwnd = hwnd, Frame = n,
                    Tray = c is "Shell_TrayWnd" or "Shell_SecondaryTrayWnd",
                    Titled = GetWindowTextLength(hwnd) > 0,
                    Zoomed = IsZoomed(hwnd),
                });
                return res.Count < 400;
            }, IntPtr.Zero);
            return res;
        }

        private WindowLedge FindLedge(IntPtr hwnd)
        {
            for (int i = 0; i < _ledges.Count; i++) if (_ledges[i].Hwnd == hwnd) return _ledges[i];
            return null;
        }

        /// <summary>Применить снимок окон: новые окна получают сугроб, закрытые участки краёв пересчитываются, пропавшие осыпаются.</summary>
        private bool ApplyScan(List<WinSnap> snap, double sourceBottom, bool snowing)
        {
            var host = Window.GetWindow(this);
            if (host == null) return false;
            _screenBottom = SystemParameters.VirtualScreenTop + SystemParameters.VirtualScreenHeight - host.Top;

            bool changed = false;
            var above = _aboveBuf; above.Clear();      // окна выше по Z — закрывают тех, кто ниже
            var seen = _seenBuf; seen.Clear();
            foreach (var s in snap)
            {
                Rect r;
                try { r = ToLocal(s.Frame); } catch { continue; }
                var ledge = FindLedge(s.Hwnd);
                // развёрнутое окно упирается в верх экрана — сугробу там не место
                bool candidate = !s.Tray && s.Titled
                    && r.Width >= 120 && r.Height >= 90 && r.Top >= _spanT + 4 && !s.Zoomed
                    && Math.Min(r.Right, _spanR) - Math.Max(r.Left, _spanL) >= 60
                    && (double.IsNaN(sourceBottom) || r.Top >= sourceBottom - 3) && r.Top < _spanB;
                if (ledge == null && candidate && snowing)
                {
                    ledge = new WindowLedge { Hwnd = s.Hwnd, Max = MaxDepth * (0.8 + 0.3 * Random.Shared.NextDouble()) };
                    Place(ledge, r);
                    _ledges.Add(ledge);
                }
                if (ledge != null)
                {
                    seen.Add(s.Hwnd);
                    // окна со снегом двигает Track каждый кадр (там же считается скорость и срыв снега);
                    // пустые — переставляем здесь, чтобы снежинки садились на окно там, где оно сейчас
                    if (!HasDepth(ledge.Depths) || Math.Abs(ledge.Width - r.Width) > 0.5) Place(ledge, r);
                    if (UpdateVisibility(ledge, above)) { ledge.Dirty = true; changed = true; }
                }
                above.Add(r);
            }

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
                // плавный шум вместимости из трёх «октав»: длинные сугробы, средние бугры и мелкая рябь.
                // У намёта на панели задач (Hwnd == 0) перепады сильнее — настоящие наносы с ложбинами
                var room = new double[cells];
                bool drift = l.Hwnd == IntPtr.Zero;
                double ph0 = Random.Shared.NextDouble() * 6.3, ph1 = Random.Shared.NextDouble() * 6.3, ph2 = Random.Shared.NextDouble() * 6.3;
                double f0 = 0.04 + 0.03 * Random.Shared.NextDouble(), f1 = 0.15 + 0.12 * Random.Shared.NextDouble(), f2 = 0.5 + 0.4 * Random.Shared.NextDouble();
                double baseK = drift ? 0.55 : 0.70, a0 = drift ? 0.26 : 0.12, a1 = drift ? 0.16 : 0.14, a2 = drift ? 0.07 : 0.04, lo = drift ? 0.2 : 0.4;
                for (int i = 0; i < cells; i++)
                    room[i] = l.Max * Math.Clamp(baseK + a0 * Math.Sin(i * f0 + ph0) + a1 * Math.Sin(i * f1 + ph1) + a2 * Math.Sin(i * f2 + ph2), lo, 1);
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
            // левая кнопка зажата и окно на переднем плане — значит, его тащат за заголовок
            bool mouseDown = (GetAsyncKeyState(0x01) & 0x8000) != 0;
            IntPtr fg = mouseDown ? GetForegroundWindow() : IntPtr.Zero;
            for (int k = _ledges.Count - 1; k >= 0; k--)
            {
                var l = _ledges[k];
                if (!HasDepth(l.Depths)) { l.Grabbed = false; continue; }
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
                // окно схватили и тащат: снег сразу начинает сыпаться комьями и осыпается за ~0,4 с — как с настоящего подоконника
                bool grabbed = fg == l.Hwnd && (dx * dx + dy * dy) > 0.5;
                if (grabbed)
                {
                    frac = Math.Min(1, frac + (l.Grabbed ? 0 : 0.3) + 3.5 * dt);
                    l.Grabbed = true;
                }
                else if (fg != l.Hwnd) l.Grabbed = false;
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
                // у низа экрана снег копится в настоящие наносы: высокий потолок, крутой откос, бугристая «вместимость»
                _floor = new WindowLedge { Hwnd = IntPtr.Zero, Max = FloorMax, Slope = 1.6 };
                Place(_floor, new Rect(_spanL, _floorTop, _spanR - _spanL, 1));
            }
            int cell = Math.Clamp((int)((x - _floor.Left) / Math.Max(1, _floor.Width) * _floor.Depths.Length), 0, _floor.Depths.Length - 1);
            _floor.Depths[cell] = Math.Min(RoomAt(_floor, cell), _floor.Depths[cell] + amount);
            _floor.Dirty = true;
            return _floorTop - _floor.Depths[cell] * .6;
        }

        /// <summary>Снежинка (полноэкранный режим) долетела до кромки панели задач — кормит намёт.</summary>
        private bool TryLandOnFloor(ref Flake flake, double oldY)
        {
            if (PlowOnFloor || double.IsNaN(_floorTop) || oldY > _floorTop + 1 || flake.Y < _floorTop - 1 || flake.X < _spanL || flake.X > _spanR) return false;
            FeedFloor(flake.X, (0.8 + flake.R * 0.12) * PileGain * _pileSpeed * Lerp(.7, 1.3, Rnd()));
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
                l.Depths[cell] = Math.Min(RoomAt(l, cell), l.Depths[cell] + (1.1 + flake.R * 0.15) * PileGain * _pileSpeed * Lerp(.7, 1.3, Rnd()));
                l.Dirty = true;
                return true;
            }
            return false;
        }

        // ---------- курсор сдувает снег ----------

        private int _dustBudget;

        /// <summary>
        /// Снежная пыль от взмаха курсора: несколько пылинок на ячейку, летят по направлению движения, тормозятся воздухом,
        /// растут и угасают плавно (≈1 с); редкая крупинка — настоящая мелкая частица. Число пылинок за кадр ограничено.
        /// </summary>
        private void SpawnDust(double x, double y, double spread, double amount, double cvx, double cvy)
        {
            int n = Math.Clamp((int)Math.Ceiling(amount * .8), 1, 3);
            double sp = Math.Sqrt(cvx * cvx + cvy * cvy);
            double vx0 = Math.Clamp(cvx * .55, -900, 900), vy0 = Math.Clamp(cvy * .25, -300, 300);
            for (int k = 0; k < n && _np < MaxPuffs * 7 / 10 && _dustBudget > 0; k++, _dustBudget--)
            {
                ref var p = ref _puffs[_np++];
                p.X = x + (Rnd() - .5) * spread;
                p.Y = y - Rnd() * 3;
                double j = 1 + sp / 1500;
                p.Vx = vx0 * Lerp(.5, 1.15, Rnd()) + (Rnd() - .5) * 70 * j;
                p.Vy = vy0 - Lerp(15, 120, Rnd()) + (Rnd() - .5) * 50 * j;
                p.R = Lerp(.8, 2.0, Rnd());
                p.Age = 0;
                p.Life = Lerp(.7, 1.5, Rnd());
                p.Drag = Lerp(1.3, 2.4, Rnd());
                p.G = Lerp(30, 110, Rnd());
            }
        }

        private bool Blow(double dt)
        {
            _dustBudget = 16;   // пылинок за кадр — не больше 16, и пока общий запас не выбран на 70% (остальное — для ударов комьев)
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
                    double take = Math.Min(d, Math.Min(10, Math.Max(0.9, d * sweep)));   // глубокий сугроб за один взмах не сметается весь
                    l.Depths[i] = d - take;
                    // пудра: облачко летит по ходу курсора (влево — значит влево), чуть вверх, плывёт и медленно тает
                    SpawnDust(x, y, step, take, cvx, cvy);
                    l.Dirty = true;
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
            // глубокие сугробы стали выше — комьев на ячейку не больше четырёх, зато крупнее (иначе обвал съедает все кадры)
            int count = spray ? Math.Clamp((int)Math.Ceiling(amount * 1.5), 1, 3) : Math.Clamp((int)Math.Ceiling(amount * .7), 1, 4);
            double jv = spray ? 140 : 60;
            for (int k = 0; k < count && _nc < MaxClumps; k++)
            {
                ref var c = ref _clumps[_nc++];
                c.X = x + (Rnd() - .5) * spread;
                c.Y = y - Rnd() * 2;
                c.Vx = vx + (Rnd() - .5) * jv;
                c.Vy = vy - Rnd() * (spray ? 60 : 30) + (spray ? (Rnd() - .5) * jv : 0);
                c.R = Lerp(rMin, rMax, Rnd()) * (!spray ? Math.Clamp(.85 + amount * .12, 1, 1.6) : 1);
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
                        l.Depths[cell] = Math.Min(RoomAt(l, cell), l.Depths[cell] + c.R * .5);
                        l.Dirty = true;
                        landed = true;
                        puffY = l.Top - l.Depths[cell] * .6;
                        break;
                    }
                // долетел до кромки панели задач — тонкий намёт
                if (!landed && c.Vy > 0 && !PlowOnFloor && c.From != (IntPtr)FloorId && !double.IsNaN(_floorTop) && oldY <= _floorTop + 1 && c.Y >= _floorTop - 1 && c.X >= _spanL && c.X <= _spanR)
                {
                    puffY = FeedFloor(c.X, c.R * .5);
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
                p.Drag = 3.2; p.G = 380;
            }
        }

        private void UpdatePuffs(double dt)
        {
            // у пылинок одинаковый набор сопротивлений на пачку кадров — экспоненты считаем по значению Drag каждой
            for (int i = _np - 1; i >= 0; i--)
            {
                ref var p = ref _puffs[i];
                p.Age += dt;
                if (p.Age >= p.Life || p.Y > _screenBottom + 10 || p.X < _spanL - 40 || p.X > _spanR + 40) { _puffs[i] = _puffs[--_np]; continue; }
                double kx = Math.Exp(-dt * p.Drag), ky = Math.Exp(-dt * p.Drag * .45);
                p.Vx *= kx;
                p.Vy = p.Vy * ky + p.G * dt;
                p.X += p.Vx * dt; p.Y += p.Vy * dt;
            }
        }

        // шаги перерисовки слоёв оверлея: снежинки плывут медленно (≤ 40 точек/с) — 40 Гц им за глаза; комья, пудра и бульдозер быстрее — 60 Гц
        private const double FlakeStep = 1 / 40.0, FastStep = 1 / 60.0;

        private void UpdateOverlay(double dt)
        {
            var floorCap = _floor?.Cap;
            bool full = _full && (_n > 0 || HasSnow || _plowing);
            if (_nc == 0 && _np == 0 && floorCap == null && !full && !_plowing)
            {
                if (_overlay != null) CloseOverlay();
                _floorRedraw = false; _fullRedraw = false; _pilesPending = false; _flakeWas = false; _clumpWas = false;
                return;
            }
            var host = Window.GetWindow(this);
            if (host == null) return;
            try
            {
                if (_overlay != null && _overlay.Full != _full) CloseOverlay();   // сменился режим — нужен другой путь отрисовки
                _overlay ??= new FallingSnowOverlay(_full);
                _pilesAcc += dt; _flakeAcc += dt; _clumpAcc += dt;
                double tol = dt * .5;   // допуск в полкадра: на 144 Гц шаг 1/60 иначе округлялся бы до 48 Гц

                // слой сугробов — только когда что-то изменилось (силуэт, положение окна, перекрытие), не чаще 60 Гц
                bool rP = (_pilesPending || _floorRedraw) && (_blowHot > 0 || _trayMoving > 0 || _pilesAcc + tol >= FastStep);
                if (rP) { _pilesAcc = 0; _pilesPending = false; _floorRedraw = false; _statRedrawP++; }

                // слой снежинок и бульдозера — пока они есть; после последней снежинки — ещё один раз, чтобы стереть
                bool flakesNow = (_full && (_n > 0 || _fullRedraw)) || _plowing;
                double fStep = _plowing ? FastStep : FlakeStep;
                bool rF = (flakesNow || _flakeWas) && _flakeAcc + tol >= fStep;
                if (rF) { _flakeAcc = 0; _flakeWas = flakesNow; _fullRedraw = false; _statRedrawF++; }

                // слой комьев и пыли — пока они летят (и один раз после); летят быстро — каждый кадр, в частоту монитора
                bool clumpsNow = _nc > 0 || _np > 0;
                bool rC = clumpsNow || _clumpWas;
                if (rC) { _clumpAcc = 0; _clumpWas = clumpsNow; _statRedrawC++; }

                if (_full)
                    _overlay.PresentFull(host, _clumps, _nc, _puffs, _np, floorCap, _floorTop, _floor?.Left ?? 0,
                                         _drawPiles ??= DrawPiles, _drawFlakes ??= DrawFlakeLayer, rP, rF, rC);
                else
                    _overlay.Present(host, _clumps, _nc, _puffs, _np, floorCap, _floorTop, _screenBottom, rP, rC, PlowDrawer, PlowY, rF);
            }
            catch { CloseOverlay(); }
        }

        private Action<DrawingContext> _drawPiles, _drawFlakes;

        /// <summary>Слой снежинок: летящий снег и бульдозер.</summary>
        private void DrawFlakeLayer(DrawingContext dc)
        {
            DrawFlakes(dc);
            DrawPlow(dc);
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
        [ThreadStatic] private static double[] _capA, _capB;
        private static readonly List<Point> _capPts = new(512);   // только поток интерфейса

        private static Geometry BuildSnowCap(double width, double[] depths, List<(double A, double B)> spans, bool taperEnds)
        {
            if (!HasDepth(depths) || width < 1) return null;
            // снежинки оседают в ячейках, а силуэт должен читаться как мягкий сугроб — сглаживаем соседей (два прохода; буферы общие, в кадре не выделяем)
            int n = depths.Length;
            if (_capA == null || _capA.Length < n) { _capA = new double[n + 64]; _capB = new double[n + 64]; }
            var prof = _capA; var soft = _capB;
            Array.Copy(depths, prof, n);
            for (int pass = 0; pass < 3; pass++)
            {
                for (int j = 0; j < n; j++)
                    soft[j] = prof[Math.Max(0, j - 1)] * 0.25 + prof[j] * 0.5 + prof[Math.Min(n - 1, j + 1)] * 0.25;
                (prof, soft) = (soft, prof);
            }
            double cell = width / n;
            double edge = taperEnds ? Math.Min(14, width * 0.3) : 0;   // у Win11 радиус угла ~8 px — к краю снег сходит на нет заранее

            // границы текущего открытого участка и длина скругления на его концах (у чужого окна снег сходит на нет, а не обрубается)
            double runA = 0, runB = width, taperA = edge, taperB = edge, insA = 0, insB = 0;
            const double GapTaper = 12;

            double H(double x)
            {
                double t = x / cell - 0.5;
                int i = (int)Math.Floor(t);
                double f = t - i;
                double a = prof[Math.Clamp(i, 0, n - 1)], b = prof[Math.Clamp(i + 1, 0, n - 1)];
                double h = a + (b - a) * (f * f * (3 - 2 * f));   // плавный переход между ячейками
                if (taperA > 0 || taperB > 0)
                {
                    double ua = taperA > 0 ? Math.Clamp((x - runA - insA) / taperA, 0, 1) : 1;
                    double ub = taperB > 0 ? Math.Clamp((runB - insB - x) / taperB, 0, 1) : 1;
                    double u = Math.Min(ua, ub);
                    h *= u * u * (3 - 2 * u);
                }
                return h;
            }

            var geo = new StreamGeometry();
            using (var ctx = geo.Open())
            {
                var pts = _capPts; pts.Clear();
                // шаг выборки профиля: у обычного края — 2,5 точки; у очень широкого (намёт на весь экран) — реже,
                // до одной точки на 2 ячейки: геометрия в разы легче, а на глаз бугры те же
                double sampleStep = width > 1500 ? 2 * cell : width > 600 ? cell : 2.5;
                void Run(double a, double b)
                {
                    runA = a; runB = b;
                    // конец участка у края окна — как и раньше (edge); у чужого окна — мягкий спад GapTaper (у намёта на панели концов нет)
                    taperA = a <= 0.5 ? edge : (taperEnds ? GapTaper : 0);
                    taperB = b >= width - 0.5 ? edge : (taperEnds ? GapTaper : 0);
                    // у края окна снег сходит на нет чуть раньше: не залезает на скруглённый угол (Win11 — ~8 px)
                    insA = a <= 0.5 && taperEnds ? 3 : 0;
                    insB = b >= width - 0.5 && taperEnds ? 3 : 0;
                    // участок [a, b] режем на куски, где снег реально есть (высота > порога) — без плоских полосок
                    double step = sampleStep;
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
