$dir = 'C:\ProgramData\MicFX'
& "$dir\micfx.exe" --check
$job = Start-Process -FilePath "$dir\micfx.exe" -ArgumentList '--input', '"loopback:Digital Output"', '--headless', '7' -RedirectStandardOutput "$dir\headless.log" -NoNewWindow -PassThru
Start-Sleep -Milliseconds 1500
& "$dir\probe.exe" Digital | Select-Object -Last 2
$job.WaitForExit()
Get-Content "$dir\headless.log"
"settings file: " + (Test-Path "$env:APPDATA\MicFX\state.json")
