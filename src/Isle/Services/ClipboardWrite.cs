using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows;
using IComDataObject = System.Runtime.InteropServices.ComTypes.IDataObject;

namespace Isle.Services
{
    /// <summary>
    /// Запись в буфер обмена с коротким ожиданием. Стандартный Clipboard.SetText/SetImage в WPF, если буфер держит
    /// другая программа, сам ждёт ~1 с (10 попыток по 100 мс), а мы вызывали его до 5 раз — интерфейс замирал на 5 секунд.
    /// Здесь пробуем напрямую через OLE каждые 40 мс, но не дольше ~0,7 с.
    /// </summary>
    public static class ClipboardWrite
    {
        [DllImport("ole32.dll")] private static extern int OleSetClipboard(IComDataObject data);
        [DllImport("ole32.dll")] private static extern int OleFlushClipboard();

        public static bool Set(DataObject data, string what, int budgetMs = 700)
        {
            if (budgetMs > 0) CancelPending("прямая запись: " + what);
            var sw = Stopwatch.StartNew();
            for (int tries = 1; ; tries++)
            {
                int hr = OleSetClipboard(data);
                if (hr == 0)
                {
                    OleFlushClipboard(); // данные остаются в буфере и после выхода из Isle
                    if (tries > 1) Journal.Debug("clipboard", what + ": буфер освободился с " + tries + "-й попытки за " + sw.ElapsedMilliseconds + " мс");
                    return true;
                }
                if (sw.ElapsedMilliseconds >= budgetMs)
                {
                    if (budgetMs > 0) Journal.Debug("clipboard", what + ": буфер занят другой программой, " + tries + " попыток за " + sw.ElapsedMilliseconds + " мс (0x" + hr.ToString("X8") + ")");
                    return false;
                }
                Thread.Sleep(40);
            }
        }

        /// <summary>
        /// Короткая попытка сразу (до 0,3 с), а если буфер всё ещё занят — дописываем в фоне: ещё до 5 с, не замораживая интерфейс.
        /// Возвращает true, если записалось сразу. done(true/false) — когда стало ясно окончательно.
        /// </summary>
        public static bool SetOrLater(Func<DataObject> make, string what, Action<bool> done = null)
        {
            // новая запись отменяет старую отложенную: иначе прошлый снимок, дождавшись освобождения буфера,
            // затирал бы более новый («вставляется старый скриншот»)
            CancelPending("вытеснена новой записью: " + what);
            if (Set(make(), what, 300)) { done?.Invoke(true); return true; }
            var started = DateTime.Now;
            var timer = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(150) };
            _pending = timer;
            timer.Tick += (_, __) =>
            {
                if (!ReferenceEquals(_pending, timer)) { timer.Stop(); return; }
                bool ok = Set(make(), what, 0);
                if (!ok && DateTime.Now - started < TimeSpan.FromSeconds(5)) return;
                timer.Stop();
                if (ReferenceEquals(_pending, timer)) _pending = null;
                Journal.Debug("clipboard", what + (ok ? ": записано, когда буфер освободился, через " : ": так и не записано за ") + (int)(DateTime.Now - started).TotalMilliseconds + " мс");
                done?.Invoke(ok);
            };
            timer.Start();
            return false;
        }

        [DllImport("ole32.dll")] private static extern int OleInitialize(IntPtr reserved);
        [DllImport("ole32.dll")] private static extern void OleUninitialize();

        /// <summary>
        /// Большая картинка — в буфер из отдельного потока: OleFlushClipboard переводит 4K-снимок во все форматы за 300–500 мс,
        /// и в потоке интерфейса остров на это время замирал. Картинка должна быть «замороженной». Вызывать из потока интерфейса.
        /// </summary>
        public static System.Threading.Tasks.Task<bool> ImageAsync(System.Windows.Media.Imaging.BitmapSource bmp)
        {
            CancelPending("запись картинки в фоне");
            int mine = Volatile.Read(ref _generation);
            var done = new System.Threading.Tasks.TaskCompletionSource<bool>(System.Threading.Tasks.TaskCreationOptions.RunContinuationsAsynchronously);
            var t = new Thread(() =>
            {
                bool ole = false, ok = false;
                try
                {
                    ole = OleInitialize(IntPtr.Zero) >= 0;
                    var data = new DataObject(DataFormats.Bitmap, bmp);
                    var sw = Stopwatch.StartNew();
                    // ждём занятый буфер, но не дольше, чем эта картинка — самое новое: иначе она затёрла бы более позднюю запись
                    while (!(ok = Set(data, "картинка", 0)) && sw.ElapsedMilliseconds < 5000)
                    {
                        Thread.Sleep(40);
                        if (Volatile.Read(ref _generation) != mine) { Journal.Debug("clipboard", "картинка: ожидание снято — пришла новая запись"); break; }
                    }
                }
                catch (Exception ex) { Journal.Debug("clipboard", "картинка не записана: " + ex.Message); }
                finally { if (ole) OleUninitialize(); done.TrySetResult(ok); }
            }) { IsBackground = true, Name = "Isle clipboard image" };
            t.SetApartmentState(ApartmentState.STA);
            t.Start();
            return done.Task;
        }

        private static System.Windows.Threading.DispatcherTimer _pending;
        private static int _generation; // номер последней начатой записи

        /// <summary>Снять отложенную запись (её уже не нужно дописывать: пришла более новая).</summary>
        public static void CancelPending(string why)
        {
            Interlocked.Increment(ref _generation);
            var t = _pending;
            if (t == null) return;
            _pending = null;
            t.Stop();
            Journal.Debug("clipboard", "отложенная запись снята: " + why);
        }

        public static bool Text(string text, Action<bool> done = null) => !string.IsNullOrEmpty(text) && SetOrLater(() => new DataObject(DataFormats.UnicodeText, text), "текст", done);
        public static bool Image(System.Windows.Media.Imaging.BitmapSource bmp, Action<bool> done = null) => bmp != null && SetOrLater(() => new DataObject(DataFormats.Bitmap, bmp), "картинка", done);
    }
}
