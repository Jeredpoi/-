using System.Windows;
using System.Windows.Controls;

namespace Isle.Helpers
{
    /// <summary>
    /// Держит ребёнка в его собственном (фиксированном) размере и ставит по центру сверху, даже если сам уже ребёнка.
    /// Пока остров растёт, раскладка содержимого не пересчитывается каждый кадр — дёргаться нечему.
    /// </summary>
    public class FixedCenter : Decorator
    {
        protected override Size MeasureOverride(Size constraint)
        {
            Child?.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            return new Size(0, 0);
        }

        protected override Size ArrangeOverride(Size arrangeSize)
        {
            if (Child is { } c)
            {
                var d = c.DesiredSize;
                c.Arrange(new Rect((arrangeSize.Width - d.Width) / 2, 0, d.Width, d.Height));
            }
            return arrangeSize;
        }
    }
}
