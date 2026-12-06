# One command: the Prim session (it owns the room daemon and voice) plus the desktop client window,
# then a clean stop of everything started here.
#
#   powershell -ExecutionPolicy Bypass -File windows-play.ps1 [-Join <invite>] [-Name <name>]
#              [-Dir <folder>] [-Socket <path>] [-Headless] [-RoomArgs <extra room options>]
#
# <folder> (default: this script's folder) holds prim.exe, prim-client.exe (the engine),
# prim-client.pck (the game), prim_native.dll. Without -Join this founds a room (print an
# invite with `prim.exe ctl invite`); with -Join it joins that room.
#
# The session is the app root: it starts the room daemon and voice as its own children, so
# stopping the session (`session quit`) ends them all, and nothing is left running if it is
# killed instead. The control channel is an owner-only named pipe, not a file: there is no endpoint
# to wait for or clean up. A session that is already running is not ours to stop, so this run refuses
# to start over it. Nothing is sent to a session this run has not first seen answer: before that,
# only the child this script started is killed.
param([string]$Join, [string]$Name = $env:USERNAME, [string]$Dir = $PSScriptRoot, [string]$Socket, [switch]$Headless, [string[]]$RoomArgs, [int]$ReadyTimeoutSec = 60)
$ErrorActionPreference = 'Stop'
$prim = Join-Path $Dir 'prim.exe'; $engine = Join-Path $Dir 'prim-client.exe'
foreach ($f in $prim, $engine, (Join-Path $Dir 'prim-client.pck'), (Join-Path $Dir 'prim_native.dll')) {
    if (-not (Test-Path $f)) { Write-Error "missing $f"; exit 2 }
}
function Quote([string]$a) { '"' + ($a -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' }
function Ctl([string[]]$a) { $ErrorActionPreference = 'Continue'; $c = @('ctl'); if ($Socket) { $c += @('--socket', $Socket) }; $script:ctlOut = (& $prim @c @a 2>&1 | Out-String).Trim(); $LASTEXITCODE }
if ((Ctl @('session', 'status')) -eq 0) {
    Write-Error 'a Prim session is already running; quit it first (it is not ours to stop)'; exit 2
}
$sargv = @('session'); if ($Socket) { $sargv += @('--socket', $Socket) }
$out = Join-Path ([IO.Path]::GetTempPath()) ("prim-play-" + [guid]::NewGuid().ToString('N').Substring(0, 8) + '.log')
$s = Start-Process -FilePath $prim -ArgumentList ($sargv | ForEach-Object { Quote $_ }) -PassThru -WindowStyle Hidden -RedirectStandardOutput $out -RedirectStandardError "$out.err"
$null = $s.Handle
$rc = 1
$owned = $false   # true once our own session has answered
try {
    $ok = $false
    for ($i = 0; $i -lt ($ReadyTimeoutSec * 1000 / 300) -and -not $ok; $i++) {
        if ((Ctl @('session', 'status')) -eq 0) { $ok = $true } elseif ($s.HasExited) { break } else { Start-Sleep -Milliseconds 300 }
    }
    if (-not $ok) { Write-Error ("the session did not answer: " + ((Get-Content $out, "$out.err" -ErrorAction SilentlyContinue) -join ' | ')); exit 1 }
    $owned = $true
    $req = if ($Join) { @('session', 'join', $Join) } else { @('session', 'create', 'Prim room') }
    if ($RoomArgs) { $req += $RoomArgs }
    if ((Ctl $req) -ne 0) { Write-Error ("the session could not start the room: " + $script:ctlOut); exit 1 }
    $cargs = @('--', '--desktop', '--name', $Name)
    if ($Socket) { $cargs += @('--socket', $Socket) }
    if ($Headless) { $cargs = @('--headless') + $cargs }
    $e = Start-Process -FilePath $engine -ArgumentList ($cargs | ForEach-Object { Quote $_ }) -PassThru -WorkingDirectory $Dir
    $null = $e.Handle
    $e.WaitForExit()
    $rc = $e.ExitCode
} finally {
    if ($owned) {
        [void](Ctl @('session', 'quit'))   # ends the daemon and voice with it
        if (-not $s.WaitForExit(15000)) { $s.Kill() }   # our own child
        # Nothing may still answer: the room daemon went with the session.
        if ((Ctl @('status')) -eq 0) { Write-Host 'the room daemon still answers after the session ended'; $rc = 1 }
    } elseif (-not $s.HasExited) {
        $s.Kill()   # never answered: no protocol message, only our own child
    }
    Remove-Item $out, "$out.err" -ErrorAction SilentlyContinue
}
exit $rc
