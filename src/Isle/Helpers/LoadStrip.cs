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

        private readonly TextBlock _cpu, _ram, _gpu, _net;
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

        private TextBlock Item(string iconPath, out UIElement icon)
        {
            var ic = new Icon { Data = iconPath, Width = 13, Height = 13, StrokeWidth = 2, Foreground = Dim, VerticalAlignment = VerticalAlignment.Center };
            var tb = new TextBlock
            {
                FontSize = 12, FontWeight = FontWeights.SemiBold, Foreground = Num, VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(4, 0, 0, 0)
            };
            Typography.SetNumeralAlignment(tb, FontNumeralAlignment.Tabular);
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
        }

        private void ApplyText(LoadSnapshot s)
        {
            _cpu.Text = s.Cpu + "%";
            _ram.Text = s.Ram + "%";
            if (s.HasGpu) _gpu.Text = s.Gpu + "%";
            _net.Text = SystemLoad.FormatShort(s.NetDown);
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
