//! Section meshing on the GPU, many sections a batch (`gpu_batches`; docs/gpu-chunk-loading.md). The quads
//! are the CPU's; within a side of a section they keep the mesher's order, not `sides`'. The CPU meshes what
//! the shaders don't know: other settings than the defaults, far terrain, packs and mods that change how
//! blocks look, and chunks of another height.
use super::{
    Done as Finished, Job, MeshSettings, Queued, Shared, WorkerContext,
    gpu_batches::{Batches, Done, FRAMES, Made, Retry, Work},
};
use crate::{
    chunk::{Light, Section},
    ghost_blocks::DrawnRegion,
    graphics::LeafCullingMode,
    mesher::{self, ModelData, Region, SectionMesh, SharedSlots, gpu_tables},
};
use horizon_core::{fast_hash::FxHashMap, paletted::PalettedContainer};
use horizon_gpu_compute::{
    Block, Error, Frame, Groups, Kit, Memory, Program, Shared as Ring, Step,
};
use horizon_optifine::better_grass::Mode as BetterGrass;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// The most sections a column; the Nether's and the End's have 16.
const SECTIONS: i32 = 24;
/// `shaders/gpu_mesh/common.glsl`'s words of `counts` for the level's height in blocks and its floor.
const N_HEIGHT: usize = 60;
const N_MIN_Y: usize = 61;
/// Words of a section's job (`shaders/gpu_mesh/common.glsl`).
const JOB: usize = 64;
/// Sections to keep in flight while the GPU meshes.
pub(super) const ROOM: usize = 4096;
/// With fewer sections than this in a second the CPU has them sooner: blocks that change, a step over a
/// border.
const FEW: usize = 256;
/// Columns a side of the grid a batch's sections are in: `consts.glsl` has it too.
const GRID: i32 = 128;
/// Sections a batch: to mesh, and to read (equal ones once), and how many of those may have several biomes.
const JOBS: usize = 512;
const SLOTS: usize = 2048;
const MIXED: usize = 512;
/// The most words a section's palette and indices take.
const PACKED: usize = 2304;
/// The words of `packed` a mixed section's biomes take at most: 256 ids and 8 bits a block.
const PACKED_BIOMES: usize = 1280;
/// Words a slot of `packs` (`expand.comp`), and the bit of its last that says the light is one value.
const PACKS: usize = 5;
const UNIFORM: u32 = 1 << 8;
/// The lists whose length the shaders find out, in their order in the push constants, with their room and
/// the bytes of an entry. A batch that needs more is meshed by the CPU.
const LISTS: [(&str, u32, u64); 11] = [
    ("jobs", JOBS as u32, 256),
    ("slices", 12 << 10, 4),
    ("cubes", 3 << 17, 12),
    ("others", 3 << 16, 12),
    ("clears", 3 << 15, 12),
    ("tintwork", 4 << 10, 4),
    ("tints", 4 << 18, 4),
    ("specials", 1 << 15, 12),
    ("centres", 3 << 15, 12),
    ("arena", 3 << 18, 24),
    // The finished meshes, their solid quads narrow: smaller than in the arena.
    ("narrowed", 1 << 19, 24),
];
/// Of blend radius 2, the default.
const BLEND: i32 = 2;

/// Whether so many sections are being meshed that they are worth batches.
#[derive(Default)]
pub(super) struct Wave {
    since: Option<Instant>,
    /// Sections since then, and in the half second before.
    now: usize,
    before: usize,
}
impl Wave {
    /// Counts `sections` more, submitted at `now`.
    pub fn goes_on(&mut self, now: Instant, sections: usize) -> bool {
        const HALF: Duration = Duration::from_millis(500);
        let passed = (self.since).map_or(Duration::MAX, |since| now.duration_since(since));
        if passed >= HALF {
            self.before = if passed < 2 * HALF { self.now } else { 0 };
            (self.since, self.now) = (Some(now), 0);
        }
        self.now += sections;
        self.now + self.before >= FEW
    }
}

