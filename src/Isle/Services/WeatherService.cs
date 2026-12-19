using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Net.Http;
using System.Text.Json;
using System.Threading.Tasks;
using System.Threading;

namespace Isle.Services
{
    public class HourWeather
    {
        public string Time { get; set; }
        public string Temp { get; set; }
        public string Icon { get; set; }
        /// <summary>Вид рисованного значка WeatherGlyph (sun, cloud, rain…) — в списке рисуем его, а не текстовый символ.</summary>
        public string Kind { get; set; } = "cloud";
        public DateTime At { get; set; }
        public double Snowfall { get; set; }
        public int PrecipitationProbability { get; set; }
    }

    public class DayWeather
    {
        public string Name { get; set; }
        public string Icon { get; set; }
        /// <summary>Вид рисованного значка WeatherGlyph на день (всегда дневной вариант).</summary>
        public string Kind { get; set; } = "cloud";
        public double Min { get; set; }
        public double Max { get; set; }
        public double Precip { get; set; }
        public int PrecipProbability { get; set; }
        public string MinText => WeatherService.Deg(Min) + "°";
        public string MaxText => WeatherService.Deg(Max) + "°";
        public string PrecipText => Precip >= 0.1 ? Precip.ToString("0.#", CultureInfo.CurrentCulture) + " мм" : "";
        // для полоски диапазона
        public double BarLeft { get; set; }
        public double BarWidth { get; set; }
    }

    /// <summary>Ожидаемое погодное явление: гроза, ливень, снег, туман, сильный ветер, мороз, жара…</summary>
    public sealed record WeatherAlert(string Kind, string Title, DateTime At, string Glyph);

    public class WeatherNow
    {
        public string City = "";
        public double Temp, Feels, Wind, WindDeg, Precip, Pressure, TodayMin, TodayMax;
        public double WindGust = -1;
        public double CloudCover = -1;
        /// <summary>УФ-индекс сейчас (−1 — источник не отдаёт).</summary>
        public double UvIndex = -1;
        /// <summary>Короткая сводка об осадках на ближайшие часы: «Около 02:00 начнётся дождь, до 04:00».</summary>
        public string RainSummary = "";
        public string UvText => UvIndex < 0 ? "—" : Math.Round(UvIndex).ToString("0") + " · " +
            (UvIndex < 3 ? "низкий" : UvIndex < 6 ? "умеренный" : UvIndex < 8 ? "высокий" : UvIndex < 11 ? "очень высокий" : "экстремальный");
        /// <summary>Откуда дует ветер: С, СВ, В, ЮВ, Ю, ЮЗ, З, СЗ.</summary>
        public string WindFrom => new[] { "С", "СВ", "В", "ЮВ", "Ю", "ЮЗ", "З", "СЗ" }[(int)Math.Round(((WindDeg % 360) + 360) % 360 / 45.0) % 8];
        public int Humidity, Code;
        public bool IsDay = true;
        public DateTime Sunrise, Sunset;
        public DateTime ForecastNow;
        public DateTime? NextSnowAt;
        public string SnowForecast
        {
            get
            {
                if (!NextSnowAt.HasValue) return "Снег в прогнозе не ожидается";
                var day = NextSnowAt.Value.Date - ForecastNow.Date;
                var when = day == TimeSpan.Zero ? "сегодня" : day == TimeSpan.FromDays(1) ? "завтра" : NextSnowAt.Value.ToString("dd.MM");
                return "Снег ожидается " + when + " около " + Isle.Helpers.TextTools.Time(NextSnowAt.Value);
            }
        }
        /// <summary>Ближайшее явление в следующие 12 часов, которого нет сейчас (null — спокойно).</summary>
        public WeatherAlert NextAlert;
        public string AlertForecast
        {
            get
            {
                if (NextAlert == null) return SnowForecast;
                var day = NextAlert.At.Date - ForecastNow.Date;
                var when = day == TimeSpan.Zero ? "сегодня" : day == TimeSpan.FromDays(1) ? "завтра" : NextAlert.At.ToString("dd.MM");
                return NextAlert.Glyph + " " + NextAlert.Title + " " + when + " около " + Isle.Helpers.TextTools.Time(NextAlert.At);
            }
        }
        public List<HourWeather> Hours = new();
        public List<DayWeather> Days = new();
        public string Description => WeatherService.Describe(Code);
        public string Glyph => WeatherService.Glyph(Code, IsDay);
    }

