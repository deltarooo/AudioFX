$dir = 'C:\ProgramData\MicFX'
function Run-Interactive($name, $exe, $arguments) {
    $action = if ($arguments) { New-ScheduledTaskAction -Execute $exe -Argument $arguments } else { New-ScheduledTaskAction -Execute $exe }
    $principal = New-ScheduledTaskPrincipal -UserId (whoami) -LogonType Interactive
    Register-ScheduledTask -TaskName $name -Action $action -Principal $principal -Force | Out-Null
    Start-ScheduledTask -TaskName $name
}
Remove-Item "$dir\shot.png" -ErrorAction SilentlyContinue
Run-Interactive 'MicFX-ui-test' "$dir\micfx.exe" '--input "loopback:Digital Output"'
Start-Sleep -Seconds 5
$p = Get-Process micfx -ErrorAction SilentlyContinue
"app running: $([bool]$p)  window title: '$($p.MainWindowTitle)'  memory MB: $([math]::Round($p.WorkingSet64/1MB))"
$tone = Start-Process -FilePath "$dir\probe.exe" -ArgumentList 'Digital' -NoNewWindow -PassThru -RedirectStandardOutput "$dir\tone.log"
Start-Sleep -Milliseconds 1800
Run-Interactive 'MicFX-shot' 'wscript.exe' "//B $dir\shot.vbs"
Start-Sleep -Seconds 3
$tone.WaitForExit()
"screenshot: $(Test-Path "$dir\shot.png")"
"settings saved: $(Test-Path "$env:APPDATA\MicFX\state.json")"
$p = Get-Process micfx -ErrorAction SilentlyContinue
"cpu seconds so far: $([math]::Round($p.CPU,1))"
Unregister-ScheduledTask -TaskName 'MicFX-ui-test' -Confirm:$false
Unregister-ScheduledTask -TaskName 'MicFX-shot' -Confirm:$false
