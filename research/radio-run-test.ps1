# Quran Radio in the real Hilal, very quietly, for a few minutes: every change of what its
# player does, and each start again, from Hilal's log. Your Hilal is put back after.
param([string]$Url = 'https://stream.radiojar.com/8s5u5tpdtwzuv', [int]$Minutes = 5, [string]$Exe = 'K:\hilal\target\release\hilal.exe')
$out = 'K:\hilal\research\radio-run'; New-Item -ItemType Directory -Force $out | Out-Null
$log = "$out\log.txt"; Remove-Item $log -ErrorAction SilentlyContinue
Get-Process hilal -ErrorAction SilentlyContinue | Stop-Process -Confirm:$false; Start-Sleep 1
try {
  $env:HILAL_RADIO_TEST = $Url; $env:HILAL_FPS = $log
  Start-Process $Exe; Remove-Item Env:HILAL_RADIO_TEST, Env:HILAL_FPS
  Start-Sleep ($Minutes * 60 + 5)
} finally {
  Get-Process hilal -ErrorAction SilentlyContinue | Stop-Process -Confirm:$false; Start-Sleep 2
  Start-Process "$env:LOCALAPPDATA\Programs\Hilal\hilal.exe"
}
$lines = Get-Content $log | Select-String '\[radio\]' | ForEach-Object Line
"$Url, $Minutes min: " + ($lines | Select-String 'stuck').Count + " starts again"
$lines
