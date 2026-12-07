using System;
using System.Windows;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Threading;
using Isle.Helpers;
using Isle.Native;
using Isle.Services;

namespace Isle
{
    /// <summary>
    /// Главное окно без AllowsTransparency: прозрачность даёт DWM (см. GpuWindow), а не layered-битмап в ~1010×660 точек на каждый кадр.
    /// Цена: у такого окна прозрачные пиксели ловят мышь сами — поэтому вне «живой» области (остров + запас) окну
    /// включаем WS_EX_TRANSPARENT, и клики уходят в окна под ним. Решает опрос положения курсора (GetCursorPos против
    /// прямоугольника острова в физических пикселях) — он работает и для окон других процессов, в отличие от HTTRANSPARENT
    /// в WM_NCHITTEST, который пропускает клик только окнам того же потока; этот ответ оставлен вторым рубежом на время между опросами.
    /// </summary>
    public partial class MainWindow
    {
        private bool _gpuCompose;
        /// <summary>Значение настройки GPU-композиции на момент запуска — чтобы настройки знали, нужен ли перезапуск.</summary>
        public static bool GpuComposeAtStart { get; private set; }
        private bool _gpuLive = true;       // окно сейчас ловит мышь (WS_EX_TRANSPARENT снят)
        private DispatcherTimer _gpuPoll;
        private const int LiveMarginPx = 8; // запас вокруг острова, физ. пиксели

        /// <summary>Выбрать путь до создания окна: GPU-композиция (если включена в настройках и пробник прошёл) или прежний layered.</summary>
        private void InitGpuCompose()
        {
            string why;
            // эксперимент: серый фон и мёртвая зона кликов были от того, что WPF снимал layered, а DWM-рамка красилась цветом заголовка
            // (оба лечит StyleGuard + «размытие позади»); пока включается только переменной окружения ISLE_GPU_ISLAND=1
            if (Environment.GetEnvironmentVariable("ISLE_GPU_ISLAND") != "1") { _gpuCompose = false; why = "выключено (включается ISLE_GPU_ISLAND=1)"; }
            else _gpuCompose = GpuWindow.Probe(out why);
            AllowsTransparency = !_gpuCompose;
            Journal.Debug("render", _gpuCompose ? "остров: GPU" : "остров: layered (" + why + ")");
            GpuComposeAtStart = false;
        }

        /// <summary>После создания окна: DWM-настройка и опрос курсора для клик-прозрачности.</summary>
        private StyleGuard _gpuGuard;

        private void SetupGpuCompose()
        {
            if (!_gpuCompose) return;
            _gpuGuard = StyleGuard.Attach(_hwnd, GpuWindow.WsExLayered, "render");
            bool ok = GpuWindow.Apply(_hwnd, "render");
            if (_gpuGuard != null) _gpuGuard.Armed = ok;
            if (!ok)
            {
                // настройка не прошла — окно уже без layered-режима, дальше как есть (клики ловит всё окно); просто не включаем опрос
                _gpuCompose = false;
                Journal.Debug("render", "остров: GPU-настройка не удалась, клик-прозрачность отключена");
                return;
            }
            _src.AddHook(GpuHitHook);
            _gpuPoll = new DispatcherTimer(DispatcherPriority.Input) { Interval = TimeSpan.FromMilliseconds(20) };
            _gpuPoll.Tick += (_, __) => UpdateClickThrough();
            _gpuPoll.Start();
            UpdateClickThrough();
        }

        /// <summary>Прямоугольник «живой» области в физических пикселях экрана: остров с запасом (+ запас снизу под жидкий край).</summary>
        private bool TryGetLiveRect(out double l, out double t, out double r, out double b)
        {
            l = t = r = b = 0;
            if (Root.Opacity < 0.01 || Scaler.Visibility != Visibility.Visible || Island.ActualWidth <= 0) return false;
            try
            {
                var tl = Island.PointToScreen(new Point(0, 0));
                var br = Island.PointToScreen(new Point(Island.ActualWidth, Island.ActualHeight));
                double extraBottom = 0;
                if (Edge.IsVisible && Edge.Moving)
                    extraBottom = 24 * DpiY() * ScaleT.ScaleY;
                l = Math.Min(tl.X, br.X) - LiveMarginPx; r = Math.Max(tl.X, br.X) + LiveMarginPx;
                t = Math.Min(tl.Y, br.Y) - LiveMarginPx; b = Math.Max(tl.Y, br.Y) + LiveMarginPx + extraBottom;
                return true;
            }
            catch { return false; }
        }

        private double DpiY() => System.Windows.Media.VisualTreeHelper.GetDpi(this).DpiScaleY;

        private bool PointIsLive(double x, double y)
        {
            if (!TryGetLiveRect(out var l, out var t, out var r, out var b)) return false;
            return x >= l && x <= r && y >= t && y <= b;
        }

        private void UpdateClickThrough()
        {
            if (!_gpuCompose || _hwnd == IntPtr.Zero || !IsVisible) return;
            bool live;
            // кнопка зажата или мышь захвачена (перетаскивание, ползунок) — состояние не трогаем, чтобы не оборвать жест на границе
            if (Mouse.Captured != null || (Win32.GetAsyncKeyState(0x01) & 0x8000) != 0 || (Win32.GetAsyncKeyState(0x02) & 0x8000) != 0) return;
            live = !Win32.GetCursorPos(out var p) || PointIsLive(p.X, p.Y);
            if (live == _gpuLive) return;
            _gpuLive = live;
            int ex = Win32.GetWindowLong(_hwnd, Win32.GWL_EXSTYLE);
            int want = live ? ex & ~GpuWindow.WsExTransparent : ex | GpuWindow.WsExTransparent;
            if (want != ex) Win32.SetWindowLong(_hwnd, Win32.GWL_EXSTYLE, want);
        }

        /// <summary>Второй рубеж: вне живой области окно отвечает HTTRANSPARENT (клик уходит окнам того же потока под ним).</summary>
        private IntPtr GpuHitHook(IntPtr hwnd, int msg, IntPtr w, IntPtr l, ref bool handled)
        {
            if (msg != 0x0084 /* WM_NCHITTEST */ || Mouse.Captured != null) return IntPtr.Zero;
            long v = l.ToInt64();
            int x = (short)(v & 0xFFFF), y = (short)((v >> 16) & 0xFFFF);
            if (PointIsLive(x, y)) return IntPtr.Zero;
            handled = true;
            return new IntPtr(-1); // HTTRANSPARENT
        }
    }
}
