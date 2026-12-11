<#
.SYNOPSIS
  One setting at a time against a PolyStrata profile, as in docs/STRATA_TUNING.md: baseline, shorter context,
  q8_0 KV, VRAM pool, AMD value split, tail-skip, threads, then all of them together.

.EXAMPLE
  .\strata-matrix.ps1 -Config <PolyStrata folder>\terminal\strata-<model>.json
  .\strata-matrix.ps1 -Config ... -Threads 6 -Sizes short,7k,30k -Runs 3
#>
param(
  [Parameter(Mandatory)] [string] $Config,
  [string] $PolyDir = "",
  [string[]] $Sizes = @("short", "7k"),
  [int] $Runs = 2,
  # physical cores by default
  [int] $Threads = (Get-CimInstance Win32_Processor | Measure-Object NumberOfCores -Sum).Sum,
  [string] $Csv = (Join-Path $PSScriptRoot "results\strata-matrix.csv")
)
trap { Write-Host "FAILED: $_"; continue }   # one failing setting does not stop the rest
New-Item -ItemType Directory -Force (Split-Path $Csv -Parent) | Out-Null
$b = Join-Path $PSScriptRoot "strata-bench.ps1"
$common = @{ Config = $Config; Sizes = $Sizes; Runs = $Runs; Csv = $Csv }
if ($PolyDir) { $common.PolyDir = $PolyDir }
& $b @common -Label baseline
& $b @common -Label ctx16k -Flags @{ "--max-context" = "16384" }
& $b @common -Label kv-q8 -Flags @{ "--kv" = "q8_0" }
& $b @common -Label vram-pool -Flags @{ "--vram-pool" = $null }
& $b @common -Label value-split -EnvVars @{ STRATA_HIP_VALUE_SPLIT = "1" }
& $b @common -Label tail-skip4 -Flags @{ "--tail-skip" = "4" }
& $b @common -Label "threads$Threads" -Flags @{ "--threads" = "$Threads" }
& $b @common -Label combo -Flags @{ "--max-context" = "16384"; "--kv" = "q8_0"; "--vram-pool" = $null; "--tail-skip" = "4" } -EnvVars @{ STRATA_HIP_VALUE_SPLIT = "1" }
