# METADATA
# scope: package
# title: No Rust edit under crates/ without a Frida measurement behind it
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-RUST-EDIT-WITHOUT-FRIDA-PROOF
#   description: >-
#     Refuse a Write/Edit to `crates/**/*.rs` unless a Frida session has attached to
#     the game and reported observations since the last commit.
#
#     User directive 2026-09-16. AGENTS.md has said it for months -- "The order is
#     Frida, then Frida, then Frida, and only then a DLL: prototype with it, run the
#     experiment with it, and fix the thing with it if a hook can. Build a DLL when
#     the mechanism is already known and the code is the product, never to find
#     something out" -- and on this day the agent did the opposite twice in one
#     session: it tore the user's game down, ran a build, relaunched, and did it again,
#     to land a change whose mechanism it had never measured. The justification it gave
#     itself was an argument about a prior A/B it had already shown was confounded.
#     The user's answer was that a note is not a rule, so here is the rule.
#
#     The tell this encodes: when the reason for an edit is reasoning rather than a
#     measurement, the edit is a guess, and a guess here costs a teardown, a build and
#     a relaunch of somebody's game -- against an agent file that reloads in place for
#     nothing.
#
#     What opens the gate is `scripts/er-frida-evidence.py --check` printing PROVEN
#     with the edited crate in its `crate=` field, which needs a session that attached
#     to a pid, received at least one message and named that crate when it started
#     (`er-frida-watch.py --crate`), recorded after the newest Rust commit to the crate
#     being edited. A session names its crates because on 2026-12-02 one that named
#     none -- `fp-regen.js`, measuring FP regeneration -- opened every crate, and a
#     subagent used it to add a GetSpawnPos address to `er-npc-summons`. The signal pipes
#     the pending event to the reader, which maps each target to its crate under
#     `crates/` or `third_party/`; a target outside any crate, or no target, falls back
#     to every `crates/**/*.rs` commit. The log lives under XDG_STATE_HOME, not in
#     the repo, and a Write, Edit, MultiEdit or NotebookEdit of `frida-evidence.jsonl`
#     is refused, so the write tools being gated cannot forge their own permission. A
#     commit to that crate spends the evidence: one measurement licenses one change.
#     A static match of a function's bytes across two builds' images, performed by the
#     reader (`--record-static`), is admitted for one crate the same way.
#
#     Deliberately not carved out: tests and host-only crates. Every carve-out is a door,
#     and the failure this exists to stop was the agent walking through the door it argued
#     for itself. Comments are admitted only when the reader proves, per edit, that no code
#     word of the file changed: for an Edit, MultiEdit or Write of an existing file, and for a
#     plain `sed -i` the reader replays sandboxed on a copy. `scripts/`, `.cupcake/`, docs and every non-Rust file
#     stay editable, which is what makes it possible to build and fix this gate.
#
#     A SECOND INSTRUMENT was added 2026-09-19, and it is not one of those doors. It
#     exempts no file: it accepts a different measurement, taken at the branch by our own
#     DLL and quoted verbatim out of a live run's log, for the class Frida physically
#     cannot see -- our own unexported internals in a `cdylib` that exports only `DllMain`.
#     It opens the one crate whose log it came from. The three conditions that keep it a
#     measurement (verbatim line, log newer than the last committed Rust change, real
#     crate) are enforced when the record is written, by the evidence reader.
#     A THIRD INSTRUMENT is not what arrived 2026-09-22 -- the Bash tool did. The rule
#     routed on the write TOOLS and denied on `tool_input.file_path`, and a Bash call
#     carries no such key, so the rule was undefined for it and the gate never saw the
#     edit. Measured: a `for c in ...; do sed -i ... crates/$c/src/config.rs; done`
#     rewrote four crate sources with no measurement behind it, and the very next
#     Edit-tool call adding a `pub fn` to the four `lib.rs` files beside them was refused.
#     Same change, same files, two different answers, decided by which tool typed it. The
#     description above says every carve-out is a door and the failure it exists to stop
#     was the agent walking through the door it argued for itself; this one nobody argued
#     for.
#
#     A third instrument did arrive later the same day, and unlike the two above it attaches to
#     nothing: it is the compiler. One change moved the loading-cover detour off the variadic
#     named-child binder, which left `TITLE_SCENE_OBJ_PROXY_NAMED_CHILD_BIND_RVA` with one reader
#     in `er-quickload`, inside a module gated behind feature `quit-rows`. The cross-compile
#     without that feature then failed with `error: constant ... is never used`, and the repair
#     was one `#[cfg(feature = "quit-rows")]` line -- the same one `constants/profile_render.rs`
#     already carries on two constants of its own. This gate refused it and left no way out.
#     Frida has no address for a constant nothing references and which that feature set does not
#     compile at all; the telemetry path wants a verbatim line out of a live run's log, and no
#     run prints which items a `cfg` removed. The only route left open was to launch the game and
#     attach Frida in order to earn the right to type an attribute -- spending the teardown, the
#     build and the relaunch this file exists to prevent, on an error `cargo xwin check`
#     reproduces offline with nothing running.
#
#     That is a hole in the coverage model rather than a door somebody argued open. Tests, doc
#     comments and host-only crates are arguments an agent makes about its own edit, which the
#     policy has to take on trust. This one is decided from the tool input and nothing else:
#     delete every line of the Edit's `old_string` and `new_string` that is nothing but a
#     `#[cfg(...)]` attribute, and what is left must match byte for byte. A body change smuggled
#     into the same edit moves a non-attribute line, so it does not match and it is refused.
#     `#[cfg_attr(...)]` is not in the class, because it injects some other attribute rather than
#     deciding whether an item exists, and `path = "other.rs"` is not something the compiler has
#     an opinion about. It reaches the Edit tool alone -- a Write carries no diff to compare, a
#     MultiEdit is n edits that can each be typed on their own, and a Bash call has no
#     `old_string` at all, so a `sed -i` inserting the same line is refused exactly as before.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["Write", "Edit", "MultiEdit", "NotebookEdit", "Bash", "write", "edit", "multiedit", "notebookedit", "bash"]
#     required_signals: ["frida_evidence"]
package cupcake.policies.claude.no_rust_edit_without_frida_proof

import rego.v1

import data.cupcake.system.commands

# Defaulted at both levels for the same reason the signal below is: `input.tool_input` read
# directly is undefined when the key is absent, and an undefined term anywhere in the deny body
# takes the whole rule with it. Nothing in this file may depend on a key being present.
file_path := object.get(object.get(input, "tool_input", {}), "file_path", "")

# Rust source that compiles into something the game loads. The gate is the file
# extension plus the directory, so a `.toml`, a `.md` or a script is never caught.
rust_under_crates if {
	endswith(file_path, ".rs")
	contains(file_path, "/crates/")
}

rust_under_crates if {
	endswith(file_path, ".rs")
	startswith(file_path, "crates/")
}

# The verdict line from `scripts/er-frida-evidence.py --check`.
#
# Read through a defaulted `signals` object rather than `input.signals` directly. The
# engine attaches signals for a policy that declares `required_signals`, but the direct
# form is undefined when the key is absent, and an undefined term in the deny body below
# makes the whole rule undefined -- the gate would open on exactly the input that proves
# least. Measured by `test_deny_when_the_signals_object_is_missing_entirely`, which failed
# against the direct form.
signals := object.get(input, "signals", {})

raw_evidence := object.get(signals, "frida_evidence", "")

# A signal whose command exits non-zero does not reach a policy as its output at all: cupcake
# replaces the string with a failure record, an object carrying `error`, `exit_code`, `output`
# and `success`. Every string operation on that object is then undefined, and an undefined term
# in the deny body takes the whole rule with it -- so the gate opens on exactly the input that
# proves least.
#
# That is not hypothetical. Measured 2026-09-16 against cupcake 0.5.2: this signal script was the
# only one in `.cupcake/signals/` without its executable bit, an auto-discovered signal is exec'd
# directly rather than through `bash`, and the result was `Signal 'frida_evidence' failed with
# exit code 126` on every evaluation. `cupcake eval` allowed a `crates/` edit with no measurement
# behind it while `opa test` was green, because the tests all handed the rule a string.
#
# Coercing a non-string to the empty string makes that case deny instead, and the reason below
# says which of the two nothings it was.
evidence := raw_evidence if {
	is_string(raw_evidence)
}

evidence := "" if {
	not is_string(raw_evidence)
}

# Anything that is not a `PROVEN` line naming the edited crate leaves this undefined and the deny
# below fires -- including an empty signal, which is what a broken or timed-out reader produces.
# Failing closed is the point: a gate that opens when its evidence reader breaks is not a gate.
#
# No verdict opens every crate. A Frida session opens the crates it named when it started; see
# `proven_for` below for the day one that named none opened `er-npc-summons`.
proven if {
	proven_for(file_path)
}

proven if {
	conflict_resolution
}

proven if {
	comment_only_edit
}

# An edit that changes only comments and whitespace of an existing file (user directive
# 2026-11-28: "change the Frida guard to allow comment-only edits"). There is no new behaviour
# to measure. The reader decides it by lexing the file before and after and comparing every
# code word; here, as for a conflict, the verdict must name the path being judged. A Bash
# command is admitted only by its own verdict, for a plain `sed -i` (`bash_comment_only` below).
comment_only_edit if {
	commands.is_any_tool(input, {"Edit", "Write", "MultiEdit"})
	startswith(evidence, "COMMENT-ONLY ")
	verdict := trim_right(evidence, "\r\n")
	matches := regex.find_all_string_submatch_n(`^COMMENT-ONLY path=([^\n]+)$`, verdict, 1)
	count(matches) == 1
	matches[0][1] == file_path
}

proven if {
	dead_code_deletion
}

proven if {
	revert_to_head
}