    /// <summary>Прогноз MET Norway Locationforecast с ограничением частоты запросов по их правилам.</summary>
    public static class WeatherService
    {
        /// <summary>Градусы без «-0»: округляем до целого, минус — типографский.</summary>
        public static string Deg(double v) { int r = (int)Math.Round(v); return r < 0 ? "−" + (-r) : r.ToString(); }

        private static readonly HttpClient Http = Helpers.Net.Client(TimeSpan.FromSeconds(15));
        private static readonly SemaphoreSlim ForecastLock = new(1, 1);
        private static readonly Dictionary<string, ForecastCache> Forecasts = new(StringComparer.Ordinal);
        /// <summary>Сырой прогноз храним целиком: «сейчас», почасовой и предупреждения пересчитываются от текущего времени при каждом обращении.</summary>
        private sealed record ForecastCache(WeatherNow Weather, DateTimeOffset RefreshAfter, string ETag, string Json, bool OpenMeteo);

        /// <summary>Прогноз из кэша, но «сейчас» — настоящее (а не время скачивания: оно бывает 3 часа назад).</summary>
        private static WeatherNow Fresh(ForecastCache cached, string city)
        {
            try
            {
                if (string.IsNullOrEmpty(cached.Json)) { cached.Weather.City = city; return cached.Weather; }
                using var doc = JsonDocument.Parse(cached.Json);
                var w = cached.OpenMeteo ? ParseOpenMeteo(doc.RootElement, city) : ParseLocationForecast(doc.RootElement, city);
                w.Sunrise = cached.Weather.Sunrise;
                w.Sunset = cached.Weather.Sunset;
                return w;
            }
            catch { cached.Weather.City = city; return cached.Weather; }
        }

        static WeatherService()
        {
            Http.DefaultRequestHeaders.UserAgent.ParseAdd("Isle/0.2 (+https://github.com/Jeredpoi/-)");
        }

        public static async Task<(string name, double lat, double lon)?> GeocodeAsync(string city)
        {
            var url = "https://geocoding-api.open-meteo.com/v1/search?count=1&language=ru&name=" + Uri.EscapeDataString(city);
            using var doc = JsonDocument.Parse(await Http.GetStringAsync(url));
            if (!doc.RootElement.TryGetProperty("results", out var res) || res.GetArrayLength() == 0) return null;
            var r = res[0];
            return (r.GetProperty("name").GetString(), r.GetProperty("latitude").GetDouble(), r.GetProperty("longitude").GetDouble());
        }

