# Chunk loading on the GPU

**GPU Chunk Loading** (Performance, "Chunk loading"; `gpuChunkLoading` in `horizon-graphics.txt`; off by default)
makes new terrain, lights new columns, meshes sections and compresses saved chunks in compute shaders. The results are
the CPU's: every block, biome, heightmap, light level and quad. Saved chunks hold the same data in other bytes: any
zlib reader opens them, and the files are about 2% bigger. It applies from the next world load.

| Step | Where | Falls back to the CPU |
| --- | --- | --- |
| Terrain: density, aquifers, ore veins, carvers, biomes, surface rules, heightmaps | `horizon-gpu-terrain` | mods' dimensions, changed worldgen the shaders don't know, chunks next to ones from before 1.18 |
| Structures and features (ores, trees, ...): decoration | CPU | always there |
| Light of whole new columns | `horizon-client-render/src/streaming/gpu_light.rs` | light changes in loaded chunks, columns of more than 24 sections, blocks with a dampening other than 0, 1 and 15 |
| Saving: zlib of chunk records, in batches of up to 128 | `horizon-gpu-deflate`, fed by `horizon-client/src/save/batched.rs` | dedicated servers, other `region-file-compression` values, batches of fewer than 8 chunks, entities and points of interest, while the shaders compile |
| Meshes | `horizon-client-render/src/streaming/gpu_mesh.rs` | settings other than the defaults for smooth light, biome blend, leaves and ice; shader packs, connected textures, Better Grass; mods that change how blocks look; far terrain and Simple Distant Chunks; columns of more than 24 sections; fewer than 256 sections a second, such as blocks that change |

The Overworld, the Nether and the End each have their own shaders, opened when the level first loads.

In single player the server's level makes and lights the chunks, and the client's meshes them.

The shaders write and read sections in the layouts the CPU stores them in (palette and packed indices, block biomes),
so a worker only copies words. A light or mesh job that finds every batch in use waits for one, rather than go to the CPU.

What can be seen through a section that is not drawn yet is found on the CPU. The mesher's program writes meshes in
the renderer's 12-byte layout. A 32 MB pool in host memory lets finished meshes wait for upload while the next
batch runs. When the pool is full, workers copy the meshes from the batch buffer. In both cases the CPU uploads
the bytes through the renderer's staging buffers after the compute fence completes.

Terrain is made in tiles, two at a time: a tile's passes wait for each other, so one alone leaves the GPU partly idle.
The second has buffers and a queue of its own (`Kit::twin`). Without memory for it, tiles are made one at a time.

## Saving

With the setting on, an encoder thread in front of the region writer makes the chunks' NBT on the save pool and sends it
to the deflate thread in batches. The shaders find the matches and count the symbols, the CPU makes each stream's Huffman
codes, and the shaders write the bits. The writer still gets every save in the order it was made, and compresses on the CPU
whatever came back without a result. The levels of a world share one deflater.

Up to 4,096 chunk writes may be under way (512 without batches) before the server waits for them.

## What it needs

`horizon-gpu-compute` opens a Vulkan device of its own, whatever the renderer draws with, and only uses a compute-only
queue, so frames don't wait for it. It takes a discrete GPU with 6 GB or more on Vulkan 1.3 that can do `f32` rounded to
even with signed zeros, infinities and NaN kept, `f64`, 64-bit integers and subgroup arithmetic. Anything else keeps
the CPU, and the log says why. macOS always does.

The first world load compiles the shaders in the background, which takes seconds; the CPU makes the chunks until
they are ready. The driver's cache in `.horizon-cache/gpu` makes later loads quick. After 10 seconds without work the
video memory is given back, one buffer every 5 ms: freeing it all at once held up a frame. New work ends that at once.

The deflater takes about 140 MB of video memory and the second terrain tile 140 to 212 MB.

## How it stays right

- **The shaders are exact.** `tools/gpu_shaders.py` forbids contraction in every float operation and fixes the rounding.
  Java's `Math` is done in integers or `f64` where `f32` would differ.
- **A device proves itself.** Until a program has made enough results on this device and driver (512 chunks, 512
  columns, 4096 sections), the CPU makes them too, they are compared, and the CPU's are used. The CPU always fills its own biome
  cache so a rejected GPU result cannot affect a later comparison.
- **Changed data proves itself again.** The proof belongs to the finished shaders, with the level's numbers and tables in
  them. A data pack that changes a single number of the terrain starts a proof of its own.
- **Proven programs are still sampled.** One chunk of every 16x16 square is compared for terrain, light and meshes, at
  another place in each square, and one more in every terrain tile. The place depends only on the chunk's position.
