# Tuning PolyStrata models

PolyStrata runs large mixture-of-experts (MoE) models by keeping the experts that don't fit in VRAM in RAM, and
reading the rest from the disk. How fast it decodes depends mostly on how much of the model fits in free VRAM and
free RAM, so the right settings differ from PC to PC. This page explains the options the harness exposes, what they
trade, and how to measure them on your own machine.

Everything here is a launch argument or an environment variable of PolyStrata's own profile
(`<PolyStrata folder>\terminal\strata-*.json`). The harness never changes PolyStrata itself: it applies the options
you pick in the load dialog to a copy of the profile when it loads the model.

## Getting models

PolyStrata only runs model families its setup knows. In the harness, **Settings → Download → PolyStrata models**
lists them, straight from your PolyStrata install:

- Each size shows PolyStrata's own check of this PC: **fits**, or **may run slower** (part of it would be read from
  the disk). "Only show sizes that fit this PC" hides the others.
- **Install** first shows the plan: download size, free disk space, the folder it goes to. Then it runs
  PolyStrata's installer in the background, which downloads, checks and writes the profile. The install keeps going
  if the harness is closed, and stopping it keeps what was downloaded.
- **Already downloaded these files?** points the installer at a folder with the model's GGUF files under their
  original names; it checks their size and SHA-256 and skips the download.
- Newer PolyStrata releases add families: update PolyStrata under **Settings → Runtimes**.

GGUFs from **Any GGUF model** run on llama.cpp. A GGUF of a family PolyStrata supports can also be set up for it
with "Already downloaded these files?" when the file names match the ones PolyStrata expects.

## The load options

Open them with the gear icon next to a model (model picker or Models tab), or Alt+click. Empty fields keep the
profile's value. "Remember for this model" saves them.

| Option | Profile argument | What it trades |
| --- | --- | --- |
| Context | `--max-context` | The KV cache is reserved in VRAM at load (with `--kv-whole`); a shorter context leaves more VRAM for experts. |
| KV cache | `--kv` (`q8_0`, `int8`, …) | Roughly halves KV memory against fp16, with little quality loss. |
| Tail skip | `--tail-skip N` | Skips the least-weighted routed experts when their weight is small. Faster decode, small quality cost (PolyStrata's docs: about 95% of top tokens unchanged at 6). |
| CPU threads | `--threads` | Rarely matters; the physical core count is a good start. |
| VRAM pool | `--vram-pool` | Lets more experts stay resident in VRAM. |
| AMD value split | `STRATA_HIP_VALUE_SPLIT=1` | AMD cards (HIP) only. Helps mostly at long context. |

The dialog estimates the KV cache from the model's GGUF header and compares it with the free VRAM and RAM this PC
reports. It warns before a load when free RAM can't hold the part of the model that doesn't fit in free VRAM.

## Memory first, flags second

The biggest gains come from free memory, before any flag:

1. **Free VRAM.** Browsers with hardware acceleration, chat apps, game launchers and editors' GPU processes can
   hold gigabytes of VRAM. PolyStrata's engine log says how much ("other programs hold … MiB of card 0") and how
   many experts fit. Every gigabyte freed keeps more experts on the GPU.
2. **Free RAM.** Experts outside VRAM are read from the Windows file cache; when RAM runs short they come from the
   disk instead, and decode can halve. PolyStrata logs "Host RAM pressure" when that happens.
3. **A smaller quant** of the same model leaves more of it in VRAM and RAM. The PolyStrata models page shows which
   sizes fit.
4. **Keep the data folder on the fastest SSD.** Experts that miss the cache are read from there.

## An example measurement

One run of the method below, on a 16 GB AMD RDNA4 card with 32 GB of RAM and an 8-core CPU, with Qwen4-35B-A3B
UD-Q4_K_XL on PolyStrata v0.2.20-poly.10. Settings were changed one at a time from the installer's profile
(32k context, `--kv-whole`). Prompts of about 200 and 8,000 tokens, 256 tokens of output, temperature 0;
run 1 / run 2.

| Setting | Decode, 200-token prompt (tok/s) | Decode, 8k prompt (tok/s) | Prefill, 8k (tok/s) |
| --- | ---: | ---: | ---: |
| baseline | 21.6 / 27.8 | 26.9 / 28.9 | 494 |
| `--max-context 16384` | 22.2 / 32.3 | 26.8 / 30.8 | 502 |
| `--kv q8_0` | 23.1 / 29.6 | 25.3 / 31.9 | 491 |
| `--vram-pool` | 21.9 / 26.4 | 24.8 / 30.7 | 487 |
| `STRATA_HIP_VALUE_SPLIT=1` | 22.8 / 27.8 | 24.6 / 32.1 | 497 |
| `--threads 8` | 23.1 / 29.5 | 27.5 / 30.1 | 495 |
| **`--tail-skip 4`** | **28.7 / 37.7** | **32.8 / 40.9** | 500 |
| **all of the above** | **33.7 / 42.0** | **32.4 / 42.0** | 503 |

What it showed on that PC:

- Memory was the limit: other programs held about 3 GB of VRAM, so only 31% of the routed experts fit on the GPU,
  and RAM was nearly full while the model was cached.
- Only `--tail-skip 4` clearly helped on its own (about +30% decode). All options together reached about 1.5 times
  the baseline.
- The other options moved decode by less than the run-to-run noise at these prompt sizes. Value split and q8_0 KV
  are expected to matter more at long context, which this run didn't cover.
- Vision was off: PolyStrata's image encoder needs CUDA, so it doesn't run on AMD cards.

Your numbers will differ with your GPU, RAM, model and what else is running. Measure before keeping a setting.

## Measuring on your PC

```
scripts\strata-bench.ps1 -Config <PolyStrata folder>\terminal\strata-<model>.json -Label baseline
scripts\strata-bench.ps1 -Config ... -Label kv-q8 -Flags @{ "--kv" = "q8_0" }
scripts\strata-bench.ps1 -Config ... -Label value-split -EnvVars @{ STRATA_HIP_VALUE_SPLIT = "1" }
scripts\strata-matrix.ps1 -Config ...        # the whole table above, one setting at a time
```

- The PolyStrata folder is taken from the profile's path (`-PolyDir` overrides it). `-ModelRoot <folder>` looks up
  GGUF files a profile names but that have moved.
- Before each start the script records free RAM and the VRAM other programs hold, then writes one CSV row per
  request (time to first token, prefill and decode tok/s) to `scripts\results\`, which git ignores.
- Each run changes the prompt, so prefill is measured fresh rather than served from the KV cache. Run each setting
  at least twice: the first run warms the expert cache.

Sampling for agent use: follow the model card. Note that PolyStrata keeps MTP drafting on only for requests that
leave the sampling parameters at their defaults (greedy).
