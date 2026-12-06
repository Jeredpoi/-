using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net.WebSockets;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;
using Windows.Devices.Enumeration;

namespace Isle.Services
{
    /// <summary>
    /// Слежение за зарядом беспроводных устройств (как в приложении Logitech): когда мышь, наушники или клавиатура
    /// садятся — красная плашка в чёлке. Источники:
    /// 1) Bluetooth / BLE — заряд, который Windows знает (DEVPKEY_Bluetooth_Battery, см. BluetoothDevices);
    /// 2) мыши и гарнитуры Logitech на приёмнике (Lightspeed / Unifying) — через локальный websocket G HUB
    ///    (ws://localhost:9010), если G HUB запущен. Протокол не документирован — всё «по возможности», молча.
    /// Опрос раз в 5 минут в фоне; подключение/отключение Bluetooth-устройства — внеочередная проверка.
    /// Имена устройств в журнал не пишем (только на уровне Debug).
    /// </summary>
    public static class DeviceBattery
    {
        private static readonly TimeSpan Interval = TimeSpan.FromMinutes(5);
        private static Timer _timer;
        private static Timer _kick;
        private static int _busy;
        private static bool _started;
        private static DeviceWatcher _btWatch, _leWatch;
        private static readonly SemaphoreSlim GHubListGate = new(1, 1);
        private static List<BtDevice> _ghubListCache = new();
        private static DateTime _ghubListAt;

        /// <summary>Какой порог уже показан для устройства: 20, 10, 5 (0 — ничего). Только в памяти.</summary>
        private static readonly Dictionary<string, int> Notified = new(StringComparer.OrdinalIgnoreCase);
        private static readonly int[] Thresholds = { 5, 10, 20 };
        private const int ResetAbove = 30;

        /// <summary>Одно показание заряда.</summary>
        internal sealed class Reading
        {
            public string Key;
            public string Name;
            public BtKind Kind;
            public int Percent;
            public bool Charging;
            /// <summary>Само устройство говорит «мало заряда» (G HUB), даже если процент выше 20.</summary>
            public bool LowFlag;
        }

        public static void Start()
        {
            if (_started) return;
            _started = true;
            // первая проверка — не сразу, чтобы не мешать запуску
            _timer = new Timer(_ => Check("опрос"), null, TimeSpan.FromSeconds(45), Interval);
            _kick = new Timer(_ => Check("подключение"), null, Timeout.Infinite, Timeout.Infinite);
            try
            {
                _btWatch = Watch(false);
                _leWatch = Watch(true);
            }
            catch (Exception ex) { Journal.Info("devbattery", "наблюдатель Bluetooth не запустился: " + ex.GetType().Name); }
        }

        /// <summary>Выход из приложения: остановить наблюдатели Bluetooth и таймеры.</summary>
        public static void Stop()
        {
            _started = false;
            foreach (var w in new[] { _btWatch, _leWatch })
                try { if (w != null && (w.Status == DeviceWatcherStatus.Started || w.Status == DeviceWatcherStatus.EnumerationCompleted)) w.Stop(); } catch { }
            _btWatch = _leWatch = null;
            var k = _kick; _kick = null; k?.Dispose();
            var t = _timer; _timer = null; t?.Dispose();
        }

        /// <summary>Подключилось / отключилось Bluetooth-устройство — проверить заряд через 20 с (Windows публикует его не сразу).</summary>
        private static DeviceWatcher Watch(bool le)
        {
            var w = BluetoothDevices.CreateConnectionWatcher(le);
            bool ready = false;
            w.EnumerationCompleted += (_, __) => ready = true;
            w.Added += (_, __) => { };
            w.Removed += (_, __) => { };
            w.Updated += (_, u) =>
            {
                if (!ready || BluetoothDevices.ConnectedOf(u) != true) return;
                try { _kick?.Change(TimeSpan.FromSeconds(20), Timeout.InfiniteTimeSpan); } catch { }
            };
            w.Start();
            return w;
        }

