using System.Windows.Media;

namespace Isle.Helpers
{
    /// <summary>
    /// Акцент: один цвет («#4ADE80») или градиент из двух («#22D3EE>#A855F7»).
    /// Градиент кладётся в ресурс Accent целиком — кнопки, таймер, полоски музыки переливаются.
    /// </summary>
    public static class AccentPaint
    {
        public static (Color a, Color? b) Parse(string s)
        {
            var parts = (s ?? "").Split('>');
            // каждый конец разбираем отдельно: опечатка во втором цвете не должна отменять первый
            var a = TryColor(parts[0]) ?? Color.FromRgb(0xEC, 0xEC, 0xF1);
            Color? b = parts.Length > 1 ? TryColor(parts[1]) : null;
            return (a, b);
        }

        /// <summary>Цвет из текста («#RRGGBB» и т. п.) или null, если текст не цвет.</summary>
        private static Color? TryColor(string text)
        {
            try { return (Color)ColorConverter.ConvertFromString(text.Trim()); }
            catch { return null; }
        }

        /// <summary>
        /// Основной цвет (текст, контурные значки, точки): у градиента — более светлый из концов.
        /// Середина по RGB выходила тусклее обоих концов («Аврора» давала серо-синий).
        /// </summary>
        public static Color Main(string s)
        {
            var (a, b) = Parse(s);
            if (b is not Color c) return a;
            static double L(Color x) => 0.2126 * x.R + 0.7152 * x.G + 0.0722 * x.B;
            return L(a) >= L(c) ? a : c;
        }

        /// <summary>Кисть: градиент слева направо (angle 0) или снизу вверх (angle 90, для полосок музыки).</summary>
        public static Brush Brush(string s, double angle = 0)
        {
            var (a, b) = Parse(s);
            Brush br = b is Color c
                ? angle == 90 ? new LinearGradientBrush(a, c, new System.Windows.Point(0, 1), new System.Windows.Point(0, 0))
                              : new LinearGradientBrush(a, c, angle)
                : new SolidColorBrush(a);
            br.Freeze();
            return br;
        }

        public static bool IsGradient(string s) => (s ?? "").Contains('>');
    }
}
