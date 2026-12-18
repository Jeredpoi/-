using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Windows.Media;

namespace Isle.Helpers
{
    /// <summary>
    /// Один общий кадр на всё приложение: Клоди, жидкий край и чёлка обновляются в один момент,
    /// в такт кадрам монитора (CompositionTarget.Rendering), а не по своему таймеру.
    /// Частоту можно ограничить (<see cref="MaxFps"/>): 30, 60, 120 или без ограничения.
    /// Всё, что двигается, считает шаг через <see cref="K"/> и <see cref="Lerp"/>, поэтому
    /// скорость анимаций одинакова на 30, 60 и 144 Гц — меняется только плавность.
    /// </summary>
    public static class FrameClock
    {
        private const double BaseStep = 1 / 30.0; // все «шаги за кадр» в коде подобраны под 30 кадров/с

        private static readonly Stopwatch Watch = Stopwatch.StartNew();
        private static FramePacer _pacer;
        private static bool _hooked;
        private static event Action<double> _tick;
        private static Action<double>[] _handlers = Array.Empty<Action<double>>();
        private static readonly Dictionary<Action<double>, double> FailingSince = new();

        private static int _statFrames; private static double _statWorst; private static double _statFrom;
        /// <summary>Для подробного журнала: кадров общего такта и худший кадр с прошлого вызова.</summary>
        public static (double fps, double worstMs, bool running) TakeStats()
        {
            double now = Watch.Elapsed.TotalSeconds, span = now - _statFrom;
            var r = (span > 0 ? _statFrames / span : 0, _statWorst * 1000, _hooked);
            _statFrames = 0; _statWorst = 0; _statFrom = now;
            return r;
        }

        /// <summary>Ограничение кадров в секунду; 0 — как у монитора.</summary>
        public static int MaxFps { get; set; } = 60;

        /// <summary>
        /// Впереди игра: мелкие анимации чёлки — не чаще 60 кадров/с. Каждый кадр чёлки заставляет Windows пересобирать экран
        /// поверх игры, а на мониторах с G-Sync/FreeSync такие лишние кадры видны как мерцание. Раскрытие идёт без ограничения.
        /// </summary>
        public static bool InGame { get; set; }

        private static int Limit => InGame && !IsActive && (MaxFps == 0 || MaxFps > 60) ? 60 : MaxFps;

        /// <summary>Остров спрятан (OLED) — рисовать незачем, анимации стоят.</summary>
        public static bool Hidden { get; set; }

        private static double _activeUntil;
        /// <summary>Отметить «что-то движется» (размер, край): <see cref="IsActive"/> остаётся true ещё 400 мс после последнего вызова.</summary>
        public static void MarkActive() => _activeUntil = Watch.Elapsed.TotalSeconds + 0.4;
        /// <summary>Идёт анимация (или закончилась меньше 400 мс назад) — подписчикам с «интервалом перерисовки» надо рисовать каждый кадр.</summary>
        public static bool IsActive => Watch.Elapsed.TotalSeconds < _activeUntil;

        /// <summary>
        /// Простой «интервал перерисовки»: копит dt в acc и говорит, пора ли рисовать.
        /// intervalMs = 0 — каждый кадр; иначе не чаще раза в intervalMs (с запасом 2 мс на дрожание кадров).
        /// </summary>
        public static bool Due(ref double acc, double dt, double intervalMs)
        {
            acc += dt;
            if (intervalMs <= 0 || acc >= intervalMs / 1000.0 - 0.002) { acc = 0; return true; }
            return false;
        }

        /// <summary>Во сколько раз текущий кадр длиннее «базового» (1/30 с). На 60 Гц ≈ 0,5.</summary>
        public static double K { get; private set; } = 1;

        /// <summary>Коэффициент сглаживания «x += (цель − x) · f», пересчитанный под длину кадра.</summary>
        public static double Lerp(double perBaseFrame) => 1 - Math.Pow(1 - Math.Clamp(perBaseFrame, 0, 1), K);

        private static void RefreshHandlers()
        {
            var list = _tick?.GetInvocationList();
            _handlers = list == null ? Array.Empty<Action<double>>() : Array.ConvertAll(list, h => (Action<double>)h);
            bool want = _handlers.Length > 0;
            if (want && !_hooked) { _pacer = default; CompositionTarget.Rendering += OnRendering; _hooked = true; }
            else if (!want && _hooked) { CompositionTarget.Rendering -= OnRendering; _hooked = false; }
        }

        /// <summary>Подписка: в обработчик приходит длина кадра в секундах (не больше 0,1 — после зависаний без скачков).</summary>
        public static event Action<double> Tick
        {
            // повторная подписка того же обработчика (Loaded дважды) не должна удваивать шаг анимации
            add { if (value == null) return; _tick -= value; _tick += value; RefreshHandlers(); }
            remove
            {
                if (value == null) return;
                _tick -= value;
                FailingSince.Remove(value);
                SlowLogged.Remove(value);
                RefreshHandlers();
            }
        }

        private static readonly System.Collections.Generic.Dictionary<Action<double>, double> SlowLogged = new();

