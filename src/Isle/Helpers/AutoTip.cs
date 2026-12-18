using System;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;

namespace Isle.Helpers
{
    /// <summary>
    /// Подсказка с полным текстом у любой обрезанной многоточием строки: проверяем в момент наведения,
    /// ничего не считаем заранее. Свои подсказки (и уже заданные в коде) не трогаем.
    /// </summary>
    public static class AutoTip
    {
        private static readonly DependencyProperty OwnTip = DependencyProperty.RegisterAttached("OwnTip", typeof(bool), typeof(AutoTip));

        public static void Register()
        {
            EventManager.RegisterClassHandler(typeof(TextBlock), UIElement.MouseEnterEvent, new System.Windows.Input.MouseEventHandler(OnEnter));
        }

        private static void OnEnter(object sender, System.Windows.Input.MouseEventArgs e)
        {
            if (sender is not TextBlock tb || tb.TextTrimming == TextTrimming.None || tb.TextWrapping != TextWrapping.NoWrap) return;
            bool own = (bool)tb.GetValue(OwnTip);
            if (tb.ToolTip != null && !own) return;                 // подсказку задали сами
            if (tb.Name != null && tb.Name.StartsWith("Toast", StringComparison.Ordinal)) return; // у плашек уведомлений своя
            var text = tb.Text;
            bool trimmed = false;
            if (!string.IsNullOrEmpty(text) && tb.ActualWidth > 0)
            {
                try
                {
                    var ft = new FormattedText(text, CultureInfo.CurrentUICulture, tb.FlowDirection,
                        new Typeface(tb.FontFamily, tb.FontStyle, tb.FontWeight, tb.FontStretch), tb.FontSize, Brushes.Black,
                        VisualTreeHelper.GetDpi(tb).PixelsPerDip);
                    trimmed = ft.WidthIncludingTrailingWhitespace > tb.ActualWidth + 0.5;
                }
                catch { }
            }
            if (trimmed) { tb.ToolTip = text; tb.SetValue(OwnTip, true); }
            else if (own) { tb.ClearValue(FrameworkElement.ToolTipProperty); tb.SetValue(OwnTip, false); }
        }
    }
}