# An edit that only puts a file, or part of one, back to its committed content. Refused before
# this: an Edit re-adding a just-deleted static byte-identical to HEAD ("UNPROVEN spent-by-commit").
# Committed content already passed this gate. The reader decides it (`revert_to_head_verdict` in
# scripts/er-frida-evidence.py): the edit's result, diffed against `git show HEAD:<path>`, must be
# part of the current file's diff against HEAD, every added line one the file already added at
# that place and every missing line one it already lacked. As for a comment-only edit, the verdict
# must name the path being judged and only the write tools are admitted; Bash has its own form,
# `bash_revert_to_head` below.
revert_to_head if {
	commands.is_any_tool(input, {"Edit", "Write", "MultiEdit"})
	startswith(evidence, "REVERT-TO-HEAD path=")
	verdict := trim_right(evidence, "\r\n")
	matches := regex.find_all_string_submatch_n(`^REVERT-TO-HEAD path=([^\n]+)$`, verdict, 1)
	count(matches) == 1
	matches[0][1] == file_path
}

# An edit that only deletes items nothing references (user decision, after an agent was refused
# deleting 106 constants, statics, functions and a struct from `crates/er-quickload/src` whose
# names each appeared only at their definition). A deleted item nothing names changes nothing the
# game runs. The reader decides it: the edit's result must be the file with lines removed, each
# run of removed lines whole `const`/`static`/`fn`/`struct`/`enum`/`type`/`mod`/`use` items with
# their comments and only inert attributes, and no removed name may appear in the file after the
# edit or in any other tracked file (`git grep -w`). When it refuses, its `UNPROVEN` line carries
# the reason, naming the item still referenced. As for a comment-only edit, the verdict must name
# the path being judged and only the write tools are admitted; a Bash write is never.
dead_code_deletion if {
	commands.is_any_tool(input, {"Edit", "Write", "MultiEdit"})
	startswith(evidence, "DEAD-CODE-DELETION ")
	verdict := trim_right(evidence, "\r\n")
	matches := regex.find_all_string_submatch_n(`^DEAD-CODE-DELETION items=[A-Za-z0-9_]+(?:,[A-Za-z0-9_]+)* path=([^\n]+)$`, verdict, 1)
	count(matches) == 1
	matches[0][1] == file_path
}

# Resolving a conflict of a stopped rebase, merge, cherry-pick or revert. It combines changes that
# are each already committed, so there is no new behaviour for an instrument to measure, and the
# measurement those commits needed was spent when they were made.
#
# Measured 2026-10-07: `git rebase --onto <branch> <base> HEAD` stopped on
# `crates/er-npc-summons/src/addr.rs`, and the Edit deleting the conflict markers was refused with
# `UNPROVEN spent-by-commit` -- a refusal to replay work that had already passed this gate.
#
# The judgement is the reader's, from git and not from the edit: an operation stopped in the
# checkout holding the file, and unmerged index stages for that very file. What is enforced here
# is that the verdict names the path being judged, so it cannot open a different file, and that
# only the single-path write tools are admitted -- a Bash command names its targets in free text
# and keeps the ordinary rule.
conflict_resolution if {
	tool_name in {"edit", "write", "multiedit"}
	startswith(evidence, "CONFLICT-RESOLUTION ")
	verdict := trim_right(evidence, "\r\n")
	matches := regex.find_all_string_submatch_n(`^CONFLICT-RESOLUTION op=(?:rebase|merge|cherry-pick|revert) path=([^\n]+)$`, verdict, 1)
	count(matches) == 1
	matches[0][1] == file_path
}

proven if {
	conflict_resolved_from_its_own_sides
}

# Resolving a conflict, read from the edit itself rather than from git.
#
# Measured 2026-10-13: a `git rebase --onto` of two commits stopped on
# `crates/er-npc-summons/src/addr.rs`, and the Edit resolving it was refused with "no Frida
# measurement behind it". Its `old_string` was the whole conflict block and its `new_string` held
# lines from the two sides and nothing else: the `#[cfg(windows)]` `ADD_INVENTORY_EQUIP` from one,
# the `GET_SPAWN_POS` doc and constant from the other, the duplicate
# `CS_WORLD_GEOM_MAN_GLOBAL_RVA` dropped. That checkout's `.cupcake/` did not carry the verdict
# path above yet, but the path also misses conflicts it does carry: it admits an edit only while
# the git dir holds `rebase-merge`, `rebase-apply`, `MERGE_HEAD`, `CHERRY_PICK_HEAD` or
# `REVERT_HEAD` (`OPERATION_MARKERS` in scripts/er-frida-evidence.py) and the index still holds
# unmerged stages for the file. A conflicting `git cherry-pick -n` writes none of those markers
# (measured 2026-11-29: the linked worktree's git dir held AUTO_MERGE, MERGE_MSG and ORIG_HEAD
# only), and neither does `git merge --squash`, so their conflicts were refused. A rule decided
# from the tool input alone does not depend on the reader, the cwd or the git dir.
#
# The shape, all of it required:
#   * `old_string` holds one or more complete conflict blocks: `<<<<<<<`, an optional `|||||||`
#     base section, `=======`, `>>>>>>>`, in that order, none nested and none left open. The Edit
#     tool applies an edit only where `old_string` is already in the file.
#   * every non-blank line of `new_string` inside that context is, trailing whitespace trimmed, a
#     line of one of the two sides, and is used no more often than the sides hold it -- so a call
#     cannot be doubled. The base section does not count: taking it restores what both sides
#     changed.
#   * no marker line is left in `new_string`.
#   * text of `old_string` before the first block and after the last one is context, and has to
#     open and close `new_string` byte for byte, so a deletion of committed code outside the
#     conflict cannot ride along with the resolution.
#
# Residue, stated rather than hidden. Line order is not checked: a resolution usually interleaves
# the sides, and that also admits reordering lines within one. An empty resolution, which keeps
# neither side, is admitted too. Text between two blocks of one
# `old_string` is neither a side nor context, so it must itself be on a side or the edit is
# refused; such blocks are resolved one at a time. Edit and MultiEdit only, and every edit of a
# MultiEdit must have the shape -- a Write replaces a whole file and shows no block to choose
# from, and a Bash call carries no `old_string`.
conflict_tool_input := object.get(input, "tool_input", {})

conflict_edit_pairs := [[object.get(conflict_tool_input, "old_string", null), object.get(conflict_tool_input, "new_string", null)]] if {
	commands.is_tool(input, "Edit")
	is_object(conflict_tool_input)
}

# Every entry has to be an object, so a malformed one cannot be skipped while the rest vouch for
# the call.
conflict_edit_pairs := [[object.get(edit, "old_string", null), object.get(edit, "new_string", null)] |
	some edit in edits
] if {
	commands.is_tool(input, "MultiEdit")
	is_object(conflict_tool_input)
	edits := object.get(conflict_tool_input, "edits", null)
	is_array(edits)
	every edit in edits {
		is_object(edit)
	}
}

conflict_resolved_from_its_own_sides if {
	count(conflict_edit_pairs) > 0
	every pair in conflict_edit_pairs {
		resolves_from_its_sides(pair[0], pair[1])
	}
}

# A marker line, by the letter the block grammar below is written in. Matched on the line with its
# trailing whitespace trimmed, which is how a CRLF file's markers still read as markers.
conflict_marker(line) := "O" if regex.match(`^<{7}(?: |$)`, line)

conflict_marker(line) := "B" if regex.match(`^\|{7}(?: |$)`, line)

conflict_marker(line) := "S" if line == "======="

conflict_marker(line) := "C" if regex.match(`^>{7}(?: |$)`, line)

conflict_line(line) := trim_right(line, " \t\r")

# What precedes the first marker line and follows the last one, with the newline that joins it to
# the block, so the comparison with `new_string` is exact text and not a set of lines.
conflict_context_before(_, first) := "" if first == 0

conflict_context_before(raw, first) := concat("", [concat("\n", array.slice(raw, 0, first)), "\n"]) if first > 0

conflict_context_after(raw, last) := "" if last == count(raw) - 1

conflict_context_after(raw, last) := concat("", ["\n", concat("\n", array.slice(raw, last + 1, count(raw)))]) if {
	last < count(raw) - 1
}

resolves_from_its_sides(old, new) if {
	is_string(old)
	is_string(new)
	raw := split(old, "\n")
	lines := [conflict_line(line) | some line in raw]
	markers := [i | some i, line in lines; conflict_marker(line)]
	regex.match(`^(?:OB?SC)+$`, concat("", [conflict_marker(lines[i]) | some i in markers]))

	before := conflict_context_before(raw, markers[0])
	after := conflict_context_after(raw, markers[count(markers) - 1])
	startswith(new, before)
	endswith(new, after)
	count(new) >= count(before) + count(after)
	middle := substring(new, count(before), (count(new) - count(before)) - count(after))

	# The lines of each side: from an opening or separator marker up to the next marker. A base
	# section starts at `|||||||` and is skipped.
	sides := [line |
		some k, start in markers
		conflict_marker(lines[start]) in {"O", "S"}
		some line in array.slice(lines, start + 1, markers[k + 1])
		trim_space(line) != ""
	]
	kept := [line |
		some text in split(middle, "\n")
		line := conflict_line(text)
		trim_space(line) != ""
	]
	every line in kept {
		count([l | some l in kept; l == line]) <= count([l | some l in sides; l == line])
	}
	not conflict_marker_left(new)
}

conflict_marker_left(text) if {
	some line in split(text, "\n")
	conflict_marker(conflict_line(line))
}

# Said only when the refused edit was replacing a conflict block, because there the Frida advice
# is the wrong instruction and the agent needs to know which shape would have been admitted.
conflict_hint := "\n\nThis edit replaces a git conflict block. A resolution is admitted without proof when every non-blank line it keeps is a line of one of the two sides (the base section does not count), none is used more often than the sides hold it, no marker is left, and any context around the block is kept byte for byte. This one does not have that shape." if {
	conflict_hint_applies
}