        private static void Check(string why)
        {
            if (!AppSettings.Current.DeviceBatteryToasts) return;
            if (Interlocked.Exchange(ref _busy, 1) == 1) return;
            _ = Task.Run(async () =>
            {
                try
                {
                    var readings = new List<Reading>();
                    try { readings.AddRange(await BluetoothAsync().ConfigureAwait(false)); }
                    catch (Exception ex) { Journal.Debug("devbattery", "Bluetooth: " + ex.GetType().Name); }
                    try
                    {
                        var g = await GHub.ReadAsync().ConfigureAwait(false);
                        // устройство Logitech по Bluetooth видно и Windows, и G HUB — одно показание на имя
                        foreach (var r in g)
                            if (!readings.Any(b => string.Equals(b.Name, r.Name, StringComparison.CurrentCultureIgnoreCase)))
                                readings.Add(r);
                    }
                    catch (Exception ex) { Journal.Debug("devbattery", "G HUB: " + ex.GetType().Name); }
                    // имена устройств в журнал не пишем (даже в Debug): только тип и заряд
                    Journal.Debug("devbattery", why + ": " + readings.Count + " устр. с зарядом"
                        + (readings.Count > 0 ? " — " + string.Join(", ", readings.Select(r => r.Kind + " " + r.Percent + "%" + (r.Charging ? "⚡" : ""))) : ""));
                    foreach (var r in readings) Evaluate(r);
                }
                catch (Exception ex) { Journal.Debug("devbattery", "проверка: " + ex.GetType().Name); }
                finally { Interlocked.Exchange(ref _busy, 0); }
            });
        }

        private static async Task<List<Reading>> BluetoothAsync()
        {
            var list = await BluetoothDevices.ConnectedAsync().ConfigureAwait(false);
            return list.Where(d => d.Battery is int)
                .Select(d => new Reading { Key = "bt:" + (d.ContainerId ?? d.Id), Name = d.Name, Kind = d.Kind, Percent = d.Battery.Value })
                .ToList();
        }

        /// <summary>Устройства Logitech Lightspeed из G HUB, включая те, что не сопряжены в Windows Bluetooth.</summary>
        internal static async Task<List<BtDevice>> GHubDevicesAsync()
        {
            await GHubListGate.WaitAsync().ConfigureAwait(false);
            try
            {
                if (DateTime.UtcNow - _ghubListAt < TimeSpan.FromSeconds(30)) return CopyGHubList();
                var readings = await GHub.ReadAsync(includeDevices: true).ConfigureAwait(false);
                _ghubListCache = readings.Select(r => new BtDevice
                {
                    Id = r.Key, Name = r.Name, Kind = r.Kind, Connected = true,
                    Battery = r.Percent >= 0 ? r.Percent : null, Charging = r.Charging, Source = "Logitech G HUB"
                }).Where(d => !string.IsNullOrWhiteSpace(d.Name)).ToList();
                _ghubListAt = DateTime.UtcNow;
                return CopyGHubList();
            }
            finally { GHubListGate.Release(); }
        }

        private static List<BtDevice> CopyGHubList() => _ghubListCache.Select(d => new BtDevice
        {
            Id = d.Id, Name = d.Name, Kind = d.Kind, Connected = d.Connected, Battery = d.Battery, Charging = d.Charging, Source = d.Source
        }).ToList();

        /// <summary>
        /// Порог: ≤20 % (или флаг «мало» от устройства) — один раз, ≤10 % — ещё раз, ≤5 % — ещё раз.
        /// Зарядка или заряд выше 30 % — всё сбрасывается (между 20 и 30 — не сбрасываем, чтобы не мигало на границе).
        /// </summary>
        internal static int? NextThreshold(int already, int percent, bool charging, bool lowFlag, out int state)
        {
            state = already;
            if (charging || percent > ResetAbove) { state = 0; return null; }
            int level = 0;
            foreach (var t in Thresholds)
                if (percent <= t) { level = t; break; }
            if (level == 0 && lowFlag) level = 20;
            if (level == 0) return null;
            if (already != 0 && level >= already) return null;
            state = level;
            return level;
        }

        private static void Evaluate(Reading r)
        {
            if (r.Percent < 0 || r.Percent > 100) return;
            int already;
            lock (Notified) Notified.TryGetValue(r.Key, out already);
            var hit = NextThreshold(already, r.Percent, r.Charging, r.LowFlag, out var state);
            lock (Notified) { if (state == 0) Notified.Remove(r.Key); else Notified[r.Key] = state; }
            if (hit == null) return;
            Journal.Info("devbattery", "мало заряда: " + KindWord(r.Kind) + ", " + r.Percent + "% (порог " + hit + "%)");
            ShowToast(r.Kind, r.Name, r.Percent, r.Key);
        }

