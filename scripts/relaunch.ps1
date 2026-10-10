$exe = 'C:\ProgramData\MicFX\MicFX.exe'
Get-Process MicFX -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 800
Copy-Item 'C:\ProgramData\MicFX\MicFX.new.exe' $exe -Force
Remove-Item 'C:\ProgramData\MicFX\MicFX.new.exe'
$action = New-ScheduledTaskAction -Execute $exe
$principal = New-ScheduledTaskPrincipal -UserId (whoami) -LogonType Interactive
Register-ScheduledTask -TaskName 'MicFX-launch' -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask -TaskName 'MicFX-launch'
Start-Sleep -Seconds 3
Unregister-ScheduledTask -TaskName 'MicFX-launch' -Confirm:$false
"running again: $([bool](Get-Process MicFX -ErrorAction SilentlyContinue))  size: $((Get-Item $exe).Length)"