conflict_hint := "" if {
	not conflict_hint_applies
}

conflict_hint_applies if {
	some pair in conflict_edit_pairs
	is_string(pair[0])
	some line in split(pair[0], "\n")
	conflict_marker(conflict_line(line)) == "O"
}

# Every verdict opens only the crates its `crate=` field lists, whichever instrument it came from.
#
# Until 2026-12-02 a Frida verdict opened every crate. That day the newest record in the log was a
# session of `scripts/frida/fp-regen.js` (pid 364, 55 messages), which measured FP regeneration,
# and it let a subagent edit `crates/er-npc-summons/src/addr.rs` and `mimic_hooks.rs` to add a new
# GetSpawnPos address no part of that session had looked at. So a Frida session now names the
# crates it was taken for (`er-frida-watch.py --crate <crate>`), the reader lists the ones the
# pending edit touches, and a verdict with no crate in it -- the old unscoped `PROVEN agent=...`,
# or `PROVEN frida crate= ...` for a session that named none -- opens nothing.
proven_for(path) if {
	some crate in licensed_crates
	contains(path, concat("", ["crates/", crate, "/"]))
}

# Anchored at the front of the verdict: everything to the right of the crate list is free text
# (an agent path, a log line, a reason), and free text must not be able to impersonate the field
# that decides scope. One or more names, comma-separated; an empty field matches nothing.
licensed_crates := {name |
	matches := regex.find_all_string_submatch_n(`^PROVEN (?:frida|telemetry|waiver|static) crate=([A-Za-z0-9_-]+(?:,[A-Za-z0-9_-]+)*)(?: |$)`, trim_right(evidence, "\r\n"), 1)
	count(matches) == 1
	some name in split(matches[0][1], ",")
}

# A telemetry verdict opens exactly one crate: the shell whose own log the quoted line came out of.
#
# The blind spot this closes, measured 2026-09-19. Frida reaches the GAME; it does not reach our
# own DLLs. A release `cdylib` here exports `DllMain` and nothing else, so an unexported Rust
# static, a `pub(crate)` seam, or "which of our functions calls which of our setters" has no
# address to attach to and no name to resolve. `er-save-game-row` served its destination browser
# undressed for exactly that reason -- `gfx_swap::set_profile_05_010_edit_armed` has one caller and
# that shell does not go through it -- and the gate answered a provable defect by demanding an
# instrument which cannot see it. An agent facing that either stalls or reaches for one of the
# forgery routes `scripts/er-frida-evidence.py` names in its own docstring, and neither is the
# behaviour this was written to get.
#
# What makes it evidence rather than an argument is enforced at record time, not here: the quoted
# line must be present verbatim in the named log, the log must be newer than the last committed
# Rust change, and the crate must exist. What is enforced HERE is the scope -- a measurement of one
# shell's branch says nothing about any other crate, so it may not open one. The reader prints one
# crate for it, and `licensed_crates` above opens that one.
#
# The user's waiver (2026-10-22), for a change no instrument can measure (a module move has no
# mechanism to hook and no branch to report), is scoped and spent exactly like telemetry, and the
# rule at the end of this file refuses it from the agent's Bash, so it is issued from the user's own
# shell or not at all.
#
# A static match (2026-12-02) is admitted beside them: the reader itself finds the function's
# opening bytes once in the installed build's image at the claimed rva and once in another build's
# image at the claimed address, both `.pdata` function entries, and records the crate, the address,
# both images' sha256 and the command. It is scoped and spent like telemetry.

block_reason := "🧁 Cupcake blocked a Rust edit with no Frida measurement behind it for this crate. AGENTS.md: \"The order is Frida, then Frida, then Frida, and only then a DLL: prototype with it, run the experiment with it, and fix the thing with it if a hook can. Build a DLL when the mechanism is already known and the code is the product, never to find something out.\"\n\nGo and look first, and name the crate the measurement is for:\n  python3 scripts/er-frida-up.py\n  uv run --with frida python3 scripts/er-frida-watch.py --agent scripts/frida/<agent>.js --crate <crate>\n\nThe watch records what it saw on exit, and `python3 scripts/er-frida-evidence.py --check` is what opens this gate. It needs a session that attached to a pid, received at least one message, and named the crate being edited: a session opens the crates it names and no other, and one started without `--crate` opens none. A commit to the crate spends the evidence, so the next change needs its own measurement.\n\nIf the change rests on which game function an address is, a static match is evidence for it: the function's opening bytes, branch targets and rip-relative displacements as ??, found once in the installed build's image at the rva and once in an older build's image where Ghidra names it:\n  python3 scripts/er-frida-evidence.py --record-static --crate <crate> --rva 0x<rva> --reference-image eldenring-deobf.bin --reference-va 0x<va> --pattern '<hex with ??>'\nBoth addresses must be function entries and the pattern must match each image exactly once. It opens that ONE crate, and proves which function the address is, not what it does at runtime.\n\nIf the mechanism is inside one of OUR DLLs rather than in the game -- an unexported static, a `pub(crate)` seam, which of our functions calls which of our setters -- Frida has nothing to attach to, and the instrument that reaches it is the shell's own in-process telemetry from a live run:\n  python3 scripts/er-frida-evidence.py --record-telemetry --crate <crate> --log <the run's log> --line '<a line from it, verbatim>'\nThe line must be in that log word for word and the log must be newer than the last committed Rust change. It opens that ONE crate.\n\nIf neither instrument can reach it, say so in one sentence and say what can. Do not edit around this by narrowing the change until it looks harmless.\n\nEditable without proof: `scripts/`, `.cupcake/`, docs, and every non-Rust file. A change to Rust comments only (`//`, `///`, `//!`, `/* */`), made with Edit, MultiEdit or Write on an existing file, or with one plain `sed -i '<script>' <file.rs>` and nothing chained, redirected or substituted around it: the reader lexes the file before and after, and admits it when every code word, string literals included, is unchanged. An Edit, MultiEdit or Write that only deletes whole const, static, fn, struct, enum, type, mod or use items (with their comments) whose names appear nowhere else in the file or in any tracked file: the reader checks it with `git grep -w`, and when it refuses, the reason it gives is in the evidence line below. An edit that only puts a tracked file, or part of it, back to its content at HEAD (every line it adds is one HEAD has at that place, every line it removes one HEAD lacks), or one literal `git checkout [HEAD] -- <paths>` or `git restore [--staged] [--source=HEAD] <paths>`. And one shape of Rust edit, because the compiler is the instrument for it rather than either of the two above: an Edit whose only difference is a `#[cfg(...)]` line added, removed or reworded, with every other line byte-identical on both sides. A feature-gate repair for a `dead_code` error is that shape; a body change carried alongside one is not, and is refused here."

# What the refusal quotes back. The three cases are worth telling apart: a verdict line is the
# reader answering, an absent signal is nobody having asked, and a failure record is the reader
# being broken -- which is a bug to fix rather than a measurement to go and take.
said := evidence if {
	is_string(raw_evidence)
	raw_evidence != ""
}

said := "<signal absent>" if {
	is_string(raw_evidence)
	raw_evidence == ""
}

said := "<the frida_evidence signal failed; cupcake replaced its output with a failure record, so it exited non-zero. Check that .cupcake/signals/frida_evidence.sh is executable and runs>" if {
	not is_string(raw_evidence)
}

# The tools that only look. Everything else carrying a `crates/**/*.rs` path is treated as a
# write, so a write tool nobody thought to list is still refused.
#
# Routing metadata was the whole guard until 2026-09-16, when a subagent reading
# `crates/er-telemetry-core/src/counters.rs` with the Read tool was refused by this policy and
# could not find anything in `.cupcake/` that explained it. A gate whose purpose is to make an
# agent go and look must never be the thing that stops it looking, and a reader has nothing to
# offer as evidence because it changes nothing.
#
# The previous shape was argued for rather than measured: a test here recorded that a hand-built
# Read event does reach the deny, and reasoned that it did not matter because routing keeps Read
# out. It did matter. Routing is an optimisation; the deny body is the contract. Listing readers
# rather than writers keeps the fail-closed direction the old argument was right about.
read_only_tools := {"read", "grep", "glob", "notebookread", "webfetch", "websearch", "lsp"}

# Folded to one spelling: harnesses disagree on `Bash` and `bash` (see "Tool identity" in
# `.cupcake/system/commands.rego`), and every comparison below is against the lowercase name.
tool_name := commands.tool_name(input)