        public static async Task<WeatherNow> LoadAsync(double lat, double lon, string city)
        {
            // название города в журнал не пишем (это пользовательский текст), только координаты
            Journal.Info("weather", "запрос (" + lat.ToString("0.###", CultureInfo.InvariantCulture) + "," + lon.ToString("0.###", CultureInfo.InvariantCulture) + ")");
            var inv = CultureInfo.InvariantCulture;
            lat = Math.Round(lat, 4);
            lon = Math.Round(lon, 4);
            string key = lat.ToString("0.####", inv) + "," + lon.ToString("0.####", inv);
            await ForecastLock.WaitAsync();
            try
            {
                var now = DateTimeOffset.UtcNow;
                Forecasts.TryGetValue(key, out var cached);
                if (cached != null && now < cached.RefreshAfter) return Fresh(cached, city);

                var minInterval = MinimumRefreshInterval(lat, lon);
                var url = "https://api.open-meteo.com/v1/forecast?latitude=" + lat.ToString("0.####", inv) + "&longitude=" + lon.ToString("0.####", inv) +
                    "&current=temperature_2m,relative_humidity_2m,apparent_temperature,is_day,precipitation,weather_code,wind_speed_10m,wind_direction_10m,wind_gusts_10m,cloud_cover,surface_pressure,uv_index" +
                    "&hourly=temperature_2m,relative_humidity_2m,apparent_temperature,precipitation_probability,precipitation,snowfall,weather_code,is_day,wind_speed_10m,wind_direction_10m" +
                    "&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum,precipitation_probability_max,sunrise,sunset" +
                    "&timezone=auto&wind_speed_unit=ms&forecast_days=7";
                try
                {
                    using var request = new HttpRequestMessage(HttpMethod.Get, url);
                    if (!string.IsNullOrWhiteSpace(cached?.ETag)) request.Headers.TryAddWithoutValidation("If-None-Match", cached.ETag);
                    using var response = await Http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead);
                    if (response.StatusCode == System.Net.HttpStatusCode.NotModified && cached != null)
                    {
                        cached = cached with { RefreshAfter = now + minInterval };
                        Forecasts[key] = cached;
                        return Fresh(cached, city);
                    }
                    response.EnsureSuccessStatusCode();
                    var json = await response.Content.ReadAsStringAsync();
                    using var doc = JsonDocument.Parse(json);
                    var weather = ParseOpenMeteo(doc.RootElement, city);
                    Forecasts[key] = new ForecastCache(weather, now + minInterval, response.Headers.ETag?.ToString(), json, true);
                    return weather;
                }
                // FormatException — битая дата в ответе (DateTime.Parse): раньше она мимо резервного источника уходила в ошибку
                catch (Exception ex) when (ex is HttpRequestException or TaskCanceledException or JsonException or KeyNotFoundException or InvalidOperationException or FormatException)
                {
                    // При временной ошибке сети оставляем уже показанный прогноз. Если кэша ещё нет,
                    // используем MET Norway как запасной источник вместо пустого окна погоды.
                    if (cached != null)
                    {
                        cached = cached with { RefreshAfter = now + TimeSpan.FromMinutes(10) };
                        Forecasts[key] = cached;
                        Journal.Warn("weather", "Open-Meteo недоступен, показываю кэш: " + ex.GetType().Name);
                        return Fresh(cached, city);
                    }
                    var fallbackUrl = "https://api.met.no/weatherapi/locationforecast/2.0/compact?lat=" + lat.ToString("0.####", inv) + "&lon=" + lon.ToString("0.####", inv);
                    using var fallbackResponse = await Http.GetAsync(fallbackUrl);
                    fallbackResponse.EnsureSuccessStatusCode();
                    var fallbackJson = await fallbackResponse.Content.ReadAsStringAsync();
                    using var fallbackDoc = JsonDocument.Parse(fallbackJson);
                    var fallbackWeather = ParseLocationForecast(fallbackDoc.RootElement, city);
                    await LoadSunAsync(lat, lon, fallbackWeather);
                    Forecasts[key] = new ForecastCache(fallbackWeather, now + minInterval, null, fallbackJson, false);
                    Journal.Warn("weather", "Open-Meteo недоступен, использован резервный MET Norway");
                    return fallbackWeather;
                }
            }
            finally { ForecastLock.Release(); }
        }

