<#
.SYNOPSIS
  Benchmark one PolyStrata launch profile with optional extra args / env, and append the results to a CSV.

.DESCRIPTION
  Starts PolyStrata's server with the profile (a patched copy: missing .gguf paths are looked up under -ModelRoot
  when it is given, -Flags are set or replaced, -EnvVars is added), sends fixed prompts of about 200, 7,000 and
  30,000 tokens through /v1/chat/completions (streaming), and records time to first token, prefill and decode
  speed, plus free RAM and the VRAM other programs held before the start. The server is stopped afterwards.
  Results go to scripts\results\ (not tracked by git: they describe one PC).

.EXAMPLE
  .\strata-bench.ps1 -Config <PolyStrata folder>\terminal\strata-<model>.json -Label baseline
  .\strata-bench.ps1 -Config ... -Label value-split -EnvVars @{ STRATA_HIP_VALUE_SPLIT = "1" }
  .\strata-bench.ps1 -Config ... -Label kv-q8 -Flags @{ "--kv" = "q8_0" }
  .\strata-bench.ps1 -Config ... -Label vram-pool -Flags @{ "--vram-pool" = $null }     # a flag without a value
#>
param(
  [Parameter(Mandatory)] [string] $Config,
  [string] $Label = "run",
  [hashtable] $Flags = @{},
  [hashtable] $EnvVars = @{},
  # the PolyStrata folder; default: the one the profile is in (<folder>	erminal\strata-*.json)
  [string] $PolyDir = "",
  # where to look for .gguf files a profile names but that have moved (optional)
  [string] $ModelRoot = "",
  [int] $Port = 8095,
  [int] $Runs = 3,
  [string[]] $Sizes = @("short", "7k", "30k"),
  [int] $MaxTokens = 256,
  [string] $Csv = (Join-Path $PSScriptRoot "results\strata-bench.csv"),
  [int] $StartTimeoutSec = 600
)
$ErrorActionPreference = "Stop"
if (-not $PolyDir) { $PolyDir = Split-Path (Split-Path (Resolve-Path $Config).Path -Parent) -Parent }
if (-not (Test-Path (Join-Path $PolyDir "terminal\serve\server.py"))) { throw "$PolyDir is not a PolyStrata folder: pass -PolyDir" }
New-Item -ItemType Directory -Force (Split-Path $Csv -Parent) | Out-Null

function Get-FreeMemory {
  $os = Get-CimInstance Win32_OperatingSystem
  $ramFree = [math]::Round($os.FreePhysicalMemory / 1MB, 2)          # KB -> GiB
  $vramUsed = 0
  try {
    $s = (Get-Counter "\GPU Adapter Memory(*)\Dedicated Usage" -ErrorAction Stop).CounterSamples
    $vramUsed = [math]::Round((($s | Measure-Object CookedValue -Maximum).Maximum) / 1GB, 2)
  } catch { }
  [pscustomobject]@{ RamFreeGiB = $ramFree; VramUsedGiB = $vramUsed }
}

function New-PatchedProfile([string] $path) {
  $j = Get-Content $path -Raw | ConvertFrom-Json
  $files = @{}
  if ($ModelRoot) { Get-ChildItem $ModelRoot -Recurse -Filter *.gguf -ErrorAction SilentlyContinue | ForEach-Object { if (-not $files[$_.Name.ToLower()]) { $files[$_.Name.ToLower()] = $_.FullName } } }
  $fix = {
    param($v)
    if ($v -is [string] -and $v.ToLower().EndsWith(".gguf") -and -not (Test-Path $v)) {
      $hit = $files[[IO.Path]::GetFileName($v).ToLower()]
      if ($hit) { return $hit }
    }
    $v
  }
  $a = [System.Collections.ArrayList]@($j.args | ForEach-Object { & $fix $_ })
  foreach ($k in $Flags.Keys) {
    $i = $a.IndexOf($k)
    $v = $Flags[$k]
    if ($null -eq $v) { if ($i -lt 0) { [void]$a.Add($k) }; continue }
    if ($i -ge 0 -and $i + 1 -lt $a.Count -and -not "$($a[$i + 1])".StartsWith("--")) { $a[$i + 1] = "$v" }
    elseif ($i -ge 0) { $a.Insert($i + 1, "$v") }
    else { [void]$a.Add($k); [void]$a.Add("$v") }
  }
  $j.args = @($a)
  if ($j.vision -and $j.vision.model) { $j.vision.model = & $fix $j.vision.model }
  if ($EnvVars.Count) {
    if (-not $j.env) { $j | Add-Member -NotePropertyName env -NotePropertyValue ([pscustomobject]@{}) }
    foreach ($k in $EnvVars.Keys) { $j.env | Add-Member -NotePropertyName $k -NotePropertyValue "$($EnvVars[$k])" -Force }
  }
  $out = Join-Path $env:TEMP "strata-bench-$([IO.Path]::GetFileName($path))"
  $j | ConvertTo-Json -Depth 20 | Set-Content -Encoding utf8 $out
  $out
}

function Get-Prompt([string] $size, [int] $run) {
  # one line is about 22 tokens with the Qwen tokenizers
  $lines = switch ($size) { "short" { 8 } "7k" { 315 } "30k" { 1350 } default { [int]([int]$size / 22) } }
  $sb = [Text.StringBuilder]::new()
  for ($i = 1; $i -le $lines; $i++) { [void]$sb.AppendLine("def handler_$i(x): return x * $i + $(($i * 7) % 13)  # step $i") }
  # the run number goes first, so no run can reuse the previous run's prompt from the KV cache
  "Run $run. Here is some code:`n$sb`nIn two sentences, what pattern do these functions follow?"
}

