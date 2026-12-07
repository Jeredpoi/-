using System;
using System.Windows;
using System.Windows.Media;

namespace Isle.Helpers
{
    /// <summary>
    /// Волна голоса во время диктовки, как в ChatGPT: столбики бегут справа налево,
    /// каждый растёт вверх и вниз от середины — чем громче говоришь, тем выше. Сразу видно, что микрофон тебя слышит.
    /// </summary>
    public class VoiceWave : FrameworkElement
    {
        private const int Bars = 44;   // тонкие частые столбики
        private const double Step = 0.11; // новый столбик каждые 110 мс — волна плывёт спокойно, но отзывчиво
        private readonly double[] _levels = new double[Bars];
        private double _pending, _acc, _shown, _grow, _ref = -30, _floor = double.NaN;
        private bool _subscribed;

        public Brush Fill { get; set; } = Brushes.White;

        public VoiceWave()
        {
            IsHitTestVisible = false;
            IsVisibleChanged += (_, __) => { if (IsVisible) Subscribe(); else Unsubscribe(); };
            Unloaded += (_, __) => Unsubscribe();
        }

        /// <summary>Громкость с микрофона 0..1 (приходит много раз за кадр — берём максимум за шаг).</summary>
        public void Push(float level) => _pending = Math.Max(_pending, level);

        public void Clear() { Array.Clear(_levels); _pending = 0; _shown = 0; _grow = 0; _ref = -30; _floor = double.NaN; InvalidateVisual(); }

        /// <summary>Текущая высота свежего столбика 0..1 — для Клоди, который кивает в такт голосу.</summary>
        public double Current => _grow;

        private void Subscribe() { if (_subscribed) return; _subscribed = true; FrameClock.Tick += OnFrame; }
        private void Unsubscribe() { if (!_subscribed) return; _subscribed = false; FrameClock.Tick -= OnFrame; }

        private void OnFrame(double dt)
        {
            _acc += dt;
            while (_acc >= Step)
            {
                _acc -= Step;
                Array.Copy(_levels, 1, _levels, 0, Bars - 1);
                // Громкость — в децибелах (так её слышит ухо): от шумового фона микрофона до недавнего пика речи.
                // Раньше шкала была линейной от пика, и после одной громкой фразы обычная речь ~4 с казалась тихой.
                // Фон медленно ползёт вверх и сразу падает на тишину; пик быстро растёт и забывается за ~2 с,
                // но держится минимум на 18 дБ выше фона, чтобы шум не раздувался во всю высоту.
                double db = 20 * Math.Log10(Math.Max(_pending, 1e-5));
                if (double.IsNaN(_floor) || db < _floor) _floor = db;
                else _floor += db - _floor < 12 ? 0.35 : 0.03;   // рядом с фоном — подстраиваемся быстро, на речи — почти стоим
                _ref = db > _ref ? db : _ref - 1.2;
                double top = Math.Max(_ref, _floor + 18), bottom = _floor + 5;
                double v = Math.Clamp((db - bottom) / Math.Max(6, top - bottom), 0, 1);
                v = 1 - (1 - v) * (1 - v);   // обычная речь — уверенно в середине и выше, а не у самого низа
                _levels[Bars - 1] = _levels[Bars - 2] * 0.45 + v * 0.55;
                _pending = 0;
            }
            _shown = _acc / Step; // плавный сдвиг между столбиками
            // самый свежий столбик растёт плавно, а не прыгает на новую высоту
            _grow += (_levels[Bars - 1] - _grow) * FrameClock.Lerp(0.2);
            InvalidateVisual();
        }

        protected override void OnRender(DrawingContext dc)
        {
            double w = ActualWidth, h = ActualHeight;
            if (w <= 0 || h <= 0) return;
            dc.DrawRectangle(Brushes.Transparent, null, new Rect(0, 0, w, h));
            double slot = w / (Bars - 1), bar = Math.Max(1.5, slot * 0.34), mid = h / 2;   // столбики тонкие, с заметным зазором
            for (int i = 0; i < Bars; i++)
            {
                double x = (i - _shown) * slot;
                if (x < -bar) continue;
                double lv = i == Bars - 1 ? _grow : _levels[i];
                double amp = Math.Max(bar, lv * h * 0.96); // в тишине — точка; громко — почти во всю высоту
                double fade = Math.Min(1, (x + bar) / (w * 0.18)); // слева столбики плавно гаснут
                dc.PushOpacity(Math.Clamp(fade, 0, 1));
                dc.DrawRoundedRectangle(Fill, null, new Rect(x, mid - amp / 2, bar, amp), bar / 2, bar / 2);
                dc.Pop();
            }
        }
    }
}