        /// <summary>Open-Meteo объединяет подходящие модели для координат; локальные часы приходят с часовым поясом места.</summary>
        private static WeatherNow ParseOpenMeteo(JsonElement root, string city)
        {
            var current = root.GetProperty("current");
            int utcOffset = root.TryGetProperty("utc_offset_seconds", out var offset) && offset.ValueKind == JsonValueKind.Number ? offset.GetInt32() : 0;
            DateTime now = DateTime.SpecifyKind(DateTime.UtcNow.AddSeconds(utcOffset), DateTimeKind.Unspecified);
            var times = root.GetProperty("hourly").GetProperty("time");
            var hourly = root.GetProperty("hourly");
            int count = times.GetArrayLength();
            var daily = root.GetProperty("daily");
            var dayTimes = daily.GetProperty("time");
            var dayRows = new Dictionary<DateTime, (double min, double max)>();
            for (int i = 0; i < dayTimes.GetArrayLength(); i++)
            {
                var date = DateTime.Parse(dayTimes[i].GetString(), CultureInfo.InvariantCulture).Date;
                dayRows[date] = (ArrayNumber(daily.GetProperty("temperature_2m_min"), i), ArrayNumber(daily.GetProperty("temperature_2m_max"), i));
            }
            var points = new List<ForecastPoint>(count);
            for (int i = 0; i < count; i++)
            {
                DateTime at = DateTime.SpecifyKind(DateTimeOffset.Parse(times[i].GetString(), CultureInfo.InvariantCulture).DateTime, DateTimeKind.Unspecified);
                double temp = ArrayNumber(hourly.GetProperty("temperature_2m"), i);
                dayRows.TryGetValue(at.Date, out var range);
                points.Add(new ForecastPoint(at, temp, range.min == 0 && range.max == 0 ? temp : range.min, range.min == 0 && range.max == 0 ? temp : range.max,
                    ArrayNumber(hourly.GetProperty("relative_humidity_2m"), i), ArrayNumber(hourly.GetProperty("wind_speed_10m"), i), ArrayNumber(hourly.GetProperty("wind_direction_10m"), i),
                    ArrayNumber(hourly.GetProperty("precipitation"), i), (int)Math.Round(ArrayNumber(hourly.GetProperty("precipitation_probability"), i)),
                    (int)ArrayNumber(hourly.GetProperty("weather_code"), i), ArrayNumber(hourly.GetProperty("is_day"), i, at.Hour is >= 6 and < 20 ? 1 : 0) > 0));
            }
            if (points.Count == 0) throw new JsonException("Open-Meteo returned no hourly forecast.");

            double GetCurrent(string name, double fallback = 0) => current.TryGetProperty(name, out var value) && value.ValueKind == JsonValueKind.Number ? value.GetDouble() : fallback;
            var nearest = points.OrderBy(p => Math.Abs((p.At - now).TotalMinutes)).First();
            var weather = new WeatherNow
            {
                City = city, ForecastNow = now, Temp = GetCurrent("temperature_2m", nearest.Temp), Feels = GetCurrent("apparent_temperature", nearest.Temp),
                Humidity = (int)Math.Round(GetCurrent("relative_humidity_2m", nearest.Humidity)), Code = (int)GetCurrent("weather_code", nearest.Code),
                Wind = GetCurrent("wind_speed_10m", nearest.Wind), WindDeg = GetCurrent("wind_direction_10m", nearest.WindDeg),
                WindGust = GetCurrent("wind_gusts_10m", -1), Precip = GetCurrent("precipitation", nearest.Precip),
                Pressure = GetCurrent("surface_pressure"), UvIndex = GetCurrent("uv_index", -1), CloudCover = GetCurrent("cloud_cover", -1), IsDay = GetCurrent("is_day", nearest.IsDay ? 1 : 0) > 0,
                Sunrise = DailyTime(daily, "sunrise", now.Date), Sunset = DailyTime(daily, "sunset", now.Date)
            };
            foreach (var point in points.Where(p => p.At >= now.AddMinutes(-60)))
            {
                if (!weather.NextSnowAt.HasValue && point.At > now && IsSnow(point.Code)) weather.NextSnowAt = point.At;
                if (weather.Hours.Count >= 8) continue;
                weather.Hours.Add(new HourWeather
                {
                    Time = weather.Hours.Count == 0 ? "Сейчас" : Isle.Helpers.TextTools.Time(point.At), Temp = Deg(point.Temp) + "°", At = point.At,
                    Icon = Glyph(point.Code, point.IsDay), Kind = Helpers.WeatherGlyph.KindFor(point.Code, point.IsDay, point.Temp, point.Wind),
                    Snowfall = ArrayNumber(hourly.GetProperty("snowfall"), points.IndexOf(point)), PrecipitationProbability = point.Probability
                });
            }
            weather.NextAlert = FindAlert(points, nearest, now);
            weather.RainSummary = BuildRainSummary(points, now, weather);
            var ru = new CultureInfo("ru-RU");
            double globalMin = dayRows.Values.Min(x => x.min), globalMax = dayRows.Values.Max(x => x.max);
            for (int i = 0; i < dayTimes.GetArrayLength(); i++)
            {
                DateTime date = DateTime.Parse(dayTimes[i].GetString(), CultureInfo.InvariantCulture).Date;
                int dayCode = (int)ArrayNumber(daily.GetProperty("weather_code"), i);
                double min = ArrayNumber(daily.GetProperty("temperature_2m_min"), i), max = ArrayNumber(daily.GetProperty("temperature_2m_max"), i);
                int probability = (int)Math.Round(ArrayNumber(daily.GetProperty("precipitation_probability_max"), i));
                weather.Days.Add(new DayWeather
                {
                    Name = date == now.Date ? "Сегодня" : ru.TextInfo.ToTitleCase(date.ToString("ddd", ru)), Kind = Helpers.WeatherGlyph.KindFor(dayCode, true, (min + max) / 2, nearest.Wind),
                    Icon = Glyph(dayCode, true), Min = min, Max = max, Precip = ArrayNumber(daily.GetProperty("precipitation_sum"), i), PrecipProbability = probability,
                    BarLeft = (min - globalMin) / Math.Max(1, globalMax - globalMin) * 210,
                    BarWidth = Math.Max(6, (max - min) / Math.Max(1, globalMax - globalMin) * 210)
                });
                if (date == now.Date) { weather.TodayMin = min; weather.TodayMax = max; }
            }
            return weather;
        }

