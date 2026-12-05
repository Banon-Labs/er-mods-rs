# Script deletion and consolidation plan

Generated 2026-12-05 from a read-only workflow over every tracked `.py`/`.sh` file (994). Each script was
classified with its callers cited, every delete or merge proposal was given to a skeptic told to refute it,
the merge families were deduplicated into consolidation groups, and a critic checked the result. The
critic's corrections are applied below. Nothing here has been changed in the tree yet.

| Verdict | Scripts | Lines |
|---|---|---|
| delete | 189 | 33225 |
| merge | 170 | 33767 |
| keep | 635 | 321245 |

Skeptics overturned 50 of the first-pass proposals.

## Order of work

1. Delete the high-confidence dead scripts that have no caller to edit (the first table below).
2. Delete the scripts whose removal needs a gate, allowlist, baseline or doc edited in the same change.
3. Consolidation groups in the order given, one PR each, lowest risk first. Groups 34 and 38-42, 44, 51
   and 54 touch Stop guards, push authorization or many check.sh gates: each needs its signal tests and
   the stop-guard suite green before its push.
4. Recheck the medium and low confidence deletes one family at a time.

## 1. Deletes with nothing to edit alongside

### high confidence (53)

| Script | Lines | Last touch | Why |
|---|---|---|---|
| `.auto/scratch-jsm/analyze.py` | 121 | 2026-07-28 | A single dated RE probe whose finding is already recorded in bd memory nowloading-gfx-display-list-zorder-2026-07-05, and that memory names it only as an artifact. Nothing references it: the only hit is .gitignore:72,... |
| `.cupcake/signals/workspace_build_running.sh` | 47 | 2026-09-16 | Its only named consumer, .cupcake/policies/claude/block_measurement_during_build.rego, does not exist and never did: `git log --all` on that path returns nothing, and `git log --all -S workspace_build_running` shows o... |
| `scripts/aip-underfloor-audit.py` | 511 | 2026-10-01 | Superseded: scripts/collision-column-audit.py:4-8 says it replaces this audit, after both of this audit's under-floor-no-catch verdicts tested live came back false positives (2026-09-21). Its only reference is that se... |
| `scripts/analyze-core-contention.py` | 111 | 2026-09-07 | One-off dated probe. bd memory LOBOTOMIZE-single-core-contention-is-a-nothingburger-tune-early-semaphores-2026-07-22 records the answer. The two crate references are comments listing field readers, which need updating... |
| `scripts/aob-scan-both-images.py` | 68 | 2026-09-07 | docs/plans/retire-old-re-inputs.md:36-50 lists it among the 1.16.2-to-1.17.0 migration scripts that answer a closed question, separate from the five generic ones the plan says to keep |
| `scripts/build-callgraph-from-ghidra-funcs.py` | 161 | 2026-09-07 | The retire plan lists it as a closed 1.17.0 migration script. Its consumer, pair-by-callgraph-topology-1162-1170.py, no longer exists (last touched in the 2026-10-23 deletion). The result is recorded in bd memory call... |
| `scripts/capture-er-window-fullres.py` | 112 | 2026-09-07 | Near-duplicate of capture-er-window.py: both define hypr_clients, find a window, check problems and write a summary. The only difference is no downscale. Its only caller is being deleted. Make it a --full-res flag on ... |
| `scripts/check-refactor-equivalence.py` | 588 | 2026-11-26 | No references anywhere: check.sh, hooks, CI, cupcake, docs, skills, other scripts and Elden profiles all lack it. The bd memory dormant-gate-sweep-2026-08-31 records that its mismatches were the intended address repoi... |
| `scripts/classify-arxan-witness.py` | 116 | 2026-09-07 | The retire plan lists it as a closed 1.16.2-to-1.17.0 migration script. It also has its own .pdata parsing. |
| `scripts/er-mechanics-ash-interrupt-report.py` | 100 | 2026-10-22 | No callers, docs or memories. It is a single-change comparison report. It re-applies combo-loadout's blacklist, off-stat and dominance filters by hand (docstring lines 5-8), so it drifts from the plan as combo-loadout... |
| `scripts/er-mechanics-r1-vs-ash.py` | 130 | 2026-10-13 | Only mention is prose in er-mechanics-2h-setup-rank.py:20 (itself referenced nowhere); no loader, doc, memory. A thin composition of er-mechanics-ash-table and er-mechanics-ash-stats written for one Shamshir question. |
| `scripts/er-mechanics-reacted-interrupt.py` | 191 | 2026-10-13 | Zero references anywhere, no bd memory; a single-question probe (Blood Tax / Dueling Shield) that reuses er-mechanics-interrupt PoolRows and er-mechanics-ashes. The interrupt matrix covers the general job. |
| `scripts/er-mechanics-stat-gear-unlocks.py` | 162 | 2026-10-13 | Zero references, no memory; a one-off question for one build id (b495a31a5249be in its usage). |
| `scripts/er-moveset-join.py` | 141 | 2026-09-07 | er-moveset-table-gen.py replaced it. That script loads the same three modules (:72-74 vs this file's :22-24) and does the corrected join (TAE owner by behaviorVariationId). er-moveset-probe.py is now the per-creature ... |
| `scripts/ersc_pe.py` | 166 | 2026-09-07 | No importer; every 'ersc_pe' hit is ersc_pe_refute or its own docstring. It is an 08-13 module superseded by locate-ersc-entry-points.Pe/ersc-disas.py. |
| `scripts/ersc_pe_refute.py` | 102 | 2026-09-07 | Its only importers are the other two refute scripts, which are also deleted in this proposal. |
| `scripts/ersc_scan_refute.py` | 109 | 2026-09-07 | No caller; a one-off refute pass from 2026-08-13. ersc-xrefs/ersc-disas cover xrefs. |
| `scripts/find-1170-vtable-by-rtti.py` | 97 | 2026-10-23 | docs/plans/retire-old-re-inputs.md:39,50 classes it as answering a closed 1.17.0 question. find-vtable-rva.py and er-rtti-map.py do RTTI-to-vtable lookup on the current image. |
| `scripts/find-bytes-1170.py` | 54 | 2026-08-30 | Superseded by scripts/find-deobf-bytes.py, which does the same masked search on any image (ER_DEOBF_BIN). The retire plan lists it as answering a closed 1.17.0 question. |
| `scripts/frida-nudge.py` | 144 | 2026-09-07 | A one-off experiment from 2026-07-23, recorded in bd RE-frida-rank1-loading-cover-write-4-candidates-falsified-2026-07-23. Its documented invocation needs WSL, which this host no longer has. Delete scripts/frida-nudge... |
| `scripts/frida-steam-matchmaking-trace.py` | 270 | 2026-09-07 | The approach was refuted: bd seamless-bypasses-steam-flat-api-hook-the-vtable-2026-08-04 records zero flat-export calls across a full invasion, and the vtable tracer replaced it. Point er-stale-run-sentinel.sh:1062 at... |
| `scripts/frida/hud-arts-chain.py` | 238 | 2026-10-23 | Single dated diagnostic whose finding (icon lives on EquipParamGem, SwordArtsParam+0x1A is 0) is recorded at hud_badge.rs:433-437. The comment can keep citing it through git history. |
| `scripts/gfx-abc-dump.py` | 227 | 2026-07-04 | No reference anywhere since 2026-07-04. gfx_display_list.py and the er-gfx crate cover the structural dump without FFDec. |
| `scripts/ghidra-mcp.py` | 74 | 2026-09-07 | Nothing references it. Its default bridge, ~/projects/ghidra-mcp-13bm/mcp-bridge/mcp_bridge, does not exist (checked), and the ghidra MCP is registered as session tools. Only July 2026 memories mention it. |
| `scripts/gs-displace-proto.py` | 530 | 2026-10-15 | Its own docstring says 'Evaluation only'. The plan it fed rejected the geometry-shader approach in its section 1 table, pointing to section 14, and chose DXIL vertex-shader patching instead. |
| `scripts/invasion-dwell-verdict.py` | 331 | 2026-11-29 | No caller. The finding is recorded in bd ersc-retry-is-15s-wall-clock-not-frame-counter-2026-08-06, which also says the script attributes each dwell to the wrong state, because it groups by destination rather than sou... |
| `scripts/join-npc-netsync-proof.py` | 192 | 2026-09-18 | No crate contains npc_netsync or npc-netsync any more (git grep over crates/ is empty), and its only caller has no references either. Delete it together with scripts/run-npc-netsync-proof-attach.py. |
| `scripts/npcparam-fp-stamina-census.py` | 365 | 2026-09-07 | A one-off question, answered in bd creatures-have-zero-fp-and-flat-50-stamina-hud-rule-2026-09-01. scripts/dump-param-rows.py generalised its param-row stage to any param (`dump-param-rows.py NpcParam ...`). Fix the d... |
| `scripts/package_mushroom_man_release.py` | 136 | 2026-07-21 | No reference anywhere. It is superseded: .github/workflows/release.yml:136-173 ships mushroom-man-builder.exe because the model content cannot ship, and tools/mushroom-man-builder writes the package and profile itself. |
| `scripts/pdata-lookup-1162-1170.py` | 104 | 2026-09-07 | Superseded by classify-entry-kind.py (ENTRY/MID/LEAF/CHAINED on the 2.7.2.0 image). It hard-codes the retired 1162/1170 pair, and the plan calls it closed work. |
| `scripts/re117_container_scan.py` | 68 | 2026-09-07 | Hard-codes the retired 1162/1170 images. The retirement plan lists it as answering a closed 1.17.0 question. No caller and no memory. |
| `scripts/re117_module_field_scan.py` | 92 | 2026-09-01 | Closed 1.17.0 question per the retirement plan. The crate comment cites it only as corroboration for 1.16.2/1.17, so repoint or drop that line. |
| `scripts/re117_pair.py` | 28 | 2026-09-01 | A 28-line scratch tool on the retired image pair. compare-fn-shape.py --show does the same on the current pair. |
| `scripts/refs-to-va-1162-1170.py` | 119 | 2026-10-23 | Closed 1.17.0 work per the retirement plan. scripts/refscan-deobf.py does the same scan (E8/E9 rel32 plus 8-byte pointers) on any image via --img. |
| `scripts/rtti-classmap-both.py` | 301 | 2026-09-07 | docs/plans/retire-old-re-inputs.md:30-50 lists it among the 1.16.2->1.17.0 migration scripts that 'answer a question about 1.17.0 that is closed'. Its only code consumer is suggest-autoload-object-classes.py, which ha... |
| `scripts/rtti-vtable-identity-1170.py` | 135 | 2026-09-07 | Its only mention is the retire plan, which lists it as a closed 1.17.0-migration script. The address carry was deleted 2026-10-23. |
| `scripts/run-detached.sh` | 20 | 2026-09-07 | No tracked reference, memory pointer or agent run. It is superseded by the harness's run_in_background, which AGENTS.md prescribes for long commands. |
| `scripts/run-golden-mount-trace.sh` | 292 | 2026-12-04 | A dated single-question RE probe whose result the 2026-06-22 memory records. Its RVA is a pre-2.7.2.0 address, and nothing calls it. The 2026-12-04 touch was the CPU-affinity sweep ba59a308. |
| `scripts/run-title-rebuild-ab.sh` | 50 | 2026-09-07 | A dated A/B experiment (bd decoupled-diagnostics-architecture-buildplan-2026-07-24) with no caller, memory pointer or agent run. |
| `scripts/scan_disp.py` | 55 | 2026-06-19 | No reference, and it cannot run: it imports static_re_export from .auto/, which does not exist (only .rego/.sh/.json files are tracked there). |
| `scripts/score-claims-run.py` | 170 | 2026-09-07 | No code or doc reference. It was written for the single claims76 settlement run, which bd claims76-product-settlement-run-2026-08-31 records. |
| `scripts/sq-repro-selfdrive-monitor.py` | 288 | 2026-09-07 | No reference. It is a one-off 2026-07 repro launcher superseded by er-run-branch.py and er-teardown.py. Deleting it leaves semaphore_watchdog.py with no consumer. |
| `scripts/test-multi-load-proof-monitor.py` | 129 | 2026-09-07 | Nothing references it: no check.sh line, tsv row, doc, skill or bd memory. Both of its inputs are gone or unreachable: target/product-runtime-manual/frozen-reload-20260718-143500/telemetry.json is absent, and so is th... |
| `scripts/vanilla-control-probe.py` | 117 | 2026-09-07 | Its only reference is an exemption entry. It was a one-off A/B probe; remove check-no-timeouts.py:36 with it. |
| `scripts/vs-patch/review_census.py` | 116 | 2026-10-15 | One-off adversarial review of 2026-10-15; plan line 543 records its outcome ('Decisions are unchanged') and its outputs live in a session scratchpad. No executable caller. |
| `scripts/vs-patch/review_groups.py` | 68 | 2026-10-15 | Same one-off review set; finding recorded in the plan. |
| `scripts/vs-patch/review_invariant.py` | 78 | 2026-10-15 | One-off review; the measured fact is written into plan line 144. |
| `scripts/vs-patch/review_ir.py` | 118 | 2026-10-15 | One-off review; it also re-implements pos_slice.py's metadata()/signatures() parsers. |
| `scripts/vs-patch/review_linkage.py` | 105 | 2026-10-15 | One-off review; it duplicates review_census.py's parts() container parser. |
| `scripts/vs-patch/review_sign.py` | 86 | 2026-10-15 | One-off review; result recorded at plan line 60. |
| `scripts/vs-patch/review_spirv_time.py` | 63 | 2026-10-15 | One-off review; vsplice_sweep --timing now measures timing (item 10). |
| `scripts/watch-capture-extract.sh` | 33 | 2026-08-26 | No reference, and it hard-codes /home/banon. kitty-tail-bg and kitty-tail-task.py --split (the tail-build-task skill) now do this job. |
| `scripts/y22i_bounded_probe.py` | 146 | 2026-09-07 | No reference. It is a one-off y22i Windows probe from 2026-07-15, and that validation is recorded as blocked (bd y22i-vm-validation-blocked-warp-render-wall). |

### medium confidence (101)

| Script | Lines | Last touch | Why |
|---|---|---|---|
| `scripts/analyze-rdc.py` | 109 | 2026-09-07 | No tracked caller. docs/goals/switch-reload-framerate-parity-acceptance.md:131 calls RenderDoc a verified dead end for the active goal. It is configured for the retired Windows/WSL path (C:/temp/rdc-analyze.json). Its... |
| `scripts/analyze-title-binding-stream.py` | 136 | 2026-09-07 | Half of a dated July A/B experiment. Its only caller, scripts/run-title-rebuild-ab.sh, is referenced by no tracked file (git grep) and should be deleted in the same change. Update the crate comment. |
| `scripts/armament-icon-resolution-census.py` | 158 | 2026-09-07 | No tracked reference and no bd memory names it. It is a one-off table of a divergence it was written to show (docstring). |
| `scripts/audit-const-mechanism-claims.py` | 189 | 2026-09-07 | No tracked reference outside the file itself, no bd memory names it, and no agent ran it since 2026-11-07. It depends on the 1.16.2 Ghidra bridge, which docs/plans/retire-old-re-inputs.md:22 plans to retire. |
| `scripts/autoload-picker-fallback-verdict.py` | 433 | 2026-11-29 | No tracked reference. It is a dated verdict for a 2026-08-26 feature run, recorded in bd memory seamless-boot-accepts-sl2-while-game-opens-blank-co2-2026-08-26. |
| `scripts/build-me3-poc-package.sh` | 337 | 2026-10-15 | No tracked reference. The user deliverable is now built by build-installer-release.py (run by check.sh) and build-user-release-package.py (checked by check-user-release-package.py). The artifact-redirect audit finds i... |
| `scripts/capture-er-at-marker.sh` | 84 | 2026-09-07 | No tracked reference. It does its own teardown with pkill/pgrep (lines 26-35) instead of er-teardown.py, and it is the only caller of capture-er-window-fullres.py. |
| `scripts/capture-er-window-loop.sh` | 72 | 2026-09-07 | No tracked reference. It requires focusHistoryID==0, the focus-dependent gate that capture-er-window.py and bd memory teardown-screenshots-mandatory-focus-independent-2026-06-27 replaced. It reimplements the same Hypr... |
| `scripts/chr-flver-bbox-census.py` | 141 | 2026-09-03 | Its header calls it a one-off measurement script. The finding is recorded in geometry.rs:64-65 and bd memory possession-camera-framing-solve-2026-09-02. It hard-codes /home/banon/er-extract (the header). |
| `scripts/chr-hitheight-bbox-ratio.py` | 174 | 2026-09-07 | The second half of the same one-off. The ratio result is written in geometry.rs:65. |
| `scripts/closure-sync.py` | 83 | 2026-09-07 | No tracked reference and no bd memory. It served a workflow for landing an uncommitted pile, which the current worktree and commit-authorization flow in AGENTS.md replaces. It runs git checkout/clean on its target. |
| `scripts/er-behbnd-corpus-sweep.py` | 69 | 2026-09-01 | No caller. The finding is recorded in bd behbnd-event-names-w-attack-w-event-alias-anim-id-2026-09-01 (identity rule). It is a dated single-question sweep on attack-map.Graph. |
| `scripts/er-behbnd-events.py` | 101 | 2026-09-07 | No caller. Its eventNames read (+0x18 of hkbBehaviorGraphStringData) is re-implemented exactly in er-behbnd-attack-map.py Graph.__init__, and er-behbnd-tree.py reads variableNames (+0x38). Its --corpus mode duplicates... |
| `scripts/er-builds-trade-dig.py` | 196 | 2026-10-06 | One-off dig. Its docstring calls it an impact estimate, and memory trade-value-and-punish-pricing-dig-2026-10-01 describes it as an untracked dig script. The result is written into exchange.md:108, and the --trades pr... |
| `scripts/er-cancel-stuck-search.py` | 136 | 2026-12-02 | No caller in the repo, ~/Elden, skills, settings or bd memories. It was written for run br-20260917-234208-1e25. The 2026-12-02 touch (180ec629) was a mechanical frida-gate sweep, not use. It re-implements the remote-... |
| `scripts/er-closure-chain-stability.py` | 102 | 2026-09-17 | A single dated RE probe (run br-20260917-025609-d24a). Its conclusion is in the session_scan.rs comment, which is the only reference, and it has no memory. It also hand-rolls the remote eldenring.exe attach. |
| `scripts/er-drive-to-continue.sh` | 306 | 2026-11-29 | No caller, doc or memory. The profile it requires, ~/Elden/quit-rows-harness.me3, does not exist. It was written for the 2026-07-22 'agent drives every input' order, which the user removed on 2026-09-23. The 2026-11-2... |
| `scripts/er-fd-trace.py` | 286 | 2026-10-01 | Nothing runs it. The three hits are policy-test fixtures that only quote the command as text, so deleting the file breaks none of them. No docs/agents page, skill or bd memory points at it, and it is a one-off diagnos... |
| `scripts/er-frida-scan-vtable.py` | 112 | 2026-09-09 | No reference anywhere in the repo, the skills, the me3 profiles or bd memories. It is a single dated stall probe whose finding sits in docs/recon/boot-stall-1171-2026-09-09. |
| `scripts/er-grass-model-colors.py` | 174 | 2026-10-21 | No reference in the repo, skills, profiles or bd memories. It is a one-off flower-vs-grass measurement from the 2026-10-21 grass work. |
| `scripts/er-handoff-trace.py` | 178 | 2026-10-27 | A single dated probe (2026-09-16), with its result already in bd memory. Its Steam-query counter is the oracle that memory steam-lobby-exports-are-the-wrong-oracle-for-a-seamless-invasion-2026-09-16 retired. The 2026-... |
| `scripts/er-hitbox-angles.py` | 103 | 2026-10-01 | No reference in the repo, docs, skills or bd memories. It is a thin printer over er-mechanics-reach._capsule_points. If the view is still wanted, it belongs as a flag on er-mechanics-reach.py. |
| `scripts/er-invade-proof.py` | 297 | 2026-12-02 | bd memory steam-lobby-exports-are-the-wrong-oracle-for-a-seamless-invasion-2026-09-16 calls its NOT PROVEN verdict 'unsound on this target' and says to use er-invasion-landed's readings instead. Nothing references it.... |
| `scripts/er-launch-check.py` | 125 | 2026-10-02 | Only the changelog names it. AGENTS.md has agents confirm a DLL came up through scripts/er-run-branch.py, which waits on the DLL's own log line (--stamp-only, er-run-branch.py:49/:1456), and that covers the same quest... |
| `scripts/er-mechanics-2h-setup-rank.py` | 227 | 2026-12-02 | Nothing calls it (git grep for both spellings found no hits, and there are no bd memories or issues). Its own docstring (line 20) says each ash is scored 'as er-mechanics-r1-vs-ash.py scores one'. Both scripts compute... |
| `scripts/er-mechanics-ash-builds.py` | 210 | 2026-10-14 | No callers, docs, memories or issues. The 'page' its docstring writes for does not exist in the repo. It is a loop of er-mechanics-ash-stats.optimal over ar-export.ash_options. The ash ranking the user settled on is e... |
| `scripts/er-mechanics-ash-mount-rank.py` | 174 | 2026-10-23 | No callers, docs, memories or issues. It is a one-weapon investigation. The last touch was the repo-wide rva refactor, not use. Mount counts come from AshTables.can_mount, which er-mechanics-ashes.py already provides. |
| `scripts/er-mechanics-buff-dominance.py` | 227 | 2026-10-13 | No callers, docs, memories or issues. Its only commit is the bulk 2026-10-13 import. No other script or doc carries its dominance result (git grep -i dominat over buffs.py, buffs.md, er-builds-pvp.py and er-weapon-bui... |
| `scripts/er-mechanics-build-spread.py` | 218 | 2026-10-20 | Nothing runs or imports it. er-weapon-build's kit_spread/joint_pick now chooses the stats with the same 'breadth' idea: a class's best weapon at the spread over the class's best, averaged over classes, as the kit's sh... |
| `scripts/er-mechanics-effect-embed.py` | 183 | 2026-10-02 | No callers, docs, memories or issues, and no mention of 'effect embed' anywhere else in the repo. It is a standalone query tool from 2026-10-02. gear-synergy and talismans cover the gear-selection path that is live. |
| `scripts/er-mechanics-move-feint-report.py` | 156 | 2026-10-22 | git grep finds no reference to it anywhere (scripts, docs, .cupcake, crates), no bd memory; a one-off report over er-mechanics-class-roles terms added in b942f88c. If still wanted it belongs as a report flag of er-mec... |
| `scripts/er-mechanics-swap-windows.py` | 72 | 2026-10-13 | Only mention is a provenance comment at scripts/er-mechanics-combo-loadout.py:160 recording the number it produced; written to answer one question. Update that comment to cite the clips, not the script. |
| `scripts/er-mechanics-talisman-usage-corr.py` | 333 | 2026-10-04 | Zero references, no doc, no memory; a 2026-10-04 study that consumes talisman-affinity --json output. |
| `scripts/er-mechanics-weapon-flex.py` | 170 | 2026-10-22 | Only mention is a comment at scripts/er-mechanics-weapon-embed.py:540 ('as er-mechanics-weapon-flex.py does'); no loader, doc or memory. One-off flex.json report. |
| `scripts/er-mechanics-weapon-recovery.py` | 109 | 2026-10-13 | No loader anywhere. docs/er-mechanics/weapon-embedding.md:68 claims weapon-embed uses it, but weapon-embed loads moveset-sweep (:102), not this file, so the doc line is stale and should be fixed in the same change. It... |
| `scripts/er-msb-assembly-check.py` | 81 | 2026-10-17 | A one-off measurement. Its answer (the sign) is already coded into scripts/blender/assemble-msb-building.py. Nothing runs it and no doc or memory points at it. |
| `scripts/er-pad-reaches.py` | 93 | 2026-09-16 | A one-off measurement whose result (31 polls, 20 received) is recorded in driver.md:38 and bd memory. Nothing calls it. |
| `scripts/er-run-default-save.sh` | 121 | 2026-11-26 | No caller, doc, skill or bd memory. Its stated reason ('er-run-branch.py ... cannot launch the default save', lines 10-12) no longer holds: er-run-branch.py now has --default-save (er-run-branch.py:45, 832, 1005) with... |
| `scripts/er-run-with-frida.sh` | 94 | 2026-09-08 | No caller, doc, skill or bd memory; single commit 392b4b3c. It is a thin wrapper chaining er-run-branch.py and er-frida-up.py, and it parses the run id from launcher stdout. |
| `scripts/er-ship.sh` | 122 | 2026-11-29 | Both references are prose (a printf hint and a docstring), not invocations. It is superseded: run stamping is `er-run-branch.py --stamp-only` (check-runtime-evidence.sh:497), and staleness is judged by er-runtime-evid... |
| `scripts/er-speedtree-flver-scan.py` | 46 | 2026-10-17 | No caller, doc or bd memory; a one-off 46-line scan from the 6418867d asset-tooling commit. docs/recon/er-asset-catalog.xml already lists materials per asset. |
| `scripts/er-tae-idspace-sweep.py` | 207 | 2026-09-07 | One-off 2026-09-02 runtime probe for er-npc-possess. Its findings are recorded in bd npc-possess-runtime-taeid-is-not-the-table-animid-2026-09-02 and er-tae-idspace-sweep-chr-arg-bare-digits-...-2026-09-02. No caller. |
| `scripts/er-use-finger.py` | 99 | 2026-09-16 | Superseded by scripts/er-drive-item.py (2026-11-29), which uses a goods item with no repo DLL. Its own docstring cites the 2026-09-16 directive not to drive experiments through er_invasion_warp.dll. No caller, doc or ... |
| `scripts/er-voidtech-report.py` | 72 | 2026-10-13 | One-off report for the 2026-10-13 lab experiment (single commit 4c27ac98). Void tech has since been implemented in crates/er-npc-summons-core/src/void_tech.rs with the measurements cited there. No caller, doc or memory. |
| `scripts/er-watch-lobby-filters.py` | 93 | 2026-10-21 | Superseded by er-watch-seamless-search.py (2026-12-02), which does the same job (filters per RequestLobbyList, plus the host's published keys) through the maintained frida/seamless-search-filters.js. This one hard-cod... |
| `scripts/ersc-mutex-map.py` | 227 | 2026-10-27 | One-off 2026-09-08 investigation whose finding is recorded in bd session-guard-14c-is-stdmutex-count-and-osm-is-probably-wrong-2026-09-08. No live caller; the cupcake fixture only quotes a command string. |
| `scripts/ersc-osm-tagscan.py` | 294 | 2026-11-26 | Written on 2026-09-08 to test one question before building it into the DLL. The DLL now has session_scan::cached_scan_for_session (crates/er-invasion-warp/src/local_invasion_filter.rs:106). No caller, doc or memory na... |
| `scripts/find-identifier.py` | 77 | 2026-09-07 | Superseded: `git grep -n -w <ident>` is guard-allowed and reads real bytes, and find-dead-items.py does the repo-wide consumer count itself. No doc, skill or memory points to it as the current way, and no agent ran it... |
| `scripts/find-menu-event-id-callers.py` | 108 | 2026-10-23 | A single-question RE probe from 2026-09-05. Its finding is recorded in the bd memory. Nothing calls it and no doc points to it as a tool. |
| `scripts/frida-hunt-drive-query.py` | 423 | 2026-11-29 | A one-off question probe with no caller, doc or memory pointer. Remove its check-no-timeouts.py allowlist entry in the same change. |
| `scripts/frida-invasion-mechanism-trace.py` | 897 | 2026-11-29 | One-off 'decide in one invasion' experiment. No caller, doc or memory pointer; the only memory hit is the rename list. |
| `scripts/frida-lobby-watch-members.py` | 250 | 2026-09-07 | Nothing runs it. It uses the retired gadget-as-me3-native attach; docs/agents/frida.md now sends live work through er-frida-up.py and er-frida-watch.py with scripts/frida/*.js agents. It is a single-question RE probe ... |
| `scripts/frida-session-lobby-fields.py` | 262 | 2026-11-29 | Nothing references it: no repo file, launcher, settings file or memory beyond a bulk rename list. It was a one-off offset hunt from 2026-08-06 over the gadget attach path. |
| `scripts/frida-steam-lobby-keys.py` | 295 | 2026-09-07 | Nothing runs it. scripts/frida/lobby-key-watch.js and scripts/frida/seamless-search-filters.js cover the same lobby-key and filter capture on the supported er-frida-watch path. The readCString lesson is kept in bd fri... |
| `scripts/frida/badge-scale.py` | 108 | 2026-11-26 | A tuning loop whose result is settled: the badge size is now derived in crates/er-gfx/src/arts_badge.rs:60,782 (BADGE_RENDER_PX * attr_scale). Nothing runs it. The two mentions are prose examples of the gadget mechani... |
| `scripts/gate-quickload-quit-rows-deadcode.py` | 141 | 2026-11-29 | The migration it performed is done: er-quickload/Cargo.toml:48 already defines the quit-rows feature and its gates. Nothing runs it, and its hard-coded --features line has already broken once, per bd boot-flow-on-er-s... |
| `scripts/gpu-oracle-delta.py` | 207 | 2026-09-07 | No reference. docs/goals/switch-reload-framerate-parity-acceptance.md does not name it, and the goals docs point at analyze-reload-fps-oracle-diff.py instead. The 2026-07-23 result is in bd step4-D_mod-framems-plus29m... |
| `scripts/launch-better-refills-user-qa.sh` | 341 | 2026-12-04 | Nothing references it. bd better-refills-qa-launcher-calls-undefined-me3-to-host-path-2026-09-14 recorded it broken on main. The supported launcher is `scripts/er-run-branch.py --with <package>`, per AGENTS.md and doc... |
| `scripts/launch-vanilla-offline.sh` | 62 | 2026-09-07 | No caller. The experiment's result is in bd er-window-offscreen-is-vanilla-detached-launch-not-dll-2026-06-28. Its teardown mode kills eldenring.exe outside er-teardown.py. |
| `scripts/me3_live_launch.py` | 439 | 2026-12-04 | Nothing executes it. bd step3-manual-run-exonerates-fabricated-input-2026-07-17 called it the canonical launcher in July, but docs/agents and AGENTS.md now name scripts/er-run-branch.py, which also does the provenance... |
| `scripts/multi-load-proof-monitor.py` | 523 | 2026-10-23 | docs/goals/repeatable-multi-save-load-acceptance.md no longer names it; it points at er-run-branch.py, check-world-lost.py and analyze-reload-fps-oracle-diff.py. Only memories dated 2026-07-18 mention it. Delete scrip... |
| `scripts/opa-query.sh` | 18 | 2026-11-30 | Nothing calls it. scripts/check-stages.py:25 and scripts/ci-gate-portability.py:7 name it only as the history example of a script check.sh's shellcheck list missed. The guard it works around is not in .cupcake/policie... |
| `scripts/open-draft-prs.sh` | 190 | 2026-11-29 | No reference anywhere in the repo, docs, skills, Elden profiles or bd memories. It came in with the menus-and-saves plan (fae3fb5a), and bb41d002 (2026-11-29) deleted that plan. AGENTS.md now hands pushes over as one ... |
| `scripts/oracle-compare.py` | 205 | 2026-09-07 | No caller. scripts/run-vanilla-reload-agentdriven.sh:15 and the oracle-store.py and oracle-steadystate-diff.py docstrings mention it only in comments. Its imprint input came from scripts/oracle-imprint.py, which 48816... |
| `scripts/oracle-steadystate-diff.py` | 312 | 2026-09-07 | No caller. The only reference is a comment at scripts/run-vanilla-reload-agentdriven.sh:14. bd memories cite it only for the Milestone-1 results of 2026-07-23. Splitting by oracle_current_load_epoch with a settle coun... |
| `scripts/oracle-store.py` | 226 | 2026-09-07 | No caller. Its producer, oracle-imprint.py, was deleted in 4881684e (2026-09-05). Its only consumer is oracle-compare.py, which is also unreferenced. |
| `scripts/oracle-verdict.py` | 205 | 2026-09-07 | Not called by any script, hook, doc or skill. bd memory USER-load2-...-2026-07-21 is history, not a current entry point. It also re-implements load_rows, which oracle_common.py and four other scripts carry too. |
| `scripts/oracle_common.py` | 92 | 2026-09-07 | All three importers are unreferenced, and autoload-picker-fallback-verdict.py has no reference anywhere. Delete it together with the oracle-* tools and autoload-picker-fallback-verdict.py. The oracle_common_* strings ... |
| `scripts/planner-image-layout.py` | 91 | 2026-10-16 | No reference anywhere and no bd memory. A one-off DOM measurement from 2026-10-16. |
| `scripts/profile-launch-gate.py` | 80 | 2026-09-17 | A one-off measurement (2026-09-17) whose finding is recorded at save-slot-oracle.py:582. Nothing runs it and nothing points at it as a current tool. |
| `scripts/prove-gate-enumeration-equivalence.py` | 183 | 2026-10-23 | No reference anywhere. bd memory gate-ignore-lists-share-repo_source_scan-...-2026-08-31 records the one migration it proved (to repo_source_scan.py, commit 153a67b9) as RESOLVED. |
| `scripts/render-scale/qwords.py` | 50 | 2026-10-21 | Render-scale RE scratch with no caller, doc or memory naming it. The investigation's finding is in bd er-dynamic-resolution-runtime-proof-2026-10-15. The commit that kept it (483becc0) was titled wip. |
| `scripts/render-scale/strs.py` | 27 | 2026-10-21 | 27-line scratch with no caller, doc or memory, from the closed render-scale investigation. |
| `scripts/route_a_mushroom_build_arm_sweep.sh` | 475 | 2026-12-04 | No reference anywhere. Its 2026-12-04 touch is the repo-wide CPU-affinity sweep (ba59a308), not use. tools/mushroom-man-builder (package.rs:1-36) is the Rust replacement for the Route A shell pipeline and ships in rel... |
| `scripts/route_a_mushroom_hide_armor_regulation.sh` | 242 | 2026-09-07 | Superseded at runtime: mushroom_man.dll zeroes every protector model id (README.md:49, mushroom-man-builder package.rs:22-24). Both callers are proposed for deletion. Delete scripts/route_a_mushroom_hide_armor_regulat... |
| `scripts/run-better-refills-smoke.sh` | 209 | 2026-07-27 | No tracked reference and no agent run since 2026-11-07. `er-run-branch.py --with <pkg> --stamp-only` (AGENTS.md, Session Completion step 4) is the sanctioned way to prove a DLL loads. Its default_game_dir() is duplica... |
| `scripts/run-camera-smoke.sh` | 26 | 2026-09-07 | No live caller; the two references only use its name as example text in policy tests and keep working without the file. It is a one-off manual camera-lever probe whose instructions use a raw pkill. |
| `scripts/run-golden-observe.sh` | 110 | 2026-11-07 | No tracked reference and no agent run. User-driven DLL launches go through er-run-branch.py, and it duplicates that launcher's me3/steam/teardown wiring. |
| `scripts/run-save-oracle-check.sh` | 20 | 2026-06-23 | No live caller. It hard-codes one Steam id path, and find-save-char.py (the skill entry point) decodes saves through the same save-slot-oracle.py for any root. The rego tests only use the string. |
| `scripts/run-vanilla-continue-capture.sh` | 156 | 2026-11-07 | No tracked reference or memory pointer; transcript hits are loops that only read or list it. run-vanilla-reload-agentdriven.sh, the agent-driven version, superseded the same baseline capture. |
| `scripts/run-vanilla-reload-fps.sh` | 130 | 2026-11-07 | A one-off question about the retired WSLg environment, with no caller and no memory pointer. analyze-vanilla-reload-fps.py should go with it. |
| `scripts/run-vanilla-trace-userdrive.sh` | 114 | 2026-11-07 | A dated baseline launcher with no tracked caller. A user-driven single-DLL launch is `er-run-branch.py --with er-reload-trace`. |
| `scripts/run-watch-onscreen.sh` | 27 | 2026-09-07 | Its only caller, capture-er-at-marker.sh, has no caller, and the memory warns the path does not deploy the DLL. Delete together with capture-er-at-marker.sh. |
| `scripts/rustc-guided-trim.py` | 186 | 2026-09-11 | No reference by basename or stem in tracked files, $HOME/Elden or bd memories. No doc, skill or memory points anyone at it. |
| `scripts/save-event-flag-read.py` | 101 | 2026-10-16 | No reference anywhere and no bd memory. It is a thin layer over save-slot-oracle.py (it loads it by path). If it is wanted again it belongs as a subcommand of one save inspector (see the save-slot family). |
| `scripts/save-flow-run-evidence.py` | 287 | 2026-09-07 | No reference. save-write-witness.py does the sha256 snapshot/diff job, and check-save-suppression.py (check.sh:1521) gates the oracle side. |
| `scripts/save-slot-goods.py` | 81 | 2026-10-16 | No reference anywhere. It is a thin wrapper over er-save-planner-doc.py's Slot. Fold it into a save-inspector subcommand if the job recurs. |
| `scripts/save-slot-stat-invariant.py` | 212 | 2026-09-07 | No reference. It is a one-off diagnostic, and its finding is in bd load-character-row-blank-stats-rune-level-identity-is-a-locator-not-a-licence-2026-09-01. |
| `scripts/smoke-save-picker-dll.sh` | 103 | 2026-08-24 | No reference. It re-implements build+profile+launch that er-build-dlls.sh and er-run-branch.py now own; docs/agents/runtime-launch.md names only the latter. |
| `scripts/switch-character-oracle.py` | 312 | 2026-09-07 | Its only loader is multi-load-proof-monitor.py. That script is referenced only by test-multi-load-proof-monitor.py, which check.sh does not run (no hit for it in check.sh). This verdict holds only if the multi-load-pr... |
| `scripts/triage-er-softlock.sh` | 208 | 2026-08-26 | No reference. Process status and teardown go through er-teardown.py (bd no-pgrep-process-checks), and per-run artifacts are collected by er-run-branch.py. |
| `scripts/vm-sendkeys.py` | 80 | 2026-09-07 | Its only reference is an exemption entry. The y22i VM validation is recorded as blocked (bd y22i-vm-validation-blocked-warp-render-wall). Remove check-no-timeouts.py:35 with it. |
| `scripts/vs-patch/fix_lift_hlsl.py` | 141 | 2026-10-15 | Only caller is lift_one.sh, part of the shell prototype sweep that vsplice_sweep.rs replaced (vsplice_sweep.rs:1-10 runs the splice, dxv, dxil-spirv, spirv-val itself). No doc names it. |
| `scripts/vs-patch/lift_one.sh` | 63 | 2026-10-15 | Only called by sweep_one.sh; the prototype sweep is superseded by scripts/vsplice/src/bin/vsplice_sweep.rs. |
| `scripts/vs-patch/summarize.py` | 169 | 2026-10-15 | Reads only the prototype sweep's outputs (results.jsonl from sweep_one.sh, pos2_*.tsv). vsplice_sweep writes its own summary.json and carries the PASS regex itself (vsplice_sweep.rs:512-513). |
| `scripts/vs-patch/sweep_all.sh` | 13 | 2026-10-15 | Superseded by vsplice_sweep (one Rust binary doing the whole sweep with --jobs). The plan names it only as the origin of old scratchpad results. |
| `scripts/vs-patch/sweep_one.sh` | 66 | 2026-10-15 | Only called by sweep_all.sh; superseded by vsplice_sweep. |
| `scripts/vs-patch/sweep_previous.sh` | 28 | 2026-10-15 | vsplice_sweep runs check_previous on each velocity pass itself (item 6, vsplice_sweep.rs:1284-1324,1719). |
| `scripts/vs-patch/velo_outputs.py` | 103 | 2026-10-15 | Its only consumer is summarize.py, which goes with the prototype sweep. |
| `scripts/vs-patch/vscmp.py` | 47 | 2026-10-15 | Only callers are the prototype shell sweeps. vsplice_sweep checks variants by the plan's rules 1-8 in-process. |
| `scripts/which-dll-is-loaded.py` | 130 | 2026-09-07 | No reference. It guarded against the old ~/Elden/launch.sh main-tree profile. The 'build git=' stamp that check-runtime-evidence.sh checks and er-run-branch.py's load-line confirmation now prove which build ran. |

### low confidence (14)

| Script | Lines | Last touch | Why |
|---|---|---|---|
| `scripts/arena-extents.py` | 134 | 2026-10-21 | One-off measurement. Its result is recorded in docs/recon/bmp-arena-extents.tsv and in bd memory bmp-den-arena-extents-2026-10-21. Delete it together with scripts/frida/arena-extents.js and point the tsv header at git... |
| `scripts/audit_mushroom_blender_topology.py` | 235 | 2026-07-21 | No tracked reference. scripts/build_mushroom_blender_edit.sh:371 runs only export_mushroom_blender_edit.py under --python, and its post-export gate is audit_mushroom_export_weights.py. No memory points to it. |
| `scripts/bd-remember-from-file.sh` | 36 | 2026-09-07 | No tracked reference and no doc points at it. It is a 36-line wrapper whose whole body is `bd remember "$(cat file)" --key k` (lines 35-36). |
| `scripts/er-asset-join-check.py` | 295 | 2026-10-17 | One-off question, answered and recorded in bd er-carved-stone-blocks-are-independent-props-not-joined-2026-10-17. Both callers are comments only. Its MSB transform (read_part/rot/matrix/load_verts) duplicates er-rock-... |
| `scripts/er-boot-timer.py` | 505 | 2026-09-21 | The only reference is an exemption entry in check-no-timeouts.py. No doc, skill or memory points at it. It served one 2026-09-21 quickload timing comparison. Remove the check-no-timeouts.py:81 entry with it. Its docst... |
| `scripts/er-opponent-family-pool-probe.py` | 235 | 2026-11-29 | A dated probe (2026-10-01) whose results are recorded in neutral.md and ashes-of-war.md, and the memory calls it a dig script. Nothing runs it. The two doc citations would then point at git history, which is why confi... |
| `scripts/er-prove-lobby-handoff.py` | 194 | 2026-12-02 | One-off proof whose result is now recorded and implemented: lobby_preflight.rs:325-327 says fetch_lobbies was 'Proven live (scripts/er-prove-lobby-handoff.py, run br-20260918-003310-606c)'. No executable caller. The h... |
| `scripts/er-save-keyconfig.py` | 212 | 2026-09-18 | Single-commit probe (9c4142a4) from the d-pad-right investigation; the finding is in bd dpad-right-dead-binding-what-is-known-and-what-is-not-2026-09-19. No caller or doc. |
| `scripts/er-watch-run.py` | 160 | 2026-11-26 | No caller, doc or skill. Its only memory mention is focus-gate-is-open-...-2026-09-05, which records it as the instrument of one measurement. The 2026-11-26 touch was a comment sweep. Run following is covered by er-re... |
| `scripts/frida-steam-filter-probe.py` | 473 | 2026-11-29 | No repo caller. bd invasion-warp-own-lobby-not-returned-two-machines-required-2026-08-06 still names it as the way to settle missing-key exclusion. scripts/er-lobby-search-proof.py sends the same lobby query, with and... |
| `scripts/read-tracebreakpoint.py` | 86 | 2026-06-21 | No reference in scripts, docs or skills. The only mention is bd memory b80-worker-dir-component-malformed-sl2-offset-chain-2026-06-21, which is history. The MCP tool returns its evidence directly. |
| `scripts/run-npc-netsync-proof-attach.py` | 146 | 2026-09-18 | No tracked reference, memory or agent run since 2026-11-07. It is a proof harness for a single investigation. If deleted, scripts/join-npc-netsync-proof.py and scripts/frida/npc-netsync-proof.js should be checked for ... |
| `scripts/watch-invasion-path.py` | 586 | 2026-09-07 | No code or doc reference. bd invasion-path-routes-found-is-lifetime-not-per-frame-2026-09-04 mentions it only as where a measurement was made. The er-invasion-path crate is still in the tree, so this is a hand tool no... |
| `scripts/witchy-param-dump.py` | 183 | 2026-09-07 | No reference. Paramdef offset computation already exists in er-paramdef-offsets.py, paramdef-field-offset.py, er-param-read.py and dump-param-rows.py (parse_paramdef at :132). Keep one paramdef-offset module, and brin... |

## 2. Deletes that need an edit in the same change

| Script | Lines | Last touch | Why |
|---|---|---|---|
| `.auto/measure.sh` | 136 | 2026-08-26 | LIVE CALLER: check-runtime-probe-contract.py and its test read it; remove MEASURE_PATH and fixtures in the same change |
| `.auto/run_runtime_experiment.sh` | 8 | 2026-06-19 | LIVE CALLER: check-runtime-probe-contract.py and its test read it; remove RUNTIME_WRAPPER_PATH and fixtures in the same change |
| `scripts/build-invasion-warp-profile.sh` | 112 | 2026-11-26 | LIVE CALLER: check.sh:2273 runs shellcheck on it |
| `scripts/check-ifpe-finalization-proof.py` | 275 | 2026-08-26 | LIVE CALLER: loaded by test-ifpe-finalization-proof.py (check.sh:1520), ledger row |
| `scripts/er-cel-shade.py` | 741 | 2026-10-14 | lower its entry in scripts/color-spelling.baseline.json (--write-baseline after authorize commit) |
| `scripts/er-mechanics-ash-loadout.py` | 153 | 2026-10-13 | repoint: planner-ash-loadout-upload.py docstring takes its --plan-json |
| `scripts/er-smoke-driver.sh` | 441 | 2026-12-04 | LIVE CALLER: check-runtime-probe-contract.py, er-artifact-redirect-audit.py selftest, test-runtime-probe-contract.py, positive control |
| `scripts/ersc_dis_refute.py` | 29 | 2026-08-13 | remove its row from scripts/decode-extent-allowlist.tsv (check-decode-extent-bounds fails on stale rows) |
| `scripts/frida-steam-vtable-trace.py` | 280 | 2026-09-07 | repoint: er-launch-gate.py names it as a predicate owner |
| `scripts/gfx_features.py` | 156 | 2026-06-28 | repoint: edit-menu-gfx skill lists it |
| `scripts/gfx_verify_tags.py` | 198 | 2026-06-28 | repoint: edit-menu-gfx skill lists it |
| `scripts/ghidra/compare-existing-facts-local-disasm.py` | 166 | 2026-06-19 | remove its row from scripts/decode-extent-allowlist.tsv (check-decode-extent-bounds fails on stale rows) |
| `scripts/ghidra/import-dump.sh` | 33 | 2026-10-23 | repoint: scripts/ghidra/bootstrap.sh prints it as the next step |
| `scripts/ghidra/query.sh` | 63 | 2026-09-07 | repoint: scripts/ghidra/rt/README.md documents it |
| `scripts/invasion-topup-timeline.py` | 276 | 2026-11-29 | lower its entry in scripts/color-spelling.baseline.json (--write-baseline after authorize commit) |
| `scripts/re117_read.py` | 30 | 2026-09-01 | remove its row from scripts/decode-extent-allowlist.tsv (check-decode-extent-bounds fails on stale rows) |
| `scripts/scan-disp.sh` | 11 | 2026-06-19 | remove its row from scripts/decode-extent-allowlist.tsv (check-decode-extent-bounds fails on stale rows) |
| `scripts/semaphore_watchdog.py` | 139 | 2026-09-07 | LIVE CALLER: loaded by test-semaphore-watchdog.py (check.sh:1466), ledger row, positive control |
| `scripts/sweep-dll-1170-runtime.py` | 416 | 2026-10-23 | LIVE CALLER: er-artifact-redirect-audit.py --selftest expects it (check.sh:1459) |
| `scripts/verify-hook-address.py` | 157 | 2026-10-23 | remove its row from scripts/decode-extent-allowlist.tsv (check-decode-extent-bounds fails on stale rows) |
| `scripts/verify-thunk-rva-1170.py` | 170 | 2026-10-23 | remove its row from scripts/decode-extent-allowlist.tsv (check-decode-extent-bounds fails on stale rows) |

## 3. Consolidation groups

### 1. vs-patch adversarial-review one-offs

- Target: delete (scripts/vs-patch/pos_slice.py stays as the one IR parser)
- Members: `scripts/vs-patch/review_census.py`, `scripts/vs-patch/review_groups.py`, `scripts/vs-patch/review_invariant.py`, `scripts/vs-patch/review_ir.py`, `scripts/vs-patch/review_linkage.py`, `scripts/vs-patch/review_sign.py`, `scripts/vs-patch/review_spirv_time.py`
- What moves: Nothing moves. review_ir.py re-implements pos_slice.py's metadata()/signatures(), and review_census/review_linkage each define the same parts() container parser. All seven belong to one finished review.
- Callers to update: docs/plans/er-shader-editor-vertex.md (names review_census/review_ir/review_linkage/review_sign; cite them by git history instead)
- Risk: None. No check.sh stage, signal or hook runs them. The only references are in the plan doc.
- Duplication read at: scripts/vs-patch/review_ir.py:21 metadata, :30 signatures vs scripts/vs-patch/pos_slice.py:36 metadata, :65 signatures; scripts/vs-patch/review_census.py:21 parts vs scripts/vs-patch/review_linkage.py:27 parts; git grep shows only docs/plans/er-shader-editor-vertex.md references them

### 2. Ghidra MCP CLI front-ends

- Target: scripts/ghidra/q.py (one CLI); scripts/ghidra/mcp-grep-decompile.py (one grep tool); scripts/ghidra/mcp_query.py (one wire client)
- Members: `scripts/ghidra/q.py`, `scripts/ghidra/gq.py`, `scripts/ghidra/mcp_dec.py`, `scripts/render-scale/g.py`, `scripts/ghidra/decomp_context.py`, `scripts/ghidra/mcp-grep-decompile.py`, `scripts/check-dump-deobf-identity.py`
- What moves: q.py gains a GPORT/--port option (from gq.py), a positional address shortcut for getDecompiledCode (from mcp_dec.py) and one-line-per-xref printing (from render-scale/g.py, which also hard-codes a /home/banon sys.path). decomp_context.py becomes a single-address --context N mode of mcp-grep-decompile.py. check-dump-deobf-identity.py drops its private mcp_query() copy (same 4-byte big-endian framing) and imports scripts/ghidra/mcp_query.query, as detect-struct-field-drift.py already does. Then delete gq.py, mcp_dec.py, render-scale/g.py and decomp_context.py.
- Callers to update: .claude/workflows/profile-row-rl-and-wl.js:32 (names q.py; unchanged), scripts/check-dump-deobf-identity.py:79-105 (replace with an import)
- Risk: Low. None of the deleted files has a caller, doc or memory: git grep finds only self-references for gq.py, mcp_dec, decomp_context and render-scale/g.py. check-dump-deobf-identity.py is not run by check.sh (no check.sh line found), so the import change does not touch a gate.
- Duplication read at: scripts/ghidra/gq.py vs scripts/ghidra/q.py: both parse `method key=value` (0.41 line similarity over 36/56 lines); scripts/check-dump-deobf-identity.py:79 mcp_query (22 lines) duplicates scripts/ghidra/mcp_query.py:7 query; git grep: no references to gq.py, mcp_dec, decomp_context or render-scale/g.py outside themselves

### 3. Blender reference-frame measuring scripts

- Target: scripts/blender/_frame.py (loaded by path), with the four entry points kept, or one scripts/blender/measure.py with plan/inventory/elevation/profile subcommands
- Members: `scripts/blender/building-plan.py`, `scripts/blender/ruin-inventory.py`, `scripts/blender/wall-elevation.py`, `scripts/blender/wall-profile.py`
- What moves: The `-- <holder> <regex>` argument parsing, `frame = objects[reference].matrix_world.inverted()`, the walk over the regex-matched holders' children_recursive meshes, and the BVHTree build that wall-elevation and wall-profile share.
- Callers to update: scripts/blender/kitbash-church.py and scripts/blender/restore-church.py (they name wall-elevation, wall-profile and building-plan; repoint them if the files are renamed)
- Risk: Low. Blender-only scripts with no gate. Keeping the four filenames over a shared helper avoids touching the church scripts at all.
- Duplication read at: scripts/blender/building-plan.py:31 + :37, scripts/blender/ruin-inventory.py:21 + :25, scripts/blender/wall-elevation.py:37 + :42, scripts/blender/wall-profile.py:28 + :33 (same frame inversion + holder.children_recursive walk); BVHTree at wall-elevation.py:49 and wall-profile.py:42

### 4. Mushroom raw-game Blender compare variants

- Target: scripts/create_mushroom_raw_game_blender_compare.py --variant child|adult
- Members: `scripts/create_mushroom_raw_game_blender_compare.py`, `scripts/create_mushroom_adult_raw_game_blender_compare.py`
- What moves: The adult script's chr id (c2270) and output names become a --variant table. lock_objects, duplicate_collection_objects and main exist once. The WSL-era open_*.ps1 writer is dropped.
- Risk: Low. No caller of either outside the pair (git grep finds the raw script only in the adult script).
- Duplication read at: scripts/create_mushroom_raw_game_blender_compare.py:41 lock_objects == scripts/create_mushroom_adult_raw_game_blender_compare.py:51 lock_objects (identical body); 0.58 whole-file line similarity

### 5. Planner build-document comparers

- Target: scripts/find-build-item.py with slots/order/item subcommands (or a new compare-build-docs.py)
- Members: `scripts/compare-build-armament-slots.py`, `scripts/compare-build-inventory-order.py`, `scripts/find-build-item.py`
- What moves: One loader plus active_weapon_set. Each script's comparison becomes a subcommand, and each keeps its --selftest cases.
- Callers to update: .cupcake/tests/no_grep_for_build_errors_test.rego (uses compare-build-inventory-order.py and find-build-item.py only as sample command strings; the strings still parse if the files go), bd memory bone-bow-position-change-was-a-silent-reorder-skip-not-a-hand-swap-2026-09-11 (names all three)
- Risk: Low. No gate runs them. The rego test only pattern-matches the names.
- Duplication read at: scripts/compare-build-armament-slots.py:63 active_weapon_set vs scripts/find-build-item.py:31 active_weapon_set (0.87); compare-build-armament-slots.py:57 has its own request()

### 6. Boot profiler jsonl readers

- Target: scripts/boot-profile-render.py with --stacks T0 T1 and --attribute subcommands
- Members: `scripts/boot-profile-render.py`, `scripts/boot-profile-stacks.py`, `scripts/er-profile-attribute.py`
- What moves: The er-quickload-profile.jsonl loading and main-thread window selection exist once. The stacks histogram and the DLL self/inclusive attribution become modes. Drop boot-profile-stacks' advice to symbolize with dump-deobf-shift (retired).
- Callers to update: crates/er-boot-profiler/src/lib.rs (names boot-profile-render.py; unchanged)
- Risk: Low. No gate. boot-profile-stacks and er-profile-attribute have no references in git grep, and bd shows no memory for er-profile-attribute.
- Duplication read at: scripts/boot-profile-render.py:44/:57, scripts/boot-profile-stacks.py:21/:26 and scripts/er-profile-attribute.py:31/:57 each open er-quickload-profile.jsonl themselves

### 7. Flat deobf image xref scanners

- Target: scripts/find-xrefs.py, taking its image from er_game_image.image_path() with an --image override
- Members: `scripts/find-xrefs.py`, `scripts/refscan-deobf.py`, `scripts/find-deobf-callers.py`, `scripts/riprefscan-deobf.py`, `scripts/store-scan-deobf.py`, `scripts/render-scale/rawxref.py`, `scripts/refs-to-va-1162-1170.py`, `scripts/er_game_image.py`
- What moves: find-xrefs gains --calls-only (find-deobf-callers is its E8-only subset), --riprel (riprefscan-deobf plus rawxref's RIP-relative pass) and --stores-only (store-scan-deobf). refscan-deobf.py is the same 58-line scan with only a different argv/--img front end, so it is deleted. refs-to-va-1162-1170 is closed 1.17.0 work, so it is deleted. Each private IMG= literal goes.
- Callers to update: scripts/call-graph.py (mentions find-xrefs), docs/plans/retire-old-re-inputs.md:53,56 (lists find-deobf-callers, refscan-deobf, riprefscan-deobf), bd memories own-load-67b100-callers-static-2026-06-22, load-game-functor-0x142ac3ea8-is-live-build-key-2026, deobfuscated-er-image-tooling-2026 (historical mentions only, not the current way)
- Risk: Low. No check.sh stage, signal or allowlist row names any of these. store-scan-deobf and rawxref have no references at all.
- Duplication read at: diff scripts/find-xrefs.py scripts/refscan-deobf.py: both 58 lines, differing only in docstring and argv (find-xrefs.py:14 IMG vs refscan-deobf.py:15 IMG); scripts/riprefscan-deobf.py (55L) vs scripts/store-scan-deobf.py (60L) share the RIP-relative ModRM brute force; image locator at scripts/er_game_image.py:35 image_path

### 8. MSVC RTTI readers over the flat image

- Target: scripts/er-rtti-map.py (name->vtable, plus --out TSV and --slot VA); find-vtable-rva.py stays as the two-image tool the retirement plan keeps
- Members: `scripts/er-rtti-map.py`, `scripts/rtti-deobf.py`, `scripts/rtti-scan-all.py`, `scripts/find-1170-vtable-by-rtti.py`, `scripts/find-vtable-rva.py`
- What moves: rtti-scan-all's whole-image TSV harvest becomes er-rtti-map --out FILE. rtti-deobf's slot->class+index lookup becomes er-rtti-map --slot VA. All three share one find_image, which is replaced by er_game_image.image_path(). find-1170-vtable-by-rtti.py (closed 1.17.0 question) is deleted.
- Callers to update: docs/recon/deobf-rtti-classmap.README.md (rtti-deobf, rtti-scan-all), scripts/dantelion-static-scraper.py (names rtti-scan-all), docs/recon/npc-possess-1170-address-table.md (find-1170-vtable-by-rtti), docs/plans/retire-old-re-inputs.md:39,56,64,296
- Risk: Low. er-rtti-map.py keeps its name, which crates/er-input-harness/src/rtti.rs, game_mem.rs and scripts/er-live-poke.py cite. No gate runs any member.
- Duplication read at: scripts/rtti-deobf.py:17, scripts/rtti-scan-all.py:31 and scripts/er-rtti-map.py:31 each define find_image(name="eldenring-deobf-1.17.2.bin"); the COL/TypeDescriptor+0x10 walk is described at rtti-deobf.py:7-8, rtti-scan-all.py:9-11 and er-rtti-map.py:16-21

### 9. Deobf emulator trio

- Target: scripts/deobf-recover.py with read / single-path / multipath modes; image located through er_game_image
- Members: `scripts/deobf-read.py`, `scripts/deobf-emulate.py`, `scripts/deobf-recover.py`
- What moves: find_deobf, in_arx, in_game, set_ranges, pe_stamp and load_thunks exist once. deobf-emulate is one schedule of deobf-recover's all-paths exploration, and deobf-read is the reader mode.
- Callers to update: scripts/bake-function.py:27 (load_recover loads deobf-recover.py by path; the filename must survive), docs/plans/retire-old-re-inputs.md:57
- Risk: Low to medium. No gate, but bake-function.py/bake-corpus.py import deobf-recover by path, so keep that file and its public functions.
- Duplication read at: find_deobf identical at scripts/deobf-read.py:55, scripts/deobf-emulate.py:69, scripts/deobf-recover.py:57; set_ranges identical at deobf-read.py:77, deobf-emulate.py:91, deobf-recover.py:75; pe_stamp deobf-read.py:73 == deobf-emulate.py:87; load_thunks deobf-read.py:98 == deobf-emulate.py:108

### 10. Orphan ersc.dll PE readers (refute set)

- Target: delete (scripts/locate-ersc-entry-points.py Pe and scripts/ersc-disas.py remain the ersc readers)
- Members: `scripts/ersc_pe.py`, `scripts/ersc_pe_refute.py`, `scripts/ersc_dis_refute.py`, `scripts/ersc_scan_refute.py`
- What moves: Nothing moves. ersc_pe.PE has no importer. The three refute scripts only import each other: ersc_dis_refute and ersc_scan_refute import PE and pdata from ersc_pe_refute.
- Callers to update: scripts/decode-extent-allowlist.tsv:43 (ersc_dis_refute row; remove in the same change)
- Risk: check-decode-extent-bounds.py (check.sh:2005) goes red on a row that matches no live site (check-decode-extent-bounds.py:307,354), so row 43 must go in the same commit. Otherwise none.
- Duplication read at: scripts/ersc_pe.py:47 class PE and scripts/ersc_pe_refute.py:12 class PE are separate PE parsers beside scripts/locate-ersc-entry-points.py:66 class Pe; git grep: the only importers of ersc_pe_refute are scripts/ersc_dis_refute.py:7 and scripts/ersc_scan_refute.py:12, and nothing imports ersc_pe

### 11. Struct field-displacement scanners

- Target: scripts/find-deobf-field-access.py
- Members: `scripts/find-deobf-field-access.py`, `scripts/find-struct-field-refs.py`, `scripts/find-deobf-covering-loads.py`, `scripts/scan-field-access.py`, `scripts/scan-struct-field-access.py`, `scripts/scan_disp.py`, `scripts/scan-disp.sh`
- What moves: It gains --covering (from find-deobf-covering-loads; that script's own docstring defines it relative to this one), --imm and --size (scan-field-access), a comma-separated multi-disp list and --base-reg/frame-register skip (scan-struct-field-access). Its own resolve_image becomes er_game_image.image_path(). find-struct-field-refs, scan_disp.py and scan-disp.sh are deleted.
- Callers to update: scripts/decode-extent-allowlist.tsv:47 (find-struct-field-refs) and :53 (scan-disp.sh), crates/er-npc-possess/src/camera/geometry.rs (cites scan-struct-field-access), docs/er-mechanics/status.md (cites find-deobf-covering-loads), docs/plans/retire-old-re-inputs.md:53-57
- Risk: check-decode-extent-bounds.py (check.sh:2005) fails on stale rows, so rows 47 and 53 must be removed in the same commit and any new capstone decode window in the merged script needs its own justified row. find-deobf-field-access keeps its name (crates/er-npc-possess/src/possess/thunk.rs, docs/er-mechanics/grease.md cite it).
- Duplication read at: All decode with capstone and filter on mem.disp: scripts/find-struct-field-refs.py:68/:86, scripts/find-deobf-covering-loads.py:40, scripts/scan-field-access.py:42, scripts/scan-struct-field-access.py:78; scripts/find-deobf-field-access.py:140 scan(data, disp, stores_only); both covering-loads (:90) and scan-struct-field-access (:59) re-add a --range

### 12. Flat-image .pdata / section readers onto function_extent

- Target: scripts/function_extent.py (runtime_functions, sections, chained_begins) located through scripts/er_game_image.py; scripts/classify-entry-kind.py gains --context
- Members: `scripts/function_extent.py`, `scripts/pdata-enclosing-function.py`, `scripts/pdata-lookup-1162-1170.py`, `scripts/pdata-chain-root-1170.py`, `scripts/riprel-string-targets.py`, `scripts/pe-callgraph-reach.py`, `scripts/pe-key-reads.py`, `scripts/classify-entry-kind.py`, `scripts/arxan-chase-fragment.py`
- What moves: pdata-enclosing-function becomes classify-entry-kind --context, which already holds the spans and prints that script as its next command. pdata-lookup-1162-1170 and pdata-chain-root-1170 are deleted: closed 1.17.0 work, superseded by classify-entry-kind's chain_root. riprel-string-targets, pe-callgraph-reach, pe-key-reads and arxan-chase-fragment drop their private sections()/pdata parsers and find_image for function_extent + er_game_image.
- Callers to update: scripts/classify-entry-kind.py (its printed next-command), docs/plans/retire-old-re-inputs.md:38-50
- Risk: Low. No gate runs any member. classify-entry-kind and function_extent are imported by gates (classify-entry-kind.py:54 imports er_game_image), so changes to function_extent need its importers' selftests run.
- Duplication read at: .pdata walkers: scripts/function_extent.py:96 runtime_functions, scripts/pdata-enclosing-function.py:34 records, scripts/pdata-chain-root-1170.py:41 records, scripts/pdata-lookup-1162-1170.py:41 pdata_entries, scripts/riprel-string-targets.py:52 pdata_extent, scripts/pe-callgraph-reach.py:84 pdata_functions, scripts/arxan-chase-fragment.py:59 enclosing; section tables: function_extent.py:236, pdata-lookup-1162-1170.py:27, riprel-string-targets.py:38, pe-key-reads.py:22, pe-callgraph-reach.py:48

### 13. Cross-image function comparison

- Target: scripts/compare-fn-shape.py (already takes --a/--b images) with --diff and --drift modes
- Members: `scripts/compare-fn-shape.py`, `scripts/diff-function-bodies-1162-1170.py`, `scripts/pair-object-field-drift.py`, `scripts/re117_pair.py`
- What moves: diff-function-bodies' instruction diff becomes --diff, which docs/plans/retire-old-re-inputs.md:47-50 asks for (images as arguments). pair-object-field-drift's displacement-move report becomes --drift. re117_pair is deleted. Each one's own Image/pdata code goes, and compare-fn-shape's pdata() switches to function_extent.
- Callers to update: scripts/decode-extent-allowlist.tsv:51 (pair-object-field-drift row), crate comments in er-game-base rva.rs, pgd.rs and chr_asm_layout.rs that cite pair-object-field-drift (per the bucket report; re-grep before editing)
- Risk: check-decode-extent-bounds.py gate: row 51 must go in the same commit, and the new --diff decode window needs a row. No other gate.
- Duplication read at: scripts/diff-function-bodies-1162-1170.py:76 class Image and scripts/compare-fn-shape.py:49 pdata(blob) each map images and pdata themselves; the retirement plan names compare-fn-shape and diff-function-bodies as the same 'pair of images' job (docs/plans/retire-old-re-inputs.md:47-50); decode-extent-allowlist.tsv:51 names pair-object-field-drift decode

### 14. Ghidra mcp-up per-build launchers

- Target: scripts/ghidra/mcp-up.sh <build> (1162|1170|2720), with a table of project dir, project name and port
- Members: `scripts/ghidra/mcp-up-1162.sh`, `scripts/ghidra/mcp-up-1170.sh`
- What moves: Install resolution, project check, daemon start, the bounded ready wait and the mcp_query ping/getContext validation exist once.
- Callers to update: docs/agents/ghidra.md (names both), docs/plans/retire-old-re-inputs.md (plans a single replacement), docs/recon/speffect-multiplayer-gate.md, docs/recon/speffect-stateinfo.md, scripts/check-dump-deobf-identity.py and scripts/detect-struct-field-drift.py (hint strings naming mcp-up-1162.sh)
- Risk: Low, but the hint strings matter: detect-struct-field-drift and check-dump-deobf-identity print the launcher name for the user, so a stale name hands out a dead command.
- Duplication read at: scripts/ghidra/mcp-up-1162.sh (64L) vs scripts/ghidra/mcp-up-1170.sh (62L): 0.49 raw line similarity, and the bucket's normalized diff (build/port substituted) leaves only comments, default install path and log suffix; references from git grep listed above

### 15. er-mechanics satellites that re-wire another script's main

- Target: er-mechanics-2h-setup-rank.py (--ash), er-mechanics-combo-loadout.py (--mode-report per-mode columns, --dry-sets), er-builds-optimize.py (all-weapons affinity mode), er-mechanics-backstab.py (owns ash_options/commitment)
- Members: `scripts/er-mechanics-r1-vs-ash.py`, `scripts/er-mechanics-2h-setup-rank.py`, `scripts/er-mechanics-set-modes-report.py`, `scripts/er-mechanics-combo-sets-dry.py`, `scripts/er-mechanics-ash-interrupt-report.py`, `scripts/er-mechanics-combo-loadout.py`, `scripts/er-mechanics-affinity-best.py`, `scripts/er-builds-optimize.py`, `scripts/er-mechanics-ar-export.py`, `scripts/er-ar-calc.js`, `scripts/er-mechanics-backstab.py`, `scripts/er-mechanics-weapon-recovery.py`, `scripts/er-mechanics-moveset-sweep.py`
- What moves: r1-vs-ash's single-weapon scoring becomes 2h-setup-rank --ash NAMES beside --only. set-modes-report and combo-sets-dry become combo-loadout flags, so they reuse main's wiring instead of copying it. ash-interrupt-report (one-off before/after) is deleted. affinity-best's _one(), which only calls OPT.weapon_best, becomes an er-builds-optimize sweep. ash_options/commitment move from ar-export into backstab, and ar-export plus er-ar-calc.js (consumed by nothing) are deleted. weapon-recovery is deleted, and its reach JSON becomes an option of moveset-sweep if still wanted.
- Callers to update: scripts/er-mechanics-ash-interrupt.py (its sys.modules name list and source stamp name ar-export), scripts/er-mechanics-backstab.py (loads ar-export today), docs/er-mechanics/weapon-embedding.md (wrongly says weapon-embed reads weapon-recovery), scripts/er-mechanics-2h-setup-rank.py (mentions r1-vs-ash)
- Risk: Medium. ash-interrupt's source stamp changes, which invalidates its cache once. Any board-input script edit changes crates/er-r3-view weapon_boards.inputs hashes, but check.sh only warns unless er-r3-view or the generator is touched. set-modes-report's path in scripts/test-unbacked-claim-signal.py and .cupcake/tests/fixtures/backed_claim_earlier_turn.jsonl is transcript data and is never opened.
- Duplication read at: r1-vs-ash and 2h-setup-rank both use r1_slots/AshScorer/Table.string/gates (scripts/er-mechanics-r1-vs-ash.py:6-8,56,100 and scripts/er-mechanics-2h-setup-rank.py:22-31,66,107); set-modes-report loads combo-loadout (scripts/er-mechanics-set-modes-report.py:8,35); combo-sets-dry rebuilds derive_combos (scripts/er-mechanics-combo-sets-dry.py:53,100); affinity-best calls weapon_best (scripts/er-mechanics-affinity-best.py:39); ash_options/commitment at scripts/er-mechanics-ar-export.py:42,134 used by scripts/er-mechanics-backstab.py:64,182; er-ar-calc referenced only by ar-export; no refs for combo-sets-dry, affinity-best, ash-interrupt-report
- Target conflict: er-mechanics-2h-setup-rank.py and er-mechanics-r1-vs-ash.py are on the delete list; pick a surviving target first.

### 16. er-ai-lab RPC clients

- Target: scripts/er-ai-lab.py subcommands (eval, rest, events)
- Members: `scripts/er-ai-lab.py`, `scripts/er-ai-lab-q.py`, `scripts/er-reset-world.py`, `scripts/block-trainer-events.py`
- What moves: er-ai-lab-q's /api/eval client, er-reset-world's rpc()+log tail (graceRest), and block-trainer-events' formatter over the lab's --log jsonl become client modes of the script that owns the server, port and log.
- Risk: Low. No caller, doc or skill names the three satellites.
- Duplication read at: scripts/er-ai-lab.py:5,20,23 owns the endpoint and log; scripts/er-ai-lab-q.py:22 and scripts/er-reset-world.py:25,41 re-implement the RPC/log access

### 17. --setup report wrappers

- Target: scripts/er-builds-pvp.py --setup-report mountable|stamina
- Members: `scripts/er-setup-mountable.py`, `scripts/er-setup-stamina.py`, `scripts/er-builds-pvp.py`
- What moves: Both wrappers path-load the sibling modules er-builds-pvp --setup already uses and print one number each.
- Callers to update: docs/er-mechanics combo.md (cites both scripts as the source of a number)
- Risk: Low. No gate. er-builds-pvp is a big script, so the flag must not change its default output.
- Duplication read at: scripts/er-setup-mountable.py:23 _sibling and scripts/er-setup-stamina.py:25 _sibling (same loader, same shape; 0.47 line similarity over 67/66 lines)

### 18. er-installer pty drivers

- Target: scripts/er-installer-settings-drive.py with --prompt/--configure modes (or a Rust integration test in tools/er-installer)
- Members: `scripts/er-installer-prompt-drive.py`, `scripts/er-installer-settings-drive.py`
- What moves: The capped build of tools/er-installer, the pty.fork driver with temp HOME, and the select-read prompt answering exist once.
- Risk: Low. Neither is wired into check.sh.
- Duplication read at: pty.fork at scripts/er-installer-prompt-drive.py:59 and scripts/er-installer-settings-drive.py:75; tools/er-installer build at prompt-drive.py:20 and settings-drive.py:27

### 19. fmg tree readers

- Target: scripts/fmg-id-lookup.py --diff OTHER_ROOT
- Members: `scripts/fmg-id-lookup.py`, `scripts/fmg-tree-diff.py`
- What moves: load_entries exists once, and the diff becomes a mode.
- Callers to update: bd memory fmg-message-ids-unchanged-1162-to-1170-2026-08-30 (names fmg-tree-diff as the check to re-run)
- Risk: Low. No gate.
- Duplication read at: scripts/fmg-id-lookup.py:36 load_entries vs scripts/fmg-tree-diff.py:24 load_entries (0.97)

### 20. Planner API client

- Target: new scripts/planner_api.py (importable name): API, PLANNER, USER_AGENT, SESSION, LOGIN_CODE, request(), get_build(), upload()
- Members: `scripts/planner-ash-loadout-upload.py`, `scripts/planner-copy-build.py`, `scripts/er-duelist-gear.py`, `scripts/planner-best-infusions.py`, `scripts/planner-equip-load.py`, `scripts/planner-sync-items.py`, `scripts/er-save-planner-doc.py`, `scripts/er-portrait-batch.py`
- What moves: The constants and request() that planner-copy-build copies from planner-ash-loadout-upload. The LOGIN_CODE path declared five times. er-duelist-gear's own API constant and fetch. planner-copy-build becomes a thin CLI over the module.
- Callers to update: scripts/er-mechanics-build-pipeline.sh:106 (path-loads planner-ash-loadout-upload.py and calls apply_gear; keep that function in place), scripts/color-spelling.baseline.json:14,138 (planner-copy-build count; lower it if the file shrinks)
- Risk: Low to medium. The planner session file and login code are live user credentials, so a path change breaks uploads silently. er-duelist-gear has a selftest (share_id checks at :460) that must still pass.
- Duplication read at: scripts/planner-copy-build.py:21-34 (API/PLANNER/USER_AGENT/SESSION/SERVER_FIELDS/request) duplicates scripts/planner-ash-loadout-upload.py:44-62; LOGIN_CODE at scripts/er-portrait-batch.py:94, scripts/er-save-planner-doc.py:70, scripts/planner-best-infusions.py:54, scripts/planner-equip-load.py:35, scripts/planner-sync-items.py:49; API at scripts/er-duelist-gear.py:51

### 21. Regulation decrypt/BND4/PARAM decoders

- Target: scripts/regulation-params.py (decoder, with an importable load_param) + scripts/er-param-read.py (field reader, gains --offset)
- Members: `scripts/regulation-params.py`, `scripts/dump-param-rows.py`, `scripts/npcparam-fp-stamina-census.py`, `scripts/regulation-autoreplenish-census.py`, `scripts/elden_ring_invasion_range.py`, `scripts/regulation-ammo-census.py`, `scripts/regulation-potgroup-census.py`, `scripts/er-param-read.py`, `scripts/paramdef-field-offset.py`
- What moves: dump-param-rows and elden_ring_invasion_range import decrypt/dcx_unpack/bnd4_entries from regulation-params, as diff-regulation-params.py:34 already does. npcparam-fp-stamina-census, regulation-autoreplenish-census, regulation-ammo-census and regulation-potgroup-census are one-off censuses whose results are recorded in crate comments, so they are deleted and those comments repoint to er-param-read --fields commands. ammo and potgroup carry identical locate_regulation/param_rows. paramdef-field-offset's second paramdef bit-packer becomes er-param-read --offset over its existing layout().
- Callers to update: crate comments that cite the three census scripts and paramdef-field-offset (re-grep: mark.rs and catalog comments per the bucket report), docs that hand out paramdef-field-offset as a command, scripts/test-elden-ring-invasion-range.py:16 (path-loads elden_ring_invasion_range)
- Risk: Medium. check-starting-classes.py (check.sh:2547) and armament-icon-resolution-census.py path-load the regulation reader (check-starting-classes.py:82), so regulation-params' function names must not change. Two paramdef packers disagreeing is the reason to merge, so the merge has to reproduce the old offsets.
- Duplication read at: Regulation AES key literal at scripts/dump-param-rows.py:36, scripts/elden_ring_invasion_range.py:22, scripts/npcparam-fp-stamina-census.py:31, scripts/regulation-autoreplenish-census.py:26, scripts/regulation-params.py:69; decrypt npcparam-fp-stamina-census.py:60 (0.92) and dump-param-rows.py:61 (0.91) vs regulation-params.py:80; bnd4_entries npcparam:96 and dump-param-rows.py:94 (0.96) vs regulation-params.py:122; locate_regulation identical at regulation-ammo-census.py:84 / regulation-potgroup-census.py:72, param_rows at :105 / :93

### 22. Save corpus slot listing

- Target: scripts/find-save-char.py (the skill's entry point) over save-slot-oracle.py
- Members: `scripts/find-save-char.py`, `scripts/enumerate-valid-saves.py`, `scripts/find-save-char.sh`, `scripts/run-save-oracle-check.sh`, `scripts/save-slot-oracle.py`
- What moves: enumerate-valid-saves' corpus walk becomes an unnamed --all listing in find-save-char. find-save-char.sh (an exec wrapper) and run-save-oracle-check.sh (a slot 0-5 loop over one hard-coded save) are deleted.
- Callers to update: .claude/skills/find-save-char/SKILL.md (line naming find-save-char.sh)
- Risk: Low. find-save-char.py keeps its name and CLI for the skill.
- Duplication read at: scripts/find-save-char.py:113 _load_oracle == scripts/enumerate-valid-saves.py:36 _load_oracle (identical); both walk a corpus and decode every slot through save-slot-oracle

### 23. Elden Ring window capture helpers

- Target: scripts/capture-er-window.py --full-res; scripts/record-er-window-wf.py --until-exit
- Members: `scripts/capture-er-window.py`, `scripts/capture-er-window-fullres.py`, `scripts/capture-er-window-loop.sh`, `scripts/capture-er-at-marker.sh`, `scripts/run-watch-onscreen.sh`, `scripts/run-camera-smoke.sh`, `scripts/record-er-drive-until-exit.py`, `scripts/record-er-window-wf.py`
- What moves: capture-er-window-fullres's hypr_clients and problems() checks are already near-identical, so it becomes a --full-res flag. capture-er-window-loop.sh, capture-er-at-marker.sh (uncalled, and the only caller of run-watch-onscreen.sh and of the fullres script) and run-watch-onscreen.sh are deleted. run-camera-smoke.sh (an env preset over run-product-continue-direct-probe.sh) is deleted. record-er-drive-until-exit, which already imports record-er-window-wf, becomes its --until-exit mode.
- Callers to update: scripts/check-runtime-probe-contract.py:29,365-416 (asserts snippets inside capture-er-window.py's text; keep those snippets or update the contract), scripts/armament-icons-watch.py:107 and scripts/check-shader-panel-look.py:131 (call capture-er-window.py; unchanged), scripts/test-cupcake-policies.py and .cupcake/tests/no_lint_before_commit_test.rego (use run-camera-smoke only as a sample command string)
- Risk: Medium. check-runtime-probe-contract.py --audit runs at check.sh:1461 and reads capture-er-window.py's text, so editing that file can turn the gate red. The capture rules (target class only, sane geometry, fail closed) must hold in the merged code.
- Duplication read at: scripts/capture-er-window.py:26 hypr_clients vs scripts/capture-er-window-fullres.py:32 (0.85); problems at capture-er-window.py:42 vs fullres:49 (0.98); git grep: capture-er-window-loop and capture-er-at-marker have no references, and fullres is referenced only by capture-er-at-marker.sh

### 24. Dormant Pi autoresearch scaffolding in .auto/

- Target: delete .auto/measure.sh and .auto/run_runtime_experiment.sh; scripts/check-runtime-probe-contract.py keeps its runtime_probe.sh and policy-cap checks
- Members: `.auto/measure.sh`, `.auto/run_runtime_experiment.sh`, `.auto/prompt.md`, `scripts/check-runtime-probe-contract.py`, `scripts/test-runtime-probe-contract.py`
- What moves: Drop MEASURE_PATH and RUNTIME_WRAPPER_PATH (check-runtime-probe-contract.py:24-25), their banned-snippet tuples and findings (:147, :155), and the matching fixtures in test-runtime-probe-contract.py. .auto/prompt.md is already deleted on branch chore/remove-pi (commit 665cb39a), so stack this on that branch.
- Callers to update: scripts/check-runtime-probe-contract.py:24-25,147,155, scripts/test-runtime-probe-contract.py, scripts/test-cupcake-policies.py:1291 (uses `./.auto/measure.sh` as a sample command string; leave it or reword), scripts/analyze-loading-screen-portrait-screenshot.py:6 and scripts/check-autoload-happy-path.py:36 (comments only)
- Risk: Medium. Both contract scripts are check.sh stages (check.sh:1461-1462) with ledger rows (docs/ci-gate-portability.tsv:91-92). The checker and its test must change in the same commit, or the test's fixtures go red.
- Duplication read at: scripts/check-runtime-probe-contract.py:24 MEASURE_PATH = AUTO_DIR/'measure.sh', :25 RUNTIME_WRAPPER_PATH, used at :147 and :155; scripts/check.sh:1461-1462 run checker and test; commit 665cb39a deletes .auto/prompt.md

### 25. /proc stack walkers for a wedged game

- Target: scripts/er-wedge-stacks.py (modes once / sample / until-wedged / thread-death), pid from er_run_lib.game_pid
- Members: `scripts/er-wedge-stacks.py`, `scripts/er-stall-walk-proc.py`, `scripts/er-pe-stack-sample.py`, `scripts/wine-thread-death-watch.py`, `scripts/er_run_lib.py`
- What moves: The /proc maps module-span reader, the per-thread SP from /proc/<pid>/task/<tid>/syscall, and the stack scan for return addresses inside the PE exist once. er-pe-stack-sample's repeated sampling and wine-thread-death-watch's until-Z recorder become modes. er-stall-walk-proc and er-pe-stack-sample are deleted. Each private game_pid is replaced by er_run_lib.game_pid.
- Callers to update: scripts/check-no-timeouts.py:51 and :68 (IGNORED_FILES entries for wine-thread-death-watch and er-wedge-stacks; drop the deleted one)
- Risk: Low to medium. check-no-timeouts is a gate. Its IGNORED_FILES entry has to follow the surviving file, or the sampler loop gets flagged.
- Duplication read at: /proc syscall + maps reads at scripts/er-wedge-stacks.py:83,90, scripts/er-stall-walk-proc.py:14,21,83, scripts/er-pe-stack-sample.py:52,54, scripts/wine-thread-death-watch.py:164,170; private pid lookups scripts/er-wedge-stacks.py:52 and scripts/er-stall-walk-proc.py:46 beside scripts/er_run_lib.py:295 game_pid

### 26. /proc/<pid>/mem live readers

- Target: scripts/er-live-fields.py (read / scan / refs [--include-images] / poke / grid) over new er_run_lib.read_bytes/regions/scan_qword next to read_qword
- Members: `scripts/er-live-fields.py`, `scripts/er-live-poke.py`, `scripts/er-live-refs.py`, `scripts/er-keybind-repair.py`, `scripts/er-find-seamless-osm.py`, `scripts/ersc-osm-tagscan.py`, `scripts/elden_ring_invasion_range.py`, `scripts/er_run_lib.py`
- What moves: er-live-poke's read/scan and er-live-refs' qword scan become er-live-fields subcommands. Their find_pid and regions copies, and those in er-keybind-repair, er-find-seamless-osm and elden_ring_invasion_range, are replaced by er_run_lib.game_pid plus the new region helpers. ersc-osm-tagscan (same content scan as er-find-seamless-osm, no references) is deleted after checking it has no extra signature.
- Callers to update: scripts/er-quickbar-state.py and scripts/cupcake_fix_claim.py (depend on the er-live-fields.py filename; keep it), scripts/test-elden-ring-invasion-range.py (path-loads elden_ring_invasion_range)
- Risk: Medium. cupcake_fix_claim.py names er-live-fields.py, so the filename must stay. A shared region reader changes how every live reader handles unreadable maps, so test against a running game before deleting the old files.
- Duplication read at: /proc mem+maps opened at scripts/er-live-poke.py:46,53,65, scripts/er-live-refs.py:56,59,75, scripts/er-keybind-repair.py:98,101,112, scripts/er-find-seamless-osm.py:61,94,140, scripts/ersc-osm-tagscan.py:87,129; find_pid copies scripts/er-live-refs.py:43, scripts/ersc-osm-tagscan.py:65, scripts/elden_ring_invasion_range.py:413, scripts/er-keybind-repair.py:78 beside scripts/er_run_lib.py:265 find_game_pids / :295 game_pid / :391 read_qword

### 27. Warp tools over frida/warp-to-point.js

- Target: one warp CLI (er-warp-sweep.py or a renamed er-warp.py) with to / sweep / trace
- Members: `scripts/er-warp-sweep.py`, `scripts/er-warp-to.py`, `scripts/er-warp-trace.py`
- What moves: block_id() (three slightly different copies), the Frida connect and the arrival wait exist once. er-warp-trace already path-loads er-warp-sweep.
- Callers to update: bd memory er-local-warp-no-reload-1171-2026-10-17 (names er-warp-to.py as the implementation; keep er-warp-to.py as a thin entry or update the memory)
- Risk: Low. No gate. The three block_id copies differ, so pick the correct one by test before merging.
- Duplication read at: block_id at scripts/er-warp-sweep.py:135, scripts/er-warp-to.py:71 (0.46), scripts/er-warp-trace.py:40 (0.84); add_remote_device at er-warp-sweep.py:289, er-warp-to.py:132, er-warp-trace.py:118

### 28. Seamless lobby and invasion observers

- Target: er-find-host-lobby.py --lobby <id>; er-invasion-landed.py --watch --seconds N; er-watch-lobby-filters.py reports filters and result counts
- Members: `scripts/er-find-host-lobby.py`, `scripts/er-lobby-dump.py`, `scripts/er-invasion-landed.py`, `scripts/er-watch-invasion.py`, `scripts/er-watch-lobby-filters.py`, `scripts/er-lobby-results.py`, `scripts/er-watch-seamless-search.py`
- What moves: er-lobby-dump is er-find-host-lobby's reader applied to one id, with the same agent and connect block, so it becomes a mode. er-watch-invasion streams the same invasion-observer.js that er-invasion-landed snapshots, so it becomes --watch. er-lobby-results' result counting joins er-watch-lobby-filters, which hooks the same RequestLobbyList path; er-watch-seamless-search stays until a later look.
- Callers to update: er-lobby-results.py:6 docstring pointer, Seamless 2.0.3 offset pins inside er-lobby-results (carry them over)
- Risk: Low. No gate. All need a live game to verify. These scripts' offsets were re-pinned for Seamless 2.0.3, so carry those numbers over exactly.
- Duplication read at: seamless-search-filters.js + lobby_data + add_remote_device at scripts/er-find-host-lobby.py:36,60,83 and scripts/er-lobby-dump.py:26,37,52; invasion-observer.js at scripts/er-invasion-landed.py:25 and scripts/er-watch-invasion.py:22; RequestLobbyList hooks at scripts/er-watch-lobby-filters.py:4-5 and scripts/er-lobby-results.py:19,47
- Target conflict: er-watch-lobby-filters.py is on the delete list.

### 29. Gadget-era Steam lobby Frida probes

- Target: one scripts/frida-steam-lobby.py with keys/filters/session modes, run through er-frida-up/er-frida-watch instead of attach('Gadget'); steam-matchmaking-slots becomes a --name-slots pass of frida-steam-vtable-trace.py
- Members: `scripts/frida-lobby-read-keys.py`, `scripts/frida-steam-lobby-keys.py`, `scripts/frida-session-lobby-fields.py`, `scripts/frida-invader-filter-capture.py`, `scripts/frida-hunt-drive-query.py`, `scripts/frida-invasion-mechanism-trace.py`, `scripts/steam-matchmaking-slots.py`, `scripts/frida-steam-vtable-trace.py`
- What moves: The lobby-key and filter capture through the ISteamMatchmaking vtable, now in four scripts. frida-hunt-drive-query and frida-invasion-mechanism-trace are one-question experiments, so they are deleted. Each script's GADGET constant, add_remote_device block and attach('Gadget') go.
- Callers to update: scripts/check-no-timeouts.py:59 (IGNORED_FILES entry for frida-hunt-drive-query), bd memory seamless-invasion-filters-fully-resolved-live-host-2026-08-06 (names frida-invader-filter-capture's findings)
- Risk: Medium. check-no-timeouts is a gate, so drop its entry in the same commit. Re-measuring filters after a Seamless update is a recurring need, so the merged probe has to cover the invader-filter capture before that file goes.
- Duplication read at: 127.0.0.1:27042 / attach('Gadget') blocks at scripts/frida-lobby-read-keys.py:31,248, scripts/frida-steam-lobby-keys.py:40,245, scripts/frida-session-lobby-fields.py:32,230, scripts/frida-invader-filter-capture.py:55,574, scripts/frida-hunt-drive-query.py:43,399, scripts/frida-invasion-mechanism-trace.py:54,831
- Target conflict: frida-steam-vtable-trace.py is on the delete list.

### 30. Shared Frida attach module

- Target: new scripts/er_frida.py: device/find_game/find_game_bounded moved from er-frida-watch.py, plus connect(agent_path, on_message), a bounded message-queue wait, and the er-frida-evidence loader; honors ER_FRIDA_ENDPOINT
- Members: `scripts/er-frida-watch.py`, `scripts/er-cancel-stuck-search.py`, `scripts/er-closure-chain-stability.py`, `scripts/er-dialog-state.py`, `scripts/er-drive-finger-bounds.py`, `scripts/er-frida-scan-vtable.py`, `scripts/er-invade-and-witness.py`, `scripts/er-invade-proof.py`, `scripts/er-lobby-search-proof.py`, `scripts/er-pad-reaches.py`, `scripts/er-pad-tap.py`, `scripts/er-pool-check.py`, `scripts/er-portrait-batch.py`, `scripts/er-prove-lobby-handoff.py`, `scripts/er-shader-ab-proof.py`, `scripts/er-watch-seamless-search.py`, `scripts/frida-dump-module.py`, `scripts/frida-ersc-session-trace.py`, `scripts/frida-trace-ersc.py`
- What moves: The add_remote_device('127.0.0.1:27042') + enumerate_processes + attach + create_script block, now inline in 40+ scripts. The bounded enumerate in er-frida-watch then protects every driver from the wineserver-gone hang. The identical evidence_module() loader in er-pool-check, er-prove-lobby-handoff and er-watch-seamless-search moves too. er-frida-watch keeps thin re-exports for the scripts that path-load it today.
- Callers to update: scripts that importlib-load er-frida-watch for device/find_game (er-dump-ersc-image, er-pad-release, er-handoff-trace, er-invade-drive, er-lobby-results per the bucket report; re-grep), docs/agents/frida.md (describe the module)
- Risk: Medium. It is a repo-wide sweep over live-game tools that no gate exercises, so each migrated driver needs a live smoke. Land it after groups 27-29 so fewer copies remain.
- Duplication read at: scripts/er-frida-watch.py:197 device, :203 find_game, :228 find_game_bounded; inline add_remote_device at scripts/er-cancel-stuck-search.py:90, er-closure-chain-stability.py:47, er-dialog-state.py:69, er-drive-finger-bounds.py:86, er-pool-check.py:85, er-prove-lobby-handoff.py:97, er-shader-ab-proof.py:645 (43 sites in total); evidence_module at scripts/er-pool-check.py:55, er-prove-lobby-handoff.py:37, er-watch-seamless-search.py:36

### 31. Frida command-file client

- Target: send(cmdfile, log, body, timeout) in scripts/er-frida-cmd.py (or er_run_lib), imported by er-param-csv-apply
- Members: `scripts/er-frida-cmd.py`, `scripts/er-param-csv-apply.py`
- What moves: The seq-numbered command write (starting at 30000), the log-size mark, and the DirectoryWatch wait for the reply line. Both CLIs stay, because bd memories name each.
- Risk: Low. No gate.
- Duplication read at: scripts/er-frida-cmd.py:7,31,40 (seq 30000 / DirectoryWatch) vs scripts/er-param-csv-apply.py:41,45,63 (send/reply_after re-implementation)

### 32. Reload-FPS and oracle telemetry analyzers

- Target: scripts/gpu-oracle-delta.py, with analyze-vanilla-reload-fps' vanilla first-load vs reload segmentation, plus one load_rows/epoch_slices helper if other readers stay
- Members: `scripts/gpu-oracle-delta.py`, `scripts/analyze-vanilla-reload-fps.py`, `scripts/analyze-reload-fps-oracle-diff.py`, `scripts/analyze-core-contention.py`, `scripts/analyze-title-binding-stream.py`, `scripts/analyze-rdc.py`, `scripts/run-vanilla-reload-fps.sh`, `scripts/run-title-rebuild-ab.sh`, `scripts/oracle-steadystate-diff.py`
- What moves: The vanilla D_van windowing that switch-reload-framerate-parity-acceptance.md:70 still needs moves in. analyze-reload-fps-oracle-diff (superseded per gpu-oracle-delta's own header), analyze-core-contention, analyze-rdc, analyze-title-binding-stream, run-title-rebuild-ab.sh and run-vanilla-reload-fps.sh are deleted.
- Callers to update: crates/er-telemetry-core/src/lib.rs (reader comments naming analyze-core-contention and analyze-vanilla-reload-fps), crates/er-telemetry-core/src/read/title_binding.rs (names analyze-title-binding-stream), docs/goals/repeatable-multi-save-load-acceptance.md (names analyze-reload-fps-oracle-diff)
- Risk: Low. No gate. The crate comments are prose, but they tell readers which script reads a field, so repoint them in the same change.
- Duplication read at: Each re-reads the timeseries jsonl and splits by oracle_current_load_epoch: scripts/gpu-oracle-delta.py:63,139,145, scripts/analyze-reload-fps-oracle-diff.py:79,88, scripts/oracle-steadystate-diff.py:43,160; separate row loaders at scripts/analyze-vanilla-reload-fps.py:22, scripts/analyze-core-contention.py:21, scripts/oracle_common.py:44; git grep: analyze-rdc and run-title-rebuild-ab have no references
- Target conflict: gpu-oracle-delta.py is on the delete list.

### 33. Run telemetry resolver

- Target: scripts/er_artifact_env.py resolve_telemetry(), next to resolve_artifact
- Members: `scripts/check-shader-editor-probe.py`, `scripts/check-render-scale-probe.py`, `scripts/er_artifact_env.py`
- What moves: The identical resolve_telemetry used by both probe checkers.
- Callers to update: scripts/check-shader-editor-probe.py:551, scripts/check-render-scale-probe.py:246
- Risk: Low. Both are check.sh stages, but only their --selftest runs there (check.sh:2444, :2462), and it covers the resolver.
- Duplication read at: scripts/check-shader-editor-probe.py:551 resolve_telemetry == scripts/check-render-scale-probe.py:246 resolve_telemetry (identical); scripts/er_artifact_env.py:135,142 hold the neighbouring resolvers

### 34. ersc.dll shared image module and single CLI

- Target: new scripts/ersc_image.py (built from locate-ersc-entry-points.Pe and its archived/installed build resolution: sections, pdata, runtime-image support, capstone setup); scripts/ersc-disas.py as the single CLI
- Members: `scripts/locate-ersc-entry-points.py`, `scripts/ersc-disas.py`, `scripts/disas-ersc.py`, `scripts/ersc-unwind.py`, `scripts/ersc_identify.py`, `scripts/ersc_static.py`, `scripts/ersc-find-dwords.py`, `scripts/ersc-runtime-xref.py`, `scripts/ersc-xrefs.py`, `scripts/ersc-trace.py`, `scripts/ersc-vtable.py`, `scripts/ersc-mutex-map.py`, `scripts/ersc-carry-rvas.py`, `scripts/pe-disas.py`
- What moves: Into ersc-disas.py as modes: disas-ersc's whole/raw, ersc-xrefs, ersc-trace, ersc-vtable, ersc-mutex-map, ersc-carry-rvas (already imports ersc-disas), ersc_static's strings/index, ersc-find-dwords, ersc-runtime-xref (runtime image as an image kind), and pe-disas's import labels. ersc-unwind and ersc_identify import ersc_image instead of their own Image/ErscImage.
- Callers to update: scripts/decode-extent-allowlist.tsv:44 (ersc_static) and :56 (disas-ersc), crates/er-invasion-warp/src/local_invasion_filter/actions.rs:114 and tests.rs:1196 (cite disas-ersc.py --whole), build-support/prologue_build.rs:129,252 and crates/er-invasion-warp/src/local_invasion_filter.rs:639,893,1796 (name locate-ersc-entry-points.py; keep that file as a CLI over ersc_image), crates/er-invasion-warp/build.rs:93, local_invasion_filter/ersc.rs:10,23, stall_watchdog.rs:27 (name ersc-disas.py subcommands; keep them), docs/recon/seamless-2.0.2-patch-notes.md:252-254 (ersc-unwind)
- Risk: High. ersc_identify --selftest is a check.sh stage (check.sh:1391, ci-gate-portability.tsv:83). check-decode-extent-bounds needs rows moved with every decode site. build-support prints locate-ersc-entry-points commands in build failure text. Seamless re-pins (v2.0.2, v2.0.3) depend on carry/pdatamatch/body_diff output staying identical. Land it in two commits: the module first, then the folds.
- Duplication read at: Separate ersc PE readers: scripts/disas-ersc.py:38 Image, scripts/ersc-unwind.py:57 Image (off/section_of at :94/:100 == disas-ersc.py:65/:71, 0.98), scripts/ersc_identify.py:109 Section / :139 ErscImage, scripts/locate-ersc-entry-points.py:66 Pe, scripts/ersc_static.py:38 _parse_secs / :53 r2f, scripts/ersc-find-dwords.py:16 sections; disas-ersc path-loaded by scripts/ersc-mutex-map.py:41, scripts/ersc-trace.py:31, scripts/ersc-vtable.py:23; ersc-disas loaded by scripts/ersc-carry-rvas.py:28

### 35. git worktree porcelain parser

- Target: scripts/cupcake_stamped_run.worktrees promoted to a new scripts/cupcake_git_worktrees.py returning (path, branch ref) pairs
- Members: `.cupcake/signals/last_assistant_authorize_without_run_stamp.sh`, `scripts/cupcake_stamped_run.py`, `scripts/cupcake_commit_ask.py`
- What moves: The worktree/branch line loop, now in three copies with three return shapes (list of paths, list of pairs, branch->path dict). cupcake_worktree_branches.py only prints raw porcelain for rego, so it is not a parser and stays.
- Callers to update: .cupcake/signals/last_assistant_authorize_without_run_stamp.sh:113-133 (inline worktrees()/checkouts()), scripts/cupcake_commit_ask.py:285 (Measure.worktrees keeps its cache, over the shared parser)
- Risk: Medium. Two Stop guards depend on it (no_authorize_without_run_stamp and uncommitted_needs_commit_ask), and both must fail open the same way. Run cupcake_stamped_run --selftest, cupcake_commit_ask --selftest, test-authorize-run-stamp-signal.py and test-cupcake-stop-guards.py.
- Duplication read at: .cupcake/signals/last_assistant_authorize_without_run_stamp.sh:113 worktrees, scripts/cupcake_stamped_run.py:143 worktrees, scripts/cupcake_commit_ask.py:285 worktrees: each loops `worktree list --porcelain` lines for 'worktree '/'branch '

### 36. GitHub CI verdict

- Target: new scripts/cupcake_ci_state.py: ci_verdict(rows) -> PASS/PENDING/FAIL/UNKNOWN, with a selftest; both signal files stay as discovery entries
- Members: `.cupcake/signals/ci_state_for_branch.sh`, `.cupcake/signals/last_assistant_mergeable_claim.sh`
- What moves: The `gh pr checks --json name,state` reduction. The two copies disagree today: ci_state_for_branch counts NEUTRAL as a pass and SKIPPED as neither, while mergeable_claim drops SKIPPED and NEUTRAL and requires every remaining row to be SUCCESS. The merge has to settle one rule, and the selftest pins it.
- Callers to update: .cupcake/signals/ci_state_for_branch.sh:54-87, .cupcake/signals/last_assistant_mergeable_claim.sh:47-66
- Risk: Medium. The UserPromptSubmit CI line and the mergeable Stop guard both change verdicts on NEUTRAL/SKIPPED-only PRs. Fixtures under .cupcake/tests for the mergeable guard need a case for each state.
- Duplication read at: .cupcake/signals/ci_state_for_branch.sh:76-87 (failing/pending/passing lists, NEUTRAL in passing) vs .cupcake/signals/last_assistant_mergeable_claim.sh:53-66 (live excludes SKIPPED/NEUTRAL, PASS only if all SUCCESS); identical FAIL and PENDING state lists in both

### 37. Wall-of-text paragraph and word signals

- Target: .cupcake/signals/last_assistant_wall_of_text.sh emitting both the WALLOFTEXT and the PROSEWORDS line from one read
- Members: `.cupcake/signals/last_assistant_wall_of_text.sh`, `.cupcake/signals/last_assistant_prose_words.sh`
- What moves: The duplicated hook_transcript + last_text_turn_from_end + text_runs/prose_paragraphs walk. last_assistant_prose_words.sh is deleted.
- Callers to update: .cupcake/policies/claude/wall_of_text.rego:62 (required_signals) and :114-117 (reads input.signals.last_assistant_prose_words; parse the PROSEWORDS line out of the one signal), .cupcake/tests/wall_of_text_test.rego:121,176, scripts/check.sh:1683 opa test line (unchanged paths)
- Risk: Medium. The policy and its test must change in the same commit, or every policy compile breaks (rego_must_compile). The signal runs on every UserPromptSubmit.
- Duplication read at: .cupcake/signals/last_assistant_wall_of_text.sh:66-75 and .cupcake/signals/last_assistant_prose_words.sh:75-85 both call scan.last_text_turn_from_end and loop turn.text_runs through scan.prose_paragraphs; prose_words' own header says it measures the same run 'via the same scripts/cupcake_turn_scan helpers'

### 38. Stop-signal prose helpers (prompt_text, scrub, sentence_span, clause)

- Target: scripts/cupcake_turn_scan.py (or a scripts/cupcake_prose.py it re-exports), each helper with a selftest. Never a shared .sh inside .cupcake/signals/, which would be discovered as a signal.
- Members: `.cupcake/signals/last_assistant_admission_with_defence.sh`, `.cupcake/signals/last_assistant_challenged_convention.sh`, `.cupcake/signals/last_assistant_diagnosis_without_fix.sh`, `.cupcake/signals/last_assistant_future_commitment.sh`, `.cupcake/signals/last_assistant_negated_opener.sh`, `.cupcake/signals/last_assistant_idle_hold.sh`, `.cupcake/signals/last_assistant_proof_without_observation.sh`, `.cupcake/signals/last_assistant_stall_on_friction.sh`, `.cupcake/signals/last_assistant_ask_without_receiver.sh`, `.cupcake/signals/last_assistant_deferred_evidence_read.sh`, `.cupcake/signals/last_assistant_deferred_offer.sh`, `.cupcake/signals/last_assistant_described_next_step.sh`, `.cupcake/signals/last_assistant_unexecuted_promise.sh`, `.cupcake/signals/last_assistant_authority_agreement.sh`, `scripts/cupcake_turn_scan.py`
- What moves: Step 1, byte-identical copies only: prompt_text (five identical, idle_hold a near-copy), the 4-line scrub shared by diagnosis/proof/stall_on_friction, sentence_span and clause shared by diagnosis/proof, and stall_on_friction's private is_real_user_prompt (turn_scan already exports one). Step 2: the scrub/sentence_span/clause variants (described_next_step, deferred_evidence_read, unexecuted_promise, ask_without_receiver, deferred_offer) as keyword options, and authority_agreement's assistant_text onto turn_scan's.
- Callers to update: each listed signal's inline heredoc
- Risk: High. Each signal feeds a Stop or UserPromptSubmit policy, and a helper import failure must still fail open. The variants differ (four scrub bodies), so step 2 needs each signal's test-*-signal.py plus scripts/test-cupcake-stop-guards.py fixtures to show unchanged verdicts.
- Duplication read at: prompt_text identical (md5 3834dd38) at .cupcake/signals/last_assistant_admission_with_defence.sh:75, last_assistant_challenged_convention.sh:64, last_assistant_diagnosis_without_fix.sh:682, last_assistant_future_commitment.sh:87, last_assistant_negated_opener.sh:55 (idle_hold.sh:61 differs); scrub identical (bf04e8a5) at diagnosis_without_fix.sh:59, proof_without_observation.sh:69, stall_on_friction.sh:174, with 4 other variants at ask_without_receiver.sh:71, deferred_evidence_read.sh:72, deferred_offer.sh:99, described_next_step.sh:64; sentence_span identical at diagnosis_without_fix.sh:86 / proof_without_observation.sh:158; clause identical at diagnosis_without_fix.sh:97 / proof_without_observation.sh:169; is_real_user_prompt at stall_on_friction.sh:74 vs scripts/cupcake_turn_scan.py:200; assistant_text at authority_agreement.sh:63 vs cupcake_turn_scan.py:216

### 39. Closing-message classifier sentence/quote helpers

- Target: scripts/cupcake_turn_scan.py sentences() and strip_quoted() with keyword flags (for example the quote-length cap), beside prose_paragraphs
- Members: `scripts/cupcake_admission_with_defence.py`, `scripts/cupcake_challenged_convention.py`, `scripts/cupcake_future_commitment.py`, `scripts/cupcake_narrated_action.py`, `scripts/cupcake_ci_running_claim.py`, `scripts/cupcake_unmeasured_estimate.py`, `scripts/cupcake_unbacked_claim.py`, `scripts/cupcake_unscoped_state_claim.py`, `scripts/cupcake_user_own_rule.py`, `scripts/cupcake_turn_scan.py`
- What moves: Six strip_quoted bodies and six sentences bodies, none identical, so the shared versions take flags and each classifier passes the ones that reproduce its verdicts.
- Callers to update: each listed module
- Risk: High. Every one is a Stop guard. Because no two bodies are identical, this is a behavior-preserving rewrite, not a move, and each module's --selftest and test-*-classifier/signal file must show unchanged verdicts. Low confidence that the saving is worth it.
- Duplication read at: strip_quoted at scripts/cupcake_admission_with_defence.py:57, cupcake_challenged_convention.py:49, cupcake_future_commitment.py:40, cupcake_unbacked_claim.py:103, cupcake_unscoped_state_claim.py:228, cupcake_user_own_rule.py:98 (6 distinct hashes); sentences at cupcake_admission_with_defence.py:71, cupcake_challenged_convention.py:61, cupcake_ci_running_claim.py:63, cupcake_future_commitment.py:49, cupcake_narrated_action.py:75, cupcake_unmeasured_estimate.py:247 (6 distinct hashes)

### 40. Stop-signal wrapper preamble and inline heredocs

- Target: new scripts/cupcake_stop_signal.py <module> [<function>] (repo root, CUPCAKE_SIGNAL_EVENT capture, hook_transcript, last_text_turn, the tool_after check, fail-open); the large heredocs move into scripts/cupcake_<name>.py modules
- Members: `.cupcake/signals/last_assistant_commit_ask.sh`, `.cupcake/signals/last_assistant_markdown_rule.sh`, `.cupcake/signals/last_assistant_one_question.sh`, `.cupcake/signals/last_assistant_unmeasured_estimate.sh`, `.cupcake/signals/last_assistant_untailed_agent.sh`, `.cupcake/signals/last_assistant_unwatched_red_stage.sh`, `.cupcake/signals/last_assistant_ready_ask_link.sh`, `.cupcake/signals/last_assistant_filed_not_started.sh`, `.cupcake/signals/last_assistant_diagnosis_without_fix.sh`, `.cupcake/signals/last_assistant_ask_without_receiver.sh`, `.cupcake/signals/last_assistant_stall_on_friction.sh`, `.cupcake/signals/last_assistant_idle_hold.sh`, `.cupcake/signals/last_assistant_described_next_step.sh`, `.cupcake/signals/last_assistant_deferred_evidence_read.sh`, `.cupcake/signals/last_assistant_deferred_offer.sh`, `.cupcake/signals/last_assistant_unexecuted_promise.sh`, `.cupcake/signals/last_assistant_proof_without_observation.sh`
- What moves: The repeated root/event/sys.path/import-with-fail-open block. Then the big inline heredocs (diagnosis_without_fix about 775 lines, ask_without_receiver 409, stall_on_friction 383, idle_hold 362, described_next_step 339, deferred_evidence_read 325, deferred_offer 323, unexecuted_promise 285, proof_without_observation 211) move into modules, the pattern commit_ask, markdown_rule and one_question already use. Each .sh file stays, because cupcake discovers signals by name, and shrinks to an exec of the runner.
- Callers to update: scripts/audit-*-false-positives.py that load signal_body from a .sh heredoc (they go in group 41), AGENTS.md and rego provenance comments that name the .sh files (names unchanged)
- Risk: High. It touches every Stop guard's signal, and a runner bug would fail open for all of them at once, silently. Land it one signal per commit after group 38, running scripts/test-cupcake-stop-guards.py and each test-*-signal.py.
- Duplication read at: .cupcake/signals/last_assistant_prose_words.sh:48-64 and .cupcake/signals/last_assistant_wall_of_text.sh:43-60 show the same root/event/heredoc/import/fail-open preamble; .cupcake/signals/last_assistant_mergeable_claim.sh:70-80 repeats hook_transcript + last_text_turn + tool_after(last_text_index)

### 41. Transcript-replay false-positive audits

- Target: new scripts/cupcake_replay.py (default_transcripts, boundaries, in-process run_signal over a transcript prefix, verdict-parser hook, --diff), plus a --replay flag on each guard's classifier module, matching cupcake_unmeasured_estimate.py and cupcake_markdown_rule.py
- Members: `scripts/audit-admission-with-defence-false-positives.py`, `scripts/audit-challenged-convention-false-positives.py`, `scripts/audit-deferred-evidence-read-false-positives.py`, `scripts/audit-deferred-offer-false-positives.py`, `scripts/audit-described-next-step-false-positives.py`, `scripts/audit-diagnosis-signal-false-positives.py`, `scripts/audit-future-commitment-false-positives.py`, `scripts/audit-narrated-action-false-positives.py`, `scripts/audit-unexecuted-promise-false-positives.py`, `scripts/audit-wall-of-text-false-positives.py`, `scripts/audit-ask-without-receiver-replay.py`, `scripts/audit-idle-hold-replay.py`
- What moves: default_transcripts (12 copies) and is_real_user_prompt (9 copies in the audits) go, using cupcake_turn_scan's. audit-described-next-step's in-process signal_body loader is the base. audit-idle-hold-replay's stand_in stays as an idle-hold hook. The 12 audit scripts are then deleted.
- Callers to update: AGENTS.md (names scripts/audit-idle-hold-replay.py in the idle-hold paragraph), rego and signal provenance comments citing the audits (e.g. last_assistant_wall_of_text.sh header names audit-wall-of-text-false-positives.py)
- Risk: Low for gates: nothing in check.sh runs any audit. The only live pointer is AGENTS.md's idle-hold replay line, which must name the new command.
- Duplication read at: is_real_user_prompt identical (ddcd343b) at scripts/audit-challenged-convention-false-positives.py:58, audit-deferred-evidence-read-false-positives.py:58, audit-deferred-offer-false-positives.py:59, audit-described-next-step-false-positives.py:63, audit-diagnosis-signal-false-positives.py:102, audit-future-commitment-false-positives.py:57, audit-unexecuted-promise-false-positives.py:42 (vs scripts/cupcake_turn_scan.py:200); default_transcripts in all 12, e.g. identical (12bca086) at audit-deferred-evidence-read-false-positives.py:69, audit-deferred-offer-false-positives.py:70, audit-described-next-step-false-positives.py:74, audit-unexecuted-promise-false-positives.py:53, audit-wall-of-text-false-positives.py:42

### 42. Last typed user prompt readers

- Target: scripts/cupcake_push_authorization.py (or a scripts/cupcake_transcript.py split from it) as the one owner of 'last typed prompt', for a tool call or for the transcript head
- Members: `scripts/cupcake_push_authorization.py`, `scripts/cupcake_tool_miss_report.py`, `scripts/cupcake_task_stop_waiting_agent.py`, `scripts/cupcake_correction_first.py`, `scripts/cupcake_commit_ask.py`, `scripts/cupcake_session_tasks.py`, `scripts/cupcake_turn_scan.py`
- What moves: prompt_for_call and prompt_at_head move from tool_miss_report to the owner. task_stop_waiting_agent.last_typed_prompt, correction_first.latest_typed_prompt and commit_ask._typed_prompt_index call it. session_tasks.read_events (tail and needle modes) folds into turn_scan.load_events as optional arguments.
- Callers to update: scripts/cupcake_task_stop_waiting_agent.py:383, scripts/cupcake_correction_first.py:957, scripts/cupcake_commit_ask.py:370, scripts/cupcake_session_tasks.py:251,288
- Risk: High. cupcake_push_authorization is the push and commit authorization reader (git_block_any_push, git_commit_authorization); a regression there either blocks every authorized push or admits an unauthorized one. Run test-push-authorization-signal.py, test-commit-authorization-signal.py, test-task-stop-waiting-agent-signal.py, test-correction-first-signal.py and the session-tasks selftest.
- Duplication read at: scripts/cupcake_push_authorization.py:305 TranscriptIndex, :659 prompt_text, :725 last_prompt; scripts/cupcake_tool_miss_report.py:102 prompt_at_head, :138 prompt_for_call; scripts/cupcake_task_stop_waiting_agent.py:383 last_typed_prompt; scripts/cupcake_correction_first.py:957 latest_typed_prompt; scripts/cupcake_commit_ask.py:370 _typed_prompt_index; scripts/cupcake_session_tasks.py:251 read_events, :288 read_needle_events

### 43. cupcake eval event harness

- Target: new scripts/cupcake_eval_harness.py with bash_event() and run_engine(event, policy_dir=None, env=None, log_level='error'); cupcake-check-command.py stays as its CLI (bd memories point at it)
- Members: `scripts/cupcake-check-command.py`, `scripts/test-cupcake-delivered-shape.py`, `scripts/test-cupcake-policies.py`, `scripts/test-commit-authorization-signal.py`, `scripts/test-push-authorization-signal.py`, `scripts/test-tool-miss-report-signal.py`
- What moves: The PreToolUse Bash event builder (from test-cupcake-delivered-shape.py:206) and the `cupcake eval --harness claude --strict --log-level error` subprocess call.
- Callers to update: the five test scripts' own engine calls
- Risk: Medium. These are the policy test suites check.sh runs, so a harness bug can make them pass vacuously. Keep the assertion that the engine actually ran.
- Duplication read at: cupcake eval --harness claude argv at scripts/cupcake-check-command.py:122, scripts/test-cupcake-delivered-shape.py:175, scripts/test-cupcake-policies.py:37, scripts/test-commit-authorization-signal.py:909, scripts/test-push-authorization-signal.py:1168, scripts/test-tool-miss-report-signal.py:141; bash_event at scripts/test-cupcake-delivered-shape.py:206

### 44. Cupcake signal test kit

- Target: new scripts/signal_test_kit.py: run_signal(signal, events, *, event='Stop', cwd=None, env=None) plus user/assistant_text/tool_result/assistant_tool builders
- Members: `scripts/test-ask-without-receiver-signal.py`, `scripts/test-authority-agreement-signal.py`, `scripts/test-authorize-run-stamp-signal.py`, `scripts/test-correction-first-signal.py`, `scripts/test-deferred-evidence-read-signal.py`, `scripts/test-deferred-offer-signal.py`, `scripts/test-described-next-step-signal.py`, `scripts/test-diagnosis-signal.py`, `scripts/test-idle-hold-signal.py`, `scripts/test-inline-user-command-signal.py`, `scripts/test-live-er-run-signal.py`, `scripts/test-markdown-rule-signal.py`, `scripts/test-native-ownership-vocab-signal.py`, `scripts/test-rego-compile-check-signal.py`, `scripts/test-stall-on-friction-signal.py`, `scripts/test-task-stop-waiting-agent-signal.py`, `scripts/test-tool-miss-report-signal.py`, `scripts/test-unbacked-claim-signal.py`, `scripts/test-unclosed-finished-agents-signal.py`, `scripts/test-unexecuted-promise-signal.py`, `scripts/test-unexplained-running-tasks-signal.py`, `scripts/test-unmeasured-estimate-signal.py`, `scripts/test-untailed-agent-signal.py`, `scripts/test-untailed-long-run-signal.py`, `scripts/test-wall-of-text-signal.py`, `scripts/test-turn-scan-from-end.py`
- What moves: 25 run_signal copies (temp session.jsonl, bash the signal with {transcript_path} on stdin) and 21 user(), 10 assistant_text(), 10 tool_result(), 5 assistant_tool() builders. Every test file stays. Converting pure Stop-verdict cases into .cupcake/tests/fixtures/*.jsonl for test-cupcake-stop-guards.py is a later, separate step.
- Callers to update: each listed test file
- Risk: Medium. All are check.sh stages, and AGENTS.md names several. A kit bug fails all of them at once, which is loud rather than silent. Variants that pass cwd/env or a HOME layout (authorize-run-stamp, task-stop-waiting-agent) need those as kit options.
- Duplication read at: run_signal at scripts/test-ask-without-receiver-signal.py:195, test-authority-agreement-signal.py:60, test-idle-hold-signal.py:63, test-wall-of-text-signal.py:66 (25 in total); user() at test-ask-without-receiver-signal.py:25, test-idle-hold-signal.py:27 (21 in total); assistant_text at test-authority-agreement-signal.py:41, test-diagnosis-signal.py:128 (10 in total)

### 45. Pre-push shell test kit

- Target: new scripts/lib/shell-test-kit.sh (ok, bad, finish, git_clean, make_fixture_repo, stub_block_main, run_hook), sourced by each test; beside scripts/lib/cpu-courtesy.sh
- Members: `scripts/test-pre-push-agent-worktree-ledger.sh`, `scripts/test-pre-push-authorized-teardown.sh`, `scripts/test-pre-push-deletion-only.sh`, `scripts/test-pre-push-dirty-tree.sh`, `scripts/test-pre-push-gates-pushed-ref.sh`, `scripts/test-pre-push-green-cache.sh`, `scripts/test-pre-push-scrubs-git-env.sh`, `scripts/test-er-push-watched-ref-carries-work.sh`, `scripts/test-cpu-courtesy.sh`, `scripts/test-git-pre-push-block-main.sh`
- What moves: The ok()/bad() reporters and fail counter, the git_clean env-scrub array, fixture repo bootstrap and run_hook. Each test file stays.
- Callers to update: each listed test (source the kit), scripts/check.sh shellcheck lines for each test (2260-2281 per the bucket report); test-pre-push-dirty-tree.sh has none
- Risk: Medium. All run in check.sh (check.sh:1311-1352) and guard the pre-push hook itself. A sourced kit must resolve by a path that works from a linked worktree with GIT_DIR exported (the scrub test's whole point).
- Duplication read at: ok()/bad() at scripts/test-pre-push-agent-worktree-ledger.sh:28-29, test-pre-push-authorized-teardown.sh:24-25, test-pre-push-deletion-only.sh:24-25, test-pre-push-gates-pushed-ref.sh:15-16, test-pre-push-green-cache.sh:20-21; git_clean=(env -u GIT_DIR ...) at test-pre-push-agent-worktree-ledger.sh:40, test-pre-push-authorized-teardown.sh:34, test-pre-push-gates-pushed-ref.sh:27, test-git-pre-push-block-main.sh:10, test-er-push-watched-ref-carries-work.sh:39; run_hook at test-pre-push-agent-worktree-ledger.sh:91, test-pre-push-gates-pushed-ref.sh:93, test-pre-push-green-cache.sh:78

### 46. Cupcake hook engine-failure tests

- Target: scripts/test-cupcake-hook-engine-failure.py --hook <path> (default scripts/cupcake-hook.sh; GLOBAL_HOOK_UNDER_TEST honored) plus the lib/ byte-identity assertion
- Members: `scripts/test-cupcake-hook-engine-failure.py`, `scripts/test-global-cupcake-hook-engine-failure.py`
- What moves: The shared check/git/transcript/stop_event/pre_tool/blocked helpers. The only difference is which hook is under test and the global-tree fixture.
- Risk: Low. Only the repo-hook test is wired. The global variant is run by hand, and keeping it as a --hook mode preserves that.
- Duplication read at: identical helpers: check scripts/test-cupcake-hook-engine-failure.py:34 / scripts/test-global-cupcake-hook-engine-failure.py:41, git :40/:47, transcript :80/:90, stop_event :93/:103, pre_tool :104/:114, blocked :116/:126

### 47. One guard, several test entry points

- Target: scripts/test-wall-of-text-signal.py (gains an in-process classifier phase); scripts/cupcake_correction_first.py --selftest (gains the corpus pass)
- Members: `scripts/test-wall-of-text-classifier.py`, `scripts/test-wall-of-text-signal.py`, `scripts/test-cupcake-correction-classifier.py`, `scripts/cupcake_correction_first.py`
- What moves: test-wall-of-text-classifier becomes a phase of the signal test. test-cupcake-correction-classifier's 114-line corpus loop becomes a --selftest phase.
- Callers to update: scripts/check.sh:1468 (test-wall-of-text-classifier.py) and :1631 (test-cupcake-correction-classifier.py), with their docs/ci-gate-portability.tsv ledger rows, scripts/check.sh:1613 comment, .cupcake/policies/claude/correction_encoded_first.rego (comment naming the classifier test), AGENTS.md (names test-cupcake-correction-classifier.py in the correction-first paragraph)
- Risk: Medium. These are check.sh stages, and an agent-worktree push refuses a check.sh step without a ledger row, so check.sh and the ledger change together.
- Duplication read at: scripts/check.sh:1468 runs test-wall-of-text-classifier.py and :1631 runs test-cupcake-correction-classifier.py beside cupcake_correction_first --selftest; test-wall-of-text-classifier.py:7 names the same .cupcake/signals/last_assistant_wall_of_text.sh that test-wall-of-text-signal.py:66 runs

### 48. Env/marker feature-gate twins

- Target: new scripts/policy_fact_gate.py imported by both gates (two thin entry points kept, so hooks and ledger names survive)
- Members: `scripts/check-env-gate-comments.py`, `scripts/check-marker-file-gates.py`, `scripts/check-reload-trace-policy.py`
- What moves: to_json, relative, match_is_code, rego_code_only, policy_facts_from_text, load_baseline_data, load_diagnostic_gates, policy_findings, deprecation_findings, _blank_nothing, _blank_everything and check. Only scan_findings and facts_from_text stay per gate. In the same change, re-arm both --selftest steps that check.sh:1536-1545 left commented out as UNWIRED: both flags now exist.
- Callers to update: scripts/check.sh:1536-1546, scripts/check-git-hooks-installed.sh:90-91, .githooks/pre-commit (runs both per the bucket report), scripts/test-precommit-fmt-scope.py:75, scripts/test-env-gate-comments.py:17 and scripts/test-marker-file-gates.py:17 (path-load the checkers), docs/ci-gate-portability.tsv:113-116
- Risk: Medium. Both are check.sh and pre-commit gates. Keeping the two filenames avoids touching the hook lists, and the re-armed selftests catch drift.
- Duplication read at: identical (1.00): relative scripts/check-env-gate-comments.py:135 / scripts/check-marker-file-gates.py:181, rego_code_only :162/:208, policy_facts_from_text :215/:310, load_baseline_data :259/:346, _blank_nothing :359/:462, _blank_everything :369/:472, check :385/:489; match_is_code 0.95 :142/:188; policy_findings 0.94 :273/:360; --selftest exists at check-env-gate-comments.py:580 and check-marker-file-gates.py:741 while check.sh:1540,1545 keep it commented out

### 49. Telemetry counter census

- Target: scripts/check-oracle-writers.py reporting both directions (read-but-unwritten and declared-but-unwritten) from one walk
- Members: `scripts/check-oracle-writers.py`, `scripts/check-counter-writers.py`
- What moves: asm_written_names (identical), load_allowlist and the .rs walk. Keep check-counter-writers' worktree-safe repo_sources as the single walker. Both allowlists and the union of both selftests stay.
- Callers to update: scripts/check.sh:1360-1361,1370-1371 and their ledger rows
- Risk: Medium. Two check.sh gates become one, and check.sh:521 notes check-oracle-writers was ~22s, so the merged walk must not double the cost.
- Duplication read at: scripts/check-oracle-writers.py:121 asm_written_names == scripts/check-counter-writers.py:127 (1.00); load_allowlist at check-oracle-writers.py:177 / check-counter-writers.py:157; repo_sources at :189 / :169

### 50. ME3-shipped DLL enumeration

- Target: importable scripts/me3_dll_list.py exposing shipped_packages()/shipped_pairs() (me3-dll-list.py kept as its CLI)
- Members: `scripts/me3-dll-list.py`, `scripts/check-me3-dll-catalog.py`, `scripts/check-me3-dll-conflicts.py`, `scripts/er-dll-closure.py`, `scripts/gen-installer-catalog.py`
- What moves: shipped_packages (catalog and conflicts) and shipped_pairs (dll-closure and installer catalog), each of which re-loads the same sibling by path.
- Callers to update: scripts/check-me3-dll-catalog.py:81, scripts/check-me3-dll-conflicts.py:81, scripts/er-dll-closure.py:110, scripts/gen-installer-catalog.py:79
- Risk: Medium. The catalog and conflict checks are gates, and the installer catalog is release output, so the enumeration must yield the same list. Diff the outputs before and after.
- Duplication read at: scripts/check-me3-dll-catalog.py:81 shipped_packages vs scripts/check-me3-dll-conflicts.py:81 (0.87); scripts/er-dll-closure.py:110 shipped_pairs == scripts/gen-installer-catalog.py:79 (1.00)

### 51. Rust comment stripper and source walker

- Target: scripts/repo_source_scan.py: rust_code_only(text, keep_strings=False) (from rva_symbols.code_only) beside the existing rust_source_files()
- Members: `scripts/repo_source_scan.py`, `scripts/rva_symbols.py`, `scripts/check-fnv1a-owner.py`, `scripts/check-prologue-bytes.py`, `scripts/check-hook-batch-abort.py`, `scripts/check-hook-log-sink.py`, `scripts/check-no-thread-suspension.py`, `scripts/check-profile-summary-layout.py`, `scripts/check-stale-rva-calls.py`, `scripts/check-union-hook-abi.py`, `scripts/check-refactor-equivalence.py`, `scripts/const_fold.py`, `scripts/audit-fromsoft-candidates.py`, `scripts/check-detour-rva-coverage.py`, `scripts/check-constant-feature-gates.py`, `scripts/check-object-field-offsets.py`, `scripts/check-windows-proof-render.py`, `scripts/check-counter-writers.py`, `scripts/check-profile-select-chrome-answered.py`
- What moves: Each gate's private comment blanker (code_only, strip_comments, blank_comments, mask_comments_and_strings, source_without_comments_or_strings) and its private os.walk/rglob over crates/. rva_symbols.rust_sources becomes a wrapper or goes.
- Callers to update: every listed gate
- Risk: High in aggregate. Every member is a check.sh gate, the blankers differ (strings kept or blanked, nested block comments, line vs block), and a walker that skips worktrees differently changes what each gate sees. Do it one gate per commit, each with its own --selftest.
- Duplication read at: scripts/rva_symbols.py:70 code_only (83 lines) vs scripts/check-fnv1a-owner.py:43 code_only, scripts/check-prologue-bytes.py:103 code_only, scripts/check-hook-batch-abort.py:124 mask_comments_and_strings, scripts/check-hook-log-sink.py:73 strip_comments, scripts/check-stale-rva-calls.py:94 strip_comments, scripts/check-union-hook-abi.py:182 blank_comments, scripts/const_fold.py:174 strip_comments, scripts/check-profile-summary-layout.py:79; walkers: scripts/repo_source_scan.py:70 rust_source_files vs scripts/rva_symbols.py:155, check-detour-rva-coverage.py:126, check-constant-feature-gates.py:82, check-object-field-offsets.py:1426, check-windows-proof-render.py:86, check-counter-writers.py:169

### 52. MemAvailable wait

- Target: new scripts/er_mem.py: mem_available_gib() and wait_for_memory(start_gib, poll_s)
- Members: `scripts/er-mechanics-resume.py`, `scripts/er-mechanics-attack-similarity.py`, `scripts/er-mechanics-true-combo-sweep.py`, `scripts/er-builds-pvp.py`, `scripts/gen-r3-weapon-boards.py`
- What moves: Five /proc/meminfo MemAvailable readers in three shapes. er-mechanics-resume keeps only its supervise loop on top.
- Callers to update: scripts/check-no-timeouts.py:114-127 (describes this wait in four of them; keep its exemption logic aligned)
- Risk: Medium. These are the long runs that resume after memory pressure, and gen-r3-weapon-boards is a board generator, so editing it changes weapon_boards.inputs hashes (check.sh warns unless crates/er-r3-view or the generator changes, and here the generator does change).
- Duplication read at: scripts/er-mechanics-resume.py:41 mem_available vs scripts/er-mechanics-attack-similarity.py:4371 (0.88); scripts/er-builds-pvp.py:2116 mem_available_gib vs scripts/er-mechanics-true-combo-sweep.py:2477 (0.97); scripts/gen-r3-weapon-boards.py:1231 meminfo_available

### 53. GFx SWF tag walkers

- Target: scripts/gfx_display_list.py as the one inspector (--edittext, --counts) over a new scripts/gfx_swf.py (Bits, header parse, recursive tag walk, TAGN)
- Members: `scripts/gfx_display_list.py`, `scripts/gfx_edittext_dump.py`, `scripts/gfx_inventory_deep.py`, `scripts/gfx_features.py`, `scripts/gfx_verify_tags.py`, `scripts/gfx_tag_diff.py`, `scripts/gfx_text_width.py`, `scripts/gfx-abc-dump.py`
- What moves: Five Bits/BitReader classes and seven tag-stream walkers (code = word>>6, long length at 0x3f). gfx_edittext_dump becomes --edittext, keeping its CXFORMWITHALPHA fix; gfx_inventory_deep becomes --counts. gfx_features, gfx_verify_tags (gfx_tag_diff supersedes it) and gfx-abc-dump are deleted. gfx_tag_diff and gfx_text_width import gfx_swf.
- Callers to update: .claude/skills/edit-menu-gfx/SKILL.md (names gfx_features, gfx_verify_tags, gfx_inventory_deep, gfx_display_list, gfx_tag_diff), crate comments naming gfx_display_list / gfx_tag_diff / gfx_text_width (crates/er-gfx/src/announce_notice.rs, edit.rs, title_05_010*.rs, options_02_040*.rs, build_url_02_990.rs, er-quit-menu-core row_text.rs, er-save-picker-core model.rs; filenames kept, so no edit needed), bd memory only-two-editable-textfields-in-menu-corpus-02990-02991-2026-08-23 (names gfx_edittext_dump as the proof to re-run)
- Risk: Low to medium. No gate runs them, but crate comments and the skill point at gfx_tag_diff and gfx_text_width as the way to reproduce numbers, so their outputs must not change.
- Duplication read at: class Bits at scripts/gfx_display_list.py:24, scripts/gfx_edittext_dump.py:17, scripts/gfx_features.py:18, scripts/gfx_inventory_deep.py:17 (__init__ 0.95 / ub 0.91 vs display_list); BitReader at scripts/gfx_verify_tags.py:37; >>6 tag decode at gfx_display_list.py:172, gfx_edittext_dump.py:87, gfx_features.py:110, gfx_inventory_deep.py:39, gfx_tag_diff.py:40, gfx_text_width.py:55, gfx_verify_tags.py:124; TAGN at gfx_display_list.py:17 and gfx_inventory_deep.py:9

### 54. Sibling-script loader helper

- Target: new scripts/er_sibling.py: load(fname, name=None), cached in sys.modules under one key (name with '-' -> '_')
- Members: `183 scripts/*.py that define a spec_from_file_location loader (e.g. scripts/er-mechanics-ashes.py:72, scripts/er-mechanics-ash-interrupt.py:149, scripts/er-builds-pvp.py:173, scripts/er-weapon-build.py:593, scripts/gen-r3-weapon-boards.py:653, scripts/planner-best-infusions.py:38, scripts/regulation-ammo-census.py:72)`
- What moves: Every _load/_mod/_sibling/_sib/load_module copy, which today disagree on caching and on the module key. Keep explicit second-instance names where a script loads a deliberate separate copy (rune-tears, gen-r3-weapon-boards' 'er_mechanics_weapon_card_gen').
- Callers to update: all 183 defining scripts
- Risk: High by breadth. Unifying the sys.modules key changes module identity where two scripts loaded the same file under different keys (er-mechanics-class-best.py and er-builds-pvp-ablate.py work around that today). Board-input scripts' hashes in weapon_boards.inputs change. Gates that path-load checkers (test-*.py load_checker) are in the set. Do it last, mechanically, in batches by family.
- Duplication read at: python sweep: 183 scripts/*.py have a def wrapping spec_from_file_location within 8 lines, under at least 15 names: scripts/er-mechanics-ashes.py:72 _load, scripts/er-mechanics-ash-interrupt.py:149 _sib, scripts/er-builds-optimize.py:91 _sibling, scripts/er-mechanics-backstab.py:54 _mod, scripts/er-npc-planner-link.py:57 load_module, scripts/er-build-to-save.py:96 load_script, scripts/generate-pvp-allowed.py:305 load_sibling

## 4. Duplication no group covers yet

- PE header and section parsing: 38 files parse `e_lfanew` themselves. One `scripts/pe_image.py` for function_extent and ersc_image to build on.
- Game pid lookup: wait-for-game-exit.py, er-winedbg-watchpoint.py, er-run-branch.py and er-frida-attach-probe.py re-implement `er_run_lib.game_pid`.
- Rust source walkers: 47 files walk `rglob('*.rs')` without repo_source_scan; group 51 lists 19.
- RVA constant parsing in check-no-rva-zero, check-rva-alias-drift, check-stale-rva-calls and check-shared-hook-rvas; only check-detour-rva-coverage imports rva_symbols.
- Save-file BND4 readers: er_save_slot.py, er-save-active-slots.py and er-build-to-save.py beside save-slot-oracle's walk.
- Disassembly wrappers: disas-va.sh (hard-codes a /home path), dump-data-va.sh, disas-deobf.sh, colorize-disasm.py, pe-disas.py.
- watch-workflow.sh does its own kitty placement instead of kitty-user-command's.
- Tests nothing runs: test-elden-ring-invasion-range.py, test-global-cupcake-hook-dedupe.py, test-global-cupcake-hook-engine-failure.py, test-throttle-affinity.py, test-turn-scan-from-end.py. Wire into check.sh or delete.

## 5. Rejected families

- teardown-excuse signals (push_teardown + user_asked_teardown): Not duplication. The shared part, the last-typed-prompt read, is already one function (cupcake_user_asked_teardown.py:47-50 imports last_prompt from cupcake_push_authorization, and cupcake_push_teardown.py:53 imports the module). The two judgments differ: the `authorize <sha>` push form plus branch tips and spent-ledger at cupcake_push_teardown.py:62-99, and close/quit/kill wording at cupcake_user_asked_teardown.py:70-95. Merging saves one read per teardown command but rewrites teardown_must_relaunch.rego:241-272 and two check.sh selftests (check.sh:1864,1870).
- Full merge of the 'closer ended on unstarted work' Stop signals: Each signal feeds its own tested policy with its own fixtures. Their shared helpers are handled by group 38. Merging the signals themselves would fold separate rules into one.
- Seamless ersc.dll stage/restore (.auto/runtime_probe.sh vs ~/Elden/restore-seamless-coop-dll.sh): No in-repo change is needed. runtime_probe.sh's EXIT trap (.auto/runtime_probe.sh:16-37) restores on any later run whatever the mode, and the other copy lives outside the repo (~/Elden/restore-seamless-coop-dll.sh). Retiring or keeping the ~/Elden script is a call outside this repo.
- kitty tail helpers (kitty-tail-push into kitty-tail-task): Their launch_argv bodies differ (kitty-tail-task.py:554 vs kitty-tail-agent.py:89 at 0.13 and kitty-tail-push.py:130 at 0.47). Folding push into task means changing .cupcake/signals/last_assistant_untailed_long_run.sh:196, no_unwatched_red_stage.rego, three fixtures and docs/agents/kitty-push-and-build-tabs.md:14 for little shared code.
- launch/probe contract line scanners (check-launch-guardrails vs check-runtime-probe-contract): Only to_json is shared (check-launch-guardrails.py:119 == check-runtime-probe-contract.py:79). The contracts differ, and a module for one 3-line function plus a dataclass is not worth a gate change.
- me3 release stagers (stage-autoload-release.sh / stage-net-effects-release.sh): 0.29 line similarity. Both are small, the autoload one is pinned by gates, and the shared steps are generic cargo-xwin + profile writes.
- banned Rust call gates (check-no-lossy-utf8 into check-no-unguarded-cstr-from-ptr): No shared function found (0.32 whole-file similarity). Merging rewrites AGENTS.md's lint list, no_lint_before_commit.rego, no_whole_check_sh.rego, their tests and pre-commit, for a 57-line gate.
- static title-menu checks (check-native-continue-static + check-menu-constructor-static): The function-level comparison found no shared function. The decoders have different names and shapes, and both are check.sh gates (check.sh:1524-1525). Moving rel32/rip-lea decoders into er_game_image may be worth doing, but the duplication was not confirmed here.
- check-world-lost vs er-switch-timeline: No shared function found. The two bucket entries contradict each other on direction (each proposes folding into the other). They are two readers of one field, not two copies of one job.
- whole-build ranker (er-mechanics-roar-build into er-weapon-build): A model-design question (make the ash a parameter), not duplicated code. It needs its own investigation of roar-build's resumable stages.
- gamescope launch pair (er-run-gamescope.sh / gamescope-er-run.sh): The inner and outer halves of one launch (0.21 similarity), not two copies. Collapsing into one self-reinvoking script saves a file and gains nothing.
- vs-patch prototype sweep vs vsplice_sweep.rs: Not confirmed in this pass: scripts/vsplice/src/bin/vsplice_sweep.rs was not read, so the claim that it covers every prototype step is unverified. Read it before deleting the sweep scripts.
- Mushroom Man Route A shell pipeline: Not confirmed in this pass: tools/mushroom-man-builder was not read against the eight route_a/package scripts. This may be a valid delete but needs that read first.
- Bucket families not confirmed at code level in this pass: Not verified here, so no group was proposed: field-offset OWNERS module, aip/collision under-floor audits, single-DLL ME3 profile builders, hook-installer abort detectors, per-DLL me3 launch shells and standalone launchers, env-preset probe wrappers, bespoke launch+watch+teardown probes, save-write evidence, save slot grammar (er_save_slot vs save-slot-oracle), er-reload-trace parsers, asset corpus readers, behbnd tools, adoption statistics, PvP ranking comparison runners, HKS chunk parsers, moveset join, pad CLIs, option-menu finders (er-find-seamless-osm vs ersc-osm-tagscan: no shared function found), harness command writers, flver readers, Hyprland window module (beyond group 23), launch/session watchers, bash git-target lexers, CPU throttle helpers, orphaned multi-load-proof-monitor pair, hand-rolled i/N progress counters, class/stat-spread sweep (status-infusions _job vs class-by-weapon _job is only 0.46 similar at :55/:59), combo-loadout mode report beyond group 15. Each needs the same path:line read before it gets a PR.

## 6. Merge verdicts by script

| Script | Into | Why |
|---|---|---|
| `.cupcake/signals/ci_state_for_branch.sh` | new scripts/cupcake_ci_state.py (shared gh-checks verdict function); the signal file stays as the discovery entry | Live (auto-discovered signal read by a loaded policy). Its inline python CI verdict (lines 54-87) is re-implemented in last_assistant_mergeable_claim.sh:47-66, and the two copies already disagree: ... |
| `.cupcake/signals/last_assistant_admission_with_defence.sh` | scripts/cupcake_turn_scan.py (prompt_text helper); signal file stays | Live. Carries a byte-identical inline prompt_text (line 75) also copied into challenged_convention:64, diagnosis_without_fix:682, future_commitment:87, negated_opener:55; turn_scan already has a na... |
| `.cupcake/signals/last_assistant_authority_agreement.sh` | scripts/cupcake_turn_scan.assistant_text (drop the local copy) | Live for two policies. Defines its own assistant_text (line 63) next to scripts/cupcake_turn_scan.py:216 assistant_text with a different body; one implementation should serve both. |
| `.cupcake/signals/last_assistant_authorize_without_run_stamp.sh` | shared worktree helper (scripts/cupcake_stamped_run.worktrees or a new scripts/cupcake_git_worktrees.py) | Live. Its inline worktrees()/checkouts() (lines 113,120) re-parse `git worktree list --porcelain`, as do scripts/cupcake_stamped_run.py:143, scripts/cupcake_commit_ask.py:285 and scripts/cupcake_wo... |
| `.cupcake/signals/last_assistant_challenged_convention.sh` | scripts/cupcake_turn_scan.py (prompt_text helper); signal stays | Live; carries the identical prompt_text copy (line 64). |
| `.cupcake/signals/last_assistant_deferred_evidence_read.sh` | new scripts/cupcake_deferred_evidence_read.py using a shared prose module (scrub/blank/sentence_span) | Live, but it overlaps diagnosis_without_fix's `unread` arm by design (the policy at no_deferred_evidence_read.rego:76 reads both signals and yields to that arm) and re-implements scrub (line 72), b... |
| `.cupcake/signals/last_assistant_deferred_offer.sh` | new scripts/cupcake_deferred_offer.py using a shared prose module | Live; ~300 inline lines re-implementing scrub (line 99) and sentences (216). |
| `.cupcake/signals/last_assistant_described_next_step.sh` | new scripts/cupcake_described_next_step.py using a shared prose module | Live; re-implements scrub (64), sentence_span (196), clause (231) that also exist in four sibling signals. |
| `.cupcake/signals/last_assistant_diagnosis_without_fix.sh` | new scripts/cupcake_diagnosis.py module plus shared prose module | Live for two policies. Largest inline signal; scrub (59), sentence_span (86), clause (97) are byte-identical to proof_without_observation.sh:69/158/169 and scrub to stall_on_friction.sh:174; prompt... |
| `.cupcake/signals/last_assistant_future_commitment.sh` | scripts/cupcake_turn_scan.py (prompt_text helper); signal stays | Live; carries the identical prompt_text copy (line 87). |
| `.cupcake/signals/last_assistant_idle_hold.sh` | new scripts/cupcake_idle_hold.py module; prompt_text from cupcake_turn_scan | Live for two policies. ~330 inline lines; its prompt_text (line 61) is a near-copy of the five-way duplicate. |
| `.cupcake/signals/last_assistant_mergeable_claim.sh` | new scripts/cupcake_ci_state.py (shared with ci_state_for_branch.sh); signal stays | Live. Lines 40-66 re-implement the gh pr checks verdict of ci_state_for_branch.sh:54-87 with different SKIPPED/NEUTRAL handling, though its header says it is computed the same way. It also inlines ... |
| `.cupcake/signals/last_assistant_negated_opener.sh` | scripts/cupcake_turn_scan.py (prompt_text helper); signal stays | Live; carries the identical prompt_text copy (line 55) and field() identical to one_question.sh:64. |
| `.cupcake/signals/last_assistant_proof_without_observation.sh` | new scripts/cupcake_proof_claim.py using a shared prose module | Live; scrub (69), sentence_span (158), clause (169) are byte-identical to diagnosis_without_fix.sh:59/86/97. |
| `.cupcake/signals/last_assistant_prose_words.sh` | .cupcake/signals/last_assistant_wall_of_text.sh (emit both lines from one transcript read; update wall_of_text.rego required_signals and lines 114-117) | Only consumer is wall_of_text.rego, which also reads last_assistant_wall_of_text. Its header says it measures the same longest contiguous prose run with the same turn_scan helpers. Two signals read... |
| `.cupcake/signals/last_assistant_stall_on_friction.sh` | new scripts/cupcake_stall_on_friction.py; reuse cupcake_turn_scan.is_real_user_prompt and the shared scrub | Live. Defines its own is_real_user_prompt (signal def list) while scripts/cupcake_turn_scan.py exports is_real_user_prompt, and its scrub (line 174) is byte-identical to diagnosis_without_fix's. |
| `.cupcake/signals/last_assistant_unexecuted_promise.sh` | new scripts/cupcake_unexecuted_promise.py using a shared prose module | Live; re-implements blank (62), sentence_span (183), clause (202) found in four siblings. |
| `.cupcake/signals/user_asked_teardown.sh` | .cupcake/signals/push_teardown.sh (one teardown-excuse signal backed by one merged reader) | Live, but it is the second of two signals that ask the same question for teardown_must_relaunch.rego: does the user's last typed message excuse a standalone teardown? push_teardown.sh asks it for `... |
| `scripts/analyze-reload-fps-oracle-diff.py` | scripts/gpu-oracle-delta.py | Superseded by scripts/gpu-oracle-delta.py, whose header (line 4) says it implements the precise measurement this coarse script approximates, for the active goal switch-reload-framerate-parity-accep... |
| `scripts/analyze-vanilla-reload-fps.py` | scripts/gpu-oracle-delta.py | The active goal still needs a vanilla first-load vs reload frame_ms delta (switch-reload-framerate-parity-acceptance.md:70, D_van). gpu-oracle-delta.py already windows frame_ms per load epoch for t... |
| `scripts/arxan-chase-fragment.py` | scripts/call-graph.py (rebuilt on er_game_image + function_extent) | No tracked reference. bd memory er-to-llvm-oven-lives-on-pr4-not-deleted-2026-09-14 lists it among main's Arxan tooling. It has its own image locator (line 25), .pdata enclosing lookup (line 59) an... |
| `scripts/audit-admission-with-defence-false-positives.py` | new scripts/cupcake_replay.py (shared default_transcripts/boundary/run-signal/diff) plus a --replay flag on scripts/cupcake_admission_with_defence.py | Nothing executes it; it re-implements is_real_user_prompt and default_transcripts, which cupcake_turn_scan.py:200 already defines, and it shares its whole skeleton with 11 sibling audit-*-false-pos... |
| `scripts/audit-ask-without-receiver-replay.py` | new scripts/cupcake_replay.py; replay entry becomes --replay of the ask-without-receiver signal module | Agent ran it on 2026-11-11 only. Its signal_body/run_once/replay/diff are duplicated almost verbatim in audit-idle-hold-replay.py. |
| `scripts/audit-challenged-convention-false-positives.py` | new scripts/cupcake_replay.py plus --replay on scripts/cupcake_challenged_convention.py | Nothing runs it. It has the same is_real_user_prompt/default_transcripts/fields/verdict/audit skeleton as the other replay audits. |
| `scripts/audit-deferred-evidence-read-false-positives.py` | new scripts/cupcake_replay.py (run_signal over transcript prefix) with --replay on the guard's signal | The only reference is a provenance comment. It re-implements the shared transcript-replay skeleton. |
| `scripts/audit-deferred-offer-false-positives.py` | new scripts/cupcake_replay.py | The signal cites it only in a comment, and it duplicates the replay skeleton. |
| `scripts/audit-described-next-step-false-positives.py` | new scripts/cupcake_replay.py (its signal_body/audit_fast in-process loader is the best base for the shared module) | Only comments reference it. Its in-process loader duplicates audit-ask-without-receiver-replay.py's signal_body. |
| `scripts/audit-diagnosis-signal-false-positives.py` | new scripts/cupcake_replay.py with per-rule verdict parsers | Comments cite it as the way to re-measure, but nothing executes it. Its per-arm verdict functions are the only part that is not shared. |
| `scripts/audit-future-commitment-false-positives.py` | new scripts/cupcake_replay.py plus --replay on scripts/cupcake_future_commitment.py | Only a provenance comment references it, and it duplicates the replay skeleton. |
| `scripts/audit-idle-hold-replay.py` | new scripts/cupcake_replay.py (keep its stand_in as the idle-hold-specific hook); update AGENTS.md:329 | AGENTS.md names it, so the replay capability must survive. Its loader/replay/diff were copied from audit-ask-without-receiver-replay.py (its own docstring, line 16 says so). |
| `scripts/audit-narrated-action-false-positives.py` | new scripts/cupcake_replay.py plus --replay on scripts/cupcake_narrated_action.py | Nothing executes it. It is the template the admission audit copied (same event_text/verdict/audit functions). |
| `scripts/audit-unexecuted-promise-false-positives.py` | new scripts/cupcake_replay.py | No tracked file names it, and the memory records an old finding rather than pointing to it as the current way. It duplicates the replay skeleton. |
| `scripts/audit-wall-of-text-false-positives.py` | new scripts/cupcake_replay.py (or a --replay on cupcake_turn_scan.py for the wall_of_text rule) | It already imports cupcake_turn_scan but keeps its own default_transcripts. It is the smallest member of the replay family. An agent ran it on 2026-11-11. |
| `scripts/blender/building-plan.py` | scripts/blender/measure.py (new; subcommand `plan`) | No executable caller. It is one of four measuring scripts (building-plan, ruin-inventory, wall-elevation, wall-profile) that each repeat the same arg parsing, `frame = objects[reference].matrix_wor... |
| `scripts/blender/ruin-inventory.py` | scripts/blender/measure.py (new; subcommand `inventory`) | Same holder/frame/mesh walk as building-plan, wall-elevation and wall-profile (ruin-inventory.py:19-27). No caller. |
| `scripts/blender/wall-elevation.py` | scripts/blender/measure.py (new; subcommand `elevation`) | Duplicates the holder/frame walk and --flag parsing (wall-elevation.py:23-45); BVH ray casting is shared with wall-profile.py. |
| `scripts/blender/wall-profile.py` | scripts/blender/measure.py (new; subcommand `profile`) | Same holder/frame walk plus BVHTree build as wall-elevation.py (wall-profile.py:20-36). |
| `scripts/block-trainer-events.py` | scripts/er-ai-lab.py | No tracked reference. The log it reads belongs to er-ai-lab.py (default path at scripts/er-ai-lab.py:621), and er-reset-world.py:26 also reads it. Fold the formatter into er-ai-lab.py as an events ... |
| `scripts/boot-profile-stacks.py` | scripts/boot-profile-render.py | No tracked reference. It reads the same run_dir and profile jsonl as boot-profile-render.py and is a 65-line single main(). It also tells the reader to symbolize with dump-deobf-shift, which docs/p... |
| `scripts/cheat-engine/launch-ce-locked-target-diagnostic.sh` | scripts/cheat-engine/er-duel-rules-ce.py (add `--ct <table>`) | Same job as er-duel-rules-ce.py with an older mechanism: it starts CE by WINEPREFIX/STEAM_COMPAT only (no pressure-vessel entry), which er-duel-rules-ce.py's docstring (lines 8-12) says cannot see ... |
| `scripts/check-counter-writers.py` | scripts/check-oracle-writers.py (one counter census, two directions: read-but-unwritten and declared-but-unwritten) | Its own docstring (lines 4-26) calls it the complement of check-oracle-writers.py. asm_written_names is byte-identical in both files (similarity 1.00), load_allowlist is the same loop, and both wal... |
| `scripts/check-env-gate-comments.py` | one script with check-marker-file-gates.py (e.g. scripts/check-gated-features.py --kind env/marker), or a shared module holding the common helpers | It is a near-copy of check-marker-file-gates.py. These functions are identical or at least 0.93 similar: relative, rego_code_only, policy_facts_from_text, load_baseline_data, _blank_nothing, _blank... |
| `scripts/check-marker-file-gates.py` | same merged script or module as scripts/check-env-gate-comments.py | Twin of check-env-gate-comments.py, with the same helper set and similarity figures (see that entry). check.sh:1543-1545 keeps its --selftest commented out as UNWIRED, but the flag now exists at li... |
| `scripts/check-menu-constructor-static.py` | one static title-menu image check with scripts/check-native-continue-static.py, with the rel32 and rip-lea decoders moved into scripts/er_game_image.py | It runs next to check-native-continue-static.py (check.sh:1524-1525). Both read the same image through er_game_image, both are anchored by check-autoload-happy-path, and each carries its own rel32/... |
| `scripts/check-native-continue-static.py` | same as scripts/check-menu-constructor-static.py | Sibling of check-menu-constructor-static.py, with duplicated image decoders (see that entry). |
| `scripts/check-oracle-writers.py` | single counter-census gate absorbing scripts/check-counter-writers.py | It shares asm_written_names (identical) and load_allowlist with check-counter-writers.py, which exists only to cover the other direction of the same census. Its repo_sources (REPO.glob crates/**/*.... |
| `scripts/check-world-lost.py` | scripts/er-switch-timeline.py (as its verdict / exit-code mode) | No script or gate runs it, so the 'executable guard' that bd memory no-menu-free-second-load-control-file-driver-deleted-2026-09-05 describes fires only when someone runs it by hand. er-switch-time... |
| `scripts/compare-build-armament-slots.py` | scripts/find-build-item.py (or one new compare-build-docs.py with slots/order/item subcommands) | bd memory bone-bow-position-change-was-a-silent-reorder-skip-not-a-hand-swap-2026-09-11 names it with compare-build-inventory-order.py and find-build-item.py. All three read planner build documents... |
| `scripts/compare-build-inventory-order.py` | scripts/find-build-item.py (or one new compare-build-docs.py with slots/order/item subcommands) | Same family and same bd memory as compare-build-armament-slots.py. The rego test only uses its name as a sample command string. |
| `scripts/create_mushroom_adult_raw_game_blender_compare.py` | scripts/create_mushroom_raw_game_blender_compare.py --variant adult | It has the same function set as create_mushroom_raw_game_blender_compare.py (write_open_script, lock_objects, duplicate_collection_objects, main), and both import create_mushroom_blender_compare as... |
| `scripts/cupcake_push_teardown.py` | one reader with cupcake_user_asked_teardown.py, e.g. scripts/cupcake_teardown_excuse.py, printing AUTHORIZED or ASKED | Both readers judge the same thing, the user's last typed message, for the same policy (teardown_must_relaunch.rego), and both get it from cupcake_push_authorization. Merging them gives one signal, ... |
| `scripts/cupcake_user_asked_teardown.py` | one reader with cupcake_push_teardown.py, e.g. scripts/cupcake_teardown_excuse.py | It is the same transcript question as push_teardown (does the last typed message excuse a standalone teardown?) for the same policy, through the same cupcake_push_authorization prompt reader. Merge... |
| `scripts/deobf-emulate.py` | scripts/deobf-recover.py | deobf-recover explores every path with the same emulator, and a single path is one schedule of it. Both copy find_deobf/in_arx/in_game/set_ranges. Fold it in as a --single-path mode. |
| `scripts/deobf-read.py` | scripts/deobf-recover.py (or a shared deobf_common module) | Copies find_deobf/in_arx/pe_stamp/load_thunks/set_ranges verbatim from deobf-emulate. Keep the reader as a mode of the recover CLI, and take image location from er_game_image.py. |
| `scripts/diff-function-bodies-1162-1170.py` | scripts/compare-fn-shape.py | It hard-codes the closed 1.16.2/1.17 pair. The plan (retire-old-re-inputs.md:49) says to make it take --old/--new. compare-fn-shape.py already takes --a/--b images for the 'same function?' question... |
| `scripts/disas-ersc.py` | scripts/ersc-disas.py plus a shared ersc_image module | Its Image class is one of 8 independent ersc.dll PE readers. ersc-disas.py already disassembles any archived or installed build. Move Image into the shared module and its --whole/--raw modes into e... |
| `scripts/disas-va.sh` | scripts/dump-data-va.sh (one installed-exe VA reader with --disas and --hex modes) | Same job as dump-data-va.sh on the same file. dump-data-va maps the VA through the section table; disas-va hard-codes a delta that is right only for the first .text, and hard-codes /home/banon (AGE... |
| `scripts/enumerate-valid-saves.py` | scripts/find-save-char.py (an unnamed --all listing) | Nothing calls it. Its acceptance doc (docs/goals/repeatable-multi-save-load-acceptance.md) does not name it. find-save-char.py, the skill's entry point, already walks the corpus with the same oracle. |
| `scripts/er-ai-lab-q.py` | scripts/er-ai-lab.py (an `eval` subcommand; er-ai-lab.py:557 already serves /api/eval and :618 owns the port) | No caller anywhere (git grep, ~/Elden, settings, skills, bd memories all empty). It is 20 lines that only talk to er-ai-lab.py's own endpoint, so it belongs in that script as a client mode. |
| `scripts/er-asset-material-kin.py` | scripts/er-asset-catalog.py (a query mode over the catalog's <materials>/<collision>) | No caller or memory. The catalog already records each asset's matxml materials and collision binders. Its matbin_albedo is also re-implemented in er-rock-eruption-scan.py. |
| `scripts/er-asset-placement-census.py` | scripts/er-asset-catalog.py (`--unplaced [--prefix]` over scan_placements/scan_assets) | Only a comment cites it. The catalog computes the same placed/unplaced split (er-asset-catalog.xml:2 unplaced="789") from the same MSB Part/Asset ModelName scan. Point the Rust comment at the catalog. |
| `scripts/er-asset-slab-census.py` | scripts/er-asset-catalog.py (`--slabs` filter over the catalog's <geometry> bbox, which read_flver already reads from the same 0x28/0x34 header) | Both callers are comments. The catalog already holds the LOD0 header bbox per model, so this is a filter over existing data. |
| `scripts/er-behbnd-transitions-to.py` | scripts/er-behbnd-tree.py (extend its existing `--into` with this script's parent-machine walk, e.g. `--into X --up N`) | er-behbnd-tree.py already has `--into` for inbound transitions (er-behbnd-tree.py:186, :231), re-walking the same SM_STATES/SM_WILD/TI_* layout this script re-reads in its Index class. Update the d... |
| `scripts/er-builds-ab.sh` | scripts/er-builds-rank-diff.py (a mode that runs both sides, then reports identical or the rank movement) | No code or doc caller. Only bd opponent-pool-families-and-priced-trades-rl150-2026-10-01 mentions it as 'A/B helper'. It is a thin wrapper of two er-builds-pvp.py runs plus cmp, and rank-diff alrea... |
| `scripts/er-builds-constant-sweep.sh` | scripts/er-builds-sweep-compare.py (a `--run name=flags` mode that produces the rank-*.json points it then compares) | The only reference is sweep-compare's docstring. The two scripts are one workflow split into a shell runner and a python comparer. Memory engagement-spacing-fight-window-sweep-rl150-2026-09-30 reco... |
| `scripts/er-builds-pvp-ablate.py` | scripts/er-builds-pvp.py (an `--ablate kept-on,cast-buff` flag) | No caller, doc or memory. It is a thin wrapper that only loads er-builds-pvp.py and patches two functions through SourceFileLoader. It landed 2026-12-03 in cfde8225, so it may be in active use. Fol... |
| `scripts/er-bullet-geometry-dump.py` |  | No caller. It calls itself a research helper for bd bullet-launch-geometry-for-skill-reach-2026-09-29, where the finding is recorded. It is a thin wrapper over er-mechanics-ashes.AshTables. |
| `scripts/er-frida-when-world.py` | scripts/er-frida-watch.py (a --wait-world flag) | It only sequences er-frida-up and an attach behind er_run_lib.player_in_a_world. No doc, skill or memory points at it; frida.md:129 still describes the hand-rolled until-loop it was written to repl... |
| `scripts/er-installer-prompt-drive.py` | scripts/er-installer-settings-drive.py | Nothing runs it: not check.sh, docs or memories. It is a near-copy of er-installer-settings-drive.py (same pty.fork driver at :59 vs :75, same build-and-timeout scaffolding at :42/:47, same tools/e... |
| `scripts/er-live-poke.py` | scripts/er-live-fields.py (subcommands read/scan/poke/grid) | Its read duplicates er-live-fields' dump, and its scan (every address holding a qword, :scan) is the same job as er-live-refs.py. All three re-implement pid lookup and maps/mem reading. Nothing liv... |
| `scripts/er-live-refs.py` | scripts/er-live-fields.py (a refs/scan subcommand) | Same job as er-live-poke.py's scan, with its own find_pid (:43) and regions (:59). Nothing live calls it. Only its --include-images option is new. |
| `scripts/er-lobby-dump.py` | scripts/er-find-host-lobby.py (a --lobby <id> mode) | er-find-host-lobby.py uses the same agent (DATA_AGENT = seamless-search-filters.js, :36), calls the same lobby_data export and has the same frida connect block (:83-93 vs :37-47). This script is th... |
| `scripts/er-lobby-results.py` | scripts/er-watch-lobby-filters.py | Its docstring describes it as the result-count half of er-watch-lobby-filters.py (which records filters only). Both watch the same search without driving input, so one observer should report both. ... |
| `scripts/er-mechanics-affinity-best.py` | scripts/er-builds-optimize.py (an all-weapons mode for the existing --affinity/--rl/--two-handed flags, beside --weapons-for, --quality-sweep and --grease-sweep at lines 1584-1586) | No callers, docs, memories or issues. The last commit was a mechanical VIT-to-END rename. It is a thin wrapper: _one() only calls OPT.weapon_best with the single-weapon CLI's arguments (lines 37-41... |
| `scripts/er-mechanics-ar-export.py` | scripts/er-mechanics-backstab.py takes ash_options() and commitment(). Delete export(), the --selftest and scripts/er-ar-calc.js. Update er-mechanics-ash-interrupt.py:172 and :524. | The page export and its JS port have no consumer. er-ar-calc.js is referenced only by ar-export itself (git grep er-ar-calc). The only live path into this file is backstab, which ash-interrupt load... |
| `scripts/er-mechanics-combo-sets-dry.py` | scripts/er-mechanics-combo-loadout.py as a --sets-only/--dry-sets mode beside its existing --mode-report | Nothing runs it. It copies the argument wiring of combo-loadout's main (weight cost, speed term, affinity rule, role limits; docstring lines 7-12) outside combo-loadout, so it drifts whenever main ... |
| `scripts/er-mechanics-set-modes-report.py` | scripts/er-mechanics-combo-loadout.py --mode-report | No live caller; its own docstring says it exists because combo-loadout --mode-report prints only the best set per main hand. The per-mode columns belong in that report. The path string in scripts/t... |
| `scripts/er-mechanics-status-infusions.py` | scripts/er-mechanics-class-by-weapon.py | Thin driver over class-by-weapon (loads it at :45 and reuses CW.SS/CW.OPT/CLASSES); its _job (:56-70) is class-by-weapon's _job (:59-75) restricted to three infusions. Move the infusion filter and ... |
| `scripts/er-menu-drive.py` | scripts/er-harness-drive.sh (or one python harness driver replacing both and er-drive-to-continue.sh) | It writes the same er-harness-cmd.txt seq queue that er-harness-drive.sh and er-drive-to-continue.sh write, each with its own sequence logic (next_sequence :55). Nothing references it. Keep its rou... |
| `scripts/er-pad-release.py` | scripts/er-pad-tap.py (a --release flag), or a __main__ in scripts/er_pad_frames.py | Both it and er-pad-tap.py are CLI wrappers over er_pad_frames.Pad that connect, attach, and tap or release. Nothing references it. |
| `scripts/er-param-csv-apply.py` | scripts/er-frida-cmd.py (shared send/reply_after helper) | Keep the CLI, which a memory names. Its send()/reply_after() (:45-100) re-implement er-frida-cmd.py's seq-file write and inotify wait for a reply in the agent log, at start seq 30000. Import one he... |
| `scripts/er-pe-stack-sample.py` | scripts/er-wedge-stacks.py | No caller in check.sh, hooks, cupcake, docs, skills or other scripts (git grep of name/stem empty); bd memories only mention it in passing. It re-implements the same /proc maps + syscall-SP + stack... |
| `scripts/er-profile-attribute.py` | scripts/boot-profile-render.py | No caller anywhere (name/stem git grep empty, no bd memory). It is the third reader of the same er-quickload-profile.jsonl after boot-profile-render.py (named by crates/er-boot-profiler/src/lib.rs:... |
| `scripts/er-quickbar-state.py` |  | Single dated measurement (2026-09-23) whose finding is recorded in bd quickbar-draws-from-selectedquickslot-not-the-array-2026-09-23 and in the equip_native.rs comment; nothing runs it. Generic rea... |
| `scripts/er-reset-world.py` | scripts/er-ai-lab.py | No caller or doc. It is a client of er-ai-lab.py's RPC endpoint and log (it re-implements rpc() and the log tail er-ai-lab already owns); make it an er-ai-lab subcommand (e.g. `rest`). |
| `scripts/er-save-talismans.py` | scripts/er-build-to-save.py | No caller or doc. er-build-to-save.py (2026-12-04) already writes talismans 17..20 into a slot through er_save_slot.py, while this script re-walks the slot with its own Slot class over save-slot-or... |
| `scripts/er-setup-mountable.py` | scripts/er-builds-pvp.py | A 67-line wrapper over the same sibling modules er-builds-pvp.py --setup already loads (mountable_skills, offhand candidates). combo.md cites it as the source of a number. Make it a --setup report ... |
| `scripts/er-setup-stamina.py` | scripts/er-builds-pvp.py | Same shape as er-setup-mountable.py: a thin wrapper over er-mechanics-exchange/combo/attacks for the --setup paired loop, cited once by combo.md. Fold both into one er-builds-pvp --setup report. |
| `scripts/er-stall-walk-proc.py` | scripts/er-wedge-stacks.py | No caller or doc. It duplicates er-wedge-stacks.py's game_pid() (er-stall-walk-proc.py:46 vs er-wedge-stacks.py:52) and its syscall-SP read, and er-pe-stack-sample.py's maps resolver. Keep one /pro... |
| `scripts/er-switch-timeline.py` | scripts/check-world-lost.py | Not executed by anything. It scores the same run dir and counters as check-world-lost.py: picked_save_source.rs:117 names both as readers of one field. Fold it in as a --timeline view. |
| `scripts/er-warp-to.py` | scripts/er-warp-sweep.py | bd er-local-warp-no-reload-1171-2026-10-17 names it as the implementation, so its function stays. It re-implements block_id() and the Frida connect() that er-warp-sweep.py and er-warp-trace.py each... |
| `scripts/er-warp-trace.py` | scripts/er-warp-sweep.py | No caller or memory. It loads er-warp-sweep.py by path and adds a raw trace on top, with a third copy of block_id(). Make it a --trace mode of the sweep. |
| `scripts/er-watch-invasion.py` | scripts/er-invasion-landed.py | No caller or doc. er-invasion-landed.py loads the same agent (invasion-observer.js, er-invasion-landed.py:25) for a snapshot verdict; this one streams it. bd steam-lobby-exports-are-the-wrong-oracl... |
| `scripts/ersc-carry-rvas.py` | scripts/ersc-disas.py | It imports ersc-disas.py, and ersc-disas.py already has carry_all/pdatamatch/body_diff. Used in the v2.0.2 and v2.0.3 re-pins (commits 2026-10-27 and 2026-11-23), so the job lives on as an ersc-dis... |
| `scripts/ersc-find-dwords.py` | scripts/ersc-disas.py | No caller or doc names it. ersc-disas.py already has find_bytes, and this adds only runtime-image support plus its own section parser. |
| `scripts/ersc-runtime-xref.py` | scripts/ersc-disas.py | Same job as ersc-disas xrefs_to and ersc-xrefs, on a runtime image instead of the PE. Fold it in as an image-kind option. No caller. |
| `scripts/ersc-trace.py` | scripts/ersc-disas.py | No caller; the in-repo hits are only an unrelated --ersc-trace flag (scripts/er-drive-finger-bounds.py:59) and ersc-trace.jsonl (scripts/frida-trace-ersc.py:193). It is built on disas-ersc.Image, a... |
| `scripts/ersc-vtable.py` | scripts/ersc-disas.py | No caller; one memory mention (ersc-holds-the-100-mutex-across-zero-calls-owner-is-the-suspect-2026-09-08). A generic re-pin aid built on disas-ersc.Image. Keep the job as a 'vtable' mode of the si... |
| `scripts/ersc-xrefs.py` | scripts/ersc-disas.py | Overlaps ersc-disas xrefs_to/rip_targets and is built on disas-ersc.Image. If the file goes, the rego test's command string still parses as a command and needs no change, but check it. |
| `scripts/ersc_static.py` | scripts/ersc-disas.py / shared ersc_image module | A fourth complete ersc PE+xref implementation. Move its strings and index modes into ersc-disas, repoint the handoff line, and drop the allowlist row in the same change. |
| `scripts/find-deobf-callers.py` | scripts/find-xrefs.py (add --img and a --calls-only filter) | Its job is a subset of find-xrefs.py, which already finds E8 calls plus E9 jumps and pointer refs. An agent ran it on 2026-11-15, so the capability stays, but as one tool. |
| `scripts/find-deobf-covering-loads.py` | scripts/find-deobf-field-access.py --covering | Same question (who touches struct displacement N) with a range rather than an exact match. Its own docstring (line 4) defines it relative to find-deobf-field-access.py. |
| `scripts/find-save-char.sh` | scripts/find-save-char.py (delete the wrapper, drop SKILL.md:18) | An 8-line exec wrapper that adds nothing over calling the .py, which SKILL.md:15 already documents. |
| `scripts/find-struct-field-refs.py` | scripts/find-deobf-field-access.py | It uses the same strategy and answers the same question as find-deobf-field-access.py (locate raw disp bytes, re-decode with capstone). No doc, memory or agent run cites it. The decode-extent-allow... |
| `scripts/fmg-tree-diff.py` | scripts/fmg-id-lookup.py (--diff OTHER_ROOT) | Same XML-tree loading as fmg-id-lookup. Used once for the 1.16.2->1.17 check (bd fmg-message-ids-unchanged-1162-to-1170-2026-08-30), and the next patch needs the same diff. |
| `scripts/frida-invader-filter-capture.py` | one Steam-lobby Frida probe (with frida-steam-lobby-keys.py / frida-lobby-read-keys.py / frida-session-lobby-fields.py) | No caller. Its 2026-08-06 findings are recorded in bd seamless-invasion-filters-fully-resolved-live-host-2026-08-06, but re-measuring after a Seamless update is a recurring need. It overlaps the ot... |
| `scripts/frida-lobby-read-keys.py` | one Steam-lobby Frida probe (with frida-steam-lobby-keys.py / frida-invader-filter-capture.py) | Same job as frida-steam-lobby-keys.py (read lobby keys via the ISteamMatchmaking pointer), with the same copied GADGET/add_remote_device/attach('Gadget') block. |
| `scripts/frida-trace-ersc.py` | scripts/frida/trace-ersc.js run through scripts/er-frida-watch.py | It was still maintained in October for v2.0.2, so the job is live. It connects through the gadget profile, though, while docs/agents/frida.md says to bring Frida up with er-frida-up.py and hot-relo... |
| `scripts/gfx_edittext_dump.py` | scripts/gfx_display_list.py (an --edittext view) | No repo caller. bd only-two-editable-textfields-in-menu-corpus-02990-02991-2026-08-23 names it as the 'proof to re-run', so the capability has to survive. gfx_display_list.py already parses DefineE... |
| `scripts/gfx_inventory_deep.py` | scripts/gfx_display_list.py (a --counts summary) | gfx_display_list.walk already recurses into DefineSprite and records each tag with its level, so the tallies fall out of the same walk. Update SKILL.md:42 and :64. |
| `scripts/ghidra/decomp_context.py` | scripts/ghidra/mcp-grep-decompile.py (single-address mode + --context N) | No caller, doc or memory. Same job as mcp-grep-decompile.py (regex over getDecompiledCode output), which covers a range of functions; one grep tool with a context option covers both. |
| `scripts/ghidra/gq.py` | scripts/ghidra/q.py | Near-duplicate of q.py: both parse `method key=value...` and print the first long text field (gq.py:20-31 vs q.py:16-40). Only difference is GPORT env, which q.py can take. No caller. |
| `scripts/ghidra/mcp-up-1162.sh` | scripts/ghidra/mcp-up.sh (new; `mcp-up.sh 1162/1170/2720`) | Line-for-line sibling of mcp-up-1170.sh. After normalizing build/port the diff is comments, the default install path and the per-port log suffix. docs/plans/retire-old-re-inputs.md:278 already plan... |
| `scripts/ghidra/mcp-up-1170.sh` | scripts/ghidra/mcp-up.sh (new) | Near-duplicate of mcp-up-1162.sh (see that entry). |
| `scripts/ghidra/mcp_dec.py` | scripts/ghidra/q.py | Third front-end that does what q.py does (print long string fields raw, rest as key: value; mcp_dec.py:18-29 vs q.py). Its only extra is the positional `<address>` shortcut for getDecompiledCode, w... |
| `scripts/pair-object-field-drift.py` | scripts/compare-fn-shape.py (already takes --a/--b images and decodes over .pdata extents); move the displacement-drift report in as a mode | Hard-codes the 1162/1170 images. docs/plans/retire-old-re-inputs.md:38-46 lists it among the scripts that answer a closed 1.17.0 question. Aligning one function across two images is also the job of... |
| `scripts/paramdef-field-offset.py` | scripts/er-param-read.py (add a field-offset mode on its existing layout()) | Docs hand it out as a command, so it is a live entry point. But er-param-read.py already has paramdef() and layout(fields), which compute the same field offsets from Smithbox defs. Two paramdef pac... |
| `scripts/pdata-chain-root-1170.py` |  | Superseded by scripts/classify-entry-kind.py, which classifies CHAINED and has chain_root() at :98 on the current image through function_extent.chained_begins. The retirement plan lists it as close... |
| `scripts/pdata-enclosing-function.py` | scripts/classify-entry-kind.py (as a --context mode over function_extent.runtime_functions) | Live: classify-entry-kind prints it as the next command, and the plan keeps it as a generic tool. It re-parses the exception directory by hand (records()), which function_extent.runtime_functions a... |
| `scripts/pe-disas.py` | scripts/disas-ersc.py (already takes --dll for any PE and has callers); move the import/string labels and --xref in | No reference anywhere. It landed on 2026-12-04 from stranded branches (6ce7f255). Its own docstring says disas-ersc.py reads any PE and lacks only import names. --xref also overlaps scripts/ersc-xr... |
| `scripts/pe-key-reads.py` | scripts/disas-ersc.py (together with pe-disas.py's import-slot resolution) as a --key-reads mode | No script or doc points at it. Only bd memory storage-box-opens-only-via-talk-command-30-2720-2026-11-03 mentions it. It has its own sections() and IAT-slot scan, the same import-slot cross-referen... |
| `scripts/planner-copy-build.py` | shared planner client (planner-ash-loadout-upload.py's API/SESSION/request, or a new scripts/planner_api.py) | No live caller. Its API, PLANNER, SESSION and request() at lines 21-34 are a copy of planner-ash-loadout-upload.py:44-63. Keep the CLI as a thin user of the shared client, or fold it into planner-s... |
| `scripts/record-er-drive-until-exit.py` | scripts/record-er-window-wf.py (as an --until-exit mode) | Nothing points at it. It already imports record-er-window-wf.py (line 35) for all its window validation and adds only a stop condition and frame extraction. |
| `scripts/regulation-ammo-census.py` |  | A one-off census (2026-08-30) whose numbers are recorded in the crate comments it is cited from. It loads regulation-params but re-implements locate_regulation and param_rows. er-param-read.py --fi... |
| `scripts/regulation-autoreplenish-census.py` |  | A one-off census whose result (449 rows) is recorded in mark.rs. It is a full second copy of regulation-params.py's decrypt, dcx, bnd4 and param-row stages (lines 38-128). er-param-read.py can read... |
| `scripts/regulation-potgroup-census.py` |  | Same shape as the ammo census: a one-off whose 67-row result is recorded in the catalog comments, and which re-implements locate_regulation and param_rows. er-param-read.py --fields potGroupId,good... |
| `scripts/render-scale/callargs.py` | scripts/find-imm-arg-calls.py (add a --sites FILE mode) | No caller, doc or memory. It is the inverse view of find-imm-arg-calls.py (same capstone back-scan of mov imm before a call). The image is taken positionally instead of through er_game_image. Foldi... |
| `scripts/render-scale/g.py` | scripts/ghidra/q.py | Fourth MCP front-end. It hard-codes sys.path to /home/banon/projects/er-mods-rs/scripts/ghidra (g.py:10), against the repo's no-hard-coded-path guidance. Its only distinct behaviour is one-line-per... |
| `scripts/render-scale/rawxref.py` | scripts/find-xrefs.py (add a RIP-relative disp32 data-ref pass) | Same job as find-xrefs.py, which already finds E8/E9 rel32 and absolute 8-byte pointers in the same flat image. rawxref adds RIP-relative data refs, the one thing find-xrefs lacks. No caller. |
| `scripts/riprefscan-deobf.py` | scripts/refscan-deobf.py (as a --riprel kind) | Same CLI shape, same image default and same output contract as refscan-deobf.py. They differ only in which encoding they match. No live caller. |
| `scripts/rtti-deobf.py` | scripts/er-rtti-map.py | Its only reference is a README telling readers to use it as a lookup. er-rtti-map.py parses the same COL/TypeDescriptor chain from the same image (identical find_image). Add a slot->class+index mod... |
| `scripts/rtti-scan-all.py` | scripts/er-rtti-map.py | It does the same whole-image COL walk as er-rtti-map.py (which crates/er-input-harness/src/rtti.rs:13 and scripts/er-live-poke.py:36 cite). Move its TSV output (--out FILE) into er-rtti-map.py, the... |
| `scripts/run-armament-icons-live.sh` | scripts/er-run-branch.py --with er-armament-icons (update make-test-ui-mod.rs usage text; MOD_PACKAGE becomes an er-run-branch option) | It re-implements the steam preflight, me3 staging and detached launch that er-run-branch.py already does with a provenance check. The only extra is the MOD_PACKAGE ui-mod overlay that make-test-ui-... |
| `scripts/scan-field-access.py` | scripts/find-deobf-field-access.py | It does the same job as find-deobf-field-access.py, which already has --range and --stores-only and is cited in crates/er-npc-possess/src/possess/thunk.rs:11 and docs/er-mechanics/*.md. Move the im... |
| `scripts/scan-struct-field-access.py` | scripts/find-deobf-field-access.py | find-deobf-field-access.py already does this, including --range. Move the multi-disp list and the frame-register skip into it, and repoint the geometry.rs:59 comment. |
| `scripts/steam-matchmaking-slots.py` | scripts/frida-steam-vtable-trace.py | It only post-processes that tracer's capture, and nothing executes it. Its slot->name table and corroboration belong in the tracer as a --name-slots pass. |
| `scripts/store-scan-deobf.py` | scripts/riprefscan-deobf.py | No reference. riprefscan-deobf.py already finds every RIP-relative reference to a VA with the same ModRM brute force. Store-only filtering is a --stores-only flag there. |
| `scripts/test-ask-without-receiver-signal.py` | new shared module scripts/signal_test_kit.py (the test file stays; its run_signal and transcript-event builders move into the module) | Live: check.sh runs it and AGENTS.md names it. It re-implements run_signal (temp transcript, then bash signal with a {transcript_path} stdin) and the user() builder, which 24 other signal tests cop... |
| `scripts/test-authority-agreement-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It defines its own run_signal, user, assistant_text and tool_result, the same helpers the signal-test family copies. |
| `scripts/test-authorize-run-stamp-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal and user(), with an extra cwd and env. |
| `scripts/test-correction-first-signal.py` | scripts/signal_test_kit.py for run_signal (the file stays); it should also absorb test-cupcake-correction-classifier.py | Live: check.sh runs it. cupcake_correction_first.py has three test entry points: its own --selftest (check.sh:1629), this file and test-cupcake-correction-classifier.py (check.sh:1631). The file al... |
| `scripts/test-cupcake-correction-classifier.py` | scripts/cupcake_correction_first.py --selftest (add the corpus pass) or scripts/test-correction-first-signal.py | It is the third test entry point for one module. At 114 lines it is a corpus loop that fits as a --selftest phase. Merging means rewording correction_encoded_first.rego:30, AGENTS.md:404 and check.... |
| `scripts/test-deferred-evidence-read-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal, user, assistant_text and tool_result. |
| `scripts/test-deferred-offer-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal, user, assistant_text and tool_result. |
| `scripts/test-described-next-step-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal, user, assistant_text and tool_result. |
| `scripts/test-diagnosis-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal, user, assistant_text and tool_result. |
| `scripts/test-er-push-watched-ref-carries-work.sh` | scripts/lib/shell-test-kit.sh (shared ok/bad reporters and fixture-repo setup; the file stays) | Live: check.sh runs it. It shares the copy-pasted ok()/bad() and git_clean fixture setup with the pre-push shell tests. |
| `scripts/test-global-cupcake-hook-engine-failure.py` | scripts/test-cupcake-hook-engine-failure.py (add a --hook/GLOBAL_HOOK_UNDER_TEST mode and the lib/ byte-identity check) | No repo gate runs it. It is 57% line-identical to test-cupcake-hook-engine-failure.py and shares 9 helper definitions; only the hook path and the global-tree fixture differ. |
| `scripts/test-idle-hold-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it and AGENTS.md names it. It re-implements run_signal, user, assistant_text and tool_result. |
| `scripts/test-inline-user-command-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal and user(). |
| `scripts/test-markdown-rule-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it after cupcake_markdown_rule.py --selftest (check.sh:1627). It re-implements run_signal and user(). |
| `scripts/test-native-ownership-vocab-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal, user, assistant_text and tool_result. |
| `scripts/test-pre-push-agent-worktree-ledger.sh` | scripts/lib/shell-test-kit.sh (shared ok/bad, git_clean, fixture-repo bootstrap, run_hook; the file stays) | Live: check.sh runs it. It shares verbatim lines with the other pre-push tests: the ok/bad reporters, git_clean=(env -u GIT_DIR ...), fixture git config and a stub git-pre-push-block-main.sh. run_h... |
| `scripts/test-pre-push-authorized-teardown.sh` | scripts/lib/shell-test-kit.sh (shared fixture helpers; the file stays) | Live: check.sh runs it. It has the same duplicated fixture and reporter helpers as the pre-push family. |
| `scripts/test-pre-push-deletion-only.sh` | scripts/lib/shell-test-kit.sh (shared fixture helpers; the file stays) | Live: check.sh runs it. It has the same duplicated fixture and reporter helpers as the pre-push family. |
| `scripts/test-pre-push-dirty-tree.sh` | scripts/lib/shell-test-kit.sh (shared fixture helpers; the file stays) | Live: check.sh runs it. It has the same duplicated fixture and reporter helpers as the pre-push family. Unlike its siblings, check.sh has no shellcheck line for it. |
| `scripts/test-pre-push-gates-pushed-ref.sh` | scripts/lib/shell-test-kit.sh (shared fixture helpers; the file stays) | Live: check.sh runs it. It has the same duplicated fixture and reporter helpers as the pre-push family. |
| `scripts/test-pre-push-green-cache.sh` | scripts/lib/shell-test-kit.sh (shared fixture helpers; the file stays) | Live: check.sh runs it. It has the same duplicated fixture and reporter helpers as the pre-push family. |
| `scripts/test-pre-push-scrubs-git-env.sh` | scripts/lib/shell-test-kit.sh (shared ok/bad helpers; the file stays) | Live: check.sh runs it. It has the same duplicated ok/bad reporters as the pre-push family. |
| `scripts/test-stall-on-friction-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal, user, assistant_text and tool_result. |
| `scripts/test-throttle-affinity.py` | scripts/er-mechanics-ash-interrupt.py --selftest (already exists, line 3548), or move throttle/caller_throttled into scripts/cpu_courtesy.py and test them there | Nothing runs it: no check.sh line, tsv row or doc. The helpers it pins are live code in er-mechanics-ash-interrupt.py:2617-2656. That script already has a --selftest, and these 64 lines fit there, ... |
| `scripts/test-unbacked-claim-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal and user(). |
| `scripts/test-unclosed-finished-agents-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it and AGENTS.md names it. It re-implements run_signal and user(). |
| `scripts/test-unexecuted-promise-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal, user, assistant_text and tool_result. |
| `scripts/test-unexplained-running-tasks-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it and AGENTS.md names it. It re-implements run_signal and user(). |
| `scripts/test-unmeasured-estimate-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it after cupcake_unmeasured_estimate.py --selftest. It re-implements run_signal and user(). |
| `scripts/test-untailed-agent-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it and AGENTS.md names it. It re-implements run_signal and user(). |
| `scripts/test-untailed-long-run-signal.py` | scripts/signal_test_kit.py (shared helpers; the file stays) | Live: check.sh runs it. It re-implements run_signal and user(). |
| `scripts/test-wall-of-text-classifier.py` | scripts/test-wall-of-text-signal.py | Live: check.sh runs it. One guard has two test files: this one tests the classifier in-process and test-wall-of-text-signal.py tests the same classifier through the signal. One file with an in-proc... |
| `scripts/trace-load-signal.py` | scripts/summarize-reload-trace-log.py | No reference. It parses the same er-reload-trace log format; make its spam-collapsing sequence view a mode (--signal) of the summariser. |
