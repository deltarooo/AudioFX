$setup = 'C:\ProgramData\MicFX\MicFX-Setup.exe'
$dir = "$env:LOCALAPPDATA\Programs\Mic FX"
$lnk = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Mic FX.lnk"
$unKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MicFX'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
function State($label) {
    $un = Get-ItemProperty $unKey -ErrorAction SilentlyContinue
    $run = (Get-ItemProperty $runKey -ErrorAction SilentlyContinue).MicFX
    "$label -> exe: $(Test-Path "$dir\MicFX.exe")  shortcut: $(Test-Path $lnk)  listed in Apps: $([bool]$un) $($un.DisplayName) $($un.DisplayVersion)  autostart: $([bool]$run)  settings kept: $(Test-Path "$env:APPDATA\MicFX\state.json")"
}
Get-Process MicFX -ErrorAction SilentlyContinue | Stop-Process -Force
State 'before'
$p = Start-Process $setup -ArgumentList '--silent', '--autostart' -Wait -PassThru; "install exit code: $($p.ExitCode)"
State 'after install'
if (Test-Path $lnk) { $s = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk); "shortcut points to: $($s.TargetPath)" }
"run entry: $((Get-ItemProperty $runKey).MicFX)"
"uninstall entry: $((Get-ItemProperty $unKey).UninstallString)"
$p = Start-Process "$dir\MicFX.exe" -ArgumentList '--uninstall', '--silent' -Wait -PassThru; "uninstall exit code: $($p.ExitCode)"
Start-Sleep -Seconds 5
State 'after uninstall'
"install folder gone: $(-not (Test-Path $dir))"
$p = Start-Process $setup -ArgumentList '--silent', '--autostart' -Wait -PassThru; "second install exit code: $($p.ExitCode)"
State 'installed again'
$action = New-ScheduledTaskAction -Execute "$dir\MicFX.exe"
$principal = New-ScheduledTaskPrincipal -UserId (whoami) -LogonType Interactive
Register-ScheduledTask -TaskName 'MicFX-launch' -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask -TaskName 'MicFX-launch'; Start-Sleep -Seconds 3
Unregister-ScheduledTask -TaskName 'MicFX-launch' -Confirm:$false
$run = Get-Process MicFX -ErrorAction SilentlyContinue
"running from: $($run.Path)"
Remove-Item 'C:\ProgramData\MicFX\MicFX.exe' -ErrorAction SilentlyContinue