# ---------------------------------------------------------------------------
# THE SAME GATE FROM THE BASH TOOL (2026-09-22)
#
# Everything above reads `tool_input.file_path`, which a Bash call does not have. What
# follows asks the same question of a command's text: does this command WRITE a
# `crates/**/*.rs` path? It is deliberately written to catch the write verbs and to leave
# every read alone, because a gate whose purpose is to make an agent go and look must never
# be the thing that stops it looking -- the same reasoning that put `Read` in the list above.
#
# A DESTINATION THE SHELL COMPUTES (2026-10-15). Asking for a literal `crates/` in the
# written word left every indirect spelling open, and one was walked through: a subagent
# wrote two crate sources with `sed ... > $W/lib.rs`, where `W` held
# `.worktrees/er-render-scale/crates/er-overlay-theme/src`. So a written word is now read
# for where it lands, not only for what it says:
#   * `$NAME` at its front is replaced by every literal value the same command assigns to
#     `NAME`, and `$HOME` by a home directory, which is never under `crates/`;
#   * a relative word is also read against `input.cwd`, against every `cd`/`pushd`
#     operand and against every `git -C` directory in the command;
#   * `cp`, `mv`, `ln`, `rsync` and `install` into a directory write the source's name
#     there;
#   * `xargs <writer>` and `find ... -exec <writer>` / `-delete` write paths the command
#     never spells at all.
# When the guard cannot reduce a written word to literal paths -- a substitution, a
# variable it cannot see assigned, a `cd` into one -- it refuses, unless the word ends in
# a literal extension that is not `.rs`: `> $S/build.log` cannot be a crate source
# whatever `S` holds. A redirect's target is refused only when the command names `crates`
# or `.rs` anywhere; a word a writing program is handed (`sed -i`, `tee`, `cp`, `rm`, a
# writer behind `xargs`, `find -exec` or `eval`) is refused whatever the command names,
# and so is a program whose own name the shell computes (`$V -i ...`, `eval "$line"`).
# That second half closed an escape an agent walked through: `sed -i` over files of
# `crates/er-quickload/src` from inside a `while ... eval ...` loop was let through while
# the Edit tool was refused for the same crate. `for NAME in <literal words>` binds NAME
# to those words, so a loop over spelled paths is read like the paths themselves. That is
# the fail-closed direction this file takes everywhere else; the way through is to spell
# the path, or to bind it from a literal in the same command.
#
# RESIDUE, stated rather than hidden. These write paths are invisible here and none is
# closed by pretending otherwise:
#   * `git apply <patch>` and `patch < <diff>`, where the target path lives in the patch
#     file and not in the command;
#   * `cargo fmt` / `cargo clippy --fix`, which rewrite sources while naming none;
#   * a committed `python3 scripts/<name>.py` that writes a crate source, which the
#     sibling `bash_no_python_file_write` exempts by design;
#   * a redirect to a computed target in a command that names neither `crates` nor `.rs`
#     -- `while read f; do cat /tmp/new > $f; done < list` -- because refusing every
#     computed redirect would refuse every `> "$LOG"` in the repo;
#   * a script file run by `bash <file>`, `source` or `.`, whose contents are not in the
#     command;
#   * a writer started from inside `$(...)`, whose program sits behind an assignment word;
#   * a heredoc body the shared decomposition keeps as typed (see "A heredoc body is data"
#     in `.cupcake/system/commands.rego`), which arrives welded to the line that opens it,
#     so a body line such as `> $W/lib.rs` reads as a write and is refused. That is the
#     over-refusal direction; write such a body with the Write tool instead. A data body
#     the decomposition reads has its redirects blanked and writes nothing here.
# The first two are mechanical transformations rather than the guessed change this gate
# exists to stop. The third is a reviewed script, which is the same argument.

# Words of one segment. Tabs folded first, because a segment arrives as raw shell text and
# `split` on a single space would otherwise weld a tab-separated pair into one word.
segment_words(segment) := [word |
	some word in split(replace(segment, "\t", " "), " ")
	word != ""
]

# The program this segment runs: the first word that is not a wrapper. A segment carries no
# separators -- `shell_segments` has already split on them -- so "first non-wrapper" and "in
# a command slot" are the same word, and this takes the cheaper of the two readings.
#
# Cheaper is load-bearing, not a preference. The first draft asked
# `word_in_command_slot(words, index)` for every index, and that predicate counts the words
# before `index`, so the rule was quadratic in the length of a segment. A 3.5 KB command
# whose heredoc body is one segment of ~400 words exhausted the engine's wasm memory and
# aborted the whole evaluation -- which is not a refusal but `{}` at exit 0, every policy
# silent at once. Measured 2026-09-22, while adding the tests below.
#
# Only the first 64 words are asked (2026-10-15). Wrappers come first, so the program stands
# among them unless 64 words of wrappers precede it, and the bound keeps the cost of the call
# fixed on a heredoc body of a thousand words.
program_index(words) := index if {
	indexes := [j |
		some j, _ in array.slice(words, 0, 64)
		not stands_before_program(words, j)
	]
	count(indexes) > 0
	index := min(indexes)
}

# The shared wrappers, plus what stands in front of a program in this policy's reading only:
# the compound-command openers, and `xargs` with the arguments of its options. `xargs sed -i`
# runs `sed -i` on paths it reads from its input, which `unresolved_writes` below exists for.
stands_before_program(words, j) if commands.command_slot_wrapper_at(words, j)

stands_before_program(words, j) if words[j] in {"{", "!", "if", "elif", "while", "until", "time"}

stands_before_program(words, j) if program_named(words[j], "xargs")

# `eval sed -i s/a/b/ $f` runs `sed`: unquoted, `eval` is not unwrapped by the shared reading, and
# it used to stand as the program here, so the editor behind it was never seen.
stands_before_program(words, j) if words[j] == "eval"

stands_before_program(words, j) if {
	j > 0
	words[j - 1] in {"-I", "-d", "-a", "-E", "-s"}
}

program_named(word, name) if word == name

program_named(word, name) if endswith(word, concat("", ["/", name]))

# ---------------------------------------------------------------------------
# One segment, read once.
#
# Every rule below asks the same questions of a segment -- which word is the program, does it
# write every word it is given, where is its destination -- and the first draft of this change
# asked them again for every word it looked at, which is quadratic in the length of a segment:
# `program_index` is a pass over the segment, and `segment_writes` ran it once per clause per
# word. The answers are now taken once per segment, and the work per word is constant.
#
# The ceiling this has to live under, measured in place on 2026-10-15 against cupcake 0.5.2 with
# the regression runner's signal overrides: the wasm module aborts with `opa_malloc: failed` on a
# `tee` heredoc of about 60 lines of shell, at HEAD `1a4a8b09` and with this change alike, and at
# every memory limit. That is the regex-cache defect bd `cupcake-wasm-regex-cache-reuse-oob-2026-09-16`
# records, not this file running out of room, and it moves with the layout of the whole rulebook.
# Measure a change here with `cupcake eval` from a real checkout: from any other directory
# cupcake loads no project signals, and the ceiling it reports there is not this one.

# Every segment of every executed text, with the spaces inside its quoted spans protected where
# the text's quoting is known.
text_segments contains segment if {
	some text in commands.input_executed_texts
	clean := cleanly_quoted(text)
	some raw in commands.shell_segments(text)
	segment := quoted_spaces_protected(clean, raw)
}

segment_facts[segment] := {"words": words, "info": segment_info(words)} if {
	some segment in text_segments
	words := segment_words(segment)
}

# In a text the shared decomposition read cleanly, every quote left is a real delimiter and no
# quoted span crosses a segment. Protecting the spaces inside each span makes the span one word,
# so a quoted destination with a space in it is read whole, and prose stops being words at all:
# `git commit -m "sed x > $W/lib.rs"` has no `>` word to read as a redirect. Elsewhere the quotes
# cannot be trusted, the segment is split as it stands, and every word counts, which is the
# direction that refuses more.
quoted_spaces_protected(true, segment) := spans_protected(spans_protected(segment, `"`), "'")

quoted_spaces_protected(false, segment) := segment

# Whether `commands.scan_text` resolved this text's quoting. Blanking its spans again changes
# nothing, which is the test: a text kept raw because its quoting could not be read is not a fixed
# point. A substitution or an escaped quote is never in a resolved text, and is excluded first
# because a raw text carrying one can still balance by accident.
#
# `blank_spans` and not the whole of `scan_text`, on purpose: the latter reads the heredocs of the
# whole command a second time, and every copy of a long body is wasm memory (see "A heredoc body
# is data" in `.cupcake/system/commands.rego`). Nothing in this file calls a `commands` helper that
# re-reads the whole command.
cleanly_quoted(text) if {
	not contains(text, "$(")
	not contains(text, "`")
	not contains(text, `\"`)
	not contains(text, `\'`)
	commands.blank_spans(text, `"`, "'") == text
} else := false

spans_protected(segment, quote) := concat(quote, [part |
	some i, raw in parts
	part := span_protected(i, raw)
]) if {
	parts := split(segment, quote)
	count(parts) % 2 == 1
} else := segment

span_protected(i, raw) := raw if i % 2 == 0

span_protected(i, raw) := replace(replace(raw, " ", protected_space), "\t", protected_space) if i % 2 == 1

protected_space := "\u0001"

segment_info(words) := info if {
	start := program_start(words)
	editor := editor_position(words, start)
	flagged := has_script_flag(words, editor)
	base := program_base(words, start)
	info := {
		"start": start,
		"base": base,
		"every_word": writes_every_word(words, start, base, editor),
		"destination": copy_destination(words, start, base),
		"editor": editor,
		"script": positional_script(words, editor, flagged),
	}
}

# A segment with no program -- 64 wrappers, or nothing but options -- still has its redirects
# read; it just has no program for the rules that need one.
program_start(words) := program_index(words) if {
	program_index(words)
} else := count(words)

# A subshell's `(` is welded to the first word inside it, so `(cd crates/x && ...)` would
# otherwise run a program called `(cd`.
program_base(words, start) := basename(trim_left(words[start], "(")) if {
	start < count(words)
} else := ""

writes_every_word(words, start, base, editor) if {
	every_word_writer(words, start, base, editor)
} else := false

# Programs whose whole job is to write the file they are handed.
every_word_writer(_, _, base, _) if base in {"tee", "patch", "truncate", "install", "dd", "shred"}

# In-place editors, which read like a filter until the flag is there.
every_word_writer(words, _, _, editor) if {
	editor >= 0
	some word in words
	in_place_flag(word)
}

every_word_writer(words, start, "git", _) if git_writes(words, start)

# `git` by subcommand: `checkout`, `restore`, `apply`, `rm`, `mv`, `clean` and `stash`
# rewrite the working tree; `diff`, `log`, `show`, `grep` and `blame` read it.
git_writes(words, start) if git_subcommand(words, start) in {"apply", "checkout", "clean", "stash", "rm", "mv"}