        // сколько времени за кадр съедает каждый обработчик (раз в 10 с — в журнал); остальное время кадра — раскладка и отрисовка WPF
        private static readonly System.Collections.Generic.Dictionary<System.Reflection.MethodInfo, long> _cost = new();
        private static long _costT0, _costFrames, _costBusy;

        private static void DumpCost(long now)
        {
            double secs = (now - _costT0) / (double)System.Diagnostics.Stopwatch.Frequency;
            if (_costT0 != 0 && _costFrames > 0)
            {
                var parts = new System.Collections.Generic.List<string>();
                double total = 0;
                foreach (var kv in _cost)
                {
                    double ms = kv.Value * 1000.0 / System.Diagnostics.Stopwatch.Frequency / _costFrames;
                    total += ms;
                    var tp = kv.Key.DeclaringType; while (tp != null && tp.Name.StartsWith("<")) tp = tp.DeclaringType;
                    if (ms >= 0.05) parts.Add((tp?.Name ?? "?") + "." + kv.Key.Name.Replace("<", "").Replace(">", "") + " " + ms.ToString("0.00"));
                }
                double frameMs = secs * 1000 / _costFrames;
                double uiMs = _costBusy * 1000.0 / System.Diagnostics.Stopwatch.Frequency / _costFrames;
                Services.Journal.Debug("frame", $"кадров {_costFrames / secs:0}/с, кадр {frameMs:0.0} мс, обработчики {total:0.00} мс, весь проход Rendering {uiMs:0.00} мс: " + string.Join("; ", parts));
            }
            _cost.Clear(); _costFrames = 0; _costBusy = 0; _costT0 = now;
        }

        private static void OnRendering(object sender, EventArgs e)
        {
            if (e is not RenderingEventArgs r || !_pacer.TryStep(r.RenderingTime.TotalSeconds, Limit, out double elapsed)) return;
            double now = Watch.Elapsed.TotalSeconds;
            long ts = System.Diagnostics.Stopwatch.GetTimestamp();
            if (Services.Journal.Verbose) { _costFrames++; if (ts - _costT0 > 10 * System.Diagnostics.Stopwatch.Frequency) DumpCost(ts); }
            _statFrames++; if (elapsed > _statWorst) _statWorst = elapsed;
            double dt = Math.Clamp(elapsed, 0.001, 0.1);
            K = dt / BaseStep;

            foreach (var handler in _handlers)
            {
                try
                {
                    long t0 = System.Diagnostics.Stopwatch.GetTimestamp();
                    handler(dt);
                    // на каждом кадре лезть в словарь незачем, пока никто не падает
                    if (FailingSince.Count > 0) FailingSince.Remove(handler);
                    if (Services.Journal.Verbose) { long t1 = System.Diagnostics.Stopwatch.GetTimestamp(); _cost.TryGetValue(handler.Method, out var c); _cost[handler.Method] = c + (t1 - t0); }
                    // подробный журнал: какая часть анимации «съела» кадр (не чаще раза в 10 с на обработчик)
                    double ms = (System.Diagnostics.Stopwatch.GetTimestamp() - t0) * 1000.0 / System.Diagnostics.Stopwatch.Frequency;
                    if (ms > 40 && Services.Journal.Verbose && (!SlowLogged.TryGetValue(handler, out var at) || now - at > 10))
                    {
                        SlowLogged[handler] = now;
                        var m = handler.Method; var tp = m.DeclaringType; while (tp != null && tp.Name.StartsWith("<")) tp = tp.DeclaringType;
                        Services.Journal.Debug("frame", "кадр анимации: " + (tp?.Name ?? "?") + "." + m.Name.Replace("<", "").Replace(">", "") + " занял " + Math.Round(ms) + " мс");
                    }
                }
                catch (Exception ex)
                {
                    // Одна случайная ошибка не должна навсегда выключать анимацию (через этот кадр работает
                    // и логика чёлки). Отключаем только обработчик, который падает 3 секунды подряд.
                    if (!FailingSince.TryGetValue(handler, out double since)) { FailingSince[handler] = now; App.Log("ошибка кадра анимации: " + ex); }
                    else if (now - since > 3)
                    {
                        App.Trace("анимация отключена после повторяющихся ошибок: " + ex.Message);
                        FailingSince.Remove(handler);
                        Tick -= handler;
                    }
                }
            }
            _costBusy += System.Diagnostics.Stopwatch.GetTimestamp() - ts;
        }
    }

    internal struct FramePacer
    {
        private bool _started;
        private int _limit;
        private double _last, _next;

        public bool TryStep(double time, int limit, out double elapsed)
        {
            elapsed = time - _last;
            double interval = limit > 0 ? 1.0 / limit : 0;
            if (!_started || time < _last)
            {
                _started = true;
                _last = time;
                _limit = limit;
                _next = time + interval;
                return false;
            }
            if (limit != _limit)
            {
                _limit = limit;
                _next = _last + interval;
            }
            // WPF округляет метки кадров. Сохраняем фазу ограничения, чтобы при
            // 144 Гц и лимите 60 чередовать два и три такта вместо постоянных трёх.
            const double tolerance = 0.001;
            if (elapsed == 0 || time + tolerance < _next) return false;
            _last = time;
            if (interval > 0)
                _next += (Math.Floor((time + tolerance - _next) / interval) + 1) * interval;
            return true;
        }
    }
}