/// The shaders over the game's tables.
fn program(tables: &mut gpu_tables::Export, compare: bool) -> Result<Program, Error> {
    let mut shaders = Vec::new();
    for (name, spirv) in super::gpu_batches::shaders!(
        "gpu_mesh", "expand", "scan", "start", "args", "jobs", "cells", "tint", "shade", "layout",
        "cubes", "others", "clears", "narrow"
    ) {
        shaders.push((name, tables.finish(spirv)?));
    }
    let room = |name| (LISTS.iter().find(|l| l.0 == name)).map_or(0, |l| u64::from(l.1) * l.2);
    let run = |shader, indirect: u32, phase: u32| Step::Run {
        shader,
        push: LISTS.iter().map(|l| l.1).chain([phase]).collect(),
        groups: Groups::Indirect("counts", 16 + 3 * indirect),
    };
    let counted = |from, to, word, unit| Step::CopyCounted {
        from,
        to,
        counts: "host_counts",
        word,
        unit,
    };
    let (jobs, slots) = (JOBS as u64, SLOTS as u64);
    let tables = std::mem::take(&mut tables.buffers).into_iter();
    let mut buffers: Vec<_> = tables
        .map(|(name, words)| (name, Memory::Table(bytemuck::cast_slice(&words).to_vec())))
        .collect();
    buffers.extend(LISTS.iter().map(|l| (l.0, Memory::Gpu(room(l.0)))));
    buffers.extend([
        ("counts", Memory::Input(256)),
        (
            "slots",
            Memory::Input(8 + (GRID * GRID * SECTIONS) as u64 * 4),
        ),
        ("keys", Memory::Input(jobs * 4)),
        ("blocks", Memory::Gpu(slots * 8192)),
        ("packs", Memory::Input(slots * PACKS as u64 * 4)),
        (
            "packed",
            Memory::Input((slots * PACKED as u64 + (MIXED * PACKED_BIOMES) as u64) * 4),
        ),
        ("light", Memory::Input(slots * 4096)),
        ("biomes", Memory::Input(slots * 4 + MIXED as u64 * 8192)),
        ("rows", Memory::Gpu(slots * 2048)),
        ("active", Memory::Gpu(jobs * 1024)),
        ("sliced", Memory::Gpu(room("slices") / 4 * 128)),
        ("layers", Memory::Gpu(jobs * 128)),
        ("shaded", Memory::Gpu(room("others") / 12 * 52)),
        ("host_counts", Memory::Output(256)),
        ("host_jobs", Memory::Output(room("jobs"))),
        ("host_specials", Memory::Output(room("specials"))),
        ("host_arena", Memory::Output(room("narrowed"))),
    ]);
    let mut steps = vec![
        run("expand", 6, 0),
        run("scan", 6, 0),
        run("start", 0, 0),
        run("args", 7, 0),
        run("jobs", 0, 0),
        run("args", 7, 1),
        run("cells", 1, 0),
        run("args", 7, 2),
        run("tint", 2, 0),
        run("shade", 4, 0),
        run("layout", 0, 0),
        run("cubes", 3, 0),
        run("others", 4, 0),
        run("clears", 5, 0),
        run("narrow", 0, 0),
        Step::Copy("counts", "host_counts"),
        counted("jobs", "host_jobs", 0, 256),
        counted("specials", "host_specials", 1, 12),
        counted("narrowed", "host_arena", 12, 24),
    ];
    if compare {
        // The wide records too, to narrow them on the CPU.
        buffers.push(("host_wide", Memory::Output(room("arena"))));
        steps.push(counted("arena", "host_wide", 8, 24));
    }
    Ok(Program {
        shaders,
        buffers,
        bind: vec![
            "blocks", "light", "biomes", "hot", "cold", "choices", "models", "faces", "joins",
            "colors", "math", "rows", "counts", "jobs", "active", "slices", "sliced", "cubes",
            "others", "clears", "tintwork", "tints", "specials", "centres", "arena", "shaded",
            "layers", "slots", "keys", "packs", "packed", "narrowed",
        ],
        // `run` fills the arguments 0 (a group a job), 6 (a group a slot) and 7 (one group).
        steps,
        seeded: Vec::new(),
        data: Vec::new(),
        frames: FRAMES,
    })
}

