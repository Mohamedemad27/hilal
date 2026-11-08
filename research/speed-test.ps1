# The Speed Test page for real (HILAL_SPEED_TEST starts a test 5 s in): a picture at each
# phase, the notch held open meanwhile. Uses some 30 MB or more of data. Settings put back.
param([string]$Exe = 'K:\hilal\target\release\hilal.exe', [switch]$Glass)
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class QP {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
}
'@
$cx = [QP]::GetSystemMetrics(0) / 2
$st = Join-Path $env:APPDATA 'Hilal\state.json'
$out = 'K:\hilal\research\speed'; New-Item -ItemType Directory -Force $out | Out-Null
Get-ChildItem $out -Filter *.png -ErrorAction SilentlyContinue | Remove-Item
Get-Process hilal -ErrorAction SilentlyContinue | Stop-Process -Confirm:$false; Start-Sleep 1
Copy-Item $st "$st.before-speed-test" -Force
try {
  $j = Get-Content $st -Raw | ConvertFrom-Json
  $j.settings | Add-Member -Force nova $true
  $j.settings | Add-Member -Force glass ([bool]$Glass)
  $j.settings | Add-Member -Force vertical $false
  $j.settings | Add-Member -Force anchor $null
  $j.settings | Add-Member -Force docked $true
  $j.settings | Add-Member -Force shrink_over_maximized $false
  $j | Add-Member -Force brief_day ([int](Get-Date -Format 'yyyyMMdd'))
  $j.water | Add-Member -Force enabled $false
  $j.prayer | Add-Member -Force alerts $false
  $j.reminders | Add-Member -Force on $false
  [IO.File]::WriteAllText($st, ($j | ConvertTo-Json -Depth 10), (New-Object System.Text.UTF8Encoding $false))
  [QP]::SetCursorPos(1100, 700) | Out-Null
  $env:HILAL_DUMP = $out; $env:HILAL_SPEED_TEST = '1'; $env:HILAL_FPS = "$out\log.txt"; Remove-Item "$out\log.txt" -ErrorAction SilentlyContinue
  Start-Process $Exe; Remove-Item Env:HILAL_DUMP, Env:HILAL_SPEED_TEST, Env:HILAL_FPS
  Start-Sleep 5
  [QP]::SetCursorPos($cx, 16) | Out-Null; Start-Sleep 1; [QP]::SetCursorPos($cx + 140, 70) | Out-Null
  Start-Sleep 30
  [QP]::SetCursorPos(1100, 700) | Out-Null; Start-Sleep 1
} finally {
  Get-Process hilal -ErrorAction SilentlyContinue | Stop-Process -Confirm:$false; Start-Sleep 1
  Copy-Item "$st.before-speed-test" $st -Force; Remove-Item "$st.before-speed-test"
  Start-Process "$env:LOCALAPPDATA\Programs\Hilal\hilal.exe"
}
"pictures: " + ((Get-ChildItem $out -Filter 'speed*.png').Name -join ', ')
