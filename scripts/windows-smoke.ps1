# Desktop-loop smoke for Prim on Windows, PowerShell edition (a clean Windows has no Python).
#
#   powershell -ExecutionPolicy Bypass -File scripts\windows-smoke.ps1 -Prim C:\path\prim.exe [-Windowed [-Driver opengl3_angle|d3d12|opengl3]] [-Engine C:\path\prim-client.exe -Bot C:\path\prim-bot.exe -ClientDir C:\path\client]
#
# Stages: found, ctl (open room, 1 member), join (second daemon joins by invite; both see 2
# members), pose (only with -Engine: the desktop client's --pose-test; else SKIP), exit
# (both daemons stop through the protocol, nothing answers on their pipes any more, no process we started
# is left, including a session supervisor the client started). -Windowed uses the hardware pose
# thresholds unless -SoftRender is given or the machine has no GPU adapter (then the relaxed
# software-renderer ones apply); the pose stage prints the thresholds it applied. Exit code 0 unless a stage FAILed. Runs in a private temp directory and
# redirects the per-user directories into it. Signals only PIDs this script started.
param([Parameter(Mandatory = $true)][string]$Prim, [string]$Engine, [string]$Bot, [string]$ClientDir, [string]$Remote, [string]$RemotePeer, [switch]$Windowed, [string]$Driver, [switch]$SoftRender)
$ErrorActionPreference = 'Stop'
$Prim = (Resolve-Path $Prim).Path
$root = Join-Path ([IO.Path]::GetTempPath()) ("prim-smoke-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $root | Out-Null
$results = @()
# Start-Process joins an argument array with plain spaces, so a path with one (or a
# non-ASCII character) arrives split. Quote every argument ourselves.
function Quote([string]$a) { '"' + ($a -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' }
function Stage($name, $status, $detail = '') { $script:results += ,@($name, $status); Write-Host "[$status] $name $detail" }

function Start-Daemon($tag, $mode) {
    $d = Join-Path $root $tag
    foreach ($k in 'state', 'run', 'xdg_state_home', 'xdg_config_home', 'xdg_runtime_dir') { New-Item -ItemType Directory -Force (Join-Path $d $k) | Out-Null }
    $env:XDG_STATE_HOME = Join-Path $d 'xdg_state_home'
    $env:XDG_CONFIG_HOME = Join-Path $d 'xdg_config_home'
    $env:XDG_RUNTIME_DIR = Join-Path $d 'xdg_runtime_dir'
    $sock = Join-Path $d 'run\room.sock'
    $out = Join-Path $d 'out.txt'
    $argv = @('room') + $mode + @('--state-dir', (Join-Path $d 'state'), '--socket', $sock)
    $p = Start-Process -FilePath $Prim -ArgumentList ($argv | ForEach-Object { Quote $_ }) -PassThru -WindowStyle Hidden -RedirectStandardOutput $out -RedirectStandardError (Join-Path $d 'err.txt')
    $null = $p.Handle   # keeps the handle open, so ExitCode is readable after exit
    [pscustomobject]@{ Tag = $tag; Proc = $p; Sock = $sock; Out = $out; Err = (Join-Path $d 'err.txt') }
}
function Wait-Ready($d, $secs) {
    $end = (Get-Date).AddSeconds($secs)
    while ((Get-Date) -lt $end) {
        if ((Test-Path $d.Out) -and (Select-String -Path $d.Out -Pattern '^ready' -Quiet)) { return $true }
        if ($d.Proc.HasExited) { return $false }
        Start-Sleep -Milliseconds 300
    }
    $false
}
function Ctl($d, [string[]]$a) {
    $ErrorActionPreference = 'Continue'   # a refused request writes to stderr; that is a result here, not an error
    $o = & $Prim ctl --socket $d.Sock @a 2>&1 | Out-String
    [pscustomobject]@{ Rc = $LASTEXITCODE; Out = $o.Trim() }
}
function Members($d) {
    $r = Ctl $d @('status', '--json')
    if ($r.Rc -ne 0) { return $null }
    try { ($r.Out | ConvertFrom-Json) } catch { $null }
}

$daemons = @(); $botp = $null; $e = $null
try {
    if ($Remote) {
        # Remote mode: this machine's daemon joins a room hosted elsewhere (a Linux machine; its
        # daemon has a bot publishing a moving pose), and the desktop client attaches to ours.
        $ja = @('join', $Remote, '--relay', 'none'); if ($RemotePeer) { $ja += @('--peer-addr', $RemotePeer) }
        $A = Start-Daemon 'a' $ja; $daemons += $A
        if (-not (Wait-Ready $A 90)) { Stage 'join' 'FAIL' ("no ready: " + (Get-Content $A.Out, $A.Err -ErrorAction SilentlyContinue | Out-String)); throw 'stop' }
        $ok = $false
        for ($i = 0; $i -lt 120 -and -not $ok; $i++) { $m = Members $A; $ok = $m -and @($m.members).Count -ge 2; if (-not $ok) { Start-Sleep -Milliseconds 500 } }
        if ($ok) { Stage 'join' 'PASS' 'joined the remote room, 2 members' } else { Stage 'join' 'FAIL' 'the remote room never showed a second member'; throw 'stop' }
        $B = $null
    } else {
        $A = Start-Daemon 'a' @('found'); $daemons += $A
        if (-not (Wait-Ready $A 60)) { Stage 'found' 'FAIL' ("no ready: " + (Get-Content $A.Out, $A.Err -ErrorAction SilentlyContinue | Out-String)); throw 'stop' }
        Stage 'found' 'PASS' "pid $($A.Proc.Id)"

        $st = $null
        for ($i = 0; $i -lt 40 -and -not $st; $i++) { $st = Members $A; if (-not $st) { Start-Sleep -Milliseconds 500 } }
        if (-not $st -or $st.lifecycle -ne 'open' -or @($st.members).Count -ne 1) { Stage 'ctl' 'FAIL' ($st | ConvertTo-Json -Depth 3 -Compress); throw 'stop' }
        Stage 'ctl' 'PASS' 'open, 1 member'

        $inv = Ctl $A @('invite')
        if ($inv.Rc -ne 0 -or -not $inv.Out) { Stage 'join' 'FAIL' "invite: $($inv.Out)"; throw 'stop' }
        $B = Start-Daemon 'b' @('join', $inv.Out); $daemons += $B
        if (-not (Wait-Ready $B 60)) { Stage 'join' 'FAIL' 'joiner not ready'; throw 'stop' }
        $ok = $false
        for ($i = 0; $i -lt 120 -and -not $ok; $i++) {
            $ma = Members $A; $mb = Members $B
            $ok = $ma -and $mb -and @($ma.members).Count -eq 2 -and @($mb.members).Count -eq 2
            if (-not $ok) { Start-Sleep -Milliseconds 500 }
        }
        if ($ok) { Stage 'join' 'PASS' 'both daemons see 2 members' } else { Stage 'join' 'FAIL' 'member lists differ after 60 s' }

    }
    if ($Engine) {
        # The desktop client attaches to daemon A; a bot on daemon B publishes a known moving
        # pose (tools/test-pose.py runs the same scenario on Linux). The client checks that the
        # avatar tracks it and writes <test dir>\main.report.json.
        if (-not $Bot -and -not $Remote) { Stage 'pose' 'FAIL' '-Engine needs -Bot'; throw 'stop' }
        $td = Join-Path $root 'pose'; New-Item -ItemType Directory -Force (Join-Path $td 'data') | Out-Null
        $botp = $null; if (-not $Remote) { $botp = Start-Process -FilePath $Bot -ArgumentList (@('--socket', $B.Sock, '--name', 'pose-bot', '--watch', (Join-Path $td 'watch.jsonl')) | ForEach-Object { Quote $_ }) -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $td 'bot.out') -RedirectStandardError (Join-Path $td 'bot.err')
        $null = $botp.Handle }
        $env:XDG_RUNTIME_DIR = Join-Path (Join-Path $root 'a') 'xdg_runtime_dir'
        $env:XDG_DATA_HOME = Join-Path $td 'data'
        $env:PRIM_BIN = $Prim
        $gpus = @(Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
        $hw = @($gpus | Where-Object { $_ -notmatch 'Basic|Hyper-V|Remote|Standard VGA|QEMU|Red Hat|VirtIO|Parallels|VMware SVGA|Microsoft' })
        $soft = $Windowed -and ($SoftRender -or $hw.Count -eq 0)
        Remove-Item Env:PRIM_SOFT_RENDER -ErrorAction SilentlyContinue
        if ($soft) { $env:PRIM_SOFT_RENDER = '1' }
        if ($Windowed) { Write-Host ('[INFO] display adapters: ' + ($gpus -join ', ') + '; soft render thresholds: ' + $soft) }
        if ($Windowed) { $shots = Join-Path $td 'shots'; New-Item -ItemType Directory -Force $shots | Out-Null; $env:POSE_TEST_SHOTS = $shots }
        $eargs = $(if ($Windowed) { $(if ($Driver -like 'opengl3*') { @('--rendering-method', 'gl_compatibility', '--rendering-driver', $Driver) } elseif ($Driver) { @('--rendering-driver', $Driver) } else { @() }) } else { @('--headless') }) + $(if ($ClientDir) { @('--path', $ClientDir) } else { @() }) + @('--xr-mode', 'off', '--', '--desktop', '--pose-test', 'main', '--test-dir', $td, '--socket', $A.Sock, '--name', 'godot-me')
        $e = Start-Process -FilePath $Engine -ArgumentList ($eargs | ForEach-Object { Quote $_ }) -PassThru -WindowStyle $(if ($Windowed) { 'Normal' } else { 'Hidden' }) -RedirectStandardOutput (Join-Path $td 'godot.out') -RedirectStandardError (Join-Path $td 'godot.err')
        $null = $e.Handle
        if (-not $e.WaitForExit(90000)) { Write-Host ("engine still running; threads=" + (Get-Process -Id $e.Id).Threads.Count + "; children: " + ((Get-CimInstance Win32_Process -Filter "ParentProcessId=$($e.Id)" | ForEach-Object { $_.Name + ' ' + $_.ProcessId }) -join ', ')); try { $e.Kill() } catch { }; Stage 'pose' 'FAIL' 'engine timed out (killed)' }
        else {
            $rep = Join-Path $td 'main.report.json'
            if (Test-Path $rep) {
                $json = Get-Content $rep -Raw | ConvertFrom-Json
                $checks = @($json.checks)
                $failed = @($checks | Where-Object { -not $_.pass })
                # An engine that exits 0 with an empty or short report did not run the test.
                $need = 'an avatar appears', 'tracks the bot', 'trails the newest', 'moves smoothly', 'name label', 'no malformed', 'published'
                $missing = @($need | Where-Object { $n = $_; -not ($checks | Where-Object { $_.name -like "*$n*" }) })
                $th = $json.thresholds
                # Every limit the check is judged by must be reported, not just some object.
                $thOk = $th -and (@('tracking_m', 'max_speed_mps', 'publish_min') | Where-Object { $th.$_ -isnot [double] -and $th.$_ -isnot [int] -and $th.$_ -isnot [long] }).Count -eq 0 -and ($th.soft_render -is [bool])
                $thText = if ($th) { "tracking <$($th.tracking_m) m, speed <$($th.max_speed_mps) m/s, publishes >=$($th.publish_min) in 9 s, soft=$($th.soft_render)" } else { 'not reported' }
                Write-Host "[INFO] pose thresholds applied: $thText"
                $fr = ($checks | Where-Object { $_.name -like '*moves smoothly*' } | Select-Object -First 1).detail.frames
                if ($failed.Count -eq 0 -and $missing.Count -eq 0 -and $thOk -and $e.ExitCode -eq 0) { Stage 'pose' 'PASS' "$($checks.Count) checks, $fr frames in 9 s; $thText" }
                else { Stage 'pose' 'FAIL' ("engine exit $($e.ExitCode); $($checks.Count) checks; missing: $($missing -join ', '); failed: " + (($failed | ForEach-Object { $_.name + ' ' + ($_.detail | ConvertTo-Json -Compress) }) -join '; ')) }
            } else { Stage 'pose' 'FAIL' ("engine exit $($e.ExitCode), no report; " + ((Get-Content (Join-Path $td 'godot.out') -Tail 8 -ErrorAction SilentlyContinue) -join ' | ')) }
        }
        if ($Windowed) {
            Write-Host ('[INFO] renderer: ' + ((Get-Content (Join-Path $td 'godot.out') -ErrorAction SilentlyContinue | Where-Object { $_ -match '^(OpenGL|D3D12|Vulkan|ANGLE)|Using Device' } | Select-Object -First 2) -join ' | '))
            # A real frame from inside the client (viewport capture): not black, not one flat colour.
            $png = Get-ChildItem (Join-Path $td 'shots') -Filter *.png -ErrorAction SilentlyContinue | Select-Object -First 1
            if (-not $png) { Stage 'frame' 'FAIL' 'the client wrote no frame (it did not render)' }
            else {
                Add-Type -AssemblyName System.Drawing
                $bmp = [System.Drawing.Bitmap]::FromFile($png.FullName)
                $n = 0; $sum = 0.0; $sq = 0.0; $mn = 255.0; $mx = 0.0
                for ($y = 0; $y -lt $bmp.Height; $y += 9) { for ($x = 0; $x -lt $bmp.Width; $x += 9) {
                    $c = $bmp.GetPixel($x, $y); $l = 0.2126 * $c.R + 0.7152 * $c.G + 0.0722 * $c.B
                    $n++; $sum += $l; $sq += $l * $l; if ($l -lt $mn) { $mn = $l }; if ($l -gt $mx) { $mx = $l } } }
                $w = $bmp.Width; $h = $bmp.Height; $bmp.Dispose()
                $mean = $sum / $n; $sd = [math]::Sqrt([math]::Max(0, $sq / $n - $mean * $mean))
                $detail = ('{0}x{1} mean {2:N1} sd {3:N1} range {4:N0}-{5:N0}' -f $w, $h, $mean, $sd, $mn, $mx)
                if ($mean -gt 8 -and $sd -gt 6 -and ($mx - $mn) -gt 40) { Stage 'frame' 'PASS' $detail } else { Stage 'frame' 'FAIL' ('looks blank: ' + $detail) }
                Copy-Item $png.FullName (Join-Path ([IO.Path]::GetTempPath()) 'prim-smoke-last-frame.png') -Force
            }
        }
        # The client asks the session service to start a supervisor. It is ours only if the process
        # answering is a child of the engine this run started (its recorded parent is our engine's
        # pid); anything else, including a session that was already running, is left alone.
        $sess = Ctl $A @('session', 'status')
        $sessPid = $null
        if ($sess.Rc -eq 0) { try { $sessPid = [int](($sess.Out | ConvertFrom-Json).pid) } catch { } }
        $mine = $null
        if ($sessPid) {
            # Open the process first (the handle pins it: its pid cannot be reused while we hold
            # it), then check that this very process started when the CIM record says, and that
            # its parent is the engine this run started.
            $mp = $null
            try { $mp = [System.Diagnostics.Process]::GetProcessById($sessPid); $null = $mp.Handle } catch { $mp = $null }
            $cim = if ($mp) { Get-CimInstance Win32_Process -Filter "ProcessId=$sessPid" -ErrorAction SilentlyContinue } else { $null }
            if ($mp -and $cim -and $cim.ParentProcessId -eq $e.Id -and $cim.Name -eq 'prim.exe' -and [math]::Abs(($mp.StartTime.ToUniversalTime() - $cim.CreationDate.ToUniversalTime()).TotalSeconds) -lt 2) { $mine = $mp }
        }
        if ($mine) {
            # Quit goes only to that process: a replacement that took the endpoint is refused.
            [void](Ctl $A @('--expect-pid', "$($mine.Id)", 'session', 'quit'))
            [void]$mine.WaitForExit(10000)
            $left = -not $mine.HasExited
            if ($left) { $mine.Kill() }   # the process object obtained when its identity was verified, not a pid looked up now
            Stage 'session' $(if ($left) { 'FAIL' } else { 'PASS' }) $(if ($left) { "the session supervisor did not stop on quit (killed pid $($mine.Id))" } else { 'the client started a session supervisor; it stopped on quit' })
        } elseif ($sessPid) { Stage 'session' 'PASS' 'a session this run did not start was answering; left alone' }
        else { Stage 'session' 'PASS' 'no session supervisor left' }
        if ($results | Where-Object { $_[1] -eq 'FAIL' }) { foreach ($f in 'godot.out', 'godot.err', 'bot.err') { Write-Host "--- pose/$f"; Get-Content (Join-Path $td $f) -Tail 25 -ErrorAction SilentlyContinue | Write-Host } }
    } else { Stage 'pose' 'SKIP' 'no -Engine given (no Windows engine build exists yet)' }
} catch { if ($_.Exception.Message -ne 'stop') { Stage 'scenario' 'FAIL' $_.Exception.Message } }
finally {
    # Our own children that may still be running, whatever happened above.
    if ($botp -and -not $botp.HasExited) { try { $botp.Kill() } catch { } }
    if ($e -and -not $e.HasExited) { try { $e.Kill() } catch { } }
    # Graceful stop through the protocol (Windows has no SIGTERM): ctl shutdown; then verify.
    $shutRc = @()
    foreach ($d in $daemons) { if (-not $d.Proc.HasExited) { $shutRc += (Ctl $d @('--expect-pid', "$($d.Proc.Id)", 'shutdown')).Rc } }
    foreach ($d in $daemons) { [void]$d.Proc.WaitForExit(15000) }
    $alive = @($daemons | Where-Object { -not $_.Proc.HasExited } | ForEach-Object { $_.Proc.Id })
    $gone = -not ($daemons | Where-Object { (Ctl $_ @('status')).Rc -eq 0 })   # the control pipe exists only while its daemon does
    $codes = $daemons | ForEach-Object { if ($_.Proc.HasExited) { $_.Proc.ExitCode } else { 'running' } }
    foreach ($d in $daemons) { try { if (-not $d.Proc.HasExited) { $d.Proc.Kill() } } catch { } }   # only our own children, by process object; one already gone must not stop the rest
    # Every exit code must be zero: a daemon that was killed or crashed is not a clean stop.
    $zero = -not ($codes | Where-Object { $_ -ne 0 }) -and -not ($shutRc | Where-Object { $_ -ne 0 })
    $clean = ($alive.Count -eq 0) -and $gone -and $zero
    Stage 'exit' $(if ($clean) { 'PASS' } else { 'FAIL' }) "exit codes $($codes -join ','), shutdown rc $($shutRc -join ','), nothing answers=$gone, still alive=$($alive -join ',')"
    Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
}
$bad = @($results | Where-Object { $_[1] -eq 'FAIL' })
Write-Host ("SMOKE " + $(if ($bad.Count) { 'FAIL' } else { 'OK' }))
exit ($(if ($bad.Count) { 1 } else { 0 }))