        private static double ArrayNumber(JsonElement array, int index, double fallback = 0) =>
            array.ValueKind == JsonValueKind.Array && index >= 0 && index < array.GetArrayLength() && array[index].ValueKind == JsonValueKind.Number ? array[index].GetDouble() : fallback;

        private static DateTime DailyTime(JsonElement daily, string name, DateTime date)
        {
            var times = daily.GetProperty(name);
            for (int i = 0; i < times.GetArrayLength(); i++)
                if (DateTime.Parse(daily.GetProperty("time")[i].GetString(), CultureInfo.InvariantCulture).Date == date)
                    return DateTime.SpecifyKind(DateTimeOffset.Parse(times[i].GetString(), CultureInfo.InvariantCulture).DateTime, DateTimeKind.Unspecified);
            return default;
        }

        private sealed record ForecastPoint(DateTime At, double Temp, double Min, double Max, double Humidity, double Wind, double WindDeg, double Precip, int Probability, int Code, bool IsDay);

        internal static WeatherNow ParseLocationForecast(JsonElement root, string city)
        {
            var inv = CultureInfo.InvariantCulture;
            var timeseries = root.GetProperty("properties").GetProperty("timeseries");
            var points = new List<ForecastPoint>(timeseries.GetArrayLength());
            foreach (var item in timeseries.EnumerateArray())
            {
                var at = DateTimeOffset.Parse(item.GetProperty("time").GetString(), inv).ToLocalTime().DateTime;
                var data = item.GetProperty("data");
                var instant = data.GetProperty("instant").GetProperty("details");
                string symbol = GetSymbol(data);
                var code = CodeForSymbol(symbol);
                var period = FindPeriod(data);
                var details = period.ValueKind == JsonValueKind.Object && period.TryGetProperty("details", out var d) ? d : default;
                double precip = NumberOr(details, "precipitation_amount", 0);
                int probability = (int)Math.Round(NumberOr(details, "probability_of_precipitation", 0));
                double temperature = NumberOr(instant, "air_temperature", 0);
                points.Add(new ForecastPoint(at,
                    temperature, NumberOr(details, "air_temperature_min", temperature), NumberOr(details, "air_temperature_max", temperature), NumberOr(instant, "relative_humidity", 0),
                    NumberOr(instant, "wind_speed", 0), NumberOr(instant, "wind_from_direction", 0),
                    precip, probability, code, IsDaySymbol(symbol)));
            }
            if (points.Count == 0) throw new InvalidOperationException("MET Norway returned an empty forecast.");

            var now = DateTime.Now;
            var current = points.OrderBy(p => Math.Abs((p.At - now).TotalMinutes)).First();
            var weather = new WeatherNow
            {
                City = city, Temp = current.Temp, Feels = current.Temp, Humidity = (int)Math.Round(current.Humidity),
                Code = current.Code, Wind = current.Wind, WindDeg = current.WindDeg, Precip = current.Precip,
                IsDay = current.IsDay, ForecastNow = now
            };

            var future = points.Where(p => p.At >= now.AddMinutes(-60)).ToList();
            if (future.Count == 0) future = points.Take(1).ToList();
            for (int i = 0; i < future.Count; i++)
            {
                var point = future[i];
                if (!weather.NextSnowAt.HasValue && point.At > now && IsSnow(point.Code)) weather.NextSnowAt = point.At;
                if (weather.Hours.Count >= 8) continue;
                weather.Hours.Add(new HourWeather
                {
                    Time = weather.Hours.Count == 0 ? "Сейчас" : Isle.Helpers.TextTools.Time(point.At),
                    Temp = WeatherService.Deg(point.Temp) + "°", Icon = Glyph(point.Code, point.IsDay), At = point.At,
                    Kind = Helpers.WeatherGlyph.KindFor(point.Code, point.IsDay, point.Temp, point.Wind),
                    Snowfall = IsSnow(point.Code) ? point.Precip : 0, PrecipitationProbability = point.Probability
                });
            }

            weather.NextAlert = FindAlert(points, current, now);
            weather.RainSummary = BuildRainSummary(points, now, weather);

            var ru = new CultureInfo("ru-RU");
            var days = points.GroupBy(p => p.At.Date).Where(g => g.Key >= now.Date).Take(7).ToList();
            double globalMin = days.Min(g => g.Min(p => p.Min));
            double globalMax = days.Max(g => g.Max(p => p.Max));
            // та же ширина полоски, что у Open-Meteo (210): иначе запасной источник рисовал короткие полоски температур
            const double barTotal = 210;
            foreach (var group in days)
            {
                var samples = group.ToList();
                var noon = samples.OrderBy(p => Math.Abs((p.At.Hour + p.At.Minute / 60.0) - 13)).First();
                var day = new DayWeather
                {
                    Name = group.Key == now.Date ? "Сегодня" : ru.TextInfo.ToTitleCase(group.Key.ToString("ddd", ru)),
                    // значок дня — всегда дневной: точка «около 13:00» у met.no бывает с суффиксом _night
                    // (полярная ночь, 6-часовые интервалы дальних дней), и луна «☾» в строке читалась как буква «C»
                    Icon = Glyph(noon.Code, true), Kind = Helpers.WeatherGlyph.KindFor(noon.Code, true, noon.Temp, noon.Wind), Min = samples.Min(p => p.Temp), Max = samples.Max(p => p.Temp),
                    Precip = samples.Sum(p => Math.Max(0, p.Precip)), PrecipProbability = samples.Max(p => p.Probability)
                };
                day.Min = samples.Min(p => p.Min);
                day.Max = samples.Max(p => p.Max);
                day.BarLeft = (day.Min - globalMin) / Math.Max(1, globalMax - globalMin) * barTotal;
                day.BarWidth = Math.Max(6, (day.Max - day.Min) / Math.Max(1, globalMax - globalMin) * barTotal);
                weather.Days.Add(day);
                if (group.Key == now.Date) { weather.TodayMin = day.Min; weather.TodayMax = day.Max; }
            }
            return weather;
        }

