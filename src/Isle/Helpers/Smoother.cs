using System;

namespace Isle.Helpers
{
    /// <summary>
    /// Плавное приближение числа к цели (экспоненциальное сглаживание по кадрам <see cref="FrameClock"/>):
    /// полоски нагрузки не прыгают, а «едут» к новому значению. Обработчик кадра висит, только пока значение
    /// не дошло до цели и пока включено (<see cref="Enabled"/>); дошло — снимается.
    /// </summary>
    public sealed class Smoother
    {
        private readonly Action<double> _apply;
        private bool _ticking, _enabled = true;

        public Smoother(Action<double> apply, double initial = 0) { _apply = apply; Value = Target = initial; }

        /// <summary>Доля пути до цели за «базовый» кадр (1/30 с); 0,12 даёт примерно секунду на докрутку.</summary>
        public double Speed { get; set; } = 0.12;
        public double Value { get; private set; }
        public double Target { get; private set; }

        /// <summary>Выключено (вкладка скрыта) — сразу встаёт на цель и кадры не просит.</summary>
        public bool Enabled
        {
            get => _enabled;
            set { _enabled = value; if (!value) { Stop(); Jump(Target); } else Wake(); }
        }

        public void To(double target) { Target = target; if (_enabled) Wake(); else Jump(target); }

        /// <summary>Встать на значение сразу.</summary>
        public void Jump(double v) { Target = v; Stop(); if (v != Value) { Value = v; _apply(v); } }

        private void Wake() { if (_ticking || Math.Abs(Target - Value) < 0.0005) return; _ticking = true; FrameClock.Tick += OnTick; }
        private void Stop() { if (!_ticking) return; _ticking = false; FrameClock.Tick -= OnTick; }

        private void OnTick(double dt)
        {
            double d = Target - Value;
            Value = Math.Abs(d) < 0.0005 ? Target : Value + d * FrameClock.Lerp(Speed);
            _apply(Value);
            if (Value == Target) Stop();
        }
    }
}