        private static string KindWord(BtKind k) => k switch
        {
            BtKind.Mouse => "мышь", BtKind.Audio => "наушники", BtKind.Keyboard => "клавиатура", BtKind.Gamepad => "геймпад", _ => "устройство"
        };

        private static string KindIcon(BtKind k) => k switch
        {
            BtKind.Mouse => Icons.Mouse,
            BtKind.Audio => Icons.Headphones,
            BtKind.Keyboard => Icons.Keyboard,
            BtKind.Gamepad => Icons.Gamepad,
            BtKind.Phone => Icons.Phone,
            _ => Icons.Battery
        };

        /// <summary>Заголовок: «Мышь садится» для известного типа, иначе «&lt;имя&gt; — мало заряда».</summary>
        private static string TitleFor(BtKind k, string name) => k switch
        {
            BtKind.Mouse => "Мышь садится",
            BtKind.Audio => "Наушники садятся",
            BtKind.Keyboard => "Клавиатура садится",
            BtKind.Gamepad => "Геймпад садится",
            _ => (string.IsNullOrWhiteSpace(name) ? "Устройство" : name) + " — мало заряда"
        };

        private static void ShowToast(BtKind kind, string name, int percent, string key)
        {
            bool named = kind is BtKind.Mouse or BtKind.Audio or BtKind.Keyboard or BtKind.Gamepad;
            string sub = "Осталось " + percent + " %";
            // у известного типа имя — в подписи (вдруг мышей две), у остальных оно уже в заголовке
            if (named && !string.IsNullOrWhiteSpace(name)) sub += " · " + name;
            ToastBus.Show(new Toast
            {
                Kind = ToastKind.Error, // красная плитка, как у низкого заряда ноутбука
                Title = TitleFor(kind, name), Subtitle = sub,
                Icon = KindIcon(kind), Accent = System.Windows.Media.Color.FromRgb(0xF8, 0x71, 0x71),
                ReplaceKey = "devbat:" + key,
                // «Не беспокоить» скрывает предупреждения, кроме совсем севшего (≤5 %)
                Important = percent <= 5,
                Private = true, PrivateTitle = !named,
                Duration = TimeSpan.FromSeconds(5)
            });
        }

        /// <summary>Для стенда и проверки вида: плашка-образец. kind: mouse, headphones, keyboard, gamepad или любое другое.</summary>
        public static void ShowSample(string kind = "mouse", int percent = 15, string name = null)
        {
            var k = (kind ?? "").ToLowerInvariant() switch
            {
                "mouse" => BtKind.Mouse,
                "headphones" or "headset" or "audio" => BtKind.Audio,
                "keyboard" => BtKind.Keyboard,
                "gamepad" => BtKind.Gamepad,
                _ => BtKind.Other
            };
            ShowToast(k, name ?? (k == BtKind.Other ? "MX Keys Mini" : "MX Master 3S"), percent, "sample");
        }

        /// <summary>
        /// Локальный websocket Logitech G HUB (ws://localhost:9010, подпротокол «json»). Им пользуются сторонние утилиты
        /// (LGSTrayBattery и др.). Сообщения — JSON: {"msgId","verb","path","payload"}.
        /// GET /devices/list → payload.deviceInfos[] (id, extendedDisplayName, deviceType, capabilities.hasBatteryStatus);
        /// GET /battery/&lt;id&gt;/state → payload {percentage, charging, …}.
        /// Протокол не документирован: если ответ не такой — тихо выходим (одна строка в журнал за запуск).
        /// </summary>
        private static class GHub
        {
            private static bool _warned;

            private static bool Running()
            {
                foreach (var n in new[] { "lghub_agent", "lghub" })
                {
                    var ps = Process.GetProcessesByName(n);
                    bool any = ps.Length > 0;
                    foreach (var p in ps) p.Dispose();
                    if (any) return true;
                }
                return false;
            }

            private static void Unrecognized(string detail)
            {
                Journal.Debug("devbattery", "G HUB: " + detail);
                if (_warned) return;
                _warned = true;
                Journal.Info("devbattery", "G HUB: нет ответа/формат не распознан");
            }

            private sealed class Dev { public string Name; public BtKind Kind; public bool Active = true; }

