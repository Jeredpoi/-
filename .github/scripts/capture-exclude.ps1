# Остров не попадает ни на чужой снимок, ни на снимок Isle; с ShowInCaptures=true — попадает.
# Запуск (CI, windows-latest): pwsh ./.github/scripts/capture-exclude.ps1 -Exe rust/target/release/Isle.exe
# Сохранить в UTF-8 (pwsh 7).
param([string]$Exe = "rust/target/release/Isle.exe")
$ErrorActionPreference = "Stop"
$out = Join-Path $PWD "capture"; New-Item -ItemType Directory -Force $out | Out-Null
$data = Join-Path $out "data"; New-Item -ItemType Directory -Force $data | Out-Null
$env:ISLE_DATA_DIR = $data          # настоящие данные не трогаем; Start-Process наследует
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte sc, uint f, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern IntPtr GetDC(IntPtr h);
  [DllImport("user32.dll")] public static extern int ReleaseDC(IntPtr h, IntPtr dc);
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rt, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
  [DllImport("gdi32.dll")] public static extern bool BitBlt(IntPtr d,int x,int y,int w,int h,IntPtr s,int sx,int sy,int rop);
}
"@
[W]::SetProcessDPIAware() | Out-Null
$bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$script:bad = $false
function Check($ok, $what) { if ($ok) { "OK    $what" } else { "FAIL  $what"; $script:bad = $true } }
function Wait($sec) { $until = (Get-Date).AddSeconds($sec); while ((Get-Date) -lt $until) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 50 } }

# Ровная пурпурная подложка сверху. Не на весь экран, иначе Isle сочтёт её полноэкранной и спрячется.
$form = New-Object System.Windows.Forms.Form
$form.FormBorderStyle = "None"; $form.StartPosition = "Manual"; $form.BackColor = [System.Drawing.Color]::Magenta
$form.Bounds = New-Object System.Drawing.Rectangle 0, 0, $bounds.Width, 320
# Консоль сервера сборки иногда стоит поверх — сворачиваем всё лишнее. Подложку поверх всех не закрепляем:
# после слоя снимка она поднялась бы над островом, и проверять было бы нечего.
(New-Object -ComObject Shell.Application).MinimizeAll(); Wait 2
$form.Show(); $form.Activate(); Wait 1

