using System;
using System.IO;
using System.Linq;
using System.Text.Json;
using Isle.Services;
using Xunit;

namespace Isle.Tests
{
    public class GameLibraryTests
    {
        // ---------- Steam ----------

        [Fact]
        public void SteamLibrariesUnescapeBackslashes()
        {
            const string vdf = "\"libraryfolders\"\n{\n\t\"contentstatsid\"\t\t\"-123\"\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"228980\"\t\t\"1\"\n\t\t}\n\t}\n\t// заметка\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}";
            Assert.Equal(new[] { @"C:\Program Files (x86)\Steam", @"D:\SteamLibrary" }, GameLibrary.ParseSteamLibraries(vdf));
            // старый вид файла
            Assert.Equal(new[] { @"E:\Games" }, GameLibrary.ParseSteamLibraries("\"LibraryFolders\" { \"TimeNextStatsReport\" \"1\" \"1\" \"E:\\\\Games\" }"));
        }

        [Theory]
        [InlineData(null)]
        [InlineData("")]
        [InlineData("}}}\"")]
        [InlineData("\"libraryfolders\" { \"0\" { \"path\" \"C:\\")]
        public void BrokenVdfDoesNotThrow(string text)
        {
            GameLibrary.ParseSteamLibraries(text);
            Assert.Null(GameLibrary.ParseSteamManifest(text, @"D:\SteamLibrary\steamapps"));
        }

        private static string Acf(string id, string name, string dir) =>
            "\"AppState\"\n{\n\t\"appid\"\t\t\"" + id + "\"\n\t\"name\"\t\t\"" + name + "\"\n\t\"installdir\"\t\t\"" + dir + "\"\n\t\"UserConfig\" { \"name\" \"x\" }\n}";