- **A mismatch disables the program.** Even a comparison that finishes after a world closes records a separate
  `.refused` file for that program and driver. Another worker finishing its checks cannot clear it. Three starts
  that ended in a crash also disable the program until the shaders or driver change.
- **Every compressed chunk is verified.** Before the writer can replace a saved chunk, the CPU inflates the
  complete GPU stream, checks its checksum and compares every byte with the original NBT. A mismatch sends
  the whole batch to CPU compression and disables the GPU deflater on this device and driver.
- **Errors go to the CPU.** A full list or a long run of tied biomes sends the tile back to the CPU. If waiting
  for a Vulkan fence fails or takes more than five seconds, GPU chunk loading stops for the rest of the process.
  The game keeps the compute allocations until exit because the driver may still be using them.
- `HORIZON_CHECK_GPU_CHUNKS=1` compares everything, always.

## Shaders and game data

The `.spv` files beside the shaders hold no game data. `horizon_gpu_compute::spirv::Module` fills in constants,
tables and the bodies of stub functions when a level opens: `horizon-gpu-terrain/src/density.rs` writes the density
functions of the live generator as SPIR-V, `rules.rs` its surface rules, and
`horizon-client-render/src/mesher/gpu_tables.rs` the models. A data pack that changes noise or rules is then either done
right or refused, never guessed.

After a change to a shader:

```sh
python3 tools/gpu_shaders.py            # needs glslc and spirv-tools
python3 tools/gpu_shaders.py --check    # whether each .spv is made of its sources; needs neither
```

## Check and measure

In the real game only. `HORIZON_CHECK_GPU_CHUNKS=1` compares everything the GPU makes with the CPU's and logs what
differs; load times come from the game after a teleport to fresh terrain.

When two saves differ, repeat the run with GPU Chunk Loading off. For example, on seed `1234` after
`/pregen start 400 square 50000 50000` in the Overworld, the air block at `50175 13 49951` sometimes saved with
block light 1 and sometimes 0. This happened on CPU-only main (`5b9b9158449`) with the same blocks and light 0
at all six neighbours. Compare the light at generation time as well as the saved chunks. The cause is still unknown.

Where the shaders are fast enough to change what is ready first, one more thing varies: decoration depends on the order
chunks are decorated in, as vanilla's does ([Decoration order](world-generation.md#decoration-order)). `/pregen` keeps a fixed order, so
its saves can be compared block by block. A player who teleports away while the first view is still loading leaves a band
of chunks at its edge that differs between the setting on and off, by about 21,000 blocks in one test. The GPU's results
are not the cause. `tools/decoration_replay.py` decorates such a view again on the CPU in the order each run logged: both
runs differ from their replay by the same amount (15,906 blocks on, 15,869 off), all of it water, lava, leaves, fences and
gravel that the running game changed afterwards. The chunks saved half-made, before the game could change them, match the replay exactly. The
`decorated_region` harness compares views left early with vanilla.

For throughput, run [`/pregen`](pregeneration.md) and look at two rates. The one it reports counts chunks *made*; the
last ones are still on their way to the disk then, so also count until the last region write. For each run:

1. Start with a new game folder and world (seed `1234`), the shader cache from an earlier run, a 60 FPS cap, offscreen.
2. Run `/pregen start 1600 square 50000 50000` and note the reported rate, and the time of the last region write.
3. Take turns between the builds, five rounds or more, with nothing else running: one other busy core costs about 7%.
4. Look in the log for "on the CPU" or "one terrain tile at a time": the GPU didn't do its share then.

### Current figures

2026-12-31, Ryzen 5 5600X, RTX 4060, Linux, `fast` profile, 60 FPS cap. "Before" is this branch with main merged
(`f87f62e8127`), "after" is `ded193f6561`. Medians of five alternating runs of 40,401 Overworld chunks, with the lowest
and highest in brackets. The later fixes and merges changed nothing here: `e253a78737f` made 5,604 and saved 5,094
[5,092–5,162] in three runs, 2,065 and 2,015 with the setting off. No run left work to the CPU.
"Saved" is when the system had the bytes, not when the disk did.

| | Off | On, before | On, after |
| --- | ---: | ---: | ---: |
| Made, chunks/s | 2,050 | 4,769 | **5,639** |
| Saved, chunks/s | 1,995 [1,985–2,015] | 4,109 [4,067–4,109] | **5,094** [5,031–5,298] |
| CPU seconds, whole game | 197.5 | 65.3 | 62.9 |
| CPU milliseconds a chunk | 4.89 | 1.62 | 1.56 |
| Last write after the last chunk | 0.45 s | 1.31 s | 0.63 s |
| GPU busy | 20% (idle clock) | 66% | 76% |
| Peak RAM | 963 MB | 2,291 MB | 2,230 MB |
| Peak video memory over the idle desktop | 242 MB | 863 MB | 831 MB |

