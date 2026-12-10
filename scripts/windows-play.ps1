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
# We own a session only if the process answering is the child we just started: its pid in the
# status must equal our child's pid. A run that lost a start race (another session answers, ours
# exited) owns nothing and sends nothing.
$owned = $false
# A command that changes or stops something goes only to the process this run started: the
# connection is refused, before a byte is sent, if another process serves the endpoint now.
function CtlOwn([string[]]$a) { Ctl (@('--expect-pid', "$($s.Id)") + $a) }
function SessionPid { if ((Ctl @('session', 'status')) -eq 0) { try { return [int](($script:ctlOut | ConvertFrom-Json).pid) } catch { return $null } }; $null }
try {
    $ok = $false
    for ($i = 0; $i -lt ($ReadyTimeoutSec * 1000 / 300) -and -not $ok; $i++) {
        # Our own child first: if it already exited, whatever answers now is not ours.
        if ($s.HasExited) { break }
        $sp = SessionPid
        if ($sp -eq $s.Id) { $ok = $true } elseif ($sp) { Start-Sleep -Milliseconds 300 } else { Start-Sleep -Milliseconds 300 }
    }
    if (-not $ok) {
        $why = if ($s.HasExited) { "our session exited (code $($s.ExitCode)); another session may have started first" } else { 'our session did not answer in time' }
        Write-Error ("$why : " + ((Get-Content $out, "$out.err" -ErrorAction SilentlyContinue) -join ' | ')); exit 1
    }
    $owned = $true
    $req = if ($Join) { @('session', 'join', $Join) } else { @('session', 'create', 'Prim room') }
    if ($RoomArgs) { $req += $RoomArgs }
    if ((CtlOwn $req) -ne 0) { Write-Error ("the session could not start the room: " + $script:ctlOut); exit 1 }
    $cargs = @('--', '--desktop', '--name', $Name)
    if ($Socket) { $cargs += @('--socket', $Socket) }
    if ($Headless) { $cargs = @('--headless') + $cargs }
    $e = Start-Process -FilePath $engine -ArgumentList ($cargs | ForEach-Object { Quote $_ }) -PassThru -WorkingDirectory $Dir
    $null = $e.Handle
    $e.WaitForExit()
    $rc = $e.ExitCode
} finally {
    if ($owned) {
        # Still our child that answers? (Re-check: only then is quit meant for ours.)
        if (-not $s.HasExited -and (SessionPid) -eq $s.Id) { [void](CtlOwn @('session', 'quit')) }   # ends the daemon and voice with it
        if (-not $s.WaitForExit(15000)) { $s.Kill() }   # our own child
        # Nothing may still answer: the room daemon went with the session.
        if ((Ctl @('status')) -eq 0) { Write-Host 'the room daemon still answers after the session ended'; $rc = 1 }
    } elseif (-not $s.HasExited) {
        $s.Kill()   # never confirmed as ours answering: no protocol message, only our own child
    }
    Remove-Item $out, "$out.err" -ErrorAction SilentlyContinue
}
exit $rc