/// A batch: which section of the world is where, and which of them are the same.
#[derive(Default)]
pub(super) struct Filling {
    /// The grid's first chunk.
    corner: (i32, i32),
    /// The section at each place of the grid that has a slot. The jobs' regions keep them alive.
    placed: FxHashMap<u32, usize>,
    slots: FxHashMap<usize, u32>,
    mixed: usize,
    /// Words of `packed` handed out.
    packed: usize,
    keys: Vec<u32>,
    /// The level's floor and sections a column.
    level: (i32, i32),
}
pub(super) struct Meshing {
    /// Animated sprite layers by their bit in a job.
    animated: Vec<u16>,
    /// Check mode: a mesh that was right is still the GPU's, so that the renderer's copy of it can be
    /// compared too.
    check: bool,
    /// Where finished meshes wait for upload after their batch frame is released.
    ring: OnceLock<Option<Arc<Ring>>>,
    /// Whether the faces are shaded as the Nether's.
    nether: bool,
}
/// The bytes of the meshes that may wait so: several batches. A batch that finds no room is read back.
const RING: u64 = 32 << 20;
/// What a batch leaves besides its frame.
pub(super) struct Meshed {
    /// Block entities and lights by section: cell | kinds << 12, and state.
    specials: HashMap<u32, Vec<[u32; 2]>>,
    /// The meshes, when they are not in the frame.
    block: Option<Arc<Block>>,
}
impl Work for Meshing {
    type Filling = Filling;
    type Results = Meshed;
    const NAME: &'static str = "meshing";
    const PROOF: u64 = 4096;
    fn run(
        &self,
        kit: &mut Kit,
        batch: &Filling,
        memory: &Frame,
    ) -> Result<Option<Self::Results>, Error> {
        let counts = memory.words("counts");
        let (jobs, slots) = (batch.keys.len() as u32, batch.slots.len() as u32);
        counts.iter().for_each(|w| w.store(0, Relaxed));
        let (min_y, high) = batch.level;
        counts[N_HEIGHT].store(high as u32 * 16, Relaxed);
        counts[N_MIN_Y].store(min_y as u32, Relaxed);
        let groups = |n: u32| [n.min(256), n.div_ceil(256), 1];
        for (at, value) in [(0, jobs), (11, slots)]
            .into_iter()
            .chain((16..).zip(groups(jobs)))
            .chain((34..).zip(groups(slots)))
            .chain((37..).zip([1; 3]))
            .chain([(
                13,
                u32::from(mesher::narrow::narrowing() && !mesher::meshlet::packing_meshlets()),
            )])
        {
            counts[at].store(value, Relaxed);
        }
        let all = |name: &str| memory.words(name).len() as u64 * 4;
        let used = [
            ("counts", all("counts")),
            ("slots", all("slots")),
            ("keys", u64::from(jobs) * 4),
            ("packs", u64::from(slots) * PACKS as u64 * 4),
            ("packed", batch.packed as u64 * 4),
            ("light", u64::from(slots) * 4096),
            // `expand` writes the unpacked biomes after them.
            ("biomes", SLOTS as u64 * 4),
        ];
        let ring = self.ring.get_or_init(|| {
            (kit.gpu().shared(RING))
                .map_err(|why| log::info!("Horizon: meshes use the batch readback buffer: {why}"))
                .ok()
        });
        let mut block = None;
        kit.run_into(memory, &used, &mut |name, bytes| {
            if name == "host_arena" {
                block = ring.as_ref().and_then(|ring| ring.alloc(bytes));
                if ring.is_some() && block.is_none() {
                    log::debug!("Horizon: {bytes} bytes of meshes found the shared memory full");
                }
                return block.clone();
            }
            None
        })?;
        let counts = memory.words("host_counts");
        let errors = counts[10].load(Relaxed);
        if errors & 2 != 0 {
            return Err("this GPU splits its groups".into());
        }
        if errors != 0 {
            log::debug!("Horizon: a batch of {jobs} sections overflowed the GPU mesher's lists");
            return Ok(None);
        }
        let mut specials: HashMap<u32, Vec<[u32; 2]>> = HashMap::new();
        let n = counts[1].load(Relaxed) as usize;
        for s in memory.words("host_specials")[..n * 3].as_chunks::<3>().0 {
            let [key, cell, state] = [0, 1, 2].map(|i: usize| s[i].load(Relaxed));
            specials.entry(key).or_default().push([cell, state]);
        }
        Ok(Some(Meshed { specials, block }))
    }
}

