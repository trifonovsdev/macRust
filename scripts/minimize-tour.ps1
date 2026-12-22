# Part of desktop-tour.ps1 -Minimize: windows going into the Dock and coming
# back, filmed frame by frame. Dot-sourced: uses that script's functions.
. (Join-Path $PSScriptRoot 'film.ps1')

$Out = (Resolve-Path $Out).Path
function Note([string]$text) { $text | Tee-Object -Append (Join-Path $Out 'minimize.txt') | Out-Host }
function Tap([int]$x, [int]$y) { [Desk]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 40; [Desk]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero) }
function Front { [void](New-Object -ComObject WScript.Shell).AppActivate($note.Id); Start-Sleep 1 }

# The tour has started macRust already; it reads the motion settings, and the
# Dock its apps, when it starts.
$shell | Stop-Process -Force; Start-Sleep 3
Get-Process regedit, mspaint, notepad -ErrorAction SilentlyContinue | Stop-Process -Force
[Film]::MotionOn()
Note "Windows' minimize animation before: $([Film]::Native())"
"Notepad|exe|$env:WINDIR\notepad.exe" | Set-Content (Join-Path $data 'dock.txt')
$shell = Start-Process $Exe -PassThru; Start-Sleep 10
Note "with macRust running: $([Film]::Native())"
$file = Join-Path $env:USERPROFILE 'Documents\Packing list.txt'
"Packing list`r`n`r`nTent, sleeping bags, two mats`r`nStove, gas, matches`r`nMap and compass`r`nRain jackets`r`nCoffee`r`n`r`nTrain leaves Friday 18:40, platform 3" | Set-Content $file
$note = Start-Process notepad.exe "`"$file`"" -PassThru; Start-Sleep 3
Front; [Desk]::PlaceFront(300, 140, 900, 620); Start-Sleep 2
Shot 'before'
# The Dock holds Apps, Notepad, Downloads and the Trash.
$dock = $H - 40

Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1
Film 'dock-in' { Tap }
Shot 'in-dock'
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'dock-out' { Tap }
Shot 'back'
Point (1200 - 115) 156; Start-Sleep 1
Film 'button-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'button-out' { Tap }
Point 700 60; Front
Film 'keys-in' { Keys @(0x5B, $DOWN) }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'keys-out' { Tap }
# Clicked again half way in.
Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1
Film 'turn' { Tap; Start-Sleep -Milliseconds 260; Tap } 1200
Shot 'turned'
if (-not ([Desk]::Windows() -match 'foreground: Notepad')) { Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1; Tap; Start-Sleep 2 }
Front; Keys @(0x5B, $UP); Start-Sleep 1
Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1
Film 'max-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'max-out' { Tap }
Shot 'max-back'

Keys @(0x5B, $DOWN); Start-Sleep 1

# A browser draws itself on the graphics card.
Start-Process msedge.exe '--no-first-run --new-window about:version' -ErrorAction Continue; Start-Sleep 8
[Desk]::PlaceFront(260, 120, 1200, 760); Start-Sleep 2; Shot 'edge'
Point ([Desk]::DockTile(2)) $dock; Start-Sleep 1
Film 'edge-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'edge-out' { Tap }
Shot 'edge-back'
Get-Process msedge -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2

# Our own Finder goes the same way.
Start-Process $Exe -ArgumentList '--files'; Start-Sleep 5
[Desk]::PlaceFront(260, 120, 1300, 800); Start-Sleep 1
Keys @(0x5B, $DOWN); Start-Sleep 2; Shot 'finder-in-dock'
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'finder-out' { Tap }
Shot 'finder-back'; [Desk]::CloseFinders(); Start-Sleep 1

# The report has the trace of every run: the last item but one of the menu.
Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($UP); Shot 'report-item'; Keys @($ENTER); Start-Sleep 5
Copy-Item (Join-Path $data '*') $Out -Recurse -Force -ErrorAction Continue

# Windows gets its animation back, however macRust ends.
[Desk]::ClearDesk()
Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($ENTER); Start-Sleep 5
Note "after Quit: running $(-not $shell.HasExited), animation $([Film]::Native())"
if (-not $shell.HasExited) { $shell | Stop-Process -Force; Start-Sleep 4 }

# Minimized before macRust started: there is no picture of it.
# More than once: whether the program has drawn itself in time is a race.
$note.Refresh(); $pad = $note.MainWindowHandle
foreach ($name in 'old-out', 'old-again', 'old-third') {
  if ($name -ne 'old-out') { $shell | Stop-Process -Force; Start-Sleep 3 }
  Front; [Desk]::PlaceFront(300, 140, 900, 620); Start-Sleep 1
  [void][Film]::ShowWindow($pad, 6); Start-Sleep 1
  $shell = Start-Process $Exe -PassThru; Start-Sleep 8; Shot "$name-in-dock"
  Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
  Film $name { Tap }
  Note "back: $([Film]::State($pad))"
  Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($UP); Keys @($ENTER); Start-Sleep 4
  Copy-Item (Join-Path $data 'report/events.txt') (Join-Path $Out "$name-events.txt") -ErrorAction Continue
}
# Killed while the window is behind its cloak.
[Desk]::CloseFinders(); Front
Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1; Tap; Start-Sleep 2
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1; Tap; Start-Sleep -Milliseconds 150
Note "in the air: $([Film]::State($pad))"
$shell | Stop-Process -Force; Start-Sleep 4
Note "after a kill in the air: $([Film]::State($pad))"
Copy-Item (Join-Path $data 'log.txt') (Join-Path $Out 'old-log.txt') -ErrorAction Continue
"version = 9`nauto_update = false`nminimize_effect = scale" | Set-Content (Join-Path $data 'settings.txt')
$shell = Start-Process $Exe -PassThru; Start-Sleep 8
Note "started again: animation $([Film]::Native())"
Front; Point ([Desk]::DockTile(1)) $dock; Start-Sleep 1
Film 'scale-in' { Tap }
Point ([Desk]::DockTile(-2)) $dock; Start-Sleep 1
Film 'scale-out' { Tap }
Click 20 12; Start-Sleep 1; Keys @($UP); Keys @($UP); Keys @($ENTER); Start-Sleep 5
Copy-Item (Join-Path $data 'report/events.txt') (Join-Path $Out 'scale-events.txt') -ErrorAction Continue
$shell | Stop-Process -Force; Start-Sleep 4
Note "after a kill: animation $([Film]::Native())"