            public static async Task<List<Reading>> ReadAsync(bool includeDevices = false)
            {
                var result = new List<Reading>();
                if (!Running()) return result;
                using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(6));
                using var ws = new ClientWebSocket();
                try
                {
                    ws.Options.Proxy = null; // локальный адрес — мимо системного прокси
                    ws.Options.AddSubProtocol("json");
                    try { ws.Options.SetRequestHeader("Origin", "file://"); } catch { }
                    await ws.ConnectAsync(new Uri("ws://localhost:9010"), cts.Token).ConfigureAwait(false);
                }
                catch (Exception ex) { Unrecognized("не подключился (" + ex.GetType().Name + ")"); return result; }

                var devices = new Dictionary<string, Dev>(StringComparer.OrdinalIgnoreCase);
                var batteries = new Dictionary<string, Reading>(StringComparer.OrdinalIgnoreCase);
                var asked = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                bool gotList = false, gotAnything = false;
                try
                {
                    await SendAsync(ws, "GET", "/devices/list", cts.Token).ConfigureAwait(false);
                    while (ws.State == WebSocketState.Open && !cts.IsCancellationRequested)
                    {
                        var text = await ReceiveAsync(ws, cts.Token).ConfigureAwait(false);
                        if (text == null) break;
                        gotAnything = true;
                        JsonDocument doc;
                        try { doc = JsonDocument.Parse(text); } catch { continue; }
                        using (doc)
                        {
                            var root = doc.RootElement;
                            if (root.ValueKind != JsonValueKind.Object) continue;
                            var path = Str(root, "path") ?? "";
                            if (root.TryGetProperty("result", out var res) && res.ValueKind == JsonValueKind.Object
                                && Str(res, "code") is string code && !code.Equals("SUCCESS", StringComparison.OrdinalIgnoreCase))
                            {
                                // отказ по заряду (устройство без батареи / не на связи) — больше не ждём его до таймаута
                                var em = Regex.Match(path, "^/battery/([^/]+)/state$");
                                if (em.Success) asked.Remove(em.Groups[1].Value);
                                if (gotList && asked.All(batteries.ContainsKey)) break;
                                continue;
                            }
                            if (!root.TryGetProperty("payload", out var pl) || pl.ValueKind != JsonValueKind.Object) continue;

                            if (path == "/devices/list")
                            {
                                gotList = true;
                                if (pl.TryGetProperty("deviceInfos", out var infos) && infos.ValueKind == JsonValueKind.Array)
                                    foreach (var di in infos.EnumerateArray())
                                    {
                                        var id = Str(di, "id");
                                        if (string.IsNullOrEmpty(id)) continue;
                                        var st = (Str(di, "state") ?? "").ToUpperInvariant();
                                        devices[id] = new Dev
                                        {
                                            Name = Str(di, "extendedDisplayName") ?? Str(di, "displayName") ?? Str(di, "name") ?? "",
                                            Kind = KindOf(Str(di, "deviceType")),
                                            Active = !(st.Contains("ABSENT") || st.Contains("NOT_CONNECTED") || st.Contains("DISCONNECTED") || st.Contains("INACTIVE"))
                                        };
                                        bool battery = !(di.TryGetProperty("capabilities", out var caps) && caps.ValueKind == JsonValueKind.Object
                                                         && caps.TryGetProperty("hasBatteryStatus", out var hb) && hb.ValueKind == JsonValueKind.False);
                                        if (battery && devices[id].Active && asked.Add(id))
                                            await SendAsync(ws, "GET", "/battery/" + id + "/state", cts.Token).ConfigureAwait(false);
                                    }
                                if (asked.Count == 0) break; // устройств с батареей нет
                            }
                            else if (path.StartsWith("/battery/", StringComparison.OrdinalIgnoreCase))
                            {
                                var m = Regex.Match(path, "^/battery/([^/]+)/state$");
                                var id = Str(pl, "deviceId") ?? Str(pl, "id") ?? (m.Success ? m.Groups[1].Value : null);
                                int? pct = Int(pl, "percentage") ?? Int(pl, "batteryLevel") ?? Int(pl, "level");
                                if (id == null || pct == null) continue;
                                if (pl.TryGetProperty("isConnected", out var ic) && ic.ValueKind == JsonValueKind.False) { batteries.Remove(id); asked.Remove(id); continue; }
                                bool charging = Bool(pl, "charging") || Bool(pl, "isCharging");
                                bool low = Bool(pl, "critical") || Bool(pl, "isLow") || Bool(pl, "low");
                                batteries[id] = new Reading { Key = "ghub:" + id, Percent = pct.Value, Charging = charging, LowFlag = low };
                            }
                            if (gotList && asked.All(batteries.ContainsKey)) break; // все ответили (или отказались)
                        }
                    }
                }
                catch (OperationCanceledException) { }
                catch (WebSocketException ex) { Journal.Debug("devbattery", "G HUB: обрыв (" + ex.WebSocketErrorCode + ")"); }
                finally
                {
                    try
                    {
                        if (ws.State == WebSocketState.Open)
                        {
                            using var close = new CancellationTokenSource(TimeSpan.FromSeconds(1));
                            await ws.CloseOutputAsync(WebSocketCloseStatus.NormalClosure, "", close.Token).ConfigureAwait(false);
                        }
                    }
                    catch { }
                }

