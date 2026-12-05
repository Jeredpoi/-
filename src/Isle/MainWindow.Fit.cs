using System;
using System.Windows;
using System.Windows.Media;
using System.Windows.Threading;
using Isle.Native;
using Isle.Services;

namespace Isle
{
    /// <summary>
    /// Окно острова по размеру «текущее состояние + запас». Окно с прозрачностью (layered) на каждый кадр целиком
    /// вычитывается из видеокарты, стоимость кадра пропорциональна его площади — поэтому свёрнутая пилюля живёт в маленьком окне.
    /// Растёт окно сразу (до начала пружины), уменьшается только когда пружина остановилась и прошло ~150 мс.
    /// Размер меняется только на границах (старт раскрытия, смена цели, конец сворачивания) — не каждый кадр.
    /// </summary>
    public partial class MainWindow
    {
        // запас в точках (до масштаба): по бокам — тень (28), перелёт пружины (16), гирлянда; снизу — жидкий край (~50),
        // тень (~34), гирлянда (14), снег у острова (плавно гаснет у низа окна). Поля Margin самого острова (24/24) считаются отдельно.
        private const double FitSide = 56, FitBottom = 110;
        private const double FitStepW = 80, FitStepH = 40;  // ступени: мелкая смена пилюли окно не дёргает
        private const double FullW = 1010, FullH = 660;     // полный размер окна — как раньше (раскрытая панель + перелёт)

        private Size _winDip;                 // размер окна сейчас, DIP
        private DispatcherTimer _fitTimer;
        private long _fitLogAt; private int _fitFrames;

        private static double FitScale => Math.Clamp(AppSettings.Current.Scale, 0.7, 2.0);

        /// <summary>Размер окна под остров заданного размера (DIP острова до масштаба) с запасом и ступенями, не больше полного.</summary>
        private static Size FitNeed(double iw, double ih)
        {
            double sc = FitScale;
            double w = FullW * sc;   // ширина окна постоянная — см. SetWindowDip
            double h = Math.Ceiling((ih + 24 + FitBottom) / FitStepH) * FitStepH * sc;
            return new Size(Math.Min(w, FullW * sc), Math.Min(h, FullH * sc));
        }

        /// <summary>Окно сразу в полный размер (перед раскрытием панели).</summary>
        private void FitWindowFull()
        {
            _fitTimer?.Stop();
            double sc = FitScale;
            if (Math.Abs(_winDip.Width - FullW * sc) > 0.5 || Math.Abs(_winDip.Height - FullH * sc) > 0.5) SetWindowDip(FullW * sc, FullH * sc);
        }

        /// <summary>Перед пружиной к новой цели: окно только растёт (если запаса не хватает — ступенькой), уменьшать будет таймер.</summary>
        private void FitWindowGrow(double iw, double ih)
        {
            _fitTimer?.Stop();
            var need = FitNeed(iw, ih);
            double w = Math.Max(_winDip.Width, need.Width), h = Math.Max(_winDip.Height, need.Height);
            if (Math.Abs(w - _winDip.Width) > 0.5 || Math.Abs(h - _winDip.Height) > 0.5) SetWindowDip(w, h);
        }

        /// <summary>Пружина остановилась — через ~150 мс окно ужимается под свёрнутое состояние.</summary>
        private void ScheduleFitShrink()
        {
            if (_fitTimer == null)
            {
                _fitTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(150) };
                _fitTimer.Tick += (_, __) => { _fitTimer.Stop(); TryFitShrink(); };
            }
            _fitTimer.Stop();
            _fitTimer.Start();
        }

        private void TryFitShrink()
        {
            if (_spActive || State == IslandState.Expanded) return;          // пружина снова пошла или панель открыта
            if (ExpandedView.Visibility == Visibility.Visible) return;       // панель ещё видна (прерванное сворачивание)
            var need = FitNeed(_sizeTarget.Width, _sizeTarget.Height);
            double sc = FitScale;
            // гистерезис: ужимаем, только если окно больше нужного хотя бы на две ступени (пилюля на границе ступеней окно не дёргает)
            bool shrinkW = false;
            bool shrinkH = _winDip.Height >= need.Height + 2 * FitStepH * sc - 0.5;
            if (!shrinkW && !shrinkH) return;
            SetWindowDip(shrinkW ? need.Width : _winDip.Width, shrinkH ? need.Height : _winDip.Height);
        }

        /// <summary>Поставить размер окна: одним SetWindowPos без активации и смены порядка; остров по центру экрана и у верха.</summary>
        private void SetWindowDip(double w, double h)
        {
            // ширину не трогаем никогда: при смене ширины WPF успевает показать кадр со старой раскладкой — остров прыгал влево-вправо.
            // Меняется только высота, верх окна прибит к краю экрана — содержимое не сдвигается ни на пиксель.
            w = FullW * FitScale;
            if (_hwnd == IntPtr.Zero)
            {
                _winDip = new Size(w, h);
                Height = h;
                return;
            }
            if (Math.Abs(h - _winDip.Height) < 0.5 && Math.Abs(w - _winDip.Width) < 0.5) return;
            _winDip = new Size(w, h);
            var dpi = VisualTreeHelper.GetDpi(this);
            int pw = (int)Math.Round((ActualWidth > 0 ? ActualWidth : w) * dpi.DpiScaleX), ph = (int)Math.Ceiling(h * dpi.DpiScaleY);
            SetWindowPos(_hwnd, IntPtr.Zero, 0, 0, pw, ph, 0x0010 | 0x0004 | 0x0002); // SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE
        }

        /// <summary>Раз в ~10 с: размер окна острова в физических пикселях и число кадров — по журналу видно, во что обходится кадр.</summary>
        private void FitLogTick()
        {
            _fitFrames++;
            long now = System.Diagnostics.Stopwatch.GetTimestamp();
            if (_fitLogAt == 0) { _fitLogAt = now; return; }
            if (now - _fitLogAt < 10 * System.Diagnostics.Stopwatch.Frequency) return;
            var dpi = VisualTreeHelper.GetDpi(this);
            int pw = (int)Math.Round(ActualWidth * dpi.DpiScaleX), ph = (int)Math.Round(ActualHeight * dpi.DpiScaleY);
            Journal.Debug("render", "окно острова: " + pw + "×" + ph + " px (" + Math.Round(pw * (double)ph / 1000.0) + " тыс. px), кадров за 10 с: " + _fitFrames);
            _fitLogAt = now; _fitFrames = 0;
        }
    }
}
