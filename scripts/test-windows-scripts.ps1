# Reproducer for windows-play.ps1's cleanup rules, with stand-in executables (Windows PowerShell 5.1:
# it compiles one small console program and copies it as prim.exe and prim-client.exe). No network,
# no engine, no real daemon.
#
#   powershell -ExecutionPolicy Bypass -File scripts\test-windows-scripts.ps1 [-Play <windows-play.ps1>]
#
# A: the session never answers: the script must not send it `session quit` (it never saw it answer),
#    must not start a room or the client, and must kill only the child it started.
# B: normal run: it starts the session, asks it for the room (`session create`), runs the client, then
#    `session quit`; nothing it started is left, and nothing still answers.
# C: a session was already running before this run: it is refused and left alone.
# E: the endpoint is taken over by another session just after the script's last status check:
#    the commands are bound to our child's pid, so the replacement is not quit and no room is made in it.
# D: lost the start race: our child exited and a different session answers (another pid): this run
#    owns nothing, sends no `session quit`, asks for no room, and leaves the other session alone.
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
  if (me == "prim-client") return 0;
  if (a.Length > 0 && a[0] == "session") {
    // The supervisor: answers (the file) until told to quit.
    if (Environment.GetEnvironmentVariable("STUB_NOREADY") == "1") { Thread.Sleep(600000); return 0; }
    if (Environment.GetEnvironmentVariable("STUB_LOSE") == "1") { File.WriteAllText(sess, "99999"); return 3; }   // another session won the start race
    File.WriteAllText(sess, System.Diagnostics.Process.GetCurrentProcess().Id.ToString());
    for (int i = 0; i < 600 && !File.Exists(down); i++) Thread.Sleep(100);
    File.Delete(sess);
    return 0; }
  string j = string.Join(" ", a);
  // Another process takes the endpoint right after the script's last status check, before its
  // next command: the status call answers with our pid, then the endpoint changes hands.
  string created = Path.Combine(dir, "created");
  if (j.Contains("session create")) File.WriteAllText(created, "1");
  if (j.Contains("session status") && Environment.GetEnvironmentVariable("STUB_TAKEOVER") == "1" && File.Exists(created) && File.Exists(sess) && File.ReadAllText(sess).Trim() != "99999") {
    string ours = File.ReadAllText(sess).Trim();
    Console.WriteLine("{\"pid\":" + ours + "}");
    File.WriteAllText(sess, "99999");
    return 0; }
  // --expect-pid N: only if the server is that process; otherwise refused before anything happens.
  for (int i = 0; i + 1 < a.Length; i++) if (a[i] == "--expect-pid") {
    if (!File.Exists(sess) || File.ReadAllText(sess).Trim() != a[i + 1]) { Console.Error.WriteLine("refused: another process serves the endpoint"); return 1; } }
  if (j.Contains("session status")) {
    if (!File.Exists(sess)) return 1;
    Console.WriteLine("{\"pid\":" + File.ReadAllText(sess).Trim() + "}"); return 0; }
  if (j.Contains("session quit")) { File.WriteAllText(down, "1"); return 0; }
  if (j.EndsWith(" status")) return File.Exists(sess) ? 0 : 1;   // the room: only while its session lives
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
    $env:STUB_DIR = $dir; Remove-Item Env:STUB_NOREADY, Env:STUB_LOSE, Env:STUB_TAKEOVER -ErrorAction SilentlyContinue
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
    if ($rc -eq 0) { return 'exit code 0 although the session never answered' }
    if ($calls -match 'session quit') { return 'sent session quit to a session it never saw answer' }
    if ($calls -match 'session create|session join') { return 'asked a session that never answered for a room' }
    if ($calls -match 'prim-client') { return 'started the client without a session' }
    if ($left.Count) { return 'left the child it started running' } }
Case 'B-normal' {} @{} {
    param($rc, $calls, $dir, $left)
    if ($calls -notmatch 'session create') { return 'did not ask the session for the room' }
    if ($calls -notmatch 'session quit') { return 'did not stop the session' }
    if ($calls -match 'shutdown') { return 'still talks to a daemon directly' }
    if (Test-Path "$dir\session") { return 'the session is still alive' }
    if ($left.Count) { return 'left a process running' }
    if ($rc -ne 0) { return "exit code $rc" } }
Case 'C-session-already-running' { param($d) Set-Content "$d\session" '1' } @{} {
    param($rc, $calls, $dir, $left)
    if ($rc -eq 0) { return 'ran over a session it did not start' }
    if ($calls -match 'session quit') { return 'stopped a session it did not start' }
    if ($calls -match 'session create|session join|prim-client') { return 'started work over a session it did not start' }
    if (-not (Test-Path "$dir\session")) { return 'the pre-existing session is gone' } }
Case 'D-lost-the-race' {} @{ STUB_LOSE = '1' } {
    param($rc, $calls, $dir, $left)
    if ($rc -eq 0) { return 'exit code 0 after losing the race' }
    if ($calls -match 'session quit') { return 'quit a session it did not start' }
    if ($calls -match 'session create|session join|prim-client') { return 'used a session it did not start' }
    if (-not (Test-Path "$dir\session")) { return 'the other session is gone' } }
Case 'E-endpoint-taken-over-after-the-check' {} @{ STUB_TAKEOVER = '1' } {
    param($rc, $calls, $dir, $left)
    if ($rc -eq 0) { return 'exit code 0 although the endpoint changed hands' }
    if (Test-Path "$dir\down") { return 'quit the session that took the endpoint over' }
    if (-not (Test-Path "$dir\session")) { return 'the replacement session is gone' }
    if ((Get-Content "$dir\session" -Raw).Trim() -ne '99999') { return 'the replacement session was disturbed' }
    if ($left.Count) { return 'left the child it started running' } }
Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue
Write-Host ("TEST " + $(if ($fails) { "FAIL ($fails)" } else { 'OK' }))
exit ([int]($fails -gt 0))
