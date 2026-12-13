using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>
    /// Нагрузка ПК в свёрнутой чёлке: «[ЦП] 32% · [видеокарта] 18% · [память] 61% · [↓] 2,6М» — значки и мелкие цифры.
    /// Чем выше нагрузка, тем краснее цифра. Видеокарту прячет, если счётчиков нет.
    /// </summary>
    public class LoadStrip : StackPanel
    {
        private static readonly Brush Num = Freeze(new SolidColorBrush(Color.FromRgb(0xEC, 0xEC, 0xF1)));
        private static readonly Brush Dim = Freeze(new SolidColorBrush(Color.FromRgb(0xB9, 0xB9, 0xC3)));

        private readonly RollingNumber _cpu, _ram, _gpu, _net;
        private bool _shown; // первое значение — сразу, дальше цифры прокручиваются
        private readonly UIElement _gpuIcon;
        private readonly StackPanel _title;
        private readonly Border _rec;
        private bool _hasGpu = true;

        public LoadStrip()
        {
            Orientation = Orientation.Horizontal;
            VerticalAlignment = VerticalAlignment.Center;
            HorizontalAlignment = HorizontalAlignment.Center;
            _rec = new Border
            {
                Width = 8, Height = 8, CornerRadius = new CornerRadius(4), Background = Freeze(new SolidColorBrush(Color.FromRgb(0xF8, 0x71, 0x71))),
                Margin = new Thickness(0, 0, 10, 0), VerticalAlignment = VerticalAlignment.Center, Visibility = Visibility.Collapsed
            };
            Children.Add(_rec);
            _title = new StackPanel { Orientation = Orientation.Horizontal, Visibility = Visibility.Collapsed, Margin = new Thickness(0, 0, 14, 0) };
            _title.Children.Add(new Icon { Data = Icons.Gamepad, Width = 15, Height = 15, StrokeWidth = 2, Foreground = Num, VerticalAlignment = VerticalAlignment.Center });
            _title.Children.Add(new TextBlock { Text = "Игровой режим", FontSize = 12, FontWeight = FontWeights.SemiBold, Foreground = Num, Margin = new Thickness(6, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center });
            Children.Add(_title);
            _cpu = Item(Icons.Cpu, out _);
            _gpu = Item(Icons.Gpu, out _gpuIcon);
            _ram = Item(Icons.Ram, out _);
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
            var cell = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(Children.Count == 2 ? 0 : 11, 0, 0, 0) };
            cell.Children.Add(ic); cell.Children.Add(tb);
            Children.Add(cell);
            icon = cell;
            return tb;
        }

        /// <summary>Ширина пилюли под этот набор значений.</summary>
        public static double PillWidth(bool hasGpu, bool titled = false, bool rec = false) => (hasGpu ? 260 : 206) + (titled ? 124 : 0) + (rec ? 18 : 0);

        /// <summary>Красная точка слева: OBS пишет или ведёт трансляцию.</summary>
        public bool Rec
        {
            get => _rec.Visibility == Visibility.Visible;
            set { var v = value ? Visibility.Visible : Visibility.Collapsed; if (_rec.Visibility != v) _rec.Visibility = v; }
        }

        /// <summary>Слева подпись «Игровой режим» (OLED: чёлку вызвали посмотреть, места не жалко).</summary>
        public bool Titled
        {
            get => _title.Visibility == Visibility.Visible;
            set { var v = value ? Visibility.Visible : Visibility.Collapsed; if (_title.Visibility != v) _title.Visibility = v; }
        }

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
            PutLoad(_cpu, s.Cpu);
            if (s.HasGpu) PutLoad(_gpu, s.Gpu);
            PutLoad(_ram, s.Ram);
            Put(_net, SystemLoad.FormatShort(s.NetDown));
        }

        private void PutLoad(RollingNumber n, int percent)
        {
            Put(n, percent + "%");
            var b = BrushFor(percent);
            if (!ReferenceEquals(n.Foreground, b)) n.Foreground = b;
        }

        // кисть на каждый процент готовим один раз
        private static readonly Brush[] ByPercent = new Brush[101];

        private static Brush BrushFor(int percent)
        {
            percent = System.Math.Clamp(percent, 0, 100);
            return ByPercent[percent] ??= percent <= CalmUpTo ? Num : Freeze(new SolidColorBrush(LoadColor(percent)));
        }

        private const int CalmUpTo = 60, HotAt = 75, MaxAt = 92;
        private static readonly Color Calm = Color.FromRgb(0xEC, 0xEC, 0xF1), Hot = Color.FromRgb(0xFF, 0xB5, 0x47), Max = Color.FromRgb(0xFF, 0x4D, 0x4D);

        /// <summary>Цвет цифры: до 60 % обычный, на 70 % уже заметно жёлтый, к 75 % — оранжевый, с 92 % — красный; между ними плавно.</summary>
        internal static Color LoadColor(int percent) =>
            percent <= CalmUpTo ? Calm
            : percent <= HotAt ? Mix(Calm, Hot, (percent - CalmUpTo) / (double)(HotAt - CalmUpTo))
            : Mix(Hot, Max, System.Math.Min(1, (percent - HotAt) / (double)(MaxAt - HotAt)));

        private static Color Mix(Color a, Color b, double k) =>
            Color.FromRgb((byte)(a.R + (b.R - a.R) * k), (byte)(a.G + (b.G - a.G) * k), (byte)(a.B + (b.B - a.B) * k));

        private void Put(RollingNumber n, string text)
        {
            if (_shown) n.SetText(text); else n.Snap(text);
        }

        /// <summary>Для стенда: пилюля нагрузки в обрамлении свёрнутой чёлки с вымышленными значениями.</summary>
        public static FrameworkElement Still(LoadSnapshot s, bool titled = false)
        {
            var strip = new LoadStrip { Titled = titled };
            strip.Apply(s);
            return new Border
            {
                Width = PillWidth(s.HasGpu, titled), Height = 34, CornerRadius = new CornerRadius(18), Background = Brushes.Black,
                Child = strip
            };
        }
    }
}
