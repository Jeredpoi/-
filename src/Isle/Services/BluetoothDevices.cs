using System;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using Windows.Devices.Bluetooth;
using Windows.Devices.Enumeration;

namespace Isle.Services
{
    /// <summary>Тип сопряжённого устройства — для значка в списке.</summary>
    public enum BtKind { Other, Audio, Mouse, Keyboard, Phone, Computer, Gamepad }

    /// <summary>Сопряжённое Bluetooth-устройство: имя, тип, подключено ли, заряд (если Windows его знает).</summary>
    public class BtDevice
    {
        public string Id;
        public string Name;
        public BtKind Kind;
        public bool Connected;
        /// <summary>Заряд в процентах или null — не все устройства сообщают его Windows.</summary>
        public int? Battery;
        /// <summary>Заряжается, если источник публикует это состояние (например, Logitech G HUB).</summary>
        public bool Charging;
        public bool LowEnergy;
        /// <summary>Источник, если устройство обнаружено через дополнительный интегратор (например Logitech G HUB).</summary>
        public string Source;
        internal string ContainerId;
    }

    /// <summary>
    /// Список сопряжённых Bluetooth-устройств (классических и BLE) через Windows.Devices.Enumeration.
    /// Перечисление идёт в фоне; вызывается только пока список в чёлке открыт — без постоянного опроса.
    /// </summary>
    public static class BluetoothDevices
    {
        private const string IsConnected = "System.Devices.Aep.IsConnected";
        private const string CodMajor = "System.Devices.Aep.Bluetooth.Cod.Major";
        private const string CodMinor = "System.Devices.Aep.Bluetooth.Cod.Minor";
        private const string LeAppearance = "System.Devices.Aep.Bluetooth.Le.Appearance";
        private const string AepContainer = "System.Devices.Aep.ContainerId";
        // DEVPKEY_Bluetooth_Battery: заряд, который Windows показывает в «Параметрах» (наушники с HFP, часть мышей)
        private const string BatteryKey = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";

        /// <summary>Сопряжённые устройства: подключённые — первыми, дальше по имени. При ошибке — пустой список.</summary>
        public static Task<List<BtDevice>> PairedAsync() => Task.Run(async () =>
        {
            var byKey = new Dictionary<string, BtDevice>(StringComparer.OrdinalIgnoreCase);
            await Collect(BluetoothDevice.GetDeviceSelectorFromPairingState(true), false, new[] { IsConnected, CodMajor, CodMinor, AepContainer }, byKey).ConfigureAwait(false);
            await Collect(BluetoothLEDevice.GetDeviceSelectorFromPairingState(true), true, new[] { IsConnected, LeAppearance, AepContainer }, byKey).ConfigureAwait(false);

            var list = byKey.Values.ToList();
            foreach (var d in list)
                d.Battery = await BatteryAsync(d.ContainerId).ConfigureAwait(false);
            return list.OrderByDescending(d => d.Connected).ThenBy(d => d.Name, StringComparer.CurrentCultureIgnoreCase).ToList();
        });

        /// <summary>
        /// Только подключённые устройства, заряд читаем лишь у них (для фонового слежения за зарядом).
        /// Нет подключённых — дальше перечисления не идём.
        /// </summary>
        public static Task<List<BtDevice>> ConnectedAsync() => Task.Run(async () =>
        {
            var byKey = new Dictionary<string, BtDevice>(StringComparer.OrdinalIgnoreCase);
            await Collect(BluetoothDevice.GetDeviceSelectorFromPairingState(true), false, new[] { IsConnected, CodMajor, CodMinor, AepContainer }, byKey).ConfigureAwait(false);
            await Collect(BluetoothLEDevice.GetDeviceSelectorFromPairingState(true), true, new[] { IsConnected, LeAppearance, AepContainer }, byKey).ConfigureAwait(false);
            var list = byKey.Values.Where(d => d.Connected).ToList();
            foreach (var d in list)
                d.Battery = await BatteryAsync(d.ContainerId).ConfigureAwait(false);
            return list;
        });

        /// <summary>Наблюдатель за сопряжёнными устройствами (подключение/отключение) — для фонового слежения за зарядом.</summary>
        internal static DeviceWatcher CreateConnectionWatcher(bool le) =>
            DeviceInformation.CreateWatcher(
                le ? BluetoothLEDevice.GetDeviceSelectorFromPairingState(true) : BluetoothDevice.GetDeviceSelectorFromPairingState(true),
                new[] { IsConnected }, DeviceInformationKind.AssociationEndpoint);

