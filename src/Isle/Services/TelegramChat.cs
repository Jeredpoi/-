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

        /// <summary>
        /// Прямая ссылка на чат по launch тоста Telegram Desktop («…&amp;peer=…&amp;msg=…»). В peer старшие биты — тип:
        /// 0 — пользователь (tg://openmessage?user_id=), 2 — канал/супергруппа (tg://privatepost?channel=&amp;post=).
        /// Обычной группе ссылки нет — null.
        /// </summary>
        public static string DeepLink(string launch)
        {
            ulong peer = 0; long msg = 0;
            foreach (var part in (launch ?? "").Split('&'))
            {
                if (part.StartsWith("peer=", StringComparison.Ordinal)) ulong.TryParse(part.Substring(5), out peer);
                else if (part.StartsWith("msg=", StringComparison.Ordinal)) long.TryParse(part.Substring(4), out msg);
            }
            if (peer == 0) return null;
            ulong type = peer >> 48, id = peer & 0xFFFFFFFFFFFFUL;
            if (id == 0) return null;
            if (type == 0) return "tg://openmessage?user_id=" + id;
            if (type == 2) return "tg://privatepost?channel=" + id + (msg > 0 ? "&post=" + msg : "");
            return null;
        }

        /// <summary>Жив ли тот же процесс Telegram, что показал тост (pid=… в launch): только он поймёт peer/msg.</summary>
        public static bool SameProcessAlive(string launch)
        {
            int pid = 0;
            foreach (var part in (launch ?? "").Split('&'))
                if (part.StartsWith("pid=", StringComparison.Ordinal)) int.TryParse(part.Substring(4), out pid);
            if (pid <= 0) return true; // в launch нет pid — пусть решает сам Telegram
            try { using var p = Process.GetProcessById(pid); return p.ProcessName.Equals("Telegram", StringComparison.OrdinalIgnoreCase); }
            catch { return false; }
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