        /// <summary>Какое опасное или заметное явление в этой точке прогноза (null — ничего особенного).</summary>
        private static (string Kind, string Title, string Glyph)? Hazard(int code, double temp, double wind)
        {
            if (code is 96 or 99) return ("hail", "Гроза с градом", "⛈");
            if (code == 95) return ("thunder", "Гроза", "⛈");
            if (code == 67) return ("sleet", "Мокрый снег, возможен гололёд", "🌨");
            if (code is 73 or 75 or 85) return ("snow", code == 75 ? "Сильный снег" : "Снег", "❄");
            if (code is 65) return ("rain", "Сильный дождь", "🌧");
            if (code is 61 or 80) return ("rain", code == 80 ? "Ливень" : "Дождь", "🌧");
            if (code == 45) return ("fog", "Туман", "🌫");
            if (wind >= 12) return ("wind", "Сильный ветер " + Math.Round(wind) + " м/с", "💨");
            if (temp <= -15) return ("frost", "Сильный мороз " + WeatherService.Deg(temp) + "°", "🥶");
            if (temp >= 30) return ("heat", "Жара " + WeatherService.Deg(temp) + "°", "🥵");
            return null;
        }

        /// <summary>Первое явление в ближайшие 12 часов, которого нет прямо сейчас (дождь, который уже идёт, — не новость).</summary>
        private static WeatherAlert FindAlert(List<ForecastPoint> points, ForecastPoint current, DateTime now)
        {
            var nowKind = Hazard(current.Code, current.Temp, current.Wind)?.Kind;
            foreach (var p in points.Where(p => p.At > now && p.At <= now.AddHours(12)).OrderBy(p => p.At))
            {
                var h = Hazard(p.Code, p.Temp, p.Wind);
                if (h == null || h.Value.Kind == nowKind) continue;
                return new WeatherAlert(h.Value.Kind, h.Value.Title, p.At, h.Value.Glyph);
            }
            return null;
        }