pub struct GpuMesher {
    batches: Batches<Meshing>,
    context: Arc<WorkerContext>,
}
impl GpuMesher {
    pub(super) fn open(
        context: &Arc<WorkerContext>,
        nether: bool,
        folder: PathBuf,
        compare: bool,
    ) -> Result<Self, Error> {
        let render = &context.render;
        if !render.connected.is_empty() {
            return Err("a pack's connected textures".into());
        }
        if !context.hidden_states.is_empty() || !context.part_tables.is_empty() {
            return Err("a mod's hidden or split blocks".into());
        }
        let catalog = &render.model_catalog;
        let mut tables = gpu_tables::export(&context.tables, catalog, &context.biomes, nether)?;
        let program = program(&mut tables, compare)?;
        let work = Meshing {
            animated: tables.animated,
            check: compare,
            ring: OnceLock::new(),
            nether,
        };
        Ok(Self {
            batches: Batches::open(work, program, folder, compare)?,
            context: context.clone(),
        })
    }
    pub fn is_open(&self) -> bool {
        self.batches.is_open()
    }
    /// Whether the shaders make this section's mesh as the CPU would.
    fn knows(
        &self,
        context: &Arc<WorkerContext>,
        s: &MeshSettings,
        region: &Region,
        model_data: &ModelData,
    ) -> bool {
        let better_grass = (context.render.better_grass.as_ref())
            .is_some_and(|rules| rules.resolve(s.better_grass_mode) != BetterGrass::Off);
        Arc::ptr_eq(context, &self.context)
            && s.smooth_lighting
            && s.nether == self.batches.work().nether
            && s.blend_radius == BLEND
            && s.cutout_leaves
            && s.leaf_culling == LeafCullingMode::Off
            && !s.opaque_ice
            && !(s.shader_pack_lighting || s.separate_ao || s.shader_pack || s.looks)
            && !s.distant
            && !better_grass
            && s.translucent_layers.is_empty()
            && model_data.is_empty()
            && !mesher::greedy_meshing()
            && mesher::packed::packing()
            && !mesher::grouping()
            && region.iter().flatten().all(|chunk| {
                chunk
                    .as_ref()
                    .zip(region[1][1].as_ref())
                    .is_some_and(|(c, centre)| {
                        c.min_y() == centre.min_y()
                            && c.sections.len() == centre.sections.len()
                            && c.sections.len() <= SECTIONS as usize
                            && c.sections.iter().all(|s| {
                                s.biomes.strategy().kind
                                    == horizon_core::paletted::Kind::BlockBiomes
                            })
                    })
            })
    }
    /// Adds section `sy` of `region`'s centre, the column at `x`, `z`, to a batch: `done`'s function is then
    /// called once. False if the CPU must mesh it.
    fn add(
        &self,
        (x, sy, z): (i32, i32, i32),
        region: &Region,
        done: impl FnOnce() -> Done<Meshing>,
        retry: impl FnOnce() -> Retry,
    ) -> bool {
        let Some(centre) = &region[1][1] else {
            return false;
        };
        let level = (centre.min_y(), centre.sections.len() as i32);
        // The sections around it, by their place next to it.
        let mut around: [Option<&Arc<Section>>; 27] = [None; 27];
        for (i, slot) in around.iter_mut().enumerate() {
            let (dy, dz, dx) = (i as i32 / 9, i / 3 % 3, i % 3);
            let y = sy + dy - 1;
            if (0..level.1).contains(&y) {
                *slot = region[dz][dx].as_ref().map(|c| &c.sections[y as usize]);
            }
        }
        let place = |batch: &mut Filling, memory: &Arc<Frame>| {
            if batch.keys.is_empty() {
                batch.corner = (x - GRID / 2, z - GRID / 2);
                let corner = [batch.corner.0, batch.corner.1];
                for (word, value) in memory.words("slots").iter().zip(corner) {
                    word.store(value as u32, Relaxed);
                }
            }
            let (gx, gz) = (x - batch.corner.0, z - batch.corner.1);
            if batch.keys.len() == JOBS
                || (!batch.keys.is_empty() && batch.level != level)
                || batch.slots.len() + 27 > SLOTS
                || batch.mixed + 27 > MIXED
                || !(1..GRID - 1).contains(&gx)
                || !(1..GRID - 1).contains(&gz)
            {
                return None;
            }
            batch.level = level;
            let id = |s: &Arc<Section>| Arc::as_ptr(s) as usize;
            let place = |i: usize| {
                let (dy, dz, dx) = (i as i32 / 9 - 1, i as i32 / 3 % 3 - 1, i as i32 % 3 - 1);
                (((gz + dz) * GRID + gx + dx) * SECTIONS + sy + dy) as u32
            };
            // Another version of a neighbour is in this batch already: a change came in between.
            let other = |(i, s): (usize, &Option<&Arc<Section>>)| {
                s.is_some_and(|s| batch.placed.get(&place(i)).is_some_and(|&was| was != id(s)))
            };
            if around.iter().enumerate().any(other) {
                return None;
            }
            let mut new: Vec<Fill> = Vec::new();
            for (i, section) in around.iter().enumerate() {
                let Some(section) = section else { continue };
                if batch.placed.insert(place(i), id(section)).is_some() {
                    continue;
                }
                let next = batch.slots.len() as u32;
                let slot = *batch.slots.entry(id(section)).or_insert(next);
                if slot == next {
                    let at = slot as usize;
                    let mut pack = |cells| {
                        let from = batch.packed;
                        batch.packed += packed_words(cells);
                        from
                    };
                    // Nothing of an earlier batch's: `expand` would write what these say.
                    store(&memory.words("packs")[at * PACKS + 2..][..3], [0; 3]);
                    let blocks = pack(&section.blocks);
                    let biomes = (section.biomes.uniform().is_none()).then(|| {
                        batch.mixed += 1;
                        (pack(&section.biomes), batch.mixed - 1)
                    });
                    new.push(Fill {
                        section,
                        slot: at,
                        blocks,
                        biomes,
                    });
                }
                memory.words("slots")[2 + place(i) as usize].store(slot, Relaxed);
            }
            let key = (gx | gz << 8 | sy << 16) as u32;
            memory.words("keys")[batch.keys.len()].store(key, Relaxed);
            batch.keys.push(key);
            let memory = memory.clone();
            Some(move || {
                for fill in new {
                    fill.write(&memory);
                }
            })
        };
        self.batches.add(place, done, retry)
    }
}

