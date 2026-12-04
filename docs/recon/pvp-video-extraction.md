# Extracting encounters, gear and actions from Elden Ring PvP videos

Research note, 2026-12-02. The question, as asked: "I need an agent to extract a transcription and
analyze encounter data. This would require identifying when encounters occur; who is wearing what
gear (visibly); what actions occur in the encounter (2Hr1 + roll, other user rolls, another 2Hr1 +
hit, etc). Are we capable of doing that at all? ... Maybe we could train a model to do that by
observations?" Sample video: https://www.youtube.com/watch?v=jZOhkQzVzc8

Every claim carries its source inline. A claim with no source is marked **INFERRED**. "Measured"
means a command was run on this machine on 2026-12-02 and the command is named.

## Short answer

- **Transcription:** yes, with off-the-shelf models. It is the solved part.
- **Encounter boundaries:** yes for most of the video. The game prints fixed banner text when an
  invasion starts and when someone is vanquished (strings verified below), and the start and end of
  a fight are coarse events, seconds long.
- **Gear:** partly. About 528 weapons and 745 armor pieces, many of which look alike. No published
  model recognizes Elden Ring gear. A retrieval model trained on gear we render ourselves is
  plausible. Its accuracy on YouTube footage is unmeasured.
- **Frame-level action sequences ("2H R1, then roll, then hit"):** no existing model does this. No
  published Souls-like move recognizer was found. General video-LLMs are measured below 60% on
  fine-grained motion, and Gemini samples 1 frame per second by default. The literature's closest
  working analogues are frame-precise event spotting (E2E-Spot: 96% mAP within 1 frame on tennis,
  48% on gymnastics) and VPT (OpenAI's Video PreTraining for Minecraft, which labelled 70k hours of
  YouTube from a model trained on 1,962 hours of instrumented play). Both point to the same plan:
  **render our own labelled footage with the runtime hooks this repo already has, and train a spotter
  on it**. Whether such a model transfers to other people's YouTube footage has to be measured. The
  cheapest experiment that measures it is at the end of this note.

## 0. The sample video (measured)

All from `yt-dlp --dump-json --skip-download` and `yt-dlp --write-auto-subs --sub-langs en-orig
--skip-download`, stored in
`/tmp/claude-1000/-home-banon-projects-er-mods-rs/9853a628-1518-44fe-961a-d50c974ffbc8/scratchpad/pvp-video/`.
No frames or audio were downloaded.

| field | value |
|---|---|
| title / channel | "New Strongest build in the game. (not a clickbait)" / JeeNiNe Media, uploaded 2026-06-16 |
| length | 1186 s (19:46) |
| best stream | 2560x1440, 60 fps, AV1 (`av01.0.12M.08`), about 7.3 Mbit/s (format 400) |
| other 60 fps streams | 1080p60 in avc1 (about 4.2 Mbit/s), vp9 and av01 |
| chapters | 7: Introduction to the build, Damage potential and invasions, Combat tactics and spacing, Weapon variants and stat choices, Gear, talismans, and buffs, Using sleep pots and combos, Bugged mechanics and final tips |
| captions | no uploaded subtitles; YouTube auto-captions `en-orig` and `en` exist |
| commentary | yes, nearly continuous: 2,527 caption words, 60-200 words in most minutes, with a gap in minutes 2-3 (4-32 words) |

What the captions show about the transcription problem. The description names the build "Estoc /
Arcane / Dex". YouTube's ASR wrote "S stock" 12 times and "Estoc" 0 times, and wrote "decks" for
"Dex" 4 times (counted over the `en-orig` VTT). Game vocabulary is the main ASR error source. The
commentary explains the build and the tactics; it does not narrate each move, so **the transcript
cannot be the action label source** (INFERRED from the chapter titles and a read of the first 2,500
caption characters).

The video is an edited build showcase made of invasion clips. Cuts between clips are encounter
boundaries that no in-game banner marks. FFmpeg 9.0.2 on this machine has the `scdet` scene-change
filter (measured: `ffmpeg -h filter=scdet`).

