using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>
    /// Нагрузка ПК в свёрнутой чёлке: «[ЦП] 32% · [память] 61% · [видеокарта] 18% · [↓] 2,6М» — значки и мелкие цифры.
    /// Видеокарту прячет, если счётчиков нет.
    /// </summary>
    public class LoadStrip : StackPanel
    {
        private static readonly Brush Num = Freeze(new SolidColorBrush(Color.FromRgb(0xEC, 0xEC, 0xF1)));
        private static readonly Brush Dim = Freeze(new SolidColorBrush(Color.FromRgb(0xB9, 0xB9, 0xC3)));

        private readonly RollingNumber _cpu, _ram, _gpu, _net;
        private bool _shown; // первое значение — сразу, дальше цифры прокручиваются
        private readonly UIElement _gpuIcon;
        private bool _hasGpu = true;

        public LoadStrip()
        {
            Orientation = Orientation.Horizontal;
            VerticalAlignment = VerticalAlignment.Center;
            HorizontalAlignment = HorizontalAlignment.Center;
            _cpu = Item(Icons.Cpu, out _);
            _ram = Item(Icons.Ram, out _);
            _gpu = Item(Icons.Gpu, out _gpuIcon);
            _net = Item(Icons.Download, out _);
            ApplyText(new LoadSnapshot(0, 0, 0, 0, 0));
        }

        private static Brush Freeze(SolidColorBrush b) { b.Freeze(); return b; }

        private RollingNumber Item(string iconPath, out UIElement icon)
        {
            var ic = new Icon { Data = iconPath, Width = 13, Height = 13, StrokeWidth = 2, Foreground = Dim, VerticalAlignment = VerticalAlignment.Center };
            // цифры одной ширины и плавная прокрутка при смене значения — в самом RollingNumber
            var tb = new RollingNumber
            {
                FontSize = 12, FontWeight = FontWeights.SemiBold, Foreground = Num, VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(4, 0, 0, 0)
            };
            var cell = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(Children.Count == 0 ? 0 : 11, 0, 0, 0) };
            cell.Children.Add(ic); cell.Children.Add(tb);
            Children.Add(cell);
            icon = cell;
            return tb;
        }

        /// <summary>Ширина пилюли под этот набор значений.</summary>
        public static double PillWidth(bool hasGpu) => hasGpu ? 252 : 198;

        /// <summary>Показывается ли видеокарта (от этого зависит ширина пилюли).</summary>
        public bool HasGpu => _hasGpu;

        public void Apply(LoadSnapshot s)
        {
            if (s.HasGpu != _hasGpu) { _hasGpu = s.HasGpu; _gpuIcon.Visibility = _hasGpu ? Visibility.Visible : Visibility.Collapsed; }
            ApplyText(s);
            _shown = true; // первое реальное значение — сразу, без прокрутки от нулевых заглушек конструктора
        }

        private void ApplyText(LoadSnapshot s)
        {
            Put(_cpu, s.Cpu + "%");
            Put(_ram, s.Ram + "%");
            if (s.HasGpu) Put(_gpu, s.Gpu + "%");
            Put(_net, SystemLoad.FormatShort(s.NetDown));
        }

        private void Put(RollingNumber n, string text)
        {
            if (_shown) n.SetText(text); else n.Snap(text);
        }

        /// <summary>Для стенда: пилюля нагрузки в обрамлении свёрнутой чёлки с вымышленными значениями.</summary>
        public static FrameworkElement Still(LoadSnapshot s)
        {
            var strip = new LoadStrip();
            strip.Apply(s);
            return new Border
            {
                Width = PillWidth(s.HasGpu), Height = 34, CornerRadius = new CornerRadius(18), Background = Brushes.Black,
                Child = strip
            };
        }
    }
}
