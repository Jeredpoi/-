# Обновление с последней C#-версии на свежий установщик: программа заменена, данные целы, Isle работает.
$ErrorActionPreference = "Stop"
$out = Join-Path $PWD "upgrade"; New-Item -ItemType Directory -Force $out | Out-Null
$app = "$env:LOCALAPPDATA\Programs\Isle"; $data = "$env:APPDATA\Isle"
$quiet = "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"
function Check($ok, $what) { if ($ok) { "OK    $what" } else { "FAIL  $what"; $script:bad = $true } }
# не «-Wait»: он ждёт и запущенную установщиком Isle, а она не закрывается
function Setup($exe) {
  $p = Start-Process $exe $quiet -PassThru
  if (-not $p.WaitForExit(180000)) { throw "установщик не закончил за 3 минуты: $exe" }
}
function Shot($name) {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  [System.Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  $i.Save("$out\$name.png")
}
function Weigh($name) {
  $p = @(Get-Process Isle -ErrorAction SilentlyContinue)
  $size = (Get-ChildItem $app -Recurse -File | Where-Object Name -notlike "unins*" | Measure-Object Length -Sum)
  "{0}: процессов {1}, рабочий набор {2:N0} МБ, своя память {3:N0} МБ, на диске {4:N1} МБ, файлов {5}" -f $name, $p.Count,
    (($p | Measure-Object WorkingSet64 -Sum).Sum / 1MB), (($p | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB), ($size.Sum / 1MB), $size.Count
}

gh release download v0.3.1190 -R $env:GITHUB_REPOSITORY -p Isle-Setup.exe -D $out/old
Setup "$out/old/Isle-Setup.exe"
Start-Sleep 25
Weigh "0.3"
Shot "old"
Stop-Process -Name Isle -Force; Start-Sleep 2

# данные «пользователя»
$set = if (Test-Path "$data\settings.json") { Get-Content "$data\settings.json" -Raw | ConvertFrom-Json -AsHashtable } else { @{} }
$set["ShowInCaptures"] = $true; $set["Scale"] = 1.1; $set["City"] = "Алматы"
New-Item -ItemType Directory -Force "$data\calendar" | Out-Null
$files = @{
  "settings.json" = $set
  "clipboard.json" = @{ Items = @(@{ Id = "a1"; Text = "проверка буфера"; Time = "2026-12-20T10:00:00" }) }
  "notes.json" = @{ Notes = @(@{ Text = "проверка заметки" }) }
  "chats.json" = @{ Chats = @(@{ Id = "c1"; Title = "проверка чата"; Updated = "2026-12-20T10:00:00"; Messages = @(@{ Role = "user"; Text = "привет" }) }) }
}
foreach ($n in $files.Keys) { ConvertTo-Json $files[$n] -Depth 8 | Set-Content "$data\$n" -Encoding utf8NoBOM }
# календарь — ровно как его пишет C#-версия: список, пустые поля как null
$files["calendar\events.json"] = $true
'[{"Id":"e1","Uid":null,"Title":"проверка события","Location":null,"Start":"2027-01-10T10:00:00","End":"2027-01-10T11:00:00","AllDay":false,"Reminder":15,"Rule":null,"ExDates":null,"RecurrenceId":null,"Source":"local","Color":"#4ADE80"}]' |
  Set-Content "$data\calendar\events.json" -Encoding utf8NoBOM -NoNewline
$hash = @{}; foreach ($n in $files.Keys) { $hash[$n] = (Get-FileHash "$data\$n").Hash }

# прежняя версия могла бы переписать файлы при запуске, поэтому обновляем при закрытой программе — как и сама обновлялка
Setup "$PWD/out/Isle-Setup.exe"
Start-Sleep 6; Shot "welcome"
Start-Sleep 14
Weigh "новая"
Shot "new"

$p = @(Get-Process Isle -ErrorAction SilentlyContinue)
Check ($p.Count -eq 1) "Isle запустилась сама и работает"
Check ($p.Count -eq 1 -and $p[0].Path -eq "$app\Isle.exe") "запущена из папки установки"
$have = (Get-Item "$app\Isle.exe").VersionInfo.FileVersion
Check ($have -eq $env:ISLE_VERSION) "версия файла $have"
$left = @(Get-ChildItem $app -Recurse | Where-Object Name -notlike "unins*" | Where-Object Name -ne "Isle.exe")
Check ($left.Count -eq 0) "от прежней программы ничего не осталось ($($left.Count))"
foreach ($n in $files.Keys) {
  $c = "$data\before-rust\$n"
  Check ((Test-Path $c) -and (Get-FileHash $c).Hash -eq $hash[$n]) "копия $n совпадает до байта"
}
foreach ($n in @{ "clipboard.json" = "проверка буфера"; "notes.json" = "проверка заметки"; "chats.json" = "проверка чата"; "calendar\events.json" = "проверка события"; "settings.json" = "Алматы" }.GetEnumerator()) {
  $v = (Get-Content "$data\$($n.Key)" -Raw | ConvertFrom-Json | ConvertTo-Json -Depth 9)
  Check ($v -match $n.Value) "в $($n.Key) всё на месте"
}

$log = Get-Content "$data\isle-rust.log" -Raw
Check ($log -match "своих событий 1,") "событие календаря прочитано"
Check ($log -notmatch "повреждён|не открылся|ERROR") "файлы данных читаются без ошибок"

# второй запуск не плодит копий
Start-Process "$app\Isle.exe"; Start-Sleep 4; Shot "second"
Check (@(Get-Process Isle -ErrorAction SilentlyContinue).Count -eq 1) "второй запуск не создаёт вторую Isle"
# обновление поверх Rust-версии и вежливый выход
Setup "$PWD/out/Isle-Setup.exe"; Start-Sleep 5
Check (@(Get-Process Isle -ErrorAction SilentlyContinue).Count -eq 1) "после обновления поверх себя работает"
$q = Start-Process "$app\Isle.exe" "--quit" -PassThru; $q.WaitForExit(25000) | Out-Null; Start-Sleep 1
Check (@(Get-Process Isle -ErrorAction SilentlyContinue).Count -eq 0) "выходит по просьбе установщика"
Setup (Get-Item "$app\unins*.exe").FullName; Start-Sleep 12
Check (-not (Test-Path "$app\Isle.exe")) "удаление убирает программу"
Check (Test-Path "$data\notes.json") "удаление не трогает данные"
Get-ChildItem $data -Filter "*.log" | ForEach-Object { Copy-Item $_.FullName $out }
Remove-Item -Recurse -Force "$out/old"
if ($bad) { exit 1 }