function Invoke-Stream([string] $prompt) {
  $body = @{ model = "bench"; stream = $true; max_tokens = $MaxTokens; temperature = 0
    stream_options = @{ include_usage = $true }
    messages = @(@{ role = "user"; content = $prompt }) } | ConvertTo-Json -Depth 5 -Compress
  $req = [Net.HttpWebRequest]::Create("http://127.0.0.1:$Port/v1/chat/completions")
  $req.Method = "POST"; $req.ContentType = "application/json"; $req.Timeout = 1800000; $req.ReadWriteTimeout = 1800000
  $bytes = [Text.Encoding]::UTF8.GetBytes($body)
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $st = $req.GetRequestStream(); $st.Write($bytes, 0, $bytes.Length); $st.Close()
  $rd = [IO.StreamReader]::new($req.GetResponse().GetResponseStream())
  $ttft = $null; $chunks = 0; $usage = $null
  while (($line = $rd.ReadLine()) -ne $null) {
    if (-not $line.StartsWith("data: ")) { continue }
    $d = $line.Substring(6)
    if ($d -eq "[DONE]") { break }
    $j = $d | ConvertFrom-Json
    if ($j.usage) { $usage = $j.usage }
    $delta = $j.choices | Select-Object -First 1 | ForEach-Object { $_.delta }
    if ($delta -and ($delta.content -or $delta.reasoning_content)) {
      if ($null -eq $ttft) { $ttft = $sw.Elapsed.TotalSeconds }
      $chunks++
    }
  }
  $total = $sw.Elapsed.TotalSeconds
  $rd.Close()
  $pt = if ($usage) { [int]$usage.prompt_tokens } else { 0 }
  $ct = if ($usage) { [int]$usage.completion_tokens } else { $chunks }
  [pscustomobject]@{
    PromptTokens = $pt; OutTokens = $ct; TtftS = [math]::Round($ttft, 3); TotalS = [math]::Round($total, 3)
    PrefillTokS = if ($pt -and $ttft) { [math]::Round($pt / $ttft, 1) } else { 0 }
    DecodeTokS = if ($ct -gt 1 -and $total -gt $ttft) { [math]::Round(($ct - 1) / ($total - $ttft), 1) } else { 0 }
  }
}

# ---- run ----
$mem = Get-FreeMemory
$prof = New-PatchedProfile $Config
# PolyStrata's own Python: the bundled one, else its venv
$py = @("terminal\python\python.exe", "terminal\.venv\Scripts\python.exe") | ForEach-Object { Join-Path $PolyDir $_ } | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $py) { throw "no Python in $PolyDir\terminal: run PolyStrata's START-HERE.bat once" }
$server = Join-Path $PolyDir "terminal\serve\server.py"
$logOut = Join-Path $env:TEMP "strata-bench-server.log"
Write-Host "[$Label] free RAM $($mem.RamFreeGiB) GiB, VRAM in use before start $($mem.VramUsedGiB) GiB; starting $([IO.Path]::GetFileName($Config))"
$env:PYTHONUTF8 = "1"
$p = Start-Process -FilePath $py -ArgumentList @("-u", "`"$server`"", "--engine", "strata", "--config", "`"$prof`"", "--host", "127.0.0.1", "--port", "$Port") `
  -WorkingDirectory (Join-Path $PolyDir "terminal") -RedirectStandardOutput $logOut -RedirectStandardError "$logOut.err" -PassThru -WindowStyle Hidden
try {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($true) {
    if ($p.HasExited) { throw "server exited (code $($p.ExitCode)); see $logOut and $logOut.err" }
    try { if ((Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$Port/api/health" -TimeoutSec 3).StatusCode -eq 200) { break } } catch { }
    if ($sw.Elapsed.TotalSeconds -gt $StartTimeoutSec) { throw "server not ready after $StartTimeoutSec s" }
    Start-Sleep -Milliseconds 1000
  }
  $loadS = [math]::Round($sw.Elapsed.TotalSeconds, 1)
  Write-Host "[$Label] ready in $loadS s"
  [void](Invoke-Stream "Say hi.")   # warm-up, not recorded
  foreach ($size in $Sizes) {
    for ($r = 1; $r -le $Runs; $r++) {
      $res = Invoke-Stream (Get-Prompt $size $r)
      $row = [pscustomobject]@{
        Time = (Get-Date -Format s); Label = $Label; Profile = [IO.Path]::GetFileName($Config)
        Args = ($Flags.GetEnumerator() | ForEach-Object { "$($_.Key) $($_.Value)".Trim() }) -join " "
        Env = ($EnvVars.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join " "
        Size = $size; Run = $r; LoadS = $loadS; RamFreeGiB = $mem.RamFreeGiB; VramOtherGiB = $mem.VramUsedGiB
        PromptTokens = $res.PromptTokens; OutTokens = $res.OutTokens; TtftS = $res.TtftS
        PrefillTokS = $res.PrefillTokS; DecodeTokS = $res.DecodeTokS
      }
      $row | Export-Csv -Append -NoTypeInformation -Path $Csv
      Write-Host ("[{0}] {1} run {2}: prompt {3} tok, TTFT {4}s, prefill {5} tok/s, decode {6} tok/s" -f $Label, $size, $r, $res.PromptTokens, $res.TtftS, $res.PrefillTokS, $res.DecodeTokS)
    }
  }
} finally {
  if (-not $p.HasExited) { & taskkill /PID $p.Id /T /F | Out-Null }
}
