using System;
using System.IO;
using System.Runtime.CompilerServices;
using Isle.Services;
using Xunit;

namespace Isle.Tests
{
    /// <summary>
    /// Тесты работают в своей временной папке. Раньше они писали в настоящую %AppData%\Isle: прогон на рабочем ПК
    /// сбрасывал настройки пользователя на значения по умолчанию.
    /// </summary>
    internal static class TestData
    {
        internal static readonly string Dir = Path.Combine(Path.GetTempPath(), "Isle.Tests", Guid.NewGuid().ToString("N"));

        [ModuleInitializer]
        internal static void Init()
        {
            Directory.CreateDirectory(Dir);
            Environment.SetEnvironmentVariable("ISLE_DATA_DIR", Dir);
            AppDomain.CurrentDomain.ProcessExit += (_, __) => { try { Directory.Delete(Dir, true); } catch { } };
        }
    }

    public class TestDataTests
    {
        [Fact]
        public void TestsNeverUseRealUserData() => Assert.Equal(TestData.Dir, Storage.Dir);
    }
}
