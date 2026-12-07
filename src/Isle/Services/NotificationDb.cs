using System;
using System.IO;
using System.Xml.Linq;
using Microsoft.Data.Sqlite;

namespace Isle.Services
{
    /// <summary>
    /// База уведомлений Windows (%LocalAppData%\Microsoft\Windows\Notifications\wpndatabase.db): там лежит полный XML тоста,
    /// в том числе атрибут launch, который UserNotificationListener сторонним приложениям не отдаёт.
    /// Читаем только launch и только для Telegram. Базу держит система (WAL) — копируем db/-wal/-shm во временную папку
    /// и читаем копию. Тексты уведомлений и сам launch в журнал не пишем.
    /// </summary>
    internal static class NotificationDb
    {
        private static string DbPath => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "Microsoft", "Windows", "Notifications", "wpndatabase.db");

        /// <summary>
        /// Аргумент запуска тоста приложения. Сначала строка с Notification.Id == id уведомления (предположительно это тот же
        /// Id, что у UserNotification), иначе ближайшая по времени прихода к created (не дальше 5 с). null — не нашли.
        /// </summary>
        public static string ReadLaunch(uint id, string aumid, DateTimeOffset created)
        {
            if (string.IsNullOrEmpty(aumid)) return null;
            string tmp = null;
            try
            {
                var src = DbPath;
                if (!File.Exists(src)) return null;
                tmp = Path.Combine(Path.GetTempPath(), "isle-wpn-" + Guid.NewGuid().ToString("N"));
                Directory.CreateDirectory(tmp);
                var dst = Path.Combine(tmp, "w.db");
                foreach (var ext in new[] { "", "-wal", "-shm" })
                {
                    if (!File.Exists(src + ext)) continue;
                    using var from = new FileStream(src + ext, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                    using var to = new FileStream(dst + ext, FileMode.Create, FileAccess.Write);
                    from.CopyTo(to);
                }
                var cs = new SqliteConnectionStringBuilder { DataSource = dst, Mode = SqliteOpenMode.ReadOnly, Pooling = false }.ToString();
                using var con = new SqliteConnection(cs);
                con.Open();
                using var cmd = con.CreateCommand();
                cmd.CommandText = "SELECT n.Id, n.ArrivalTime, n.Payload FROM Notification n JOIN NotificationHandler h ON n.HandlerId = h.RecordId " +
                                  "WHERE h.PrimaryId = $a ORDER BY n.ArrivalTime DESC LIMIT 40";
                cmd.Parameters.AddWithValue("$a", aumid);
                string best = null;
                long bestDiff = long.MaxValue;
                long target = created.ToFileTime();
                using var r = cmd.ExecuteReader();
                while (r.Read())
                {
                    var launch = Launch(ReadPayload(r, 2));
                    if (launch == null) continue;
                    if (!r.IsDBNull(0) && r.GetInt64(0) == id) return launch;
                    long diff = r.IsDBNull(1) ? long.MaxValue : Math.Abs(r.GetInt64(1) - target);
                    if (diff < bestDiff) { bestDiff = diff; best = launch; }
                }
                return bestDiff <= 5 * TimeSpan.TicksPerSecond ? best : null;
            }
            catch (Exception ex) { Journal.Debug("notify", "wpndatabase: " + ex.GetType().Name); return null; }
            finally { try { if (tmp != null) Directory.Delete(tmp, true); } catch { } }
        }

        private static string ReadPayload(SqliteDataReader r, int ord)
        {
            if (r.IsDBNull(ord)) return null;
            if (r.GetFieldType(ord) == typeof(string)) return r.GetString(ord);
            var s = System.Text.Encoding.UTF8.GetString((byte[])r.GetValue(ord));
            return s.TrimStart('﻿', '\0');
        }

        private static string Launch(string xml)
        {
            if (string.IsNullOrWhiteSpace(xml)) return null;
            try { return XDocument.Parse(xml.Trim('\0')).Root?.Attribute("launch")?.Value; }
            catch { return null; }
        }
    }
}