/// The words of `packed` a container's cells take as it stores them.
fn packed_words(cells: &PalettedContainer) -> usize {
    match cells.bits() {
        0 => 0,
        bits => {
            let palette = cells.palette().map_or(0, <[u32]>::len);
            palette + 4096usize.div_ceil(64 / usize::from(bits)) * 2
        }
    }
}

/// What of a section goes to its slot: its blocks, to word `blocks` of `packed`, its light and its biomes.
/// `expand.comp` unpacks blocks and biomes as the section's containers store them.
struct Fill<'a> {
    section: &'a Section,
    slot: usize,
    blocks: usize,
    /// With several biomes: the word of `packed` they are copied to and their place among the unpacked ones.
    biomes: Option<(usize, usize)>,
}
impl Fill<'_> {
    fn write(&self, memory: &Frame) {
        let packs = &memory.words("packs")[self.slot * PACKS..][..PACKS];
        store(
            &packs[..2],
            write_packed(memory, &self.section.blocks, self.blocks),
        );
        let word = match self.biomes {
            None => 1 << 31 | self.section.biome_at_block(0),
            Some((at, pool)) => {
                // `knows` takes only sections with a biome a block.
                store(&packs[2..4], write_packed(memory, &self.section.biomes, at));
                (SLOTS + pool * 2048) as u32
            }
        };
        memory.words("biomes")[self.slot].store(word, Relaxed);
        match self.section.light {
            Light::Uniform(value) => packs[4].store(UNIFORM | u32::from(value), Relaxed),
            _ => write_light(memory, self.section, self.slot),
        }
    }
}