        [Fact]
        public void SteamManifestGivesGame()
        {
            var g = GameLibrary.ParseSteamManifest(Acf("10", "The \\\"Best\\\" Game", "Best Game"), @"D:\SteamLibrary\steamapps");
            Assert.Equal("steam:10", g.Key);
            Assert.Equal("The \"Best\" Game", g.Name);
            Assert.Equal(@"D:\SteamLibrary\steamapps\common\Best Game\", g.Folder);
            Assert.False(g.Hidden);
            foreach (var bad in new[] { "", "..", ".", "a/b" }) Assert.Null(GameLibrary.ParseSteamManifest(Acf("10", "x", bad), @"D:\S\steamapps"));
        }

        [Theory]
        [InlineData("228980", "Steamworks Common Redistributables", true)]
        [InlineData("1", "Proton 9.0", true)]
        [InlineData("1", "Proton Experimental", true)]
        [InlineData("1", "Steam Linux Runtime 3.0 (sniper)", true)]
        [InlineData("1", "Source SDK Base 2013 Singleplayer", true)]
        [InlineData("1", "Wallpaper Engine", true)]
        [InlineData("1", "Soundpad", true)]
        [InlineData("1", "Lossless Scaling", true)]
        [InlineData("1", "Proton Pulse", false)]
        [InlineData("1", "Portal 2", false)]
        public void SteamToolsAreHidden(string id, string name, bool hidden) =>
            Assert.Equal(hidden, GameLibrary.ParseSteamManifest(Acf(id, name, "d"), @"D:\S\steamapps").Hidden);

        // ---------- Epic, Riot ----------

        private static string Epic(string app, string main, string exe, params string[] categories) => JsonSerializer.Serialize(new
        {
            AppName = app, MainGameAppName = main, DisplayName = "Foo", InstallLocation = @"D:\Epic\Foo", LaunchExecutable = exe, AppCategories = categories
        });

        [Fact]
        public void EpicItem()
        {
            var g = GameLibrary.ParseEpicItem(Epic("abc", "abc", "Bin/Foo.exe", "public", "games", "applications"));
            Assert.Equal(("epic:abc", "Foo", @"D:\Epic\Foo\", @"D:\Epic\Foo\Bin\Foo.exe"), (g.Key, g.Name, g.Folder, g.Exe));
            Assert.NotNull(GameLibrary.ParseEpicItem(Epic("abc", "", "Foo.exe")));
            Assert.Null(GameLibrary.ParseEpicItem(Epic("dlc", "abc", "Foo.exe", "games"))); // дополнение
            Assert.Null(GameLibrary.ParseEpicItem(Epic("abc", "abc", "", "games")));         // запускать нечего
            Assert.Null(GameLibrary.ParseEpicItem(Epic("UE_5", "UE_5", "UE.exe", "public", "engines")));
            foreach (var bad in new[] { null, "", "{", "[]", "{}", "{\"InstallLocation\":5}" }) Assert.Null(GameLibrary.ParseEpicItem(bad));
        }

        [Theory]
        [InlineData("product_install_full_path: \"C:/Riot Games/VALORANT/live\"\r\nshortcut_name: \"VALORANT.lnk\"\r\n", "VALORANT", @"C:\Riot Games\VALORANT\live\")]
        [InlineData("a: 1\nproduct_install_full_path: \"D:\\\\Riot Games\\\\VALORANT\\\\live\"\n", "VALORANT", @"D:\Riot Games\VALORANT\live\")]
        [InlineData("product_install_full_path: C:/Riot Games/League of Legends\nproduct_install_root: C:/Riot Games\n", "League of Legends", @"C:\Riot Games\League of Legends\")]
        public void RiotYaml(string yaml, string name, string folder)
        {
            var g = GameLibrary.ParseRiot(yaml, "x.live");
            Assert.Equal((name, folder), (g.Name, g.Folder));
        }

        [Fact]
        public void RiotWithoutPathIsSkipped()
        {
            Assert.Null(GameLibrary.ParseRiot("product_install_full_path: \"\"\nother: \"C:/X\"", "x.live"));
            Assert.Null(GameLibrary.ParseRiot("product_install_full_path: \"C:/Riot Games/Riot Client\"", "riot_client."));
        }

        // ---------- совпадение и порядок ----------

        private static FoundGame Found(string folder, string exe = null, string key = "steam:1") => new() { Key = key, Name = "Foo", Source = "Steam", Folder = folder, Exe = exe };

        private static bool Decide(GameSnapshot s, string path, string process = null, bool full = false, bool exclusive = false, bool known = false) =>
            GameDetector.Decide(s, path, process ?? GameLibrary.ProcessNameOf(path), "x", full, exclusive, known);

        [Fact]
        public void FolderMatchesOnlyItself()
        {
            var s = GameSnapshot.Build(new[] { Found(GameLibrary.CleanFolder(@"C:/Games/Foo")) }, null, null);
            Assert.True(Decide(s, @"c:\games\foo\bin\a.exe"));
            Assert.False(Decide(s, @"C:\Games\Foobar\a.exe"));
            Assert.False(Decide(s, @"C:\Games\Foo\chrome.exe", full: true)); // «не игра» внутри папки игры
        }

        [Fact]
        public void DisabledBeatsEverything()
        {
            var exe = @"D:\S\steamapps\common\Foo\foo.exe";
            var manual = new[] { new ManualGame { ProcessName = "foo.exe" } };
            var s = GameSnapshot.Build(new[] { Found(@"D:\S\steamapps\common\Foo\") }, manual, new[] { "STEAM:1" });
            Assert.False(Decide(s, exe, full: true, exclusive: true, known: true));
            var m = GameSnapshot.Build(null, manual, new[] { "proc:foo" });
            Assert.False(Decide(m, exe, full: true, exclusive: true, known: true));
        }

        [Fact]
        public void ManualWorksWindowedForNotGamesAndWithoutPath()
        {
            var s = GameSnapshot.Build(null, new[]
            {
                new ManualGame { Name = "B", Path = @"C:\B\blender.exe" }, new ManualGame { ProcessName = "Game.EXE" }
            }, null);
            Assert.True(Decide(s, @"C:\B\Blender.exe"));
            Assert.False(Decide(s, @"C:\Other\blender.exe", full: true, known: true)); // другой файл с тем же именем
            Assert.True(Decide(s, "", "blender"));                                       // путь не отдали
            Assert.True(Decide(s, @"C:\Any\game.exe"));
            Assert.True(Decide(s, "", "game"));
            Assert.False(Decide(s, "", "chrome", full: true, exclusive: true));
        }

        [Fact]
        public void UnknownGamesAreStillDetected()
        {
            Assert.True(Decide(GameSnapshot.Empty, @"D:\S\steamapps\common\New\new.exe"));
            Assert.True(Decide(GameSnapshot.Empty, @"C:\x\new.exe", known: true));
            Assert.False(Decide(GameSnapshot.Empty, @"C:\x\tool.exe"));
        }

        [Fact]
        public void DuplicatesAreMerged()
        {
            var all = GameLibrary.Merge(new[]
            {
                new FoundGame { Key = "win:1", Exe = @"C:\Games\Foo\foo.exe" }, Found(@"C:\Games\Foo\"), Found(@"c:\games\foo\", key: "ubisoft:1"),
                new FoundGame { Key = "steam:2", Folder = @"C:\S\Tool\", Hidden = true }, new FoundGame { Key = "win:2", Exe = @"C:\S\Tool\t.exe" },
                new FoundGame { Key = "win:3", Exe = @"C:\Games\Foobar\b.exe" }
            });
            Assert.Equal(new[] { "steam:1", "win:3" }, all.Select(g => g.Key));
            Assert.Equal(@"C:\Games\Foo\foo.exe", all[0].Exe);
            // Windows запомнила добавленную вручную — строка одна
            Assert.Single(GameSnapshot.Build(new[] { all[1] }, new[] { new ManualGame { Path = @"c:\games\foobar\B.exe" } }, null).Games);
        }

        [Fact]
        public void TooWideFoldersAreRejected()
        {
            foreach (var path in new[] { @"C:\", "C:", "Foo", "", null, Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
                Path.GetDirectoryName(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile)) })
                Assert.Null(GameLibrary.CleanFolder(path));
        }

        [Theory]
        [InlineData("game.exe", "game")]
        [InlineData(" \"C:\\G\\My Game.EXE\" ", "My Game")]
        [InlineData("game-1.2", "game-1.2")]
        [InlineData(".exe", null)]
        [InlineData("  ", null)]
        [InlineData("a|b", null)]
        public void ProcessNameIsCleaned(string text, string expected) => Assert.Equal(expected, GameLibrary.CleanProcessName(text));

        [Fact]
        public void MainExeSkipsServiceFiles()
        {
            Assert.False(GameLibrary.IsServiceExe("CrashBandicoot.exe"));
            var root = Path.Combine(Path.GetTempPath(), "isle-games-" + Guid.NewGuid().ToString("N"));
            try
            {
                void Put(string rel, int size)
                {
                    var p = Path.Combine(root, rel);
                    Directory.CreateDirectory(Path.GetDirectoryName(p));
                    File.WriteAllBytes(p, new byte[size]);
                }
                Put("unins000.exe", 90000); Put("UnityCrashHandler64.exe", 90000); Put(@"_CommonRedist\vc.exe", 90000); Put("FooLauncher.exe", 5000);
                Assert.EndsWith("FooLauncher.exe", GameLibrary.FindMainExe(root + "\\", "Foo"));
                Put(@"Foo\Binaries\Win64\Foo-Win64-Shipping.exe", 10);
                Assert.EndsWith("Foo-Win64-Shipping.exe", GameLibrary.FindMainExe(root + "\\", "Foo"));
                Put(@"a\b\c\d\Foo.exe", 10); // слишком глубоко
                Assert.EndsWith("Foo-Win64-Shipping.exe", GameLibrary.FindMainExe(root + "\\", "Foo"));
                Assert.Null(GameLibrary.FindMainExe(root + "\\нет\\", "Foo"));
            }
            finally { try { Directory.Delete(root, true); } catch { } }
        }

        // ---------- настройки ----------

        [Theory]
        [InlineData("{\"LoadInGames\":false}", 0)]
        [InlineData("{\"LoadInGames\":false,\"ManualGames\":null,\"DisabledGames\":null}", 0)]
        [InlineData("{\"LoadInGames\":false,\"ManualGames\":[null,{\"Name\":null,\"Path\":null,\"ProcessName\":\"a.exe\"},{}],\"DisabledGames\":[null,\"steam:1\"]}", 1)]
        public void OldAndDamagedSettingsLoad(string json, int games)
        {
            var s = AppSettings.Migrate(JsonSerializer.Deserialize<AppSettings>(json));
            Assert.False(s.LoadInGames);
            Assert.NotNull(s.ManualGames);
            Assert.DoesNotContain(null, s.DisabledGames);
            Assert.Equal(games, GameSnapshot.Build(null, s.ManualGames, s.DisabledGames).Games.Count);
        }
    }
}