# `git restore` writes the working tree by default, and only the index under `--staged`/`-S`.
# Refused 2026-10-02: `git restore --staged <paths>` was denied as if it rewrote the sources,
# when all it does is unstage them. `--worktree`/`-W` beside `--staged` writes both, so it
# still counts. `git reset [HEAD] -- <paths>` is not a writer at all and is not listed: with
# paths it only resets index entries.
git_writes(words, start) if {
	git_subcommand(words, start) == "restore"
	restore_writes_worktree(words)
}

# The subcommand, for the programs whose verb is their second word: `git checkout` writes
# and `git diff` does not, and the difference is not visible in the program alone.
#
# `git -C <dir> checkout -- <path>` puts a directory where the subcommand would be, so the
# arguments of git's own leading options are skipped. Before 2026-10-15 that spelling had
# `<dir>` as its subcommand and wrote crate sources unseen.
git_subcommand(words, start) := words[index] if {
	indexes := [j |
		some j, word in words
		j > start
		not startswith(word, "-")
		not words[j - 1] in git_options_with_an_argument
	]
	count(indexes) > 0
	index := min(indexes)
}

# GIT_VALUE_OPTIONS in scripts/cupcake_git_globals.py, whose --selftest keeps this copy equal.
git_options_with_an_argument := {"-C", "-c", "--git-dir", "--work-tree", "--namespace", "--config-env", "--attr-source", "--exec-path", "--super-prefix", "--list-cmds"}

restore_writes_worktree(words) if {
	not restore_has_flag(words, "--staged", "S")
}

restore_writes_worktree(words) if {
	restore_has_flag(words, "--worktree", "W")
}

# The long spelling, or the short letter alone or inside a cluster such as `-SW`. Only words
# before a `--` count, because everything after it is a pathspec.
restore_has_flag(words, long, _) if {
	some index, word in words
	word == long
	before_end_of_options(words, index)
}

restore_has_flag(words, _, letter) if {
	some index, word in words
	startswith(word, "-")
	not startswith(word, "--")
	contains(word, letter)
	before_end_of_options(words, index)
}

before_end_of_options(words, index) if {
	not "--" in array.slice(words, 0, index)
}

# Where `cp`, `mv`, `ln`, `rsync` and `install` put the file they write: the directory after
# `-t`, or else the last operand. The last operand is what tells `cp crates/a.rs /tmp/b.rs` (a
# read of the crate) from `cp /tmp/b.rs crates/a.rs` (a write of it). -1 for every other program.
copy_destination(words, start, base) := index if {
	base in {"cp", "mv", "ln", "rsync", "install"}
	index := copy_destination_index(words, start)
} else := -1

copy_destination_index(words, start) := j + 1 if {
	start >= 0
	some j, word in words
	word in {"-t", "--target-directory"}
} else := last_operand_index(words, start)

# A redirect and its target are not operands, so `cp a b 2>/dev/null` still writes `b`.
last_operand_index(words, start) := index if {
	indexes := [j |
		some j, _ in words
		j > start
		operand_word(words, j)
	]
	count(indexes) > 0
	index := max(indexes)
}

operand_word(words, j) if {
	not startswith(words[j], "-")
	not redirect_word(words[j])
	not startswith(words[j], "<")
	not follows_redirect(words, j)
}

follows_redirect(words, j) if {
	j > 0
	redirect_token(words[j - 1])
}

follows_redirect(words, j) if {
	j > 0
	words[j - 1] in {"<", "<<<"}
}

# Where the editor stands. `perl` and `ruby` are interpreters to the shared command-slot
# reading, which steps over them to find a script, so the program is never one of them: the
# perl and ruby halves of this rule could not fire until 2026-10-15. The editor is looked for
# among the words up to the program instead. -1 when there is none.
editor_position(words, start) := min(indexes) if {
	indexes := [j |
		some j, word in array.slice(words, 0, start + 1)
		basename(trim_left(word, "(")) in {"sed", "perl", "ruby"}
	]
	count(indexes) > 0
} else := -1

# `-i`, `-i.bak`, and a cluster carrying `i` -- `perl -pi`, `sed -ni`, `sed -Ei`. Until
# 2026-10-15 only a word starting `-i` counted, so `perl -pi -e ... crates/x/src/lib.rs`, the
# commonest perl spelling of an in-place edit, was not a write. The cluster is read up to its
# first non-letter and must be made of flag letters these three programs take, so a perl
# `-MList::Util=min` is not mistaken for one.
in_place_flag(word) if startswith(word, "-i")

in_place_flag(word) if startswith(word, "--in-place")

in_place_flag(word) if {
	startswith(word, "-")
	not startswith(word, "--")
	cluster := split(substring(word, 1, count(word)), ".")[0]
	contains(cluster, "i")
	count([c |
		some c in split(cluster, "")
		not contains("abEeilnprsuwz0", c)
	]) == 0
}

# The script an in-place editor runs is not a file it writes, and its `$` is the regex
# anchor or a value, not a destination: `sed -i "s/$A/$B/" scripts/x.py` writes one file.
# The script is the word after `-e`/`-f` or a cluster ending in `e` (`perl -pe`), or, when
# there is none of those, the first operand after the editor.
has_script_flag(words, editor) if {
	editor >= 0
	some word in words
	script_flag(word)
} else := false

positional_script(words, editor, flagged) := min(operands) if {
	editor >= 0
	flagged == false
	operands := [j |
		some j, word in words
		j > editor
		not startswith(word, "-")
	]
	count(operands) > 0
} else := -1

script_flag(word) if word in {"-e", "-f", "--expression", "--file"}

script_flag(word) if {
	startswith(word, "-")
	not startswith(word, "--")
	endswith(word, "e")
}

script_word(info, words, index) if {
	info.editor >= 0
	index > 0
	script_flag(words[index - 1])
}

script_word(info, _, index) if info.script == index

# Whether the word at `index` is one this segment writes.
writes_at(_, words, index) if redirect_word(words[index])

writes_at(_, words, index) if {
	index > 0
	redirect_token(words[index - 1])
}

writes_at(info, _, _) if info.every_word

writes_at(info, _, index) if info.destination == index

# A move also removes every source it is given, which is a write of each of them.
writes_at(info, words, index) if {
	info.base == "mv"
	index > info.start
	operand_word(words, index)
}

# Removal destroys every operand it is given.
writes_at(info, _, index) if {
	info.base == "rm"
	index > info.start
}

# A program that writes the paths it is given, whatever they are.
writes_given_paths(info) if info.every_word

writes_given_paths(info) if info.base in {"cp", "mv", "ln", "rsync", "rm"}

redirect_word(word) if startswith(word, ">")

redirect_word(word) if fd_redirect_word(word)

# `2>file`, `1>>file`: a file descriptor number welded to the redirect.
fd_redirect_word(word) if {
	cut := indexof(word, ">")
	cut > 0
	count([c |
		some c in split(substring(word, 0, cut), "")
		not commands.digit_char(c)
	]) == 0
}

redirect_token(word) if {
	startswith(word, ">")
}

redirect_token(word) if {
	endswith(word, ">")
}

redirect_token(word) if {
	endswith(word, ">>")
}

# ---------------------------------------------------------------------------
# Where a written word lands.

# A Rust source under `crates/`.
crate_rust_path(path) if {
	endswith(path, ".rs")
	contains(path, "crates/")
}

# What a written word names once the shell has taken its syntax off: the redirect in front
# of it (`>file`, `2>>file`, `>|file`), its quotes, and the `)` that closes a subshell it
# ends. Quotes matter because `sed -i x "crates/a/src/lib.rs"` ends in a quote and so did not
# end in `.rs` until 2026-10-15.
target_text(word) := replace(trim_right(quotes_dropped(after_redirect(word)), ")"), protected_space, " ")

after_redirect(word) := trim_left(pieces[count(pieces) - 1], "|") if {
	redirect_word(word)
	pieces := split(word, ">")
} else := word

quotes_dropped(text) := replace(replace(text, "'", ""), `"`, "")

# A `$` or a backtick outside single quotes, which is where the shell computes text.
expands(word) if {
	some i, part in split(word, "'")
	i % 2 == 0
	contains(part, "$")
}

expands(word) if {
	some i, part in split(word, "'")
	i % 2 == 0
	contains(part, "`")
}

# What resolving a word needs from the rest of the command, gathered once and handed to the
# functions below as an argument rather than read by them, so no rule is read from inside a loop
# over words. The written words are deduplicated before any of them is resolved, so a word that
# a heredoc repeats a thousand times is resolved once.
resolution_base := {"assigned": bound_values, "bare": bare_words}

resolution := {
	"assigned": bound_values,
	"bare": bare_words,
	"directories": literal_directories,
	"unresolved_directory": directory_unresolved,
	"cwd": object.get(input, "cwd", ""),
}

directory_unresolved if {
	unresolved_directory
} else := false

# The literal paths a written word can name. Undefined when the guard cannot reduce it to
# literals, which is what an `unresolved` finding records.
literal_forms(word, _) := {target_text(word)} if {
	not expands(word)
}

literal_forms(word, context) := resolved_paths(target_text(word), context) if {
	expands(word)
}

# `$NAME` or `${NAME}` at the front of a path, replaced by every literal value the command
# assigns to `NAME`. All of them, because a later assignment or a branch can pick any one. A
# name that also stands as a bare word -- `for NAME in ...`, `read NAME` -- takes values the
# command does not spell, and so does a name with no assignment at all.
resolved_paths(path, context) := paths if {
	[name, rest] := leading_variable(path)
	not expands(rest)
	not name in context.bare
	values := [value | some pair in context.assigned; pair[0] == name; value := pair[1]]
	count(values) > 0
	literals := [literal | some value in values; literal := literal_value(value)]
	count(literals) == count(values)
	paths := {concat("", [literal, rest]) | some literal in literals}
}