fn store(to: &[AtomicU32], from: impl IntoIterator<Item = u32>) {
    for (to, from) in to.iter().zip(from) {
        to.store(from, Relaxed);
    }
}

/// A container's palette and indices to `packed` from word `at`; the two words `expand.comp` reads them by.
fn write_packed(memory: &Frame, cells: &PalettedContainer, at: usize) -> [u32; 2] {
    let bits = cells.bits();
    if bits == 0 {
        return [cells.get(0), 0];
    }
    let palette = cells.palette().unwrap_or_default();
    let to = &memory.words("packed")[at..at + packed_words(cells)];
    let (to_palette, to_words) = to.split_at(palette.len());
    store(to_palette, palette.iter().copied());
    for (to, &word) in to_words.as_chunks::<2>().0.iter().zip(&*cells.words_cow()) {
        to[0].store(word as u32, Relaxed);
        to[1].store((word >> 32) as u32, Relaxed);
    }
    [at as u32, u32::from(bits) | (palette.len() as u32) << 8]
}

fn write_light(memory: &Frame, section: &Section, slot: usize) {
    let mut light = [0u8; 4096];
    section.light.copy_run(0, &mut light);
    store(
        &memory.words("light")[slot * 1024..][..1024],
        light
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_le_bytes(*b)),
    );
}

/// `n` slots of six words from slot `at` of `words`.
fn slots(words: &[AtomicU32], at: u32, n: u32) -> impl Iterator<Item = [u32; 6]> {
    let words = &words[at as usize * 6..][..n as usize * 6];
    (words.as_chunks::<6>().0.iter()).map(|w| std::array::from_fn(|i| w[i].load(Relaxed)))
}

/// The words of a batch's finished meshes.
fn arena(made: &Made<Meshing>) -> &[AtomicU32] {
    match &made.more().block {
        Some(block) => block.words(),
        None => made.frame().words("host_arena"),
    }
}

/// In check mode, whether the shader narrowed the job's records to the bytes `narrow` makes of them.
fn narrowed_difference(made: &Made<Meshing>) -> Option<String> {
    let memory = made.frame();
    let words = &memory.words("host_jobs")[made.index * JOB..][..JOB];
    let [solid, base, clear_at, narrow, out, len] =
        [18, 20, 21, 49, 50, 51].map(|i| words[i].load(Relaxed));
    if narrow == 0 || memory.words("host_wide").is_empty() {
        return None;
    }
    let mut wide: Vec<_> = slots(memory.words("host_wide"), base, clear_at).collect();
    let narrowed = mesher::narrow::narrow(&mut wide, solid as usize, &[]);
    (!narrowed || !slots(arena(made), out, len).eq(wide.iter().copied())).then(|| {
        format!(
            "narrow layout of {solid} quads: {len} slots, the CPU's {} ({narrowed})",
            wide.len()
        )
    })
}