        internal static bool? ConnectedOf(DeviceInformationUpdate u) =>
            u.Properties.TryGetValue(IsConnected, out var v) && v is bool b ? b : (bool?)null;

        private static async Task Collect(string selector, bool le, string[] props, Dictionary<string, BtDevice> byKey)
        {
            try
            {
                var found = await DeviceInformation.FindAllAsync(selector, props, DeviceInformationKind.AssociationEndpoint).AsTask().ConfigureAwait(false);
                foreach (var info in found)
                {
                    if (string.IsNullOrWhiteSpace(info.Name)) continue;
                    var d = new BtDevice
                    {
                        Id = info.Id, Name = info.Name, LowEnergy = le,
                        Connected = Prop(info, IsConnected) is bool c && c,
                        ContainerId = Prop(info, AepContainer)?.ToString(),
                        Kind = le ? KindFromAppearance(Prop(info, LeAppearance)) : KindFromCod(Prop(info, CodMajor), Prop(info, CodMinor))
                    };
                    // двухрежимное устройство видно и как классическое, и как BLE — одна строка на контейнер
                    var key = d.ContainerId ?? d.Id;
                    if (byKey.TryGetValue(key, out var prev))
                    {
                        prev.Connected |= d.Connected;
                        if (prev.Kind == BtKind.Other) prev.Kind = d.Kind;
                    }
                    else byKey[key] = d;
                }
            }
            catch (Exception ex) { Journal.Info("bluetooth", "перечисление " + (le ? "BLE" : "классических") + " не удалось: " + ex.GetType().Name); }
        }

        private static object Prop(DeviceInformation info, string key) =>
            info.Properties.TryGetValue(key, out var v) ? v : null;

        /// <summary>Заряд из узла устройства с тем же ContainerId (если драйвер его публикует).</summary>
        private static async Task<int?> BatteryAsync(string containerId)
        {
            if (string.IsNullOrEmpty(containerId)) return null;
            try
            {
                var id = containerId.Trim('{', '}');
                var nodes = await DeviceInformation.FindAllAsync("System.Devices.ContainerId:=\"{" + id + "}\"", new[] { BatteryKey }, DeviceInformationKind.Device).AsTask().ConfigureAwait(false);
                foreach (var n in nodes)
                    if (n.Properties.TryGetValue(BatteryKey, out var v) && v != null)
                    {
                        int p = Convert.ToInt32(v);
                        if (p >= 0 && p <= 100) return p;
                    }
            }
            catch { }
            return null;
        }

        /// <summary>Класс устройства (Class of Device): основной 1 — компьютер, 2 — телефон, 4 — звук, 5 — периферия.</summary>
        private static BtKind KindFromCod(object major, object minor)
        {
            int mj = ToInt(major), mn = ToInt(minor);
            switch (mj)
            {
                case 1: return BtKind.Computer;
                case 2: return BtKind.Phone;
                case 4: return BtKind.Audio;
                case 5:
                    if ((mn & 0x10) != 0) return BtKind.Keyboard; // клавиатура (и комбо клавиатура+мышь)
                    if ((mn & 0x20) != 0) return BtKind.Mouse;
                    if ((mn & 0x0F) == 1 || (mn & 0x0F) == 2) return BtKind.Gamepad; // джойстик / геймпад
                    return BtKind.Other;
                default: return BtKind.Other;
            }
        }

        /// <summary>Внешний вид BLE (GAP Appearance): категория = значение >> 6.</summary>
        private static BtKind KindFromAppearance(object appearance)
        {
            int a = ToInt(appearance), cat = a >> 6, sub = a & 0x3F;
            return cat switch
            {
                1 => BtKind.Phone,
                2 => BtKind.Computer,
                15 => sub == 1 ? BtKind.Keyboard : sub == 2 ? BtKind.Mouse : sub is 3 or 4 ? BtKind.Gamepad : BtKind.Other,
                33 or 34 or 37 => BtKind.Audio, // аудиоприёмник, аудиоисточник, носимое аудио (наушники)
                _ => BtKind.Other
            };
        }

        private static int ToInt(object v)
        {
            try { return v == null ? 0 : Convert.ToInt32(v); } catch { return 0; }
        }

        /// <summary>
        /// Подключить / отключить устройство. Публичного API Windows для подключения наушников и мышей нет
        /// (AudioPlaybackConnection — только для приёма звука с телефона), поэтому открываем страницу Bluetooth в Параметрах.
        /// </summary>
        public static void OpenSettings() => SystemControls.OpenSettings("ms-settings:bluetooth");
    }
}
