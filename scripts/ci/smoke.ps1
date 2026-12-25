# Runs a finished Keymaster.exe through scripts/ci/smoke.txt and checks what it did.
param([string]$Exe = 'dist/Keymaster.exe', [string]$Model = 'dist/dragon.stl')
$ErrorActionPreference = 'Stop'
Copy-Item scripts/ci/smoke.txt dist/smoke.txt -Force
$p = Start-Process $Exe -ArgumentList $Model, '--script', 'dist/smoke.txt' -PassThru
if (-not $p.WaitForExit(600000)) { $p.Kill(); Get-Content dist/smoke.log -ErrorAction SilentlyContinue; throw 'Keymaster did not finish the steps in 10 minutes' }
$log = Get-Content dist/smoke.log -Raw
Write-Host $log
if ($log -notmatch '> quit') { throw "Keymaster stopped early (exit code $($p.ExitCode))" }
if ($log -match 'closed false|cannot cut|Err\(|unknown step') { throw 'A step failed' }
if (([regex]::Matches($log, 'closed true')).Count -lt 8) { throw 'Too few parts came out' }
foreach ($f in 'smoke.png', 'inside.png', 'parts.3mf', 'parts.zip') { if ((Get-Item "dist/$f").Length -lt 5000) { throw "$f is missing or empty" } }
Write-Host 'Smoke test passed.'