# Два способа чужого снимка: CopyFromScreen (без CAPTUREBLT) и BitBlt с CAPTUREBLT — как в самой Isle.
function Grab($name, [bool]$layered) {
  $b = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
  $g = [System.Drawing.Graphics]::FromImage($b)
  if ($layered) {
    $dst = $g.GetHdc(); $src = [W]::GetDC([IntPtr]::Zero)
    [W]::BitBlt($dst, 0, 0, $b.Width, $b.Height, $src, $bounds.X, $bounds.Y, 0x40CC0020) | Out-Null
    [W]::ReleaseDC([IntPtr]::Zero, $src) | Out-Null; $g.ReleaseHdc($dst)
  } else { $g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size) }
  $g.Dispose(); $b.Save("$out\$name.png"); return $b
}
# Сколько НЕ пурпурных точек там, где живёт чёлка (верх по центру).
function Alien($bmp) {
  $n = 0; $cx = [int]($bmp.Width / 2)
  for ($y = 2; $y -lt 30; $y += 2) { for ($x = $cx - 80; $x -lt $cx + 80; $x += 4) {
    $p = $bmp.GetPixel($x, $y)
    if (-not ($p.R -gt 230 -and $p.G -lt 30 -and $p.B -gt 230)) { $n++ } } }
  return $n
}
function Key($vk) { [W]::keybd_event($vk, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 60; [W]::keybd_event($vk, 0, 2, [UIntPtr]::Zero) }
# Снимок самой Isle: PrintScreen -> слой -> Enter (монитор под курсором) -> Enter (сохранить).
function IsleShot($tag) {
  $dir = Join-Path ([Environment]::GetFolderPath("MyPictures")) "Isle"
  $before = @(Get-ChildItem $dir -Filter *.png -ErrorAction SilentlyContinue).Count
  [W]::SetCursorPos([int]($bounds.Width / 2), [int]($bounds.Height / 2)) | Out-Null
  Key 0x2C; Wait 2; Grab "overlay-$tag" $true | Out-Null
  Key 0x0D; Wait 1; Key 0x0D; Wait 4
  $all = @(Get-ChildItem $dir -Filter *.png -ErrorAction SilentlyContinue | Sort-Object LastWriteTime)
  if ($all.Count -le $before) { Key 0x1B; return $null }
  Copy-Item $all[-1].FullName "$out\isle-$tag.png" -Force
  return New-Object System.Drawing.Bitmap "$out\isle-$tag.png"
}
function Settings([bool]$show) {
  @{ ShowInCaptures = $show; PrintScreenIsle = $true; SaveScreenshots = $true; AutoUpdateCheck = $false; VpnStatus = $false } |
    ConvertTo-Json | Set-Content "$data\settings.json" -Encoding utf8NoBOM
}

# 0. Контроль без Isle: подложка должна быть чистой, иначе дальше мерить нечем.
Check ((Alien (Grab "base" $true)) -eq 0) "подложка чистая без Isle"
Settings $false
Set-Content "$data\rust-welcome" "1"      # без приветствия
$p = Start-Process (Resolve-Path $Exe) -PassThru
try {
  Wait 10
  Check (-not $p.HasExited) "Isle запущена"
  Check ((Alien (Grab "hidden-gdi" $false)) -eq 0) "CopyFromScreen: острова нет"
  Check ((Alien (Grab "hidden-blt" $true)) -eq 0) "BitBlt+CAPTUREBLT: острова нет"
  $s = IsleShot "hidden"
  Check ($null -ne $s) "снимок Isle сохранён"
  if ($s) { Check ((Alien $s) -eq 0) "снимок Isle: острова нет"; $s.Dispose() }

  # 1. Включаем на ходу: то же сообщение, что шлёт окно настроек (WM_APP+40).
  Settings $true
  $h = [W]::FindWindow("IsleRustIsland", [NullString]::Value) # обычный $null ушёл бы пустой строкой
  Check ($h -ne [IntPtr]::Zero) "окно острова найдено"
  [W]::PostMessage($h, 0x8028, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Wait 8      # плашка прошлого снимка должна уйти
  $a = Alien (Grab "shown-gdi" $false); $b = Alien (Grab "shown-blt" $true)
  "не-пурпурных точек: CopyFromScreen $a, CAPTUREBLT $b"
  Check ($b -gt 20) "ShowInCaptures=true: чужой снимок видит остров (иначе проверки выше ничего не доказывают)"
  $s = IsleShot "shown"
  if ($s) { Check ((Alien $s) -gt 20) "ShowInCaptures=true: снимок Isle содержит остров"; $s.Dispose() } else { Check $false "снимок Isle с островом" }

  # 2. Выключаем обратно на ходу.
  Settings $false
  [W]::PostMessage($h, 0x8028, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
  Wait 8
  Check ((Alien (Grab "hidden-again" $true)) -eq 0) "выключили на ходу: острова снова нет"

  # 3. Сменили разрешение: остров сам встаёт посередине верхнего края.
  $was = [W]::GetSystemMetrics(0)
  if (Get-Command Set-DisplayResolution -ErrorAction SilentlyContinue) {
    try { Set-DisplayResolution -Width 1280 -Height 720 -Force } catch { "разрешение не сменилось: $($_.Exception.Message)" }
  }
  Wait 4
  $now = [W]::GetSystemMetrics(0)
  if ($now -eq $was) { "ПРОПУСК  разрешение на этом сервере не меняется ($was)" }
  else {
    $r = New-Object W+R; [W]::GetWindowRect($h, [ref]$r) | Out-Null
    $mid = ($r.L + $r.Rt) / 2
    "экран $was -> $now, середина острова $mid, верх $($r.T)"
    Check ([Math]::Abs($mid - $now / 2) -le 1 -and $r.T -eq 0) "после смены разрешения остров посередине"
  }
  $log = Get-Content "$data\isle-rust.log" -Raw
  Check ($log -notmatch "не спрятать от снимков") "SetWindowDisplayAffinity без ошибок"
} finally {
  if (-not $p.HasExited) { Start-Process (Resolve-Path $Exe) "--quit" -Wait }
  Copy-Item "$data\*.log" $out -ErrorAction SilentlyContinue
  $form.Close()
}
if ($script:bad) { exit 1 }
