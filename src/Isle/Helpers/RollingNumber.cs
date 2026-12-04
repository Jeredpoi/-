using System;
using System.Collections.Generic;
using System.Globalization;
using System.Windows;
using System.Windows.Documents;
using System.Windows.Media;

namespace Isle.Helpers
{
    /// <summary>
    /// Число «как одометр»: у каждой цифры своя колонка, при смене значения она плавно прокручивается по вертикали
    /// (с лёгким затуханием уходящей и проявлением приходящей цифры). Все цифры одной ширины (табличные),
    /// поэтому текст не дёргается. Колонки выравниваются по правому краю: «9 %» → «10 %» крутит разряды единиц.
    /// Кадры считаются только пока что-то движется и контрол виден — потом обработчик снимается с <see cref="FrameClock"/>.
    /// </summary>
    public class RollingNumber : FrameworkElement
    {
        private const FrameworkPropertyMetadataOptions Look = FrameworkPropertyMetadataOptions.AffectsMeasure | FrameworkPropertyMetadataOptions.AffectsRender | FrameworkPropertyMetadataOptions.Inherits;

        public static readonly DependencyProperty FontSizeProperty = TextElement.FontSizeProperty.AddOwner(
            typeof(RollingNumber), new FrameworkPropertyMetadata(12.0, Look, OnLookChanged));
        public static readonly DependencyProperty FontWeightProperty = TextElement.FontWeightProperty.AddOwner(
            typeof(RollingNumber), new FrameworkPropertyMetadata(FontWeights.Normal, Look, OnLookChanged));
        public static readonly DependencyProperty FontFamilyProperty = TextElement.FontFamilyProperty.AddOwner(
            typeof(RollingNumber), new FrameworkPropertyMetadata(SystemFonts.MessageFontFamily, Look, OnLookChanged));
        public static readonly DependencyProperty ForegroundProperty = TextElement.ForegroundProperty.AddOwner(
            typeof(RollingNumber), new FrameworkPropertyMetadata(Brushes.White, Look, OnLookChanged));

        private static void OnLookChanged(DependencyObject d, DependencyPropertyChangedEventArgs e) => ((RollingNumber)d)._cache.Clear();

        public double FontSize { get => (double)GetValue(FontSizeProperty); set => SetValue(FontSizeProperty, value); }
        public FontWeight FontWeight { get => (FontWeight)GetValue(FontWeightProperty); set => SetValue(FontWeightProperty, value); }
        public FontFamily FontFamily { get => (FontFamily)GetValue(FontFamilyProperty); set => SetValue(FontFamilyProperty, value); }
        public Brush Foreground { get => (Brush)GetValue(ForegroundProperty); set => SetValue(ForegroundProperty, value); }

        /// <summary>Доля пути до цели за «базовый» кадр (1/30 с): больше — быстрее докручивается.</summary>
        public double Speed { get; set; } = 0.28;

        private const double Eps = 0.04; // меньше ~0,5 px от цели — считаем доехавшим и встаём ровно в 0

        private sealed class Slot { public char Ch; public bool Digit; public double Pos, Target; }

        private Slot[] _slots = Array.Empty<Slot>();
        private string _text = "";
        private bool _ticking;
        private readonly Dictionary<char, FormattedText> _cache = new();
        private double _digitW, _lineH, _top, _band; // _top/_band — окно, где у цифры бывают чернила (колонка режется по нему)

        public RollingNumber()
        {
            IsVisibleChanged += (_, __) => { if (IsVisible) Wake(); else { SnapAll(); Sleep(); } };
            Unloaded += (_, __) => { SnapAll(); Sleep(); };
        }

        /// <summary>Текущий (целевой) текст.</summary>
        public string Text => _text;

        /// <summary>Показать новое значение: цифры, которые изменились, прокручиваются.</summary>
        public void SetText(string text) => Set(text, true);

        /// <summary>Показать значение сразу, без прокрутки (первое появление, стенд).</summary>
        public void Snap(string text) => Set(text, false);

        private void Set(string text, bool animate)
        {
            text ??= "";
            if (text == _text) return;
            animate &= IsVisible && _slots.Length > 0;
            int n = text.Length, old = _slots.Length;
            var next = new Slot[n];
            for (int i = 0; i < n; i++)
            {
                char c = text[i];
                bool dig = c >= '0' && c <= '9';
                var s = new Slot { Ch = c, Digit = dig };
                int oi = old - (n - i); // колонка с тем же номером от правого края
                if (dig)
                {
                    int d = c - '0';
                    if (animate && oi >= 0 && _slots[oi].Digit)
                    {
                        var o = _slots[oi];
                        s.Pos = o.Pos;
                        int od = Mod10((int)Math.Round(o.Target));
                        int delta = d - od;
                        if (delta > 5) delta -= 10; else if (delta < -5) delta += 10; // через 9 и 0 по кратчайшему пути: рост — прокрутка вверх
                        s.Target = o.Target + delta;
                    }
                    else s.Pos = s.Target = d;
                }
                next[i] = s;
            }
            _slots = next; _text = text;
            InvalidateMeasure();
            InvalidateVisual();
            if (animate) Wake();
        }