                if (!gotList) { Unrecognized(gotAnything ? "нет списка устройств" : "нет ответа"); return result; }
                if (asked.Count > 0 && batteries.Count == 0) Unrecognized("нет данных о заряде");
                foreach (var kv in batteries)
                {
                    devices.TryGetValue(kv.Key, out var d);
                    // 0 % у выключенной мыши — не «садится», а просто нет связи
                    if (kv.Value.Percent <= 0) continue;
                    kv.Value.Name = d?.Name ?? "";
                    kv.Value.Kind = d?.Kind ?? BtKind.Other;
                    result.Add(kv.Value);
                }
                if (includeDevices)
                    foreach (var pair in devices)
                    {
                        if (!pair.Value.Active || result.Any(r => r.Key == "ghub:" + pair.Key)) continue;
                        result.Add(new Reading { Key = "ghub:" + pair.Key, Name = pair.Value.Name, Kind = pair.Value.Kind, Percent = -1 });
                    }
                return result;
            }

            private static BtKind KindOf(string type)
            {
                var t = (type ?? "").ToUpperInvariant();
                if (t.Contains("MOUSE")) return BtKind.Mouse;
                if (t.Contains("KEYBOARD")) return BtKind.Keyboard;
                if (t.Contains("HEADSET") || t.Contains("HEADPHONE") || t.Contains("SPEAKER")) return BtKind.Audio;
                if (t.Contains("GAMEPAD") || t.Contains("CONTROLLER") || t.Contains("WHEEL") || t.Contains("JOYSTICK")) return BtKind.Gamepad;
                return BtKind.Other;
            }

            private static Task SendAsync(ClientWebSocket ws, string verb, string path, CancellationToken ct)
            {
                var json = JsonSerializer.Serialize(new Dictionary<string, string> { ["msgId"] = "", ["verb"] = verb, ["path"] = path });
                return ws.SendAsync(Encoding.UTF8.GetBytes(json), WebSocketMessageType.Text, true, ct);
            }

            /// <summary>Одно сообщение целиком (могут прийти кусками); null — сокет закрыт. Не больше 1 МБ.</summary>
            private static async Task<string> ReceiveAsync(ClientWebSocket ws, CancellationToken ct)
            {
                var buf = new byte[16 * 1024];
                using var ms = new MemoryStream();
                while (true)
                {
                    var r = await ws.ReceiveAsync(new ArraySegment<byte>(buf), ct).ConfigureAwait(false);
                    if (r.MessageType == WebSocketMessageType.Close) return null;
                    ms.Write(buf, 0, r.Count);
                    if (ms.Length > 1 << 20) return null;
                    if (r.EndOfMessage) break;
                }
                return Encoding.UTF8.GetString(ms.GetBuffer(), 0, (int)ms.Length);
            }

            private static string Str(JsonElement e, string name) =>
                e.ValueKind == JsonValueKind.Object && e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() : null;

            private static int? Int(JsonElement e, string name)
            {
                if (!e.TryGetProperty(name, out var v)) return null;
                if (v.ValueKind == JsonValueKind.Number && v.TryGetDouble(out var d)) return (int)Math.Round(d);
                if (v.ValueKind == JsonValueKind.String && int.TryParse(v.GetString(), out var i)) return i;
                return null;
            }

            private static bool Bool(JsonElement e, string name) =>
                e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.True;
        }
    }
}
