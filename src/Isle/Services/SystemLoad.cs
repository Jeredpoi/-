using System;
using System.Collections.Generic;
using System.Globalization;
using System.Net.NetworkInformation;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows;
using System.Windows.Threading;

namespace Isle.Services
{
    /// <summary>Один замер нагрузки. Gpu = -1 — счётчики видеокарты недоступны (в интерфейсе скрываем).</summary>
    public readonly record struct LoadSnapshot(int Cpu, int Ram, int Gpu, double NetDown, double NetUp)
    {
        public bool HasGpu => Gpu >= 0;
    }

    /// <summary>
    /// Нагрузка компьютера «как в диспетчере задач»: процессор, память, видеокарта (3D), сеть.
    /// Замер раз в секунду в фоновом потоке и только пока на сервис кто-то подписан (счётчик Start/Stop);
    /// событие приходит в потоке интерфейса.
    /// </summary>
    public static class SystemLoad
    {
        /// <summary>Свежий замер (в потоке интерфейса).</summary>
        public static event Action<LoadSnapshot> Changed;

        public static LoadSnapshot Latest { get; private set; } = new(0, 0, 0, 0, 0);

        private static readonly object Gate = new();    // счётчик подписчиков и таймер
        private static readonly object Sampler = new(); // сам замер и счётчики PDH
        private static int _users;
        private static Timer _timer;
        private static int _busy;
        private static int _tick;

        // ЦП
        private static long _lastIdle, _lastTotal;
        // видеокарта (PDH)
        private static IntPtr _query, _gpuCounter, _buf;
        private static int _bufSize;
        private static bool _gpuDead;
        private static int _gpuValue;
        // сеть
        private static NetworkInterface[] _nics = Array.Empty<NetworkInterface>();
        private static long _lastRx, _lastTx, _lastNetTicks;
        private static bool _netBaseline;
        private static double _down, _up;

        private static readonly Action Raise = () => Changed?.Invoke(Latest);

        /// <summary>Подписаться на замеры: первый подписчик запускает таймер.</summary>
        public static void Start()
        {
            lock (Gate)
            {
                if (_users++ > 0) return;
                lock (Sampler) { _tick = 0; _gpuValue = 0; _netBaseline = false; _lastTotal = 0; }
                _timer = new Timer(_ => Sample(), null, 0, 1000);
            }
        }

        /// <summary>Отписаться: последний подписчик останавливает таймер и закрывает счётчики.</summary>
        public static void Stop()
        {
            lock (Gate)
            {
                if (_users == 0 || --_users > 0) return;
                _timer?.Dispose(); _timer = null;
            }
            lock (Sampler) CloseGpu();
        }

        private static void Sample()
        {
            if (Interlocked.Exchange(ref _busy, 1) == 1) return; // прошлый замер ещё идёт
            try
            {
                lock (Sampler)
                {
                    if (Volatile.Read(ref _users) == 0) return;
                    int cpu = ReadCpu(), ram = ReadRam(), gpu = ReadGpu();
                    ReadNet();
                    Latest = new LoadSnapshot(cpu, ram, gpu, _down, _up);
                    _tick++;
                }
                Application.Current?.Dispatcher.BeginInvoke(Raise, DispatcherPriority.Background);
            }
            catch { }
            finally { Volatile.Write(ref _busy, 0); }
        }

        // ---------- процессор и память ----------

        private static int ReadCpu()
        {
            int cpu = Latest.Cpu;
            if (GetSystemTimes(out long idle, out long kernel, out long user))
            {
                long total = kernel + user; // время ядра уже включает простой
                long dTotal = total - _lastTotal, dIdle = idle - _lastIdle;
                if (_lastTotal != 0 && dTotal > 0) cpu = (int)Math.Round(Math.Clamp(100.0 * (dTotal - dIdle) / dTotal, 0, 100));
                _lastTotal = total; _lastIdle = idle;
            }
            return cpu;
        }

        private static int ReadRam()
        {
            var m = new MEMORYSTATUSEX { dwLength = (uint)Marshal.SizeOf<MEMORYSTATUSEX>() };
            return GlobalMemoryStatusEx(ref m) ? (int)m.dwMemoryLoad : Latest.Ram;
        }

        // ---------- видеокарта: суммарная загрузка 3D-движков по всем процессам ----------

        private const string GpuPath = @"\GPU Engine(*engtype_3D)\Utilization Percentage";

        private static int ReadGpu()
        {
            if (_gpuDead) return -1;
            try
            {
                // список экземпляров (процессов) меняется: раз в 15 секунд пересоздаём запрос, иначе новые игры не видны
                if (_query != IntPtr.Zero && _tick > 0 && _tick % 15 == 0) CloseGpu();
                if (_query == IntPtr.Zero)
                {
                    if (PdhOpenQuery(null, IntPtr.Zero, out _query) != 0) { _query = IntPtr.Zero; _gpuDead = true; return -1; }
                    if (PdhAddEnglishCounterW(_query, GpuPath, IntPtr.Zero, out _gpuCounter) != 0) { CloseGpu(); _gpuDead = true; return -1; }
                    PdhCollectQueryData(_query);
                    return _gpuValue; // для скорости нужна разность двух замеров — значение придёт со следующей секундой
                }
                if (PdhCollectQueryData(_query) != 0) return _gpuValue;
                int size = _bufSize;
                uint r = PdhGetFormattedCounterArrayW(_gpuCounter, PDH_FMT_DOUBLE, ref size, out int count, _buf);
                if (r == PDH_MORE_DATA)
                {
                    if (_buf != IntPtr.Zero) Marshal.FreeHGlobal(_buf);
                    _buf = Marshal.AllocHGlobal(size); _bufSize = size;
                    r = PdhGetFormattedCounterArrayW(_gpuCounter, PDH_FMT_DOUBLE, ref size, out count, _buf);
                }
                if (r != 0) return _gpuValue;
                double sum = 0;
                int item = Marshal.SizeOf<PDH_ITEM>();
                for (int i = 0; i < count; i++)
                {
                    var it = Marshal.PtrToStructure<PDH_ITEM>(_buf + i * item);
                    if (it.status == 0 || it.status == 1) sum += it.value;
                }
                return _gpuValue = (int)Math.Round(Math.Clamp(sum, 0, 100));
            }
            catch { _gpuDead = true; CloseGpu(); return -1; }
        }