        private static JsonElement FindPeriod(JsonElement data)
        {
            foreach (var key in new[] { "next_1_hours", "next_6_hours", "next_12_hours" })
                if (data.TryGetProperty(key, out var period)) return period;
            return default;
        }

        private static string GetSymbol(JsonElement data)
        {
            var period = FindPeriod(data);
            return period.ValueKind == JsonValueKind.Object && period.TryGetProperty("summary", out var summary) && summary.TryGetProperty("symbol_code", out var symbol)
                ? symbol.GetString() ?? "" : "";
        }

        private static double NumberOr(JsonElement element, string name, double fallback) =>
            element.ValueKind == JsonValueKind.Object && element.TryGetProperty(name, out var value) && value.ValueKind == JsonValueKind.Number ? value.GetDouble() : fallback;

        private static int CodeForSymbol(string symbol)
        {
            var baseName = symbol.Split('_')[0].ToLowerInvariant();
            if (baseName.Contains("thunder") && baseName.Contains("hail")) return 99;
            if (baseName.Contains("thunder")) return 95;
            if (baseName.Contains("hail")) return 96;
            if (baseName.Contains("snowshowers")) return 85;
            if (baseName.Contains("heavysnow")) return 75;
            if (baseName.Contains("sleet")) return 67;
            if (baseName.Contains("snow")) return 73;
            if (baseName.Contains("rainshowers") || baseName.Contains("showers")) return 80;
            if (baseName.Contains("heavyrain")) return 65;
            if (baseName.Contains("rain") || baseName.Contains("drizzle")) return 61;
            if (baseName.Contains("fog")) return 45;
            if (baseName.Contains("partlycloudy")) return 2;
            if (baseName.Contains("cloudy")) return 3;
            if (baseName.Contains("fair")) return 1;
            if (baseName.Contains("clearsky")) return 0;
            return 3;
        }

        private static bool IsDaySymbol(string symbol) => symbol.Contains("_day", StringComparison.OrdinalIgnoreCase) || symbol.Contains("polartwilight", StringComparison.OrdinalIgnoreCase);