/// Section `sy` of the column at `x`, `z`, in `mesh`'s buffers. `copy`: its quads are copied into them,
/// even where they could stay in the host-visible pool until upload.
fn mesh(
    made: &Made<Meshing>,
    (x, sy, z): (i32, i32, i32),
    copy: bool,
    mut mesh: SectionMesh,
) -> SectionMesh {
    mesh.clear();
    let memory = made.frame();
    let min_y = memory.words("host_counts")[N_MIN_Y].load(Relaxed) as i32;
    let job: [u32; JOB] = {
        let words = &memory.words("host_jobs")[made.index * JOB..][..JOB];
        std::array::from_fn(|i| words[i].load(Relaxed))
    };
    let slots = |at, n| slots(arena(made), at, n);
    let (solid, clear) = (job[18], job[19]);
    let (narrow, out, len) = (job[49] != 0, job[50], job[51]);
    if solid > 0 {
        match &made.more().block {
            // The renderer takes wide records only as a copy, to narrow them.
            Some(block) if narrow && !copy => {
                mesh.shared = Some(SharedSlots {
                    block: block.clone(),
                    at: out,
                    slots: len,
                    expect: None,
                });
            }
            _ => mesh.packed.extend(slots(out, len)),
        }
    }
    (mesh.translucent)
        .extend(slots(out + len, 4 * clear).map(bytemuck::cast::<_, mesher::TerrainVertex>));
    mesh.visibility = u64::from(job[2]) | u64::from(job[3]) << 32;
    let ends = std::array::from_fn(|i| job[4 + i]);
    let planes = std::array::from_fn(|i| f32::from_bits(job[24 + i]));
    mesh.take_packed(solid, ends, planes, narrow);
    if solid + clear > 0 {
        let at =
            |i: usize| glam::Vec3::from_array(std::array::from_fn(|k| f32::from_bits(job[i + k])));
        let pad = glam::Vec3::splat(SectionMesh::BOUNDS_PAD);
        mesh.bounds = Some([at(31) - pad, at(34) + pad]);
    }
    for (i, &layer) in made.work().animated.iter().enumerate() {
        let bit = i + 1;
        if job[37 + bit / 32] >> (bit % 32) & 1 != 0 {
            mesh.sprite_layers.push(layer);
        }
    }
    mesh.finish_sprite_layers();
    let mut specials = made
        .more()
        .specials
        .get(&job[0])
        .cloned()
        .unwrap_or_default();
    specials.sort_unstable();
    // A section can be in a batch twice, with the same blocks (`GpuMesher::add`).
    specials.dedup();
    for [cell, state] in specials {
        let [cx, cy, cz] = [cell & 15, cell >> 8 & 15, cell >> 4 & 15].map(|v| v as i32);
        let at = ([x * 16 + cx, min_y + sy * 16 + cy, z * 16 + cz], state);
        if cell >> 12 & 1 != 0 {
            mesh.block_entities.push(at);
        }
        if cell >> 13 & 1 != 0 {
            mesh.lights.push(at);
        }
    }
    mesh
}

/// The first difference between the GPU's mesh and the CPU's of the same section.
pub(super) fn difference(gpu: &SectionMesh, cpu: &SectionMesh) -> Option<String> {
    let layers = |m: &SectionMesh| m.sprite_layers.clone();
    let sorted = |list: &[([i32; 3], u32)]| {
        let mut list = list.to_vec();
        list.sort_unstable();
        list
    };
    let sides = |m: &SectionMesh| {
        let planes: [f32; 7] = std::array::from_fn(|b| m.sides.bucket_plane(b));
        let ends: [u32; 14] = std::array::from_fn(|n| m.sides.part_end(n));
        (ends, planes)
    };
    let what = [
        ("solid quads", gpu.solid_quads() != cpu.solid_quads()),
        ("deferral", gpu.deferred != cpu.deferred),
        ("visibility", gpu.visibility != cpu.visibility),
        ("sides", sides(gpu) != sides(cpu)),
        ("bounds", gpu.bounds != cpu.bounds),
        ("sprites", layers(gpu) != layers(cpu)),
        (
            "block entities",
            sorted(&gpu.block_entities) != sorted(&cpu.block_entities),
        ),
        ("lights", sorted(&gpu.lights) != sorted(&cpu.lights)),
        (
            "translucent quads",
            bytemuck::cast_slice::<_, u32>(&gpu.translucent)
                != bytemuck::cast_slice::<_, u32>(&cpu.translucent),
        ),
        (
            "quads",
            gpu_tables::packed_quads(gpu) != gpu_tables::packed_quads(cpu),
        ),
    ];
    let what = what.into_iter().find(|w| w.1)?.0;
    let (gpu, cpu) = (gpu_tables::packed_quads(gpu), gpu_tables::packed_quads(cpu));
    type Quads = [(usize, [u32; 24])];
    let only = |a: &Quads, b: &Quads| {
        a.iter()
            .filter(|q| !b.contains(q))
            .cloned()
            .collect::<Vec<_>>()
    };
    let (more, less) = (only(&gpu, &cpu), only(&cpu, &gpu));
    Some(format!(
        "{what}: {} of {} quads not the CPU's, first {:x?} for {:x?}",
        more.len(),
        gpu.len(),
        more.first(),
        less.first()
    ))
}

