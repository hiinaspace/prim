# Reproducer for windows-play.ps1's cleanup rules, with stand-in executables (Windows PowerShell 5.1:
# it compiles one small console program and copies it as prim.exe and prim-client.exe). No network,
# no engine, no real daemon.
#
#   powershell -ExecutionPolicy Bypass -File scripts\test-windows-scripts.ps1 [-Play <windows-play.ps1>]
#
# A: the daemon never says ready (another daemon may own the endpoint): the script must not send it
#    `ctl shutdown` or `session quit`, and must kill only the child it started.
# B: normal run, the client starts a session supervisor: it is stopped (`session quit`), then the daemon.
# C: a session was already running before this run: it is left alone.
param([string]$Play = (Join-Path $PSScriptRoot 'windows-play.ps1'))
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ("prim-stub-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force $root | Out-Null
$src = @'
using System; using System.IO; using System.Threading;
class P { static int Main(string[] a) {
  string dir = Environment.GetEnvironmentVariable("STUB_DIR");
  string me = Path.GetFileNameWithoutExtension(Environment.GetCommandLineArgs()[0]).ToLower();
  File.AppendAllText(Path.Combine(dir, "calls.log"), me + " " + string.Join(" ", a) + "\n");
  string sess = Path.Combine(dir, "session"), down = Path.Combine(dir, "down");
  if (me == "prim-client") { File.WriteAllText(sess, "1"); return 0; }
  if (a.Length > 0 && a[0] == "room") {
    if (Environment.GetEnvironmentVariable("STUB_NOREADY") == "1") { Thread.Sleep(600000); return 0; }
    Console.WriteLine("ready"); Console.Out.Flush();
    for (int i = 0; i < 600 && !File.Exists(down); i++) Thread.Sleep(100);
    return 0; }
  string j = string.Join(" ", a);
  if (j.Contains("session status")) return File.Exists(sess) ? 0 : 1;
  if (j.Contains("session quit")) { File.Delete(sess); return 0; }
  if (j.EndsWith("shutdown")) { File.WriteAllText(down, "1"); return 0; }
  return 0; } }
'@
$stub = Join-Path $root 'stub.exe'
Add-Type -TypeDefinition $src -OutputAssembly $stub -OutputType ConsoleApplication
$fails = 0
function Case($name, [scriptblock]$setup, [hashtable]$envv, [scriptblock]$check) {
    $dir = Join-Path $root $name; New-Item -ItemType Directory -Force $dir | Out-Null
    $bin = Join-Path $dir 'bin'; New-Item -ItemType Directory -Force $bin | Out-Null
    Copy-Item $stub (Join-Path $bin 'prim.exe'); Copy-Item $stub (Join-Path $bin 'prim-client.exe')
    Set-Content (Join-Path $bin 'prim-client.pck') ''; Set-Content (Join-Path $bin 'prim_native.dll') ''
    $env:STUB_DIR = $dir; Remove-Item Env:STUB_NOREADY -ErrorAction SilentlyContinue
    foreach ($k in $envv.Keys) { Set-Item "Env:$k" $envv[$k] }
    & $setup $dir
    $p = Start-Process powershell -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$Play`"", '-Dir', "`"$bin`"", '-Name', 'x', '-Socket', "`"$dir\room.sock`"", '-ReadyTimeoutSec', '2') -PassThru -Wait -WindowStyle Hidden
    $calls = if (Test-Path "$dir\calls.log") { Get-Content "$dir\calls.log" -Raw } else { '' }
    $left = @(Get-CimInstance Win32_Process -Filter "Name='prim.exe'" | Where-Object { $_.ExecutablePath -like "$bin*" })
    $msg = & $check $p.ExitCode $calls $dir $left
    if ($msg) { $script:fails++; Write-Host "[FAIL] $name $msg" } else { Write-Host "[PASS] $name" }
    foreach ($l in $left) { Stop-Process -Id $l.ProcessId -Force -ErrorAction SilentlyContinue }
}
Case 'A-never-ready' {} @{ STUB_NOREADY = '1' } {
    param($rc, $calls, $dir, $left)
    if ($rc -eq 0) { return 'exit code 0 although the daemon never became ready' }
    if ($calls -match 'shutdown') { return 'sent ctl shutdown to an endpoint this run never owned' }
    if ($calls -match 'session quit') { return 'sent session quit before owning anything' }
    if ($left.Count) { return 'left the child it started running' } }
Case 'B-normal' {} @{} {
    param($rc, $calls, $dir, $left)
    if ($calls -notmatch 'session quit') { return 'did not stop the session supervisor the client started' }
    if (Test-Path "$dir\session") { return 'the supervisor is still alive' }
    if ($calls -notmatch 'shutdown') { return 'did not shut the daemon down through the protocol' }
    if ($left.Count) { return 'left the daemon running' } }
Case 'C-session-already-running' { param($d) Set-Content "$d\session" '1' } @{} {
    param($rc, $calls, $dir, $left)
    if ($calls -match 'session quit') { return 'stopped a session it did not start' }
    if (-not (Test-Path "$dir\session")) { return 'the pre-existing session is gone' } }
Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
Write-Host ("TEST " + $(if ($fails) { "FAIL ($fails)" } else { 'OK' }))
exit ([int]($fails -gt 0))