# `$HOME`, unassigned. Whatever it holds, it is not a crate directory, and `~` keeps the path
# absolute for the joins below.
resolved_paths(path, context) := {concat("", ["~", rest])} if {
	[name, rest] := leading_variable(path)
	name == "HOME"
	not expands(rest)
	count([pair | some pair in context.assigned; pair[0] == "HOME"]) == 0
}

leading_variable(path) := [name, rest] if {
	startswith(path, "${")
	close := indexof(path, "}")
	close > 2
	name := substring(path, 2, close - 2)
	shell_name(name)
	rest := substring(path, close + 1, count(path))
}

leading_variable(path) := [name, rest] if {
	startswith(path, "$")
	not startswith(path, "${")
	tail := substring(path, 1, count(path))
	stops := [i | some i, c in split(tail, ""); not contains(commands.shell_name_chars, c)]
	end := min(array.concat(stops, [count(tail)]))
	end > 0
	name := substring(tail, 0, end)
	rest := substring(tail, end, count(tail))
}

shell_name(name) if {
	name != ""
	count([c | some c in split(name, ""); not contains(commands.shell_name_chars, c)]) == 0
}

assigned_values contains [name, value] if {
	some word in command_words
	commands.shell_assignment_word(word)
	cut := indexof(word, "=")
	name := substring(word, 0, cut)
	value := substring(word, cut + 1, count(word))
}

command_words contains word if {
	some _, facts in segment_facts
	some word in facts.words
}

# The values a name can hold: every literal assignment, and every word of a `for NAME in ...`
# list. `for f in crates/x/src/*.rs; do sed -i ... $f; done` writes `crates/x/src/*.rs`, which is
# a crate path as written, and `for f in scripts/a.py scripts/b.py` writes two files that are not.
# A list word the shell computes (`$(git diff --name-only)`, `"$@"`) is not a literal, so the name
# stays unresolved, as it does when nothing binds it.
bound_values := assigned_values | loop_values

loop_values contains [name, value] if {
	some _, facts in segment_facts
	words := facts.words
	some j, word in words
	word == "for"
	words[j + 2] == "in"
	name := words[j + 1]
	shell_name(name)
	ends := [k | some k, w in words; k > j + 2; w in {"do", ";", "do;"}]
	end := min(array.concat(ends, [count(words)]))
	some value in array.slice(words, j + 3, end)
}

# Every word except a `for` loop's name, which the loop binds from its list. A name that also
# stands bare anywhere else -- `read NAME`, a second `for NAME` with no `in` -- takes values the
# command does not spell, and stays unresolved.
bare_words contains word if {
	some _, facts in segment_facts
	some j, word in facts.words
	not for_binder(facts.words, j)
}

for_binder(words, j) if {
	j > 0
	words[j - 1] == "for"
	words[j + 1] == "in"
}

# A value the shell takes as written: no expansion, and quotes only as one pair around it. A
# quoted value that spaces split (`W="/a b"` in a text whose quoting could not be read)
# arrives as `"/a` and is refused here.
literal_value(value) := value if {
	not expands(value)
	not contains(value, `"`)
	not contains(value, "'")
}

literal_value(value) := replace(inner, protected_space, " ") if {
	count(value) >= 2
	some quote in [`"`, "'"]
	startswith(value, quote)
	endswith(value, quote)
	inner := substring(value, 1, count(value) - 2)
	not contains(inner, quote)
	literal_inner(quote, inner)
}

literal_inner("'", _)

literal_inner(`"`, inner) if not expands(inner)

# Where a literal path can land: itself, and when relative, read from the session's working
# directory and from every directory the command moves into first.
placed(path, context) := {path} if {
	absolute(path)
} else := forms if {
	from_directories := {joined |
		some directory in context.directories
		some joined in directory_joins(directory, path, context.cwd)
	}
	forms := ({path} | cwd_joins(path, context.cwd)) | from_directories
}

absolute(path) if startswith(path, "/")

absolute(path) if startswith(path, "~")

cwd_joins(path, cwd) := {concat("/", [cwd, path])} if {
	cwd != ""
} else := set()

directory_joins(directory, path, cwd) := {joined} if {
	absolute(directory)
	joined := concat("/", [directory, path])
} else := {joined} | cwd_joins(joined, cwd) if {
	joined := concat("/", [directory, path])
}

# Every directory a relative path in this command may be read against: `cd` and `pushd`
# operands, and `git -C` directories.
directory_operands contains operand if {
	some _, facts in segment_facts
	facts.info.base in {"cd", "pushd"}
	operand := directory_operand(facts.words, facts.info.start)
}

directory_operands contains operand if {
	some _, facts in segment_facts
	facts.info.base == "git"
	some j, word in facts.words
	word == "-C"
	operand := facts.words[j + 1]
}

directory_operand(words, start) := words[min(operands)] if {
	operands := [j | some j, word in words; j > start; directory_word(word)]
	count(operands) > 0
} else := "~"

directory_word(word) if not startswith(word, "-")

directory_word("-")

literal_directories contains directory if {
	context := resolution_base
	some operand in directory_operands
	operand != "-"
	some directory in literal_forms(operand, context)
}

# `cd -`, or a directory the guard cannot reduce to a literal.
unresolved_directory if "-" in directory_operands

unresolved_directory if {
	context := resolution_base
	some operand in directory_operands
	operand != "-"
	not literal_forms(operand, context)
}

# A literal extension that is not `.rs`: `$S/build.log`, `${F}.bak`, `"$OUT/x.json"`. Whatever
# the variable holds, the file is not Rust.
provably_not_rust(path) if {
	parts := split(path, ".")
	count(parts) > 1
	extension := parts[count(parts) - 1]
	extension != ""
	extension != "rs"
	count([c | some c in split(extension, ""); c in {"$", "`", "/", "}", ")", "*", "?", "["}]) == 0
}

# Words that can name a destination worth resolving. Checked before anything that costs more.
worth_reading(word) if {
	some fragment in [".rs", "$", "`", `"`, "'"]
	contains(word, fragment)
}

# ---------------------------------------------------------------------------
# What the command writes, as `[kind, target]` pairs: `crate` for a `crates/**/*.rs` path,
# `unresolved` for a redirect target the guard cannot reduce to literal paths, and
# `unresolved-writer` for such a path handed to a writing program, or a computed program.

# Every distinct word the command writes. A set, so a word repeated a thousand times in a
# heredoc is resolved once.
written_words contains word if {
	some _, facts in segment_facts
	words := facts.words
	info := facts.info
	some index, word in words
	worth_reading(word)
	writes_at(info, words, index)
	not script_word(info, words, index)
}

# The written words a program writes because it was handed them -- an in-place editor's files,
# `tee`'s, a copy's destination, what `rm` and `mv` remove -- as opposed to a redirect's target.
# An unresolved one of these is refused whatever else the command names: an agent that runs
# `sed -i` over `$f` in a `while read f` loop, through `eval`, is editing files it chose, and the
# guard cannot show that none is a crate source. A redirect stays gated on the command naming a
# crate or a Rust file (see `finding_applies`), because `> "$LOG"` is in half the repo's commands
# and a redirect writes a program's output, not the file an edit was aimed at.
written_by_program contains word if {
	some _, facts in segment_facts
	words := facts.words
	info := facts.info
	some index, word in words
	worth_reading(word)
	writes_at(info, words, index)
	not redirect_at(words, index)
	not info.base == "tee"
	not script_word(info, words, index)
}

# `tee` is left with the redirects: like `>`, it writes a program's output, and `| tee "$LOG"`
# is how this repo keeps a log of a run.
redirect_at(words, index) if redirect_word(words[index])

redirect_at(words, index) if {
	index > 0
	redirect_token(words[index - 1])
}

unresolved_kind(word) := "unresolved-writer" if {
	word in written_by_program
} else := "unresolved"

# Measured in place against HEAD `1a4a8b09` on 2026-10-15, the longest command of four heredoc
# and payload shapes that still evaluates moved from 1,057 / 60 / 1,750 / 360 lines to
# 1,016 / 60 / 1,563 / 360 with this change and the two beside it. Before reshaping these rules,
# repeat that measurement -- `opa test` cannot see the wasm runtime at all.
bash_findings contains finding if {
	context := resolution
	some word in written_words
	some finding in word_findings(word, unresolved_kind(word), context)
}

# A word the guard can reduce to literal paths yields each crate path among them, and, after a
# `cd` it cannot follow, each relative one that could be Rust. A word it cannot reduce yields
# itself, unless its extension rules Rust out. `kind` is what an unresolved finding is called:
# `unresolved-writer` for a word a program writes, `unresolved` for a redirect's target.
word_findings(word, kind, context) := found if {
	forms := literal_forms(word, context)
	crate_paths := {["crate", path] |
		some form in forms
		some path in placed(form, context)
		crate_rust_path(path)
	}
	relative := {[kind, form] |
		context.unresolved_directory
		some form in forms
		not absolute(form)
		not provably_not_rust(form)
	}
	found := crate_paths | relative
} else := found if {
	target := target_text(word)
	found := {[kind, target] | not provably_not_rust(target)}
}

# `cp`, `mv`, `ln`, `rsync` and `install` into a directory write the source's own name there:
# `cp /tmp/lib.rs crates/x/src/` is a write of `crates/x/src/lib.rs`, and until 2026-10-15 it
# read as a write of a directory. A destination that ends in `/` or carries no extension is
# taken for a directory.
#
# `[destination, joined]`: each Rust source a copy names, joined to a destination that reads as
# a directory. Distinct pairs, for the reason `written_words` is a set. The destination is
# resolved against the command's assignments; `bash_findings` places the joined path.
bash_findings contains ["crate", path] if {
	some pair in copies_into_directories
	some path in placed(pair[1], resolution)
	crate_rust_path(path)
}