With the setting on, saving is 24% faster than before and 2.6 times as fast as with it off. The setting off did not
change (1,985 saved before, 1,995 after).

A run four times as large (`/pregen start 3200`, 160,801 chunks) varies far more. The slow runs used no
more CPU, only waited more; what for is not known. All runs, none left out: 5,062 saved after [3,950–5,814, 11 runs], 4,068 before [3,474–4,846, 8 runs], 1,995 with the
setting off (one run).

Teleports to fresh terrain, two places, until the view is loaded, medians of three; new world until the whole view is
drawn at render distance 32, medians of three:

| | Off | On |
| --- | ---: | ---: |
| Render distance 32 | 3.67 / 5.30 s | 1.41 / 1.79 s |
| Render distance 64 | 15.47 / 18.71 s | 5.23 / 5.73 s |
| New world, shaders compiled | 5.14 s | 3.75 s |
| New world, first launch with the setting | 7.11 s | 7.41 s |
| Peak RAM, render distance 32 / 64 | 1,213 / 1,913 MB | 2,159 / 3,630 MB |
| Peak video memory over idle, 32 / 64 | 512 / 1,086 MB | 1,137 / 1,703 MB |

Frame times without a cap, render distance 32, 20 s of flight at 40 blocks a second over new terrain, then at rest:

| | Off | On |
| --- | ---: | ---: |
| Flying: average / 1% low FPS | 786 / 230 | 729 / 252 |
| Flying: longest frame | 8.7 ms | 8.2 ms |
| At rest: average / 1% low FPS | 1,039 / 527 | 1,042 / 462 |

### What each change did

| Change | Measured |
| --- | --- |
| Check the GPU's streams on the save pool while the next batch deflates | saved 4,107 → 4,736 chunks/s |
| Count a section's palette slots many at a time | saved 4,969 → 5,027, CPU 67.2 → 64.0 s |
| Keep each block state's encoded palette entry | save pool 10% less CPU in every round; no change in the rate |
| Give an idle program's memory back a buffer at a time | no frame over 20 ms after a flight; before, one of 28–38 ms in each of six games |

### Older figures

The setup differed, so don't compare these with the tables above. 2026-12-28, release profile, `73f5be97c7c`, medians of
10: 5,663 made and 5,317 saved, 64 CPU seconds. `fast` profile, `45a49e33a29`, medians of three: 5,377 made and 5,004 saved
with the setting on, 1,827 and 1,800 off. Both are from before every compressed stream was verified and before finished
meshes were uploaded through the CPU.

## What limits it

The CPU. Of the 63 CPU seconds in a run, the workers take 46, about 70% of that for decoration, spread so thin that no
single function is above 2%. The server thread takes 5.5, the save pool 4.9, the deflate thread 1.4 and the region
writer 1.1. The six cores are full while the GPU is busy about 76% of the time. Compressing a chunk takes 0.08 ms of GPU
time: 0.030 to index, 0.021 to match, 0.018 to parse and 0.009 to write the bits. The other programs don't log GPU times.

Tried in the real game and left out:

- **Decoration on the GPU.** Correct, but many times slower: features depend on the ones before them, so little of it runs
  side by side. Ores alone took 0.37 ms of GPU time a chunk at best.
- **More workers, a wider band, or no core kept for the server.** No gain: the cores are full.
- **Deflate shaders with less work.** 35% shorter by the GPU's clock, yet the game was 4% slower. Judge a shader by the
  game's rate: its clock misleads while programs overlap.
- **Placing ores by layers, or keeping what jigsaw pieces face.** No gain beyond the noise (jigsaw: 5,031 saved against 5,093).
- **A verifier of our own that compares a stream while decoding it.** The full zlib check now runs beside the deflater and
  doesn't hold it up, so a second decoder to trust isn't worth it.
- **Full LTO and a higher inline limit.** Neither improved saved throughput consistently.

## What to measure next

1. **Decoration.** It is most of what is left. No single check or lookup is worth much, so a gain has to come from
   doing less per feature. Keep the order of random draws and writes, including across chunk boundaries.
2. **The end of a run.** About 2,700 chunks are still to be saved when the last one is made, which takes half a second.
   It is a fixed cost, so it matters for a teleport's saves more than for a long pregeneration.
3. **Memory.** The setting costs about 1 GB of RAM at render distance 32. Find out what holds it.
4. **Other GPUs.** Everything here is from one RTX 4060 on Linux.
5. **Direct mesh copies.** Revisit transfers between Vulkan devices with explicit queue ownership transfers in
   both directions and synchronization before reusing each range. Check the renderer's readbacks on multiple
   drivers and measure frame times while moving through new terrain.