        private static async Task LoadSunAsync(double lat, double lon, WeatherNow weather)
        {
            try
            {
                var offset = TimeZoneInfo.Local.GetUtcOffset(DateTime.Now);
                string offsetText = (offset < TimeSpan.Zero ? "-" : "+") + offset.Duration().ToString(@"hh\:mm", CultureInfo.InvariantCulture);
                string date = DateTime.Now.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture);
                string url = "https://api.met.no/weatherapi/sunrise/3.0/sun?lat=" + lat.ToString("0.####", CultureInfo.InvariantCulture) +
                    "&lon=" + lon.ToString("0.####", CultureInfo.InvariantCulture) + "&date=" + date + "&offset=" + Uri.EscapeDataString(offsetText);
                using var doc = JsonDocument.Parse(await Http.GetStringAsync(url));
                var properties = doc.RootElement.GetProperty("properties");
                if (properties.TryGetProperty("sunrise", out var rise) && rise.TryGetProperty("time", out var riseTime) && riseTime.ValueKind == JsonValueKind.String)
                    weather.Sunrise = DateTimeOffset.Parse(riseTime.GetString(), CultureInfo.InvariantCulture).LocalDateTime;
                if (properties.TryGetProperty("sunset", out var set) && set.TryGetProperty("time", out var setTime) && setTime.ValueKind == JsonValueKind.String)
                    weather.Sunset = DateTimeOffset.Parse(setTime.GetString(), CultureInfo.InvariantCulture).LocalDateTime;
            }
            catch { }
        }

        private static TimeSpan MinimumRefreshInterval(double lat, double lon) => TimeSpan.FromMinutes(30);

        private static DateTimeOffset Max(DateTimeOffset a, DateTimeOffset b) => a > b ? a : b;

        private static bool IsWet(int code, double precip) => precip >= 0.1 || code is (>= 51 and <= 67) or (>= 80 and <= 86) or >= 95;

        /// <summary>«Около 02:00 начнётся дождь, до 04:00» / «Дождь закончится около 03:00» — из почасовых данных на 24 часа вперёд.</summary>
        private static string BuildRainSummary(List<ForecastPoint> points, DateTime now, WeatherNow w)
        {
            var hours = points.Where(p => p.At >= now.AddMinutes(-30) && p.At <= now.AddHours(24)).OrderBy(p => p.At).ToList();
            if (hours.Count == 0) return "";
            string Noun(IEnumerable<ForecastPoint> ps) => ps.Any(p => IsSnow(p.Code)) ? "снег" : ps.Any(p => p.Code >= 95) ? "гроза" : "дождь";
            string T(DateTime d) => Isle.Helpers.TextTools.Time(d);
            if (IsWet(w.Code, w.Precip))
            {
                var dry = hours.FirstOrDefault(p => p.At > now && !IsWet(p.Code, p.Precip));
                var n = Noun(hours.TakeWhile(p => dry == null || p.At < dry.At));
                if (dry == null) return "Сейчас " + n + ", в ближайшие сутки не закончится";
                return char.ToUpper(n[0]) + n.Substring(1) + " закончится около " + T(dry.At);
            }
            var wet = hours.FirstOrDefault(p => p.At > now && IsWet(p.Code, p.Precip));
            if (wet == null) return "Осадков в ближайшие 24 часа не ожидается";
            var after = hours.Where(p => p.At > wet.At).FirstOrDefault(p => !IsWet(p.Code, p.Precip));
            var wetRun = hours.Where(p => p.At >= wet.At && (after == null || p.At < after.At));
            string start = "Около " + T(wet.At) + " начнётся " + Noun(wetRun);
            return after == null ? start + ", надолго" : start + ", до " + T(after.At);
        }

        private static bool IsSnow(int code) => code is 71 or 73 or 75 or 77 or 85 or 86;

        public static string Describe(int c) => c switch
        {
            0 => "Ясно",
            1 => "Преимущественно ясно",
            2 => "Переменная облачность",
            3 => "Пасмурно",
            45 or 48 => "Туман",
            51 or 53 or 55 => "Морось",
            56 or 57 => "Ледяная морось",
            61 or 63 => "Дождь",
            65 => "Сильный дождь",
            66 or 67 => "Ледяной дождь",
            71 or 73 => "Снег",
            75 => "Сильный снег",
            77 => "Снежные зёрна",
            80 or 81 or 82 => "Ливень",
            85 or 86 => "Снегопад",
            95 => "Гроза",
            96 or 99 => "Гроза с градом",
            _ => "—"
        };

        /// <summary>Символ из шрифта Segoe Fluent Icons / MDL2 нет для погоды, поэтому используем простые текстовые глифы.</summary>
        public static string Glyph(int c, bool day) => c switch
        {
            0 => day ? "☀" : "☾",
            1 or 2 => day ? "⛅" : "☁",
            3 => "☁",
            45 or 48 => "≋",
            >= 51 and <= 67 => "☂",
            >= 80 and <= 82 => "☂",
            >= 71 and <= 77 => "❄",
            85 or 86 => "❄",
            >= 95 => "⚡",
            _ => "☁"
        };
    }
}