copies_into_directories contains [destination, joined] if {
	context := resolution_base
	some _, facts in segment_facts
	info := facts.info
	info.destination >= 0
	words := facts.words
	destination := words[info.destination]
	some source_index, source_word in words
	source_index > info.start
	source_index != info.destination
	operand_word(words, source_index)
	source := target_text(source_word)
	endswith(source, ".rs")
	some form in literal_forms(destination, context)
	directory_like(form)
	joined := concat("/", [trim_right(form, "/"), basename(source)])
}

directory_like(path) if endswith(path, "/")

directory_like(path) if not contains(basename(path), ".")

directory_like(path) if basename(path) in {".", ".."}

basename(path) := parts[count(parts) - 1] if {
	parts := split(path, "/")
}

# Writes whose paths the command never spells.
bash_findings contains ["unresolved-writer", "<the paths xargs reads from its input>"] if {
	some _, facts in segment_facts
	some word in array.slice(facts.words, 0, facts.info.start)
	program_named(word, "xargs")
	writes_given_paths(facts.info)
}

bash_findings contains [find_kind(facts.words, facts.info.start), "<the paths find hands to -exec>"] if {
	some _, facts in segment_facts
	facts.info.base == "find"
	some j, word in facts.words
	word in {"-exec", "-execdir", "-ok", "-okdir"}
	writes_given_paths(segment_info(array.slice(facts.words, j + 1, count(facts.words))))
}

bash_findings contains [find_kind(facts.words, facts.info.start), "<the paths find -delete removes>"] if {
	some _, facts in segment_facts
	facts.info.base == "find"
	"-delete" in facts.words
}

# A `find` that writes is refused like any other writer of paths it was not handed literally,
# unless every directory it starts from is spelled and can hold no crate source: a literal that
# does not name `crates` and is not the working directory or above it. `find . -type f -exec
# sed -i ... {} +` names neither `crates` nor `.rs` and rewrites them all; `find target -name
# '*.d' -delete` and `find /tmp/x -delete` cannot reach a crate. A relative start is read against
# the session's working directory, so it is trusted only when the command moves into no other.
#
# Residue: a relative start that is a directory above the crates from where the session stands
# (`find er-mods-rs ...` from `~/projects`) passes. The cwd would have to be resolved against the
# checkout to see it, which this file does nowhere else.
find_kind(words, start) := "unresolved" if {
	starts := find_start_paths(words, start)
	count(starts) > 0
	every path in starts {
		find_start_cannot_hold_crates(target_text(path))
	}
	count(directory_operands) == 0
} else := "unresolved-writer"

find_start_cannot_hold_crates(path) if {
	not expands(path)
	not contains(path, "crates")
	not contains(path, "*")
	not path in {".", "./", "..", "../", "/", "~", "~/"}
	not contains(concat("", ["/", path, "/"]), "/../")
	not contains(concat("", ["/", path, "/"]), "/./")
	find_start_placed_away(path)
}

find_start_placed_away(path) if startswith(path, "/tmp/")

find_start_placed_away(path) if {
	not startswith(path, "/")
	not startswith(path, "~")
	not contains(concat("", [object.get(input, "cwd", ""), "/"]), "/crates/")
}

find_start_paths(words, start) := array.slice(words, start + 1, end) if {
	ends := [k |
		some k, word in words
		k > start
		find_expression_word(word)
	]
	end := min(array.concat(ends, [count(words)]))
}

find_expression_word(word) if startswith(word, "-")

find_expression_word(word) if startswith(word, "(")

find_expression_word(word) if startswith(word, "\\(")

find_expression_word("!")

# A program the shell computes: `V=sed; $V -i ... $f`, `eval "$line"`, `bash -c "$cmd"`, whose
# payload the shared reading unwraps to a segment whose program is a variable. What it is, and so
# whether it writes, is decided at run time, so it is refused whatever the command names. A
# program whose directory is computed and whose name is spelled (`$HOME/.local/bin/bd`,
# `python3 "$W/scripts/x.py"`) is still read by that name, as every rule above reads it.
bash_findings contains ["unresolved-writer", concat("", ["<the program `", target_text(program), "` computes at run time>"])] if {
	some _, facts in segment_facts
	facts.info.start < count(facts.words)
	program := trim_left(facts.words[facts.info.start], "(")
	expands(basename(program))
}

# The unresolved rule only fires when the command names a crate or a Rust file somewhere, so a
# `> "$LOG"` beside a plain `cargo build -p` stays allowed. `.rs` counts only as an extension,
# not as the front of `.rsync` or `.rst`.
bash_command := object.get(object.get(input, "tool_input", {}), "command", "")

names_crates_or_rust if contains(bash_command, "crates")

names_crates_or_rust if {
	some i, piece in split(bash_command, ".rs")
	i > 0
	not rust_extension_continues(piece)
}

rust_extension_continues(piece) if {
	piece != ""
	contains(commands.shell_name_chars, substring(piece, 0, 1))
}

# ---------------------------------------------------------------------------
# The compiler as an instrument: an edit that only moves a `cfg` line
#
# Frida measures the game; the telemetry path measures one of our own shells at its own branch.
# Neither can measure which Rust items a feature set compiles, and that is a question this
# workspace asks constantly -- `er-quickload` is checked in CI under several
# `--no-default-features` combinations and the workspace denies warnings, so an item whose only
# reader sits behind a feature is a build error in every combination that omits it. The answer
# comes from `cargo xwin check` in about ninety seconds with no game running, which is neither
# instrument this rule accepts, and the repair is an attribute rather than a mechanism.
#
# The shape of the carve-out is the whole of it: strip the lines that are nothing but a `cfg`
# attribute out of both sides of the Edit, and the rest has to be identical text. The policy
# decides that from the tool input; it takes no claim from the agent about what the edit means.
# See the METADATA description for the run this came from.
#
# Residue, stated rather than hidden. These are refused and each one for its own reason:
#   * the Write tool, which replaces a whole file and offers no diff to compare;
#   * MultiEdit, because n edits in one call are n edits and each can be typed on its own;
#   * every Bash spelling, which carries no `old_string`, so a `sed -i` inserting the same
#     line stays refused -- the shell path cannot show what it would replace;
#   * an inner `#![cfg(...)]`, which removes a whole file rather than one item;
#   * an attribute wrapped across several physical lines, none of which is a complete
#     attribute, so it falls through to the refusal;
#   * anything near `no_mangle`, `export_name`, `link_section` or `#[used]`. Those items are
#     live because something outside Rust names them, which makes the compiler precisely the
#     instrument that cannot speak for them.

edit_old_string := object.get(object.get(input, "tool_input", {}), "old_string", null)

edit_new_string := object.get(object.get(input, "tool_input", {}), "new_string", null)

# A line that is nothing but a `#[cfg(...)]` attribute. The trimmed line has to open the
# attribute and close it, and carry no `;`, `{` or `}` -- so
# `#[cfg(feature = "x")] pub const SMUGGLED: usize = 0;` is not one of these. It lands in the
# remainder below, where it changes the comparison and the edit is refused.
#
# `#[cfg_attr(...)]` is deliberately not one of these either, and that is where the reasoning
# stops rather than where it got tired. A `cfg` decides whether an item exists, and every
# consequence of that decision reaches the author as a compile error or as nothing at all --
# which is what makes the compiler the instrument. A `cfg_attr` injects some other attribute,
# and `path = "other.rs"` or `repr(C)` changes what the build means without the compiler having
# anything to say about it.
cfg_attribute_line(line) if {
	trimmed := trim_space(line)
	startswith(trimmed, "#[cfg(")
	endswith(trimmed, ")]")
	not contains(trimmed, ";")
	not contains(trimmed, "{")
	not contains(trimmed, "}")
}

# Everything the edit may not move, joined back into text. Text rather than a set, so that
# reordering two lines is a difference: a set would call a swap no change at all.
without_cfg_lines(text) := concat("\n", [line |
	some line in split(text, "\n")
	not cfg_attribute_line(line)
])

cfg_line_count(text) := count([line |
	some line in split(text, "\n")
	cfg_attribute_line(line)
])

# Items that are live because something outside Rust names them. The compiler cannot see that a
# loader still wants one, so it is not the instrument here and this carve-out makes no claim.
externally_named_markers := {"no_mangle", "export_name", "link_section", "link_name", "#[used]"}

names_something_externally(text) if {
	some marker in externally_named_markers
	contains(text, marker)
}

# Defaulted at both levels and type-checked for the same reason everything else in this file is:
# an absent or non-string key must leave this undefined rather than true, so the unreadable input
# is refused instead of waved through.
cfg_only_edit if {
	commands.is_tool(input, "Edit")
	is_string(edit_old_string)
	is_string(edit_new_string)
	without_cfg_lines(edit_old_string) == without_cfg_lines(edit_new_string)
	cfg_line_count(edit_old_string) + cfg_line_count(edit_new_string) > 0
	not names_something_externally(edit_old_string)
	not names_something_externally(edit_new_string)
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	not read_only_tools[tool_name]
	rust_under_crates
	not proven
	not cfg_only_edit

	decision := {
		"rule_id": "ER-EFFECTS-NO-RUST-EDIT-WITHOUT-FRIDA-PROOF",
		"severity": "HIGH",
		"reason": concat("", [
			block_reason,
			conflict_hint,
			"\n\nTarget: ",
			file_path,
			"\nEvidence reader said: ",
			said,
		]),
	}
}

