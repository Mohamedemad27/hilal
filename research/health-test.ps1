# The Health page with the oraimo watch for real: Hilal (from K:) listens to the watch for a
# few minutes, then the notch is opened on the Health page for its picture. Your settings
# are put back, and your Hilal started again.
param([string]$Exe = 'K:\hilal\target\release\hilal.exe', [int]$WaitSecs = 150)
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class QH {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
}
'@
$cx = [QH]::GetSystemMetrics(0) / 2
$st = Join-Path $env:APPDATA 'Hilal\state.json'
$out = 'K:\hilal\research\health'; New-Item -ItemType Directory -Force $out | Out-Null
Get-ChildItem $out -Filter *.png -ErrorAction SilentlyContinue | Remove-Item
Get-Process hilal -ErrorAction SilentlyContinue | Stop-Process -Confirm:$false; Start-Sleep 1
Copy-Item $st "$st.before-health-test" -Force
try {
  $j = Get-Content $st -Raw | ConvertFrom-Json
  $j.settings | Add-Member -Force nova $true
  $j.settings | Add-Member -Force glass $false
  $j.settings | Add-Member -Force vertical $false
  $j.settings | Add-Member -Force anchor $null
  $j.settings | Add-Member -Force docked $true
  $j.settings | Add-Member -Force shrink_over_maximized $false
  $j | Add-Member -Force brief_day ([int](Get-Date -Format 'yyyyMMdd'))
  $j.water | Add-Member -Force enabled $false
  $j.prayer | Add-Member -Force alerts $false
  $j.reminders | Add-Member -Force on $false
  [IO.File]::WriteAllText($st, ($j | ConvertTo-Json -Depth 10), (New-Object System.Text.UTF8Encoding $false))
  [QH]::SetCursorPos(1100, 700) | Out-Null
  $env:HILAL_DUMP = $out; $env:HILAL_PAGE = 'health'; $env:HILAL_FPS = "$out\log.txt"; Remove-Item "$out\log.txt" -ErrorAction SilentlyContinue
  Start-Process $Exe; Remove-Item Env:HILAL_DUMP, Env:HILAL_PAGE, Env:HILAL_FPS
  Start-Sleep $WaitSecs
  [QH]::SetCursorPos($cx, 16) | Out-Null; Start-Sleep 1; [QH]::SetCursorPos($cx + 140, 70) | Out-Null; Start-Sleep 4
  [QH]::SetCursorPos(1100, 700) | Out-Null; Start-Sleep 2
} finally {
  Get-Process hilal -ErrorAction SilentlyContinue | Stop-Process -Confirm:$false; Start-Sleep 1
  Copy-Item "$st.before-health-test" $st -Force; Remove-Item "$st.before-health-test"
  Start-Process "$env:LOCALAPPDATA\Programs\Hilal\hilal.exe"
}
Get-Content "$out\log.txt" | Select-String '\[watch\]' | ForEach-Object Line
"pictures: " + ((Get-ChildItem $out -Filter *.png | Where-Object Name -notmatch 'mid-').Name -join ', ')
