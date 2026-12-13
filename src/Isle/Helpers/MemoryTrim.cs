using System;
using System.Runtime;
using System.Windows.Threading;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>
    /// Вернуть память системе после тяжёлого дела (снимок 4K — это десятки мегабайт на каждую копию картинки).
    /// .NET сам не спешит убирать большие массивы, пока памяти хватает: Isle «висел» на 400–600 МБ.
    /// Полная сборка с уплотнением больших объектов — и Isle снова лёгкий. Рабочий набор не сбрасываем: это только
    /// красивая цифра в диспетчере задач, а следующее движение острова потом ждёт, пока Windows вернёт страницы.
    /// </summary>
    public static class MemoryTrim
    {
        private static DispatcherTimer _later;

        /// <summary>Убрать мусор через delayMs (повторные вызовы сдвигают срок — одна уборка после серии снимков).</summary>
        public static void Soon(string why, int delayMs = 3000)
        {
            _later?.Stop();
            _later = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromMilliseconds(delayMs) };
            var timer = _later;
            int waits = 0;
            timer.Tick += (_, __) =>
            {
                // сборка останавливает всё на ~50–100 мс: не посреди анимации и не при открытой панели (но и не откладываем вечно)
                if (waits++ < 20 && (FrameClock.IsActive || AppHost.Window?.State == IslandState.Expanded)) return;
                timer.Stop();
                Now(why);
            };
            timer.Start();
        }

        public static void Now(string why)
        {
            try
            {
                long before = Environment.WorkingSet, managed = GC.GetTotalMemory(false);
                var sw = System.Diagnostics.Stopwatch.StartNew();
                GCSettings.LargeObjectHeapCompactionMode = GCLargeObjectHeapCompactionMode.CompactOnce;
                GC.Collect(2, GCCollectionMode.Forced, true, true);
                Journal.Info("memory", "уборка после «" + why + "»: память " + (before >> 20) + " → " + (Environment.WorkingSet >> 20) + " МБ, управляемая "
                    + (managed >> 20) + " → " + (GC.GetTotalMemory(false) >> 20) + " МБ, за " + sw.ElapsedMilliseconds + " мс");
            }
            catch (Exception ex) { Journal.Warn("memory", "уборка не удалась: " + ex.Message); }
        }
    }
}