## 1. Transcription

**Accuracy (Whisper paper, https://arxiv.org/abs/2212.04356):**
- Whisper large-v2, beam search with temperature fallback: LibriSpeech test-clean 2.5% WER,
  test-other 4.9% WER (Appendix D.1.2, Table 9).
- Robustness (Table 2): against a wav2vec2 model with near-equal LibriSpeech WER, zero-shot Whisper
  averages 12.8% WER over 12 out-of-distribution English sets, against 29.3%, "55.2% less errors".
  The sets include Common Voice (9.0%), TED-LIUM (4.0%), AMI meetings (16.9% / 36.4%) and CHiME6
  (25.5%).
- large-v3: "10% to 20% reduction of errors compared to Whisper large-v2", trained on 1M hours weakly
  labelled plus 4M hours pseudo-labelled. The model card warns of hallucination and repetition
  (https://huggingface.co/openai/whisper-large-v3).

No published Whisper WER exists for game commentary over game audio. INFERRED: it lands between the
TED-LIUM and AMI figures, and item names dominate the errors, as with YouTube's ASR above.

**Vocabulary fix.** faster-whisper's `transcribe()` takes `initial_prompt` and `hotwords` ("Hotwords/
hint phrases to provide the model with"), `word_timestamps` and `vad_filter`
(https://raw.githubusercontent.com/SYSTRAN/faster-whisper/master/faster_whisper/transcribe.py).
Seeding the prompt with the build's item names from the game's own text
(`/home/banon/projects/er-msg/engus/.../WeaponName.fmg.xml`, which `scripts/fmg-id-lookup.py` reads)
should fix "S stock" (INFERRED: the reduction is unmeasured).

**Runtimes and this GPU:**
- faster-whisper: "up to 4 times faster than openai/whisper for the same accuracy". Large-v2 on 13
  min of audio: 1m03s fp16 on an RTX 3070 Ti. Small model on CPU (i7-12700K, 8 threads): 1m42s int8
  (README, https://github.com/SYSTRAN/faster-whisper). Its GPU path needs NVIDIA cuBLAS/cuDNN; the
  README does not mention AMD. CTranslate2, its backend, runs on AMD only through AMD's fork built
  from source (v3.23.0 Docker recipe, https://rocm.blogs.amd.com/artificial-intelligence/ctranslate2/README.html).
- whisper.cpp supports Vulkan (`cmake -B build -DGGML_VULKAN=1`) and HIP/ROCm (`-DGGML_HIP=1
  -DAMDGPU_TARGETS=...`), word timestamps (`-ml 1`, labelled experimental) and Silero VAD (`--vad`)
  (https://github.com/ggml-org/whisper.cpp). **The Vulkan backend does not depend on ROCm's support
  list, which leaves out the RX 6900 XT (section 6).** Recommended path.
- Speed on this machine: unmeasured. 20 minutes of audio is small enough that even CPU-only
  faster-whisper is usable (INFERRED from the CPU figures above).

## 2. Encounter segmentation (when a fight starts and ends)

**HUD text, verified from the game's own messages.** The extracted English message tree at
`/home/banon/projects/er-msg/engus/` (WitchyBND output; `scripts/fmg-id-lookup.py`'s default root)
holds:

| FMG | id | text |
|---|---|---|
| `NetworkMessage.fmg` | 2600200 | `Invaded by Bloody Finger <?joinName?>!` |
| `NetworkMessage.fmg` | 2600210 / 2600220 | `Invaded by Recusant <?joinName?>!` / `Invaded by <?joinName?>!` |
| `NetworkMessage.fmg` | 2600100 | `Duelist <?joinName?> summoned as an adversary` |
| `NetworkMessage.fmg` | 2600304 | `Hunter <?joinName?> summoned` |
| `NetworkMessage.fmg` | 2600000 / 2600010 | `... summoned as a cooperator` |
| `NetworkMessage.fmg` | 2601200 / 2601410 | `Invading another world.` / `Defeat <?hostName?>, Host of Fingers!` |
| `GR_MenuText.fmg` | 331307 | `HOST VANQUISHED` |
| `GR_MenuText.fmg` | 331308 / 331323 / 331324 / 331325 | `BLOODY FINGER` / `DUELIST` / `RECUSANT` / `INVADER VANQUISHED` |

So the invader's start-of-fight banner and the end-of-fight `... VANQUISHED` banner are fixed strings
with a player-name slot. OCR over a fixed screen region can read them. Gaps:
- An invader's own death ends the clip with the death screen, not a VANQUISHED banner (INFERRED).
- Seamless Co-op sessions may print different text (INFERRED; not checked).
- An edited video cuts many clips before any banner. Scene-cut detection (`scdet`) covers that.
- A long invasion holds several engagements with chases in between. Banners cannot split those.
  A per-frame "engaged" classifier can.

**Prior work on game-video events.** Q3Vision reads Quake III HUD numbers from screen capture with
YOLO plus OCR (https://opus.lib.uts.edu.au/bitstream/10453/197175/2/2140149.pdf, via search; not
read in full). Nothing comparable exists for Souls games (searches in section 4).

**Learned temporal localization, for the engaged/not-engaged split:**
- ActionFormer: 71.0% mAP at tIoU 0.5 on THUMOS14 (abstract, https://arxiv.org/abs/2202.07925).
- TriDet: 69.3% average mAP on THUMOS14 (abstract, https://arxiv.org/abs/2303.07347).
- These are generic sports and activity benchmarks. "Engaged" is a coarse, seconds-long state,
  which is the regime these models are built for. INFERRED: banners plus cuts plus a light
  classifier is enough, and the per-frame stage (section 4) is the hard one.

## 3. Gear recognition from visible appearance

**Class count (measured from the installed regulation through `scripts/er-param-read.py`, Paramdex
row names):**
- `EquipParamWeapon`: 3,636 rows. 663 base rows (id >= 1,000,000 and id % 10,000 == 0, i.e. without
  affinity and upgrade offsets). 597 of those are named, 528 after removing ammunition (`wepType` 81,
  83, 85, 86). They use 479 distinct `equipModelId`s, so some weapons share a model.
- `EquipParamProtector`: 838 rows, 745 named real pieces after dropping the bare-body "Type N" rows.
  By `protectorCategory`: 218 (0), 257 (1), 128 (2), 142 (3). INFERRED mapping 0/1/2/3 =
  head/body/arms/legs. That is the key order of Paramdex's `PROTECTOR_CATEGORY` enum (read from the
  AC6 copy under `~/.local/share/smithbox/app/Assets/PARAM/AC6/Param Enums/`; the ER enum file was not
  found).
- In total, about 1,270 visual classes. Many are near-duplicates (altered armor, recolors, shared
  models: 528 weapons on 479 models). The recognizable unit is a visual equivalence group, not a
  param row (INFERRED).

**What fine-grained classifiers reach on clean data.** TransFG (ViT-B/16): CUB-200-2011 91.7%,
Stanford Dogs 92.3%, NABirds 90.8% top-1 (https://arxiv.org/abs/2103.07976, Tables 1-3). Those are
benchmarks of 120-555 classes with thousands of curated photos. Here the classes are twice as many,
seen at a distance, in motion, partly occluded by the player's own body and by spell effects, and
compressed (INFERRED: accuracy will be lower; how much is unmeasured).

**What makes it tractable here** (INFERRED, follows from section 5's instrumentation): the label for
every visible item comes free from the game, and the catalog can be rendered exhaustively. A
companion c0000 can be dressed in any `CharaInitParam` loadout
(`crates/er-npc-summons-core/src/dress.rs`), so each piece can be filmed from all angles. Use
retrieval (an embedding plus nearest neighbor against the rendered catalog) rather than a 1,270-way
softmax, so unseen combinations and near-duplicates come back as a ranked list. The action stage
also constrains the weapon: a 2H R1 animation family identifies the weapon class
(`scripts/er-mechanics-attacks.py` maps `EquipParamWeapon.behaviorVariationId` to attack rows).

## 4. Action sequence recognition

**Prior art for Souls-like games: none found.** Searches for Street Fighter, Tekken or Smash move
recognition from video, and for Dark Souls or Elden Ring action recognition datasets, turned up no
paper and no repo. The closest finds:
- Incantation (https://huggingface.co/datasets/zhush/incantation-elden-ring-scenes): Elden Ring
  boss-fight clips with action metadata, aimed at video generation. No recognizer. Known from a
  search result only, not read.
- A 4-class CS:GO action classifier (https://arxiv.org/abs/2111.03882).
- Pose-based fencing move recognition (FERA, https://arxiv.org/html/2509.18527v4; known from a
  search result only, not read).

**Replay data instead of vision (Smash Melee, Slippi).** A Slippi replay records, once per frame per
character, an "Action State ID" (uint16), position, percent, every button and stick value, and, in
the post-frame update, "Last Hit By"
(https://github.com/project-slippi/slippi-wiki/blob/master/SPEC.md). That is the label stream this
repo can produce for its own sessions (section 5). Nobody can produce it for someone else's YouTube
upload.

**Video-LLMs: not for frame-level labels.**
- Gemini: "By default, video inputs use static processing (extracting frames at 1 FPS)". It can be
  raised to `fps` in (0, 24], and "Timestamps are added every second". The docs say "fast action
  sequences might lose detail due to the 1 FPS sampling rate"
  (https://aistudio.google.com/docs/video-understanding).
- The Qwen VL README's video default is `fps=2` (https://github.com/QwenLM/Qwen2.5-VL, which now
  serves the Qwen3-VL README).
- MotionBench (fine-grained motion QA): the best model, Qwen2-VL-72B, scores 0.57 dev / 0.58 test.
  The paper says higher frame rates help but accuracy stays "below 60%"
  (https://arxiv.org/abs/2501.02955, Table 3).
- GameplayQA (9 multiplayer games, ACL 2026): Gemini 2.5 Pro is the best model at 71.3% overall,
  against 80.5% for humans. On action recognition it scores 69.1% against 80.0%, and on other
  agents' actions 65.6% (Tables 3 and 4). Fast shooters are the hardest (https://arxiv.org/html/2603.24329).
  These are multiple-choice questions about clips, not frame-accurate sequences, and even humans
  miss 20% of them.

A roll is a few frames of startup, and an R1 and a roll can sit a fraction of a second apart.
Sampling at 1-2 fps cannot place them. Video-LLMs fit the narrative layer ("he baited a roll then
punished it"), on top of a structured event list from a dedicated model (INFERRED).

**Dedicated models, and what they reach on fine-grained, fast actions:**
- FineGym (gymnastics): "every frame counts". TSN accuracy on Gym99 goes from 35.46% with 1 frame to
  78.82% with 12. Sub-action localization reaches only 9.6 average mAP, against 49.4 for whole
  actions (https://arxiv.org/abs/2004.06704, Tables 4 and 5).
- Temporal action segmentation, per-frame accuracy: MS-TCN 80.7% on 50Salads
  (https://arxiv.org/abs/1903.01945, Table 1). ASFormer 85.6% on 50Salads, 79.7% on GTEA and 73.5% on
  Breakfast (https://arxiv.org/abs/2110.08568, main comparison table).
- **Precise event spotting** (E2E-Spot, https://arxiv.org/abs/2207.10213, Table 2), mAP within d=1
  and d=2 frames, RGB only, 200MF model, "can be trained quickly on a single GPU": Tennis 96.1 /
  97.7, Figure Skating 81.0-85.1 / 93.5-95.7, FineDiving 68.4 / 85.3, FineGym 47.9 / 65.2. This task
  shape matches "the frame a roll or R1 starts" best. A game action has a fixed animation (no
  between-person variation in technique), which puts it nearer tennis than gymnastics (INFERRED).
- Video backbones are data-efficient: VideoMAE reaches 75.4% on Something-Something V2 (a
  motion-sensitive benchmark) and "impressive results on very small datasets (i.e., around 3k-4k
  videos)" without extra data (https://arxiv.org/abs/2203.12602).
- Pose-based: PoseConv3D reaches 93.7% on NTU60-XSub and is "more robust against pose estimation
  noises" (https://arxiv.org/abs/2104.13586). Off-the-shelf pose estimators are trained on real
  people. Armored characters with greatshields and capes are out of their distribution (INFERRED).
  The game knows each character's skeleton, so pose labels could be rendered too, but nothing
  exports them yet.

**Label vocabulary.** A runtime animation id encodes its TimeAct (TAE) file: `anim / ANIM_TAE_STRIDE`
gives the TAE, and skill clips live in TAE `600 + swordArtsTypeNew`
(`crates/er-duel-rules-core/src/player.rs`, `skill_clip`). Human labels such as "2H R1 #2", "roll"
or "backstep" are groups of animation ids. Building that grouping table from the TAE corpus is a
build task (`scripts/er-moveset-table-gen.py` and `scripts/er-mechanics-attacks.py` already resolve
weapon attacks to clips). "Hit" is a separate event: a hit-reaction animation on the victim plus an
HP drop.

## 5. The key angle: rendering our own labelled footage

### Literature on training from game-rendered labels

- **Playing for Data** (GTA V, https://arxiv.org/abs/1608.02192). Labelling from game metadata is
  "three order of magnitude" faster (7 s per image against 5,400 s for Cityscapes fine, Table 1).
  Game data plus one third of CamVid's real training set beats the full real set (CamVid experiment, Table 2).
- **PHAV** (procedural action videos from a game engine, https://arxiv.org/abs/1612.00881): 39,982
  synthetic videos in 35 categories. Mixing them with small real sets improves UCF101 and HMDB51.
- **Sims4Action** (https://arxiv.org/abs/2107.05617): an I3D model, Kinetics-pretrained, scores 89.06%
  trained and tested on The Sims 4 footage, and 22.75% when tested on real Toyota Smarthome video
  (Tables II and IV). This is the size of the gap when the target domain is real cameras on real
  people.
- **VPT** (Minecraft, https://arxiv.org/abs/2206.11795). The closest analogue to this proposal.
  Contractors played with keypresses logged. An inverse dynamics model (IDM) trained on 1,962 hours
  of that reaches "90.6% keypress accuracy and a 0.97 R2 for mouse movements" on held-out
  contractor data. "As few as 100 hours" gives "a fairly accurate IDM". The IDM then labelled about
  70k hours of web video. The IDM is non-causal: it sees past and future frames, which is what makes
  it data-efficient. VPT also trained a clean-frame filter on 8,800 crowd-labelled images, to drop
  footage with "image overlays (a logo/brand), text annotations, a picture-in-picture of the player".
  Caveat: the 90.6% is measured on contractor data. The paper reports no IDM accuracy on web video
  itself.
- **NitroGen** (NVIDIA, CVPR 2026, https://arxiv.org/abs/2601.02427). It reads gamepad state from
  on-screen input overlays in 40,000 hours of YouTube and Twitch, across more than 1,000 games. The
  reader was trained on 8M synthetic frames whose overlay "opacity, controller size, and video
  compression" were varied. It scores button accuracy 0.96 and joystick R2 0.84 against ground-truth
  inputs. This is the template for augmenting rendered frames until they look like uploads.

### What differs here (INFERRED, to be measured)

Unlike GTA-to-Cityscapes or Sims-to-real, **the target footage comes from the same renderer, the same
assets and the same animations**. The remaining gaps:
- camera distance and FOV settings, lock-on vs free camera;
- graphics presets, resolution, HDR, ray tracing, and players' visual mods (ReShade);
- YouTube re-encoding: AV1/VP9/H.264 at 3-7 Mbit/s for 1080-1440p60 (section 0);
- facecams, overlays and logos, edit cuts, zooms and slow motion;
- game patch version: animations and VFX change between patches;
- spell and weather effects occluding the characters.

Most of these can be put into the training data on purpose: re-encode through ffmpeg at YouTube
bitrates, randomize presets and camera, paste fake facecams, as NitroGen did with overlays. The gap
should be far smaller than Sims4Action's 89% -> 23%. That expectation is unmeasured, and the
experiment below measures it.

### Instrumentation this repo already has (cited) and what needs building

| need | exists | where |
|---|---|---|
| every player in the session, local and remote, each frame | yes | `crates/er-duel-rules/src/game.rs` walks `WorldChrMan::player_chr_set` in a `FrameBegin` task, read-only; a remote player is read once `PlayerGameData` is fully synced (state `0xF`) |
| each player's animation starts | yes | `crates/er-duel-rules-core/src/player.rs`, `anim_starts` over the 10-slot `CSChrTimeActModule` anim ring (catches repeats of the same animation); `crates/er-npc-possess/src/possess/game.rs`, `current_anim_frame` (id, local time, clip length); `crates/er-quickload/src/lib_parts/runtime_helpers.rs`, `observe_animation` (local player) |
| each player's equipment, including remote players | yes | `ChrAsm::equipment_param_ids` filled from packet 12 (weapons, Ashes of War, armor, talismans, tears); two-hand state and active slots from packet 13; documented in `crates/er-duel-rules-core/src/lib.rs`; slot layout in `crates/er-duel-rules/src/game.rs` (`SLOT_WEAPON_*`, `SLOT_ARMOR`, `SLOT_TALISMAN`); `ChrAsm` offsets pinned in `crates/er-loading-portrait-core/src/chr_asm_layout.rs` |
| buffs and greases | yes | packet 38 SpEffects applied to the remote `PlayerIns` (`crates/er-duel-rules-core/src/lib.rs`) |
| spells and projectiles by owner | yes | `bullets_by_owner` in `crates/er-duel-rules/src/game.rs` |
| locked-on target's HP, stance, stamina, statuses | yes | `crates/er-target-bars/src/lib.rs` (read-only `FrameBegin` reader) |
| hit events (who hit whom, which attack, which frame) | **build** | the PvP damage route is documented: resolved on the attacker's client, sent as `Packet15` (`crates/er-npc-possess/src/possess/netdamage.rs`). A per-frame hit log needs a hook on the damage module or an HP-delta logger |
| frame-exact alignment of video and game state | **partial** | constant-60 fps window recording with frame N = N/60 s exists (`scripts/record-er-boot-video.py`, `scripts/record-er-window-wf.py`, `wf-recorder -r 60 -D`). A per-frame game-frame counter written beside it, and a sync mark, need building |
| a second fighter whose gear we choose | yes, partly | c0000 companions dressed by `CharaInitParam` (`crates/er-npc-summons-core/src/dress.rs`); `er-npc-possess` requests animations by id or behavior name |
| driving our own character's combat inputs | **build** | `crates/er-input-harness` injects input at the stages the game reads (DInput `GetDeviceState` via the quickload export, pad virtual-key array), proven for menus. Combat input driving is not built |
| quick hook prototyping | yes | Frida through a Wine-side server (`docs/agents/frida.md`, `scripts/er-frida-up.py`); a plain `frida.attach()` crashes the bootstrapper |
| screen positions of the characters (bounding boxes) | **build** | needs camera matrix plus character position projected to screen. Nothing does it yet |

Two limits on where labelled footage can come from:
- This repo's runtime is offline or Seamless Co-op. `start_protected_game.exe` (EAC) is never
  launched (AGENTS.md). So labelled footage comes from Seamless sessions with real people, or from
  offline fights against dressed NPCs, never from vanilla online invasions like the sample video.
- NPC AI fights are not human PvP habits. The best labelled data is the user's own Seamless PvP with
  the logger on, which costs only play time (INFERRED).

## 6. Feasibility on this machine

Measured: `/opt/rocm/.info/version` is 7.2.4, `rocminfo` reports `gfx1030` "AMD Radeon RX 6900 XT",
no `torch` module, 62 GB RAM. FFmpeg 9.0.2 lists `vaapi`, `vulkan` and `amf` hwaccels.

- **AMD's position:** its Linux system-requirements page lists gfx1030 only for the Radeon PRO W6800
  and V620. "If a GPU is not listed on this table, it's not officially supported by AMD." The RX
  6900 XT is not listed
  (https://rocm.docs.amd.com/projects/install-on-linux/en/latest/reference/system-requirements.html).
  AMD's ROCm 7.12-preview PyTorch page offers wheel indexes for gfx950, gfx94X, gfx90a, gfx908,
  gfx120X, gfx110X, gfx1151 and gfx1150, with none for gfx103X
  (https://rocm.docs.amd.com/en/7.12.0-preview/rocm-for-ai/pytorch.html). An AMD article on PyTorch
  2.9 variant wheels reportedly lists gfx1030 for ROCm 6.3/6.4 environments. The fetch of that page
  timed out, so it is unverified.
- **Distro route:** Arch `extra/python-pytorch-opt-rocm` 2.15.0-1 exists (measured: `pacman -Si`).
  Its PKGBUILD builds for `PYTORCH_ROCM_ARCH="$(rocm-supported-gfx -e gfx950);gfx908;gfx90a"`
  (https://gitlab.archlinux.org/archlinux/packaging/packages/python-pytorch/-/raw/main/PKGBUILD).
  Whether that list includes gfx1030 was not resolved. The first step of the experiment settles it
  in one command: install, then run `torch.cuda.is_available()` and a matmul.
- **No-ROCm fallbacks:** whisper.cpp over Vulkan for ASR. Training is the part that needs PyTorch.
  If ROCm fails on gfx1030, a PyTorch build from source with `PYTORCH_ROCM_ARCH=gfx1030` is the
  remaining local route (AMD's PyTorch-on-ROCm install guide describes that variable, per a search excerpt of
  https://rocm.docs.amd.com/projects/install-on-linux/en/latest/install/3rd-party/pytorch-install.html;
  page not read). Rented GPU time is the other.
- **Model size against 16 GB VRAM:** E2E-Spot's RegNet-Y 200MF/800MF backbones are small and
  "trained quickly on a single GPU" (paper). VideoMAE ViT-B fine-tuning at 16 frames is heavier.
  Memory use is unmeasured on this card.

## Recommended architecture

One pipeline, each stage with its own labelled data and its evidence:

1. **Ingest.** `yt-dlp` at 1080p60 (avc1 or av01; 4.2 / 3.4 Mbit/s for this video). Keep 60 fps;
   FineGym and E2E-Spot both show precision collapses with sparse frames.
2. **Transcribe.** Whisper large-v3 through whisper.cpp (Vulkan), VAD on, initial prompt seeded with
   the item and skill names. Labels needed: none. Evaluation: hand-correct 5 minutes and compute
   WER. Evidence: Whisper Table 2 / Table 9 and the large-v3 card.
3. **Clean-frame and overlay filter.** A small image classifier with a facecam or overlay region
   mask, as VPT did. Labels: about 5-10k frames marked gameplay / gameplay+overlay / menu /
   non-game. VPT used 8,800. Rendered frames with pasted fake overlays bootstrap it.
4. **Encounter segmentation.** Scene cuts (`scdet`), plus OCR of the fixed banners in section 2, plus
   a per-frame "engaged" classifier (MS-TCN/ASFormer head on frame features). The classifier trains
   on rendered sessions, where "engaged" comes from runtime state (distance between players,
   attack or defense animations). Evaluation: start and end of every fight hand-marked in about 10
   YouTube videos.
5. **Character detection and tracking.** Detector trained on rendered frames whose boxes come from
   projected character positions (to build). INFERRED: the recording player sits near screen center
   in third person, and the opponent is the other tracked character.
6. **Action spotting (the core).** E2E-Spot-style model on each tracked character's crop at 60 fps.
   Output: frame-level starts of a fixed vocabulary (roll, backstep, 1H R1 n, 2H R1 n, R2,
   charged R2, running and jumping attacks, skill, guard counter, spell, item use, hit reaction).
   Labels: `anim_starts` events from the runtime, mapped to the vocabulary, frame-aligned to the
   recording. Amount: VPT's curve suggests tens to hundreds of hours. A narrower vocabulary than
   Minecraft's full keyboard may need less (INFERRED). Start with 2-5 hours (430k-1.08M frames) and
   grow only if the curve says so. Evidence: E2E-Spot Table 2, VPT Section 4.1, FineGym Table 5.
7. **Hits.** Victim hit-reaction animation plus HP-bar drop. Labels from the hit logger to be built.
8. **Gear.** Retrieval on the character crops against the rendered catalog (section 3), constrained
   by the moveset from stage 6. Labels: rendered catalog plus `ChrAsm` ids from live sessions.
   Evidence: fine-grained benchmarks reach about 91% on clean photos (TransFG). On this domain,
   unmeasured.
9. **Narrative (optional).** A video-LLM or text LLM over the structured event list and transcript.
   It never produces the frame-level events (MotionBench, GameplayQA, Gemini 1 fps).

### What is uncertain

- How well rendered-to-YouTube transfer works for stage 6. This decides the project, and no
  literature covers it for a same-renderer game.
- Whether ROCm PyTorch runs on gfx1030 here.
- How many labelled hours stage 6 needs.
- Visual near-duplicates in gear. Some items may only ever be identifiable as a group.
- Remote-player animation as replicated by the network. The runtime labels for a remote opponent
  are what our client played, which may lag or skip frames compared with what the remote client
  played (INFERRED). The video shows our client's rendering too, so labels and pixels should agree.
- Patch drift. Old YouTube footage plays older animations.

## Cheapest experiment that shows whether action spotting works

Goal: measure rendered -> YouTube transfer on a deliberately tiny vocabulary before building anything
large.

1. **Torch check** (minutes): install a ROCm PyTorch, run one matmul on gfx1030. If it fails, use
   the source build or rented GPU time, and change nothing else.
2. **Logger:** a read-only `FrameBegin` task (reuse `er-duel-rules`' player walk and `anim_starts`)
   that writes, per game frame, a frame counter plus each player's new animation ids, and puts a sync
   mark on screen at recording start. Record the window at constant 60 fps. Collect about 60 minutes
   of Seamless PvP or offline fights against a dressed c0000 companion.
3. **Vocabulary of 5:** roll, backstep, 1H R1, 2H R1, background. Map animation ids to these by TAE
   group.
4. **Test sets:**
   - (a) 10 held-out minutes of our own rendered footage;
   - (b) the same 10 minutes re-encoded with ffmpeg to AV1 at about 3.4 Mbit/s 1080p60, with a pasted
     facecam box;
   - (c) about 10 minutes of other creators' YouTube PvP, start frames of the 4 actions marked by
     hand. **The user or a hired annotator has to do this labelling.** Under the no-image-reading
     directive the agent does not look at frames.
5. **Train** E2E-Spot (RegNet-Y 200MF + GRU, the paper's default) on the rendered footage. Report
   mAP within +-1 and +-2 frames on (a), (b) and (c).

Reading the result: (a) high and (c) low means the domain gap is the problem, and augmentation
(NitroGen-style) is the next lever. (a) low means the task or the labels are the problem, and no
amount of YouTube changes that. (c) within reach of (a) means the architecture above is worth
building. The pass threshold is the user's call. For comparison, E2E-Spot's d=2 mAP is 97.7 on
tennis and 65.2 on FineGym.
