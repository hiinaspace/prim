# One command: the Prim daemon plus the desktop client window, then a clean stop of both.
#
#   powershell -ExecutionPolicy Bypass -File windows-play.ps1 [-Join <invite>] [-Name <name>]
#              [-Dir <folder>] [-Socket <path>] [-Headless] [-RoomArgs <extra `prim room` options>]
#
# <folder> (default: this script's folder) holds prim.exe, prim-client.exe (the engine),
# prim-client.pck (the game), prim_native.dll. Without -Join this founds a room (print an
# invite with `prim.exe ctl invite`); with -Join it joins that room. Closing the window stops
# the daemon through the protocol and checks that nothing started here is left running.
param([string]$Join, [string]$Name = $env:USERNAME, [string]$Dir = $PSScriptRoot, [string]$Socket, [switch]$Headless, [string[]]$RoomArgs)
$ErrorActionPreference = 'Stop'
$prim = Join-Path $Dir 'prim.exe'; $engine = Join-Path $Dir 'prim-client.exe'
foreach ($f in $prim, $engine, (Join-Path $Dir 'prim-client.pck'), (Join-Path $Dir 'prim_native.dll')) {
    if (-not (Test-Path $f)) { Write-Error "missing $f"; exit 2 }
}
function Quote([string]$a) { '"' + ($a -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' }
$mode = if ($Join) { @('join', $Join) } else { @('found') }
$argv = @('room') + $mode
if ($Socket) { $argv += @('--socket', $Socket) }
if ($RoomArgs) { $argv += $RoomArgs }
$out = Join-Path ([IO.Path]::GetTempPath()) ("prim-play-" + [guid]::NewGuid().ToString('N').Substring(0, 8) + '.log')
$d = Start-Process -FilePath $prim -ArgumentList ($argv | ForEach-Object { Quote $_ }) -PassThru -WindowStyle Hidden -RedirectStandardOutput $out -RedirectStandardError "$out.err"
$null = $d.Handle
$rc = 1
try {
    $ok = $false
    for ($i = 0; $i -lt 200 -and -not $ok; $i++) {
        if ((Test-Path $out) -and (Select-String -Path $out -Pattern '^ready' -Quiet)) { $ok = $true } elseif ($d.HasExited) { break } else { Start-Sleep -Milliseconds 300 }
    }
    if (-not $ok) { Write-Error ("the daemon did not become ready: " + ((Get-Content $out, "$out.err" -ErrorAction SilentlyContinue) -join ' | ')); exit 1 }
    $cargs = @('--', '--desktop', '--name', $Name)
    if ($Socket) { $cargs += @('--socket', $Socket) }
    if ($Headless) { $cargs = @('--headless') + $cargs }
    $e = Start-Process -FilePath $engine -ArgumentList ($cargs | ForEach-Object { Quote $_ }) -PassThru -WorkingDirectory $Dir
    $null = $e.Handle
    $e.WaitForExit()
    $rc = $e.ExitCode
} finally {
    if (-not $d.HasExited) {
        $c = @('ctl'); if ($Socket) { $c += @('--socket', $Socket) }
        & $prim @c shutdown 2>&1 | Out-Null
        if (-not $d.WaitForExit(15000)) { Stop-Process -Id $d.Id -Force -ErrorAction SilentlyContinue }   # our own child
    }
    Remove-Item $out, "$out.err" -ErrorAction SilentlyContinue
}
exit $rc