        private static int Mod10(int v) => ((v % 10) + 10) % 10;

        private bool Settled()
        {
            foreach (var s in _slots) if (s.Digit && Math.Abs(s.Target - s.Pos) > Eps) return false;
            return true;
        }

        private void SnapAll()
        {
            foreach (var s in _slots) if (s.Digit) s.Pos = s.Target;
            InvalidateVisual();
        }

        private void Wake()
        {
            if (_ticking || !IsVisible || Settled()) return;
            _ticking = true; FrameClock.Tick += OnTick;
        }

        private void Sleep()
        {
            if (!_ticking) return;
            _ticking = false; FrameClock.Tick -= OnTick;
        }

        private void OnTick(double dt)
        {
            double f = FrameClock.Lerp(Speed);
            foreach (var s in _slots)
            {
                if (!s.Digit) continue;
                double diff = s.Target - s.Pos;
                s.Pos = Math.Abs(diff) < Eps ? s.Target : s.Pos + diff * f;
            }
            InvalidateVisual();
            if (Settled()) { SnapAll(); Sleep(); }
        }

        // ---------- рисование ----------

        private FormattedText Glyph(char c)
        {
            if (_cache.TryGetValue(c, out var ft)) return ft;
            var tf = new Typeface(FontFamily, FontStyles.Normal, FontWeight, FontStretches.Normal);
            ft = new FormattedText(c.ToString(), CultureInfo.CurrentUICulture, FlowDirection.LeftToRight, tf, FontSize,
                Foreground ?? Brushes.White, VisualTreeHelper.GetDpi(this).PixelsPerDip);
            _cache[c] = ft;
            return ft;
        }

        private double WidthOf(Slot s) => s.Digit ? _digitW : Glyph(s.Ch).WidthIncludingTrailingWhitespace;

        protected override Size MeasureOverride(Size availableSize)
        {
            _digitW = 0;
            for (char c = '0'; c <= '9'; c++) _digitW = Math.Max(_digitW, Glyph(c).WidthIncludingTrailingWhitespace);
            var z = Glyph('0');
            _lineH = z.Height;
            _top = Math.Max(0, z.Baseline - FontSize * 0.74); // верх цифры
            _band = Math.Min(_lineH - _top, FontSize * 0.74 + FontSize * 0.1 + 2); // от верха цифр до чуть ниже базовой линии
            double w = 0;
            foreach (var s in _slots) w += WidthOf(s);
            return new Size(Math.Ceiling(w), Math.Ceiling(_lineH));
        }

        private double Centered(char c, double x, double w) => x + (w - Glyph(c).WidthIncludingTrailingWhitespace) / 2;

        protected override void OnRender(DrawingContext dc)
        {
            if (_lineH <= 0) return;
            double x = 0;
            foreach (var s in _slots)
            {
                double w = WidthOf(s);
                if (!s.Digit) dc.DrawText(Glyph(s.Ch), new Point(x, 0));
                else
                {
                    double fl = Math.Floor(s.Pos), fr = s.Pos - fl;
                    char a = (char)('0' + Mod10((int)fl)), b = (char)('0' + Mod10((int)fl + 1));
                    if (fr * _band < 0.5) dc.DrawText(Glyph(a), new Point(Centered(a, x, w), 0)); // доехала: ровно как неподвижный текст
                    else if (fr * _band > _band - 0.5) dc.DrawText(Glyph(b), new Point(Centered(b, x, w), 0));
                    else
                    {
                        // окно ровно по высоте цифры: уходящая и приходящая видны только внутри него
                        dc.PushClip(new RectangleGeometry(new Rect(x, _top - 1, w, _band + 2)));
                        dc.PushOpacity(1 - fr);
                        dc.DrawText(Glyph(a), new Point(Centered(a, x, w), -fr * _band));
                        dc.Pop();
                        dc.PushOpacity(fr);
                        dc.DrawText(Glyph(b), new Point(Centered(b, x, w), (1 - fr) * _band));
                        dc.Pop();
                        dc.Pop();
                    }
                }
                x += w;
            }
        }
    }
}
