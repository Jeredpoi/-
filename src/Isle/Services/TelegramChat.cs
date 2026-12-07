using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using Isle.Native;

namespace Isle.Services
{
    /// <summary>
    /// Клик по уведомлению Telegram Desktop → открыть чат отправителя.
    /// Надёжный путь: UserNotificationListener не отдаёт launch тоста, но он лежит в базе уведомлений Windows
    /// (NotificationDb). Берём его и вызываем COM-активатор Telegram (INotificationActivationCallback) с теми же
    /// аргументами, что отдала бы система при клике на тост — Telegram сам открывает нужный чат/сообщение.
    /// Запасной путь (нет записи в базе, Telegram перезапущен): окно Telegram на передний план → Esc → Ctrl+F → имя чата
    /// → Enter (первый найденный чат). tg://-ссылки по id для личных чатов не работают (в tdesktop нет openmessage/user).
    /// В журнал имя чата не пишем — только технические данные.
    /// </summary>
    internal static class TelegramChat
    {
        public static bool IsTelegramDesktop(string appId) =>
            appId != null && appId.Contains("Telegram", StringComparison.OrdinalIgnoreCase)
            && !appId.Contains("Phone", StringComparison.OrdinalIgnoreCase);

        /// <summary>Имя чата из заголовка: «Отправитель @ Группа» → «Группа»; пусто, если заголовок не про чат.</summary>
        public static string ChatName(string title)
        {
            title = title?.Trim();
            if (string.IsNullOrEmpty(title)) return null;
            int at = title.LastIndexOf(" @ ", StringComparison.Ordinal);
            if (at >= 0) title = title.Substring(at + 3).Trim();
            if (title.Length == 0 || title.Equals("Telegram", StringComparison.OrdinalIgnoreCase)) return null;
            return title.Length > 64 ? title.Substring(0, 64) : title;
        }

        // CLSID активатора тостов Telegram Desktop (константа в исходниках tdesktop: ToastActivator)
        private static readonly Guid ToastActivatorClsid = new("F11932D3-6110-4BBC-9B02-B2EC07A1BD19");

        [ComImport, Guid("53E31837-6600-4A81-9395-75CFFE746F94"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface INotificationActivationCallback
        {
            [PreserveSig]
            int Activate([MarshalAs(UnmanagedType.LPWStr)] string appUserModelId, [MarshalAs(UnmanagedType.LPWStr)] string invokedArgs,
                         IntPtr data, uint count);
        }

        /// <summary>
        /// Активировать тост Telegram его же аргументом запуска (pid=…&amp;peer=…&amp;msg=…). Работает, только если жив тот же
        /// процесс Telegram, что показал тост (pid в аргументе). false — не вышло, нужен запасной путь.
        /// </summary>
        public static bool TryActivate(string appId, string launch)
        {
            if (string.IsNullOrEmpty(launch) || string.IsNullOrEmpty(appId)) return false;
            object com = null;
            try
            {
                int pid = 0;
                foreach (var part in launch.Split('&'))
                    if (part.StartsWith("pid=", StringComparison.Ordinal)) int.TryParse(part.Substring(4), out pid);
                if (pid <= 0) return false;
                try { using var p = Process.GetProcessById(pid); if (!p.ProcessName.Equals("Telegram", StringComparison.OrdinalIgnoreCase)) return false; }
                catch { return false; } // тот Telegram уже закрыт — активатор открыл бы только окно
                var type = Type.GetTypeFromCLSID(ToastActivatorClsid);
                if (type == null) return false;
                com = Activator.CreateInstance(type);
                if (com is not INotificationActivationCallback cb) return false;
                int hr = cb.Activate(appId, launch, IntPtr.Zero, 0);
                Journal.Debug("notify", "Telegram: COM-активация hr=0x" + hr.ToString("X8"));
                return hr >= 0;
            }
            catch (Exception ex) { Journal.Debug("notify", "Telegram: COM-активация не удалась: " + ex.GetType().Name); return false; }
            finally { if (com != null && Marshal.IsComObject(com)) Marshal.ReleaseComObject(com); }
        }

        private static bool TelegramInForeground()
        {
            try
            {
                var fg = Win32.GetForegroundWindow();
                if (fg == IntPtr.Zero) return false;
                Win32.GetWindowThreadProcessId(fg, out var pid);
                using var p = Process.GetProcessById((int)pid);
                return p.ProcessName.Equals("Telegram", StringComparison.OrdinalIgnoreCase);
            }
            catch { return false; }
        }

        public static void OpenChatAsync(string chat)
        {
            _ = Task.Run(async () =>
            {
                try
                {
                    // ждём, пока окно Telegram станет активным (оно могло быть свёрнуто или только запускаться)
                    bool ready = false;
                    for (int i = 0; i < 40 && !(ready = TelegramInForeground()); i++) await Task.Delay(100);
                    if (!ready) { Journal.Debug("notify", "Telegram: окно не стало активным — чат не открыт"); return; }
                    await Task.Delay(350); // дать окну отрисоваться и принять ввод
                    if (!TelegramInForeground()) return;
                    Win32.SendKeyCombo(0x1B);                 // Esc — закрыть открытый чат/поиск
                    await Task.Delay(150);
                    if (!TelegramInForeground()) return;
                    Win32.SendKeyCombo(0x11, 0x46);           // Ctrl+F — поиск по чатам
                    await Task.Delay(200);
                    if (!TelegramInForeground()) return;
                    Win32.TypeUnicode(chat);
                    await Task.Delay(700);                    // результаты поиска приходят не мгновенно
                    if (!TelegramInForeground()) return;
                    Win32.SendKeyCombo(0x0D);                 // Enter — первый результат
                    Journal.Debug("notify", "Telegram: чат открыт поиском");
                }
                catch (Exception ex) { Journal.Debug("notify", "Telegram: не удалось открыть чат: " + ex.Message); }
            });
        }
    }
}
