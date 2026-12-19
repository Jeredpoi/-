using System;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Sockets;
using System.Threading.Tasks;
using Isle.Services;

namespace Isle.Helpers
{
    /// <summary>Понятный русский текст ошибки для пользователя вместо «сырого» ex.Message (он бывает английским и техническим).</summary>
    public static class ErrorText
    {
        /// <summary>Короткая фраза без точки: «нет связи», «нет доступа», «файл занят другой программой».</summary>
        public static string Short(Exception ex)
        {
            if (ex == null) return "что-то пошло не так";
            if (ex is AggregateException ag && ag.InnerException != null) ex = ag.InnerException;
            // в журнал — только тип исключения, текст может содержать имена и пути
            Journal.Debug("error", ex.GetType().Name);
            switch (ex)
            {
                case HttpRequestException or SocketException or WebException: return "нет связи";
                case TimeoutException or TaskCanceledException: return "не дождался ответа";
                case OperationCanceledException: return "отменено";
                case UnauthorizedAccessException: return "нет доступа";
                case FileNotFoundException or DirectoryNotFoundException: return "файл не найден";
                case PathTooLongException: return "слишком длинный путь";
                case IOException io:
                    int code = io.HResult & 0xFFFF;
                    if (code is 32 or 33) return "файл занят другой программой";
                    if (code is 39 or 112) return "не хватает места на диске";
                    return "не получилось записать или прочитать файл";
                case OutOfMemoryException: return "не хватило памяти";
            }
            // свои исключения приложения несут готовый русский текст — его и показываем
            var m = ex.Message;
            if (!string.IsNullOrWhiteSpace(m) && m.Length <= 90 && HasCyrillic(m)) return m;
            return "что-то пошло не так";
        }

        /// <summary>Та же фраза с большой буквы — для подписей плашек.</summary>
        public static string Sentence(Exception ex)
        {
            var s = Short(ex);
            return s.Length == 0 ? s : char.ToUpperInvariant(s[0]) + s.Substring(1);
        }

        private static bool HasCyrillic(string s)
        {
            foreach (var c in s) if (c >= 'А' && c <= 'я' || c == 'ё' || c == 'Ё') return true;
            return false;
        }
    }
}