/// Leaves a mesh job to the GPU, if it can do it: the section's mesh is then made of what comes back by a
/// job in the place of this one (`again`).
#[expect(clippy::too_many_arguments)]
pub(super) fn mesh_later(
    shared: &Arc<Shared>,
    context: &Arc<WorkerContext>,
    at: (i32, i32, i32),
    region: &Arc<DrawnRegion>,
    model_data: &Arc<ModelData>,
    seq: u64,
    settings: &MeshSettings,
    again: &(impl Fn(Job) -> Queued + Copy + Send + 'static),
) -> bool {
    let Some(gpu) = shared.gpu_mesher().filter(|gpu| gpu.is_open()) else {
        return false;
    };
    if settings.on_cpu {
        return false;
    }
    if !gpu.knows(context, settings, region.drawn(), model_data) {
        gpu.batches.turned_away();
        return false;
    }
    let (x, sy, z) = at;
    // What can be seen through a section whose mesh waits is cheaper to find here than in a job.
    let section = region.drawn()[1][1]
        .as_deref()
        .map(|c| &c.sections[sy as usize]);
    if settings.defer && section.is_some_and(|s| context.tables.may_defer(s)) {
        return false;
    }
    let done = || -> Done<Meshing> {
        let (again, back) = (*again, Arc::downgrade(shared));
        let (region, model_data, settings) = (region.clone(), model_data.clone(), settings.clone());
        let context = context.clone();
        Box::new(move |made| {
            let Some(shared) = back.upgrade() else { return };
            let job = match made {
                None => {
                    let settings = MeshSettings {
                        on_cpu: true,
                        ..settings
                    };
                    Job::Mesh(x, sy, z, region, model_data, seq, settings)
                }
                Some(made) => Job::Meshed(Box::new(move |shared| {
                    let recycled = shared.meshes.lock().unwrap().take();
                    if !made.comparing(x, z) {
                        return Finished::Meshed(x, sy, z, mesh(&made, at, false, recycled), seq);
                    }
                    let cpu = super::mesh_section(
                        &context,
                        &settings,
                        &mut None,
                        &mut Default::default(),
                        region.drawn(),
                        &model_data,
                        sy,
                        recycled,
                    );
                    let read = mesh(&made, at, true, SectionMesh::default());
                    let wrong = difference(&read, &cpu).or_else(|| narrowed_difference(&made));
                    let right = wrong.is_none();
                    made.compared(wrong.map(|what| format!("section {x} {sy} {z}: wrong {what}")));
                    if right && made.work().check {
                        let mut taken = mesh(&made, at, false, SectionMesh::default());
                        if let Some(shared) = &mut taken.shared {
                            shared.expect = Some(bytemuck::cast_slice(&read.packed).into());
                            return Finished::Meshed(x, sy, z, taken, seq);
                        }
                    }
                    Finished::Meshed(x, sy, z, cpu, seq)
                })),
            };
            // Its batch's memory is free for the next one when all of them are done. Whoever hands out a
            // batch's results wakes a worker once for all of them.
            shared
                .queue
                .lock()
                .unwrap()
                .pending
                .push(again(job).first());
        })
    };
    // Every frame in use: the job goes back in the queue once one is free.
    let retry = || -> Retry {
        let (again, back) = (*again, Arc::downgrade(shared));
        let (region, model_data, settings) = (region.clone(), model_data.clone(), settings.clone());
        Box::new(move || {
            let Some(shared) = back.upgrade() else { return };
            let job = Job::Mesh(x, sy, z, region, model_data, seq, settings);
            shared
                .queue
                .lock()
                .unwrap()
                .pending
                .push(again(job).first());
            horizon_threads::jobs::pool().notify();
        })
    };
    gpu.add(at, region.drawn(), done, retry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_wave_of_sections_goes_to_the_gpu() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut wave = Wave::default();
        assert!(!wave.goes_on(at(0), 27));
        assert!(!wave.goes_on(at(600), 200));
        assert!(wave.goes_on(at(700), 40));
        // It goes on while sections come, and is over a second later.
        assert!(wave.goes_on(at(1150), 16));
        assert!(!wave.goes_on(at(3000), 27));
    }
}