# The evidence log is the one file whose contents decide this gate, so the write tools it gates may
# not write it. Its home under XDG_STATE_HOME kept it out of the repo, not out of reach: a Write
# takes an absolute path. The recorders append to it from a script; a Bash `>>` is still possible
# and is named as such in `scripts/er-frida-evidence.py`.
evidence_log_target(path) if {
	is_string(path)
	endswith(path, "frida-evidence.jsonl")
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	tool_name in {"write", "edit", "multiedit", "notebookedit"}
	tool_input := object.get(input, "tool_input", {})
	some key in ["file_path", "notebook_path"]
	evidence_log_target(object.get(tool_input, key, ""))

	decision := {
		"rule_id": "ER-EFFECTS-NO-RUST-EDIT-WITHOUT-FRIDA-PROOF",
		"severity": "HIGH",
		"reason": concat("", [
			"🧁 Cupcake blocked a write to the Frida evidence log. Its records are what open Rust edits, so they come from the recorders that take a measurement (`er-frida-watch.py --crate`, `er-frida-evidence.py --record-telemetry` or `--record-static`), never from a write tool.\n\nTarget: ",
			object.get(tool_input, key, ""),
		]),
	}
}

# A crate path is refused outright; a destination the guard cannot follow only when the command
# names a crate or a Rust file somewhere.
bash_refusals contains [said_for(kind), target] if {
	named := command_names_crates_or_rust
	some finding in bash_findings
	kind := finding[0]
	target := finding[1]
	finding_applies(kind, named)
	not proven_for(target)
	not bash_comment_only
	not bash_revert_to_head
}

# The Bash spelling of `revert_to_head`: `git checkout -- crates/er-loading-portrait-core/src/
# resource_readback.rs` was refused as a write to a crate source. The reader
# (`bash_revert_to_head_verdict`) admits one literal `git [-C <dir>] checkout [HEAD] -- <paths>` or
# `git restore [--worktree] [--staged] [--source=HEAD] <paths>` in a git checkout, with no other ref,
# option or shell syntax, and a restore from the index only when the index matches HEAD for those
# paths. As for `bash_comment_only`, the verdict repeats the whole command and must be the whole
# verdict, so it opens that command and no other.
bash_revert_to_head if {
	tool_name == "bash"
	trim_right(evidence, "\r\n") == concat("", ["REVERT-TO-HEAD bash command=", bash_command])
	not contains(bash_command, "\n")
}

# The Bash spelling of `comment_only_edit` (2026-12-05). A subagent replaced the name of a deleted
# script inside a `//!` comment of `crates/er-npc-possess/src/camera/geometry.rs` with `sed -i` and
# was refused, while the same change typed with the Edit tool was admitted: the reader answered
# `COMMENT-ONLY path=...` for it. Same change, two answers, decided by which tool typed it -- the
# split the 2026-09-22 paragraph above was written to close, from the other side.
#
# The judgement is the reader's (`bash_comment_only_verdict` in scripts/er-frida-evidence.py): the
# command must be one literal `sed -i` with no shell syntax around it, over existing `.rs` files,
# and the same script run under `sed --sandbox` on a copy of each must leave every code word as it
# was, string literals included. What is enforced here is that the verdict repeats the very command
# being judged, so a verdict about one command cannot open another, and that it is the whole
# verdict: a second line makes it something else.
bash_comment_only if {
	tool_name == "bash"
	trim_right(evidence, "\r\n") == concat("", ["COMMENT-ONLY bash command=", bash_command])
	not contains(bash_command, "\n")
}

finding_applies("crate", _)

finding_applies("unresolved", true)

finding_applies("unresolved-writer", _)

command_names_crates_or_rust if {
	names_crates_or_rust
} else := false

said_for("crate") := written_crate_path_said

said_for("unresolved") := unresolved_write_said

said_for("unresolved-writer") := unresolved_writer_said

unresolved_writer_said := "\n\nThis command runs a program that writes the files it is handed -- `sed -i`, `perl -i`, `tee`, `cp`, `mv`, `rm`, a `git checkout --`, or a writer behind `xargs`, `find -exec` or `eval` -- on paths the shell computes at run time: a `while read` variable, a substitution, an `eval` payload, input fed through `xargs`, or a program name held in a variable. The guard cannot show that none of them is a `crates/**/*.rs` source, so it refuses whether or not the command names a crate: an agent once edited `crates/er-quickload/src` with `sed -i` inside a `while ... eval ...` loop while the Edit tool was refused for the same files. Spell the paths, or bind them from literals in the same command (`F=scripts/x.py; sed -i ... $F`, `for f in scripts/a.py scripts/b.py; do sed -i ... $f; done`), and the guard reads them like any other. A path whose extension is literal and not `.rs` (`$D/notes.md`) is never refused.\n\nUnresolved destination: "

written_crate_path_said := "\n\nThis is the Bash spelling of the same edit. A `sed -i`, a `> file`, a `tee`, a `cp` or a `git checkout --` writes the file exactly as the Edit tool does, and until 2026-09-22 this rule could not see any of them because it read `tool_input.file_path` and a Bash call has none.\n\nTarget: "

unresolved_write_said := "\n\nThis command writes to a destination the shell computes -- a variable, a substitution, a `cd` into one, or paths fed through `xargs` or `find` -- and it names a crate or a Rust file, so the guard cannot show the write misses `crates/**/*.rs`. On 2026-10-15 a subagent wrote two crate sources with `sed ... > $W/lib.rs`, `W` holding a crate's `src` directory, and the gate did not see it. Spell the destination as a literal path, or assign it from a literal in the same command (`W=/abs/path; ... > $W/lib.rs`), and the gate reads it like any other. A destination whose extension is literal and not `.rs` (`> $S/build.log`) is never refused.\n\nUnresolved destination: "

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	tool_name == "bash"
	some refusal in bash_refusals

	decision := {
		"rule_id": "ER-EFFECTS-NO-RUST-EDIT-WITHOUT-FRIDA-PROOF",
		"severity": "HIGH",
		"reason": concat("", [
			block_reason,
			refusal[0],
			refusal[1],
			"\nEvidence reader said: ",
			said,
		]),
	}
}

# A waiver is the user's to issue (2026-10-22). What is refused is the agent RUNNING
# `er-frida-evidence.py --waive`, not the agent naming it.
#
# Until 2026-10-27 this was two substring tests over the raw command, and it refused the exact
# handover its own message asks for: a heredoc writing the waiver command into a file, and that
# file handed to `scripts/kitty-user-command.py --command-file`. It also refused a read-only
# python one-liner searching the script's `--help` for the word. Both name the script and the
# flag; neither runs them.
#
# So the reading is the one `no_whole_check_sh` uses, token operations over the executed
# decomposition (no regex, for the wasm defect described above), in two halves:
#
#   * the script in a command slot, outside any heredoc body no shell reads, with `--waive`
#     among the words of its own statement. That covers a direct run, a `bash -c` payload and a
#     body fed to `bash <<EOF`, because `executed_texts` unwraps the first and
#     `data_heredoc_spans` leaves the second as program.
#   * the raw command names both, and a shell, `source`, `.` or `eval` stands in a command slot
#     (or straight after a heredoc's terminator, where the production engine has already turned
#     the newline into a space). That covers `echo '...' | bash` and a heredoc written to a file
#     and then run, whose contents the guard cannot read from the file.
#
# The cheap substring gate comes first so no other command pays for the token walk.
waiver_mentioned(command) if {
	contains(command, "er-frida-evidence.py")
	contains(command, "--waive")
}

waiver_raw_command := object.get(object.get(input, "tool_input", {}), "command", "")

waiver_command if {
	some words in waiver_word_lists
	runs_waiver_in(words)
}

waiver_command if {
	some words in waiver_word_lists
	runs_a_shell_in(words)
}

# Each executed text read twice, as `no_whole_check_sh` does: split on spaces alone, and with a
# newline ending a statement as `;` does.
waiver_word_lists contains words if {
	waiver_mentioned(waiver_raw_command)
	some text in commands.input_executed_texts
	words := commands.command_slot_words(text)
}

waiver_word_lists contains words if {
	waiver_mentioned(waiver_raw_command)
	some text in commands.input_executed_texts
	words := commands.command_slot_words(replace(replace(text, "\r", "\n"), "\n", " ; "))
}

runs_waiver_in(words) if {
	spans := commands.data_heredoc_spans(words)
	some index, word in words
	endswith(word, "er-frida-evidence.py")
	not commands.index_inside(spans, index)
	not commands.operand_shaped(words, index)
	commands.word_in_command_slot(words, index)
	some flag_index, flag in words
	flag_index > index
	waive_flag(flag)
	no_separator_between(words, index, flag_index)
}

waive_flag(word) if trim(word, "\"'") == "--waive"

waive_flag(word) if startswith(trim(word, "\"'"), "--waive=")

no_separator_between(words, from, to) if {
	count([i |
		some i, w in words
		i > from
		i < to
		w == commands.command_slot_separator
	]) == 0
}

runs_a_shell_in(words) if {
	spans := commands.data_heredoc_spans(words)
	some index, word in words
	shell_runner(word)
	not commands.index_inside(spans, index)
	in_slot_or_after_heredoc(words, spans, index)
}

shell_runner(word) if commands.shell_program(word)

shell_runner(word) if word in {"source", ".", "eval"}

in_slot_or_after_heredoc(words, _, index) if commands.word_in_command_slot(words, index)

in_slot_or_after_heredoc(words, spans, index) if {
	some span in spans
	span[1] < index
	every offset, _ in array.slice(words, span[1] + 1, index) {
		commands.command_slot_wrapper_at(words, (span[1] + 1) + offset)
	}
}

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	tool_name == "bash"
	waiver_command

	decision := {
		"rule_id": "ER-EFFECTS-NO-RUST-EDIT-WITHOUT-FRIDA-PROOF",
		"severity": "HIGH",
		"reason": "🧁 Cupcake blocked the agent issuing a waiver. `er-frida-evidence.py --waive` is the user's answer to a change no instrument can measure, so it runs from the user's own shell: open a kitty tab for it with `python3 scripts/kitty-user-command.py --command-file <file>` and let the user submit it.",
	}
}