        private static void CloseGpu()
        {
            try { if (_query != IntPtr.Zero) PdhCloseQuery(_query); } catch { }
            _query = IntPtr.Zero; _gpuCounter = IntPtr.Zero;
        }

        // ---------- сеть: сумма по рабочим адаптерам ----------

        private static void ReadNet()
        {
            try
            {
                // список адаптеров перечитываем раз в 10 секунд: это самая дорогая часть
                if (!_netBaseline || _tick % 10 == 0)
                {
                    var all = NetworkInterface.GetAllNetworkInterfaces();
                    var list = new List<NetworkInterface>(all.Length);
                    foreach (var n in all)
                        if (n.OperationalStatus == OperationalStatus.Up && n.NetworkInterfaceType != NetworkInterfaceType.Loopback
                            && n.NetworkInterfaceType != NetworkInterfaceType.Tunnel) list.Add(n);
                    _nics = list.ToArray();
                    _netBaseline = false; // набор изменился — счётчики сравнивать нельзя, берём новую точку отсчёта
                }
                long rx = 0, tx = 0;
                foreach (var n in _nics)
                {
                    var s = n.GetIPStatistics();
                    rx += s.BytesReceived; tx += s.BytesSent;
                }
                long now = Environment.TickCount64;
                if (_netBaseline && now > _lastNetTicks)
                {
                    double sec = (now - _lastNetTicks) / 1000.0;
                    _down = Math.Max(0, (rx - _lastRx) / sec);
                    _up = Math.Max(0, (tx - _lastTx) / sec);
                }
                _lastRx = rx; _lastTx = tx; _lastNetTicks = now; _netBaseline = true;
            }
            catch { _netBaseline = false; }
        }

        // ---------- форматирование ----------

        private static readonly CultureInfo Ru = CultureInfo.GetCultureInfo("ru-RU");

        /// <summary>«2,6 МБ/с», «340 КБ/с», «0 Б/с».</summary>
        public static string FormatSpeed(double bytesPerSec)
        {
            const double K = 1024, M = 1024 * 1024, G = 1024.0 * 1024 * 1024;
            if (bytesPerSec < 1000) return Math.Round(bytesPerSec).ToString("0", Ru) + " Б/с";
            if (bytesPerSec < K * 1000) return (bytesPerSec / K).ToString(bytesPerSec < K * 99.5 ? "0.0" : "0", Ru) + " КБ/с";
            if (bytesPerSec < M * 1000) return (bytesPerSec / M).ToString(bytesPerSec < M * 99.5 ? "0.0" : "0", Ru) + " МБ/с";
            return (bytesPerSec / G).ToString("0.0", Ru) + " ГБ/с";
        }

        /// <summary>Коротко для пилюли: «2,6М», «340К», «0».</summary>
        public static string FormatShort(double bytesPerSec)
        {
            const double K = 1024, M = 1024 * 1024;
            if (bytesPerSec < K) return "0";
            if (bytesPerSec < K * 1000) return Math.Round(bytesPerSec / K).ToString("0", Ru) + "К";
            if (bytesPerSec < M * 99.5) return (bytesPerSec / M).ToString("0.0", Ru) + "М";
            return Math.Round(bytesPerSec / M).ToString("0", Ru) + "М";
        }

        // ---------- WinAPI ----------

        [DllImport("kernel32.dll")] private static extern bool GetSystemTimes(out long idle, out long kernel, out long user);
        [DllImport("kernel32.dll")] private static extern bool GlobalMemoryStatusEx(ref MEMORYSTATUSEX m);

        [StructLayout(LayoutKind.Sequential)]
        private struct MEMORYSTATUSEX
        {
            public uint dwLength, dwMemoryLoad;
            public ulong ullTotalPhys, ullAvailPhys, ullTotalPageFile, ullAvailPageFile, ullTotalVirtual, ullAvailVirtual, ullAvailExtendedVirtual;
        }

        private const uint PDH_FMT_DOUBLE = 0x200, PDH_MORE_DATA = 0x800007D2;

        [StructLayout(LayoutKind.Sequential)]
        private struct PDH_ITEM { public IntPtr name; public uint status; public double value; }

        [DllImport("pdh.dll", CharSet = CharSet.Unicode)] private static extern uint PdhOpenQuery(string source, IntPtr userData, out IntPtr query);
        [DllImport("pdh.dll", CharSet = CharSet.Unicode)] private static extern uint PdhAddEnglishCounterW(IntPtr query, string path, IntPtr userData, out IntPtr counter);
        [DllImport("pdh.dll")] private static extern uint PdhCollectQueryData(IntPtr query);
        [DllImport("pdh.dll")] private static extern uint PdhCloseQuery(IntPtr query);
        [DllImport("pdh.dll", CharSet = CharSet.Unicode)] private static extern uint PdhGetFormattedCounterArrayW(IntPtr counter, uint format, ref int bufferSize, out int itemCount, IntPtr buffer);
    }
}
