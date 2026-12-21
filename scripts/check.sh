#!/usr/bin/env bash
# This suite ACCUMULATES failures. It does not stop at the first one.
#
# It used to run under `set -e`, and the cost of that was measured twice on 2026-08-31: it went red
# at line 46 on `test-input-harness-static.py` -- whose subject, crates/er-input-harness/src/pad_inject.rs,
# was mid-edit by another agent -- and the ~130 gate invocations after it produced no verdict at all.
# Not pass, not fail, nothing. Earlier the same day the abort was at check-crate-extraction-roadmap.py.
#
# That is the same defect every gate in this file exists to refuse: A gate that never executed is
# indistinguishable from a gate that passed. Agents reported "check.sh is red at X" while holding no
# information whatever about the checks behind X, and several then called their own change green on
# the strength of running a handful by hand. `set -e` also silently made a check's position its
# authority: the identical check is load-bearing at line 46 and decorative at line 900, because
# anything ahead of it going red erases it. In a tree six agents edit concurrently an early red is
# the normal case, so most of this suite was unobserved for most of a day.
#
# So: every step runs, every failure is collected, and the summary at the end gives every step one
# of four states -- `passed`, `FAILED`, `INCONCLUSIVE` (killed before it reached a verdict) and, the
# load-bearing one, `NOT RUN`, which must never be silent. Exit is non-zero unless every step ran
# and passed; `NOT RUN` and `INCONCLUSIVE` are not passes.
#
# Adding a gate is still one line. Nothing has to be registered anywhere: put the invocation on its
# own line, starting in column 1 with `python3` / `bash` / `cargo` / `shellcheck` / `rustfmt` /
# `cupcake` / `opa` / `command -v`, exactly as every line below does. The summary discovers the
# step list by reading this file back at exit, so an appended gate is classified automatically and
# a `\`-continued multi-line invocation counts once, at its first line. Comments between steps are
# free. The only way to write a step the summary cannot see is to indent it or to hide it inside a
# function or subshell -- so don't.
#
# Fail-fast is still available, as an explicit, justified exception -- never as the default for all
# ~190 steps. Use it only where a later check consumes this step's output, so continuing would
# produce verdicts that are not about anything. The live example is the `command -v cupcake` guard
# below: `|| { echo ...; exit 127; }`. Write that shape deliberately, with the reason next to it;
# the exit trap then reports everything after it as `NOT RUN` instead of letting it vanish.
set -uo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)

# Yield to whoever is using this computer, before any gate runs. The agent harness runs its
# shells at nice -4, which is inherited by everything below and puts a 190-step suite at higher
# priority than the desktop -- measured 2026-09-06, load average 34 on 16 cores and an
# unresponsive machine. See scripts/lib/cpu-courtesy.sh for why this lives here and not in a
# wrapper the caller has to remember.
# shellcheck source=lib/cpu-courtesy.sh
# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
. "$repo_root/scripts/lib/cpu-courtesy.sh"
cpu_courtesy check.sh

# --- one suite, eleven stages ---------------------------------------------------------------------
# `bash scripts/check.sh` still runs everything. That has to stay true: every agent instruction,
# every git hook and every piece of documentation in this repo invokes this file by name and
# expects the whole verdict. What is new is how it gets there -- it runs its own stages as child
# processes and merges their results -- and that one stage can be run on its own:
#
#     bash scripts/check.sh --stage lint      one stage, in this process, no children
#     bash scripts/check.sh --jobs 1          every stage, one at a time
#     bash scripts/check.sh --list-stages     what the stages are and how many steps each holds
#
# The reason for stages is the reason the user gave for asking: "I would like to know when specific
# things fail faster, and it really just encapsulates too much." A formatting mistake used to be
# reported at the same distance from the push as a broken cross-compile, because both arrived in
# one summary after everything slow had finished.
#
# Which stage a step belongs to is decided by scripts/check-stages.py, from the fifth column of
# docs/ci-gate-portability.tsv -- one row per gate, already held in bijection with this file's step
# list by ci-gate-portability.py --check. `check-stages.py --check` is itself a step below, so a
# gate added here without a stage is red, and no stage list anywhere can fall behind this file. The
# same command emits the CI matrix, so a GitHub run page shows exactly these stages.
_check_stage=""
# How many stages run at once. 4 here and `max-parallel: 4` in .github/workflows/check.yml are the
# same number on purpose: the user asked for one default used in both places. Why 4 -- see the
# comment on the fan-out below, which is where the number is actually spent.
_check_jobs="${ER_CHECK_JOBS:-4}"
while [[ $# -gt 0 ]]; do
	case "$1" in
	--stage)
		_check_stage="${2:?--stage needs a name; see --list-stages}"
		shift 2
		;;
	--stage=*)
		_check_stage="${1#*=}"
		shift
		;;
	--jobs)
		_check_jobs="${2:?--jobs needs a number}"
		shift 2
		;;
	--jobs=*)
		_check_jobs="${1#*=}"
		shift
		;;
	--help | -h)
		echo "usage: check.sh [--stage <name>] [--jobs <n>] [--list-stages]" >&2
		echo "  no arguments: every stage, as child processes, ER_CHECK_JOBS at a time" >&2
		exit 0
		;;
	--list-stages)
		command python3 "$repo_root/scripts/check-stages.py" --counts
		exit 0
		;;
	*)
		echo "check.sh: unknown argument $1" >&2
		echo "  usage: check.sh [--stage <name>] [--jobs <n>] [--list-stages]" >&2
		exit 2
		;;
	esac
done
# A jobs count that is not a positive integer would make the throttle below compare against a
# string, which bash evaluates as 0 -- every stage launched at once, on a machine cpu-courtesy has
# just finished making polite. Refuse instead.
if [[ ! $_check_jobs =~ ^[1-9][0-9]*$ ]]; then
	echo "check.sh: REFUSED -- --jobs/ER_CHECK_JOBS must be a positive integer, got '$_check_jobs'." >&2
	exit 2
fi


# --- who may run this, and how many at once -------------------------------------------------
# Both REFUSALS below are measurements, not policy preferences. On 2026-09-02 three subagents
# dispatched to do reverse engineering each ran ~72 minutes. The research was not the cost: the
# Ghidra MCP accounted for 51 calls totalling 59 seconds across one of them. What consumed the
# time was this file, run repeatedly, concurrently, by every one of them.
#
# 1. Agent WORKTREES. Each subagent works in its own .claude/worktrees/agent-<id> checkout with
#    its own target/, so nothing shares a build cache and each run is a cold compile of the 24
#    cargo gates below. Four overlapped on this 16-core box: load average 54.26, and a run that
#    costs minutes on a quiet tree was still unfinished at 19 minutes. Then, because that far
#    outruns the harness Bash timeout, each agent sleep-polled its own run -- 18x `sleep 118`
#    = 2003s for one, 60x `timeout 28 sleep 27` = 1330s for another. A poll costs a whole model
#    turn, not merely its sleep; one agent spent 33 of its 45 tool-minutes asleep.
#
#    A subagent does not need this file. It needs `cargo test -p <its crate>` plus the specific
#    scripts/<gate>.py its edit touches -- seconds, and an answer to the question it actually
#    has. The whole-workspace verdict is the orchestrator's, once, at integration.
#
# 2. CONCURRENCY, whoever the caller is. Two runs of this suite do not merely take twice as
#    long, they degrade each other's answer: the summary classifies steps as `INCONCLUSIVE`
#    (killed before a verdict) and `NOT RUN`, and a contended box manufactures both. A green from
#    a quiet tree is the only green that means anything, so a second concurrent run is refused
#    rather than queued -- queueing would just re-create the polling that caused this.
#
# Both refusals happen before the summary trap installs, so a refusal prints one line rather
# than a 234-row table of steps that never ran. Deliberate override: ER_CHECK_FORCE=1.
#
# The first refusal does not apply to a run the pre-push hook starts, which sets ER_CHECK_PRE_PUSH=1.
# Only the main session pushes (git_block_any_push.rego refuses a subagent's push), but it pushes
# from whichever checkout holds the branch, often an agent worktree it took over. The hook used to
# skip this suite there, so one such push ran no lint stage and CI's `stage / lint` went red on
# check-no-tracker-refs.py, a gate the local suite would have run. The marker turns off only the
# path test: the live-game refusal and the lock still apply, which ER_CHECK_FORCE=1 would not keep.
# A subagent cannot reach this file with the marker: no_whole_check_sh.rego denies an agent Bash
# command that runs check.sh or the pre-push hook, marker or not. Stage children inherit it.
if [[ "${ER_CHECK_FORCE:-}" != "1" && "${ER_CHECK_PRE_PUSH:-}" != "1" && "$repo_root" == */.claude/worktrees/agent-* ]]; then
	echo "check.sh: REFUSED -- this is an agent worktree ($repo_root)." >&2
	echo "  Validate your own change instead: cargo test -p <crate>, plus the specific" >&2
	echo "  scripts/<gate>.py your edit touches. Naming the crates is your work; the build" >&2
	echo "  system's answer to an unscoped request is always 'all of it'." >&2
	echo "  Measured 2026-09-02: three subagents ran this file repeatedly and spent 2003s and" >&2
	echo "  1330s merely sleep-polling their own runs. See bd" >&2
	echo "  subagent-full-check-sh-sleep-poll-is-the-hour-long-tax-2026-09-02." >&2
	echo "  Deliberate override: ER_CHECK_FORCE=1 bash scripts/check.sh" >&2
	exit 2
fi

# Third refusal, same reasoning as the second and added for the same reason: a green from a quiet
# tree is the only green that means anything, and a running game is the least quiet this box gets.
#
# The whole suite pins every core for ten minutes. The user asked, 2026-09-18, "why would I ever
# want to run check.sh manually? And why would I want to allow you to run it ever?" -- while a
# suite the agent had started in the background was doing exactly that under a game the agent had
# also launched for them. It is the third time in the file's history that this cost a session: the
# other two are recorded in the two refusals above.
#
# Nobody needs the whole suite by hand. The pre-push hook runs it, and so does CI, on a box with
# no game on it. What a person or an agent wants mid-work is the stage their edit touched, which
# is seconds -- so the refusal names that rather than just saying no.
#
# A single stage is exempt: it takes a shared lock, costs seconds, and is the thing this refusal
# is steering toward. `--list-stages` and `--help` never reach here; both exit during argument
# parsing above.
#
# The detector is `er-teardown.py --status`, the one every launch script uses, so "live" means what
# it means everywhere else in the repo rather than a second opinion invented here -- and raw pgrep
# is both guard-denied and blind to the Proton container stack. Its live line reads
# `game health: pid=2014928 threads=125 cpu_ticks_in_3000ms=651 -> running` and its idle one reads
# `game health: no eldenring.exe`, so `pid=` is what tells them apart; matching the word
# `eldenring.exe` would match the idle line too and the refusal would fire with no game running.
# It samples cpu ticks over 3s, which is the whole cost of this check and is invisible against a
# ten-minute suite.
#
# The detector's output is captured into a variable rather than piped straight into the `if`, and
# that shape is load-bearing: `_check_step_pattern` matches any line beginning with `python3`, so
# a line that ran the detector directly was counted as a gate step by `ci-gate-portability.py` and
# `check-stages.py`, which then demanded a ledger row and a stage for a preflight that is neither.
# Assigning first keeps `python3` off the start of the line. `|| true` because the refusal is about
# what the detector saw, not whether it succeeded -- a detector that failed to run has not found a
# game, and turning its exit code into a refusal would block the suite whenever it broke.
_check_live_game=""
if [[ "${ER_CHECK_FORCE:-}" != "1" && -z "${_check_stage:-}" ]]; then
	_check_live_game=$(python3 "$repo_root/scripts/er-teardown.py" --status 2>/dev/null || true)
fi
if [[ "$_check_live_game" == *"game health: pid="* ]]; then
	echo "check.sh: REFUSED -- Elden Ring is running." >&2
	echo "  The whole suite pins every core for ~10 minutes, and its own verdict is worthless on a" >&2
	echo "  contended box: steps come back INCONCLUSIVE and NOT RUN, which is what the concurrent-" >&2
	echo "  run refusal below exists for. Under a live game it also costs the frames." >&2
	echo "  Run the stage your edit touched instead -- seconds, and allowed while a game is up:" >&2
	echo "    bash scripts/check.sh --list-stages" >&2
	echo "    bash scripts/check.sh --stage <name>" >&2
	echo "  The whole suite is the pre-push hook's job and CI's, on a box with no game on it." >&2
	echo "  Deliberate override: ER_CHECK_FORCE=1 bash scripts/check.sh" >&2
	exit 2
fi

# Machine-wide, not $repo_root-relative: every agent worktree is a separate checkout, so a lock
# under the repo would be per-worktree and would therefore never see the contention it exists to
# prevent. XDG_RUNTIME_DIR is per-user and tmpfs-backed; /tmp is the fallback. If flock is absent
# the gate runs anyway -- a missing tool must not make the suite unrunnable.
_check_lock="${XDG_RUNTIME_DIR:-/tmp}/er-mods-rs-check-sh.lock"
# Shared for a stage, exclusive for the whole suite (added with stages). The refusal above is
# about one run corrupting another's verdict, and that is a statement about the whole suite: a
# contended box manufactures `INCONCLUSIVE` and `NOT RUN` steps, and a whole-suite green is
# something from a quiet tree. A single stage is a fraction of that load and a fraction of that
# claim, and two people -- or one person and an editor-on-save -- running `--stage lint` and
# `--stage policy` side by side is a use the split exists to enable, not a hazard.
#
# So a `--stage` run takes a shared lock and a whole-suite run takes an exclusive one. Stages
# coexist with each other; a whole-suite run excludes every stage and every other whole-suite run,
# in both directions, because it is the one whose verdict covers everything. The fan-out's children
# take no lock at all -- they carry ER_CHECK_LOCK_HELD from the parent that already holds the
# exclusive one, the same marker scripts/test-check-sh-accumulates.py relies on.
#
# This is what lets two branches be pushed at once: scripts/hooks/pre-push runs the stages its diff
# selects one `--stage` at a time, so both pushes hold the lock shared. A push that selects every
# stage still calls this file bare and still takes the exclusive lock, because at that point its
# verdict does cover everything.
if [[ "${ER_CHECK_FORCE:-}" != "1" && "${ER_CHECK_LOCK_HELD:-}" != "1" ]] && command -v flock >/dev/null 2>&1; then
	# `<>` and not `>`: opening for write TRUNCATES, so a refusing run used to blank the
	# holder's pid a line before reading it, and every refusal said "pid unknown". The holder
	# record is the only thing that distinguishes a live run from a descriptor some unrelated
	# process inherited and never closed, which is what a Proton game tree does to fd 9.
	exec 9<>"$_check_lock" || true
	_check_lock_mode=-x
	[[ -n $_check_stage ]] && _check_lock_mode=-s
	if ! flock -n $_check_lock_mode 9; then
		_holder=$(cat "$_check_lock" 2>/dev/null || true)
		# A lock nobody is running is not contention, it is a leaked descriptor. Measured
		# 2026-09-15: `fuser` on this file named wineserver, winedevice.exe and rpcss.exe -- the
		# launched game's Proton tree, holding fd 9 it inherited from a check.sh that exited long
		# before. The refusal is correct about the flock and wrong about what it means, and no
		# amount of waiting clears it, so a push stays blocked until somebody reaches for
		# ER_CHECK_FORCE=1 and thereby disarms the guard for the case it is actually for.
		#
		# Breaking it is safe precisely because of the holder record above: a live run always
		# writes its pid, so an empty record or a dead one means no run is behind this lock.
		_holder_live=0
		[[ -n $_holder && -r /proc/$_holder/cmdline ]] && _holder_live=1
		# A /proc scan rather than a process-name search tool: the name-matching tools are
		# blocked repo-wide because they false-negative on this box's Windows-side processes,
		# and reading cmdline directly is what the sanctioned helpers do anyway.
		# Only asked when the holder is dead: a live holder means the lock is not stale whatever
		# else runs. And read with the mapfile builtin, not `tr | grep`, which forked twice per
		# process: on a box with 2,650 processes at load 60, that scan alone outran the 30 s a
		# refused fixture of test-check-sh-accumulates.py is given (pre-push of bb5aa96e).
		_other_check=0
		[[ $_holder_live == 1 ]] && _other_check=1
		for _c in /proc/[0-9]*/cmdline; do
			[[ $_other_check == 1 ]] && break
			[[ ${_c%/cmdline} == /proc/$$ ]] && continue
			mapfile -d '' -t _argv 2>/dev/null <"$_c" || continue
			[[ " ${_argv[*]} " == *scripts/check.sh* ]] && _other_check=1
		done
		if [[ $_holder_live == 0 && $_other_check == 0 ]]; then
			echo "check.sh: the lock is stale -- ${_holder:-no pid recorded} and no check.sh is running." >&2
			echo "  Breaking it. A descriptor inherited by an unrelated process (the launched" >&2
			echo "  game's Proton tree does this) keeps an flock alive after its owner exits." >&2
			rm -f "$_check_lock"
			exec 9<>"$_check_lock" || true
		fi
	fi
	# A push waits its turn instead of refusing (user directive 2026-10-20: "whenever you need to
	# push, you need to push with a command that waits until the lock is no longer held"). The
	# pre-push hook sets ER_CHECK_WAIT_LOCK=1, so an authorized push that lands while another
	# session's suite or DLL build holds the lock queues behind it rather than spending the
	# authorization on a refusal. A live holder still gets the run it started; this one starts
	# when it ends.
	if [[ ${ER_CHECK_WAIT_LOCK:-} == 1 ]] && ! flock -n $_check_lock_mode 9; then
		_holder=$(cat "$_check_lock" 2>/dev/null || true)
		echo "check.sh: waiting for $_check_lock (held by ${_holder:-an unrecorded pid}) before running." >&2
		flock $_check_lock_mode 9
	fi
	if ! flock -n $_check_lock_mode 9; then
		_holder=$(cat "$_check_lock" 2>/dev/null || true)
		_holder_what="no pid recorded"
		if [[ -n $_holder ]] && [[ -r /proc/$_holder/cmdline ]]; then
			_holder_what="alive: $(tr '\0' ' ' </proc/"$_holder"/cmdline)"
		elif [[ -n $_holder ]]; then
			_holder_what="pid $_holder is GONE -- the lock is held by a descriptor some other process inherited and never closed"
		fi
		echo "check.sh: REFUSED -- another run already holds $_check_lock (${_holder_what})." >&2
		echo "  A whole-suite run holds it exclusively; a single --stage run holds it shared, so" >&2
		echo "  the refusal you are reading is either a whole-suite run against yours, or yours" >&2
		echo "  against a whole-suite run. Two --stage runs never collide." >&2
		echo "  Concurrent runs do not just take longer, they corrupt each other's verdict:" >&2
		echo "  contention produces INCONCLUSIVE and NOT RUN steps, which are not passes." >&2
		echo "  Wait for that run and read ITS result, or override with ER_CHECK_FORCE=1." >&2
		exit 2
	fi
	# Through the path, not through fd 9: fd 9 is positioned at offset 0 and never seeks, so a
	# re-entrant write would interleave. A fresh `>` truncates and writes while we hold the
	# lock on the inode, which flock is unaffected by.
	echo "$$" > "$_check_lock"
	# ...and a step of this suite may re-enter this preamble. test-check-sh-accumulates.py lifts
	# it verbatim and drives it over synthetic suites -- deliberately, because testing a copy
	# would prove nothing about the file that runs. Those children are not a second run competing
	# for the box; they are this run's own steps, and the lock they find held is their parent's.
	# Without this marker every one of them exits 2 here and the gate reports thirteen failures
	# that have nothing to do with accumulation, which is exactly what CI showed on 2026-09-02.
	# Exported, so it reaches a grandchild through python/bash alike.
	export ER_CHECK_LOCK_HELD=1
fi

# --- failure accumulation ------------------------------------------------------------------
# The ERR trap fires on exactly the commands `set -e` would have exited on -- and, verified on
# this bash, not on the left side of `||`/`&&` -- so the `command -v opa >/dev/null && opa test ...`
# guards below keep behaving as they always did when opa is absent.
#
# Every step is classified by its own source line, not by a running count. A count cannot answer
# "which checks have no verdict", which is the only question that matters after an early exit; and
# the count was wrong anyway -- bash fires the DEBUG trap twice for a command that goes on to fire
# the ERR trap (measured on this bash), so every failing step was counted as two steps run. Both
# problems disappear when the DEBUG trap records a set of line numbers and the summary diffs that
# set against the step lines it reads back out of this file.
#
# The step list is snapshot now, at startup, and never re-read. The summary used to grep this file
# back when it finished; that is fine until somebody edits check.sh while a run is in flight, which
# is ordinary in a tree several agents share and happened during this very rewrite. The recorded
# line numbers then point into a file that no longer exists, every row shifts, and the table becomes
# confident nonsense -- the exact failure class this suite exists to refuse, produced by the
# instrument reporting it.
_check_step_pattern='^[[:space:]]*(python3|bash|cargo|shellcheck|rustfmt|cupcake|opa|command -v)[[:space:]]'
mapfile -t _check_step_rows < <(grep -nE "$_check_step_pattern" "${BASH_SOURCE[0]}" 2>/dev/null || true)
_check_failed_lines=()
_check_failed_cmds=()
_check_inconclusive_lines=()
_check_inconclusive_cmds=()
_check_skipped_lines=()
_check_skipped_cmds=()
# The step'S own text, keyed by its line. The ERR trap reads `$BASH_COMMAND`, which since the
# shims below is the INNERMOST command -- `command python3 "$@"` -- so the failure list read
# `command python3 "$@"` three times instead of naming three different gates. The line numbers
# were right and the table was right; only the human-readable list was useless. Each shim records
# what it was actually asked to run here, and _check_note_failure prefers it.
declare -A _check_step_cmd=()

# --- Which steps cannot run on this machine ------------------------------------------------
# A fifth state, and it exists because of one measurement. Run this suite in a tree that has no
# `eldenring-deobf*.bin` -- which is every tree except a developer's, since the images are
# gitignored, game-derived and ~100 MB -- and fourteen gates printed one line saying their input
# was absent and exited 0, having asserted nothing whatever. Several say so in their own output:
# `SKIPPED (NOT A PASS) ... no field offset was checked at all`. The summary above still wrote
# `passed` beside every one of them. That is the same defect as `set -e` erasing 130 steps,
# arriving by a different road: a gate whose input was absent is indistinguishable from a gate
# that agreed with the tree.
#
# So a step whose input is missing is now skipped, out loud, with the missing input named -- and
# skipped is not a pass. `scripts/ci-gate-portability.py` owns the decision. It classifies every
# step against a measured ledger (docs/ci-gate-portability.tsv), keyed by the step's command text
# rather than its line number so the ledger survives edits to this file, and `--check` (wired in
# below) refuses a step that has no ledger row -- which is what stops the classification drifting
# the way .github/workflows/check.yml's hand-written step list did.
#
# If the map cannot be computed, nothing is skipped. Failing open runs every gate and lets the
# missing input produce a red, which is loud; failing closed would skip the whole suite silently,
# which is the disease. The warning below says which happened.
# `command python3` on purpose: the shim further down would look this line up in a skip map
# that this very line is what builds. It also tells shellcheck (SC2218) that reaching the
# real binary before the function exists is deliberate rather than an ordering mistake.
_check_skip_src=$(command python3 "$repo_root/scripts/ci-gate-portability.py" --skip-lines 2>/dev/null)
_check_skip_rc=$?
declare -A _check_skip_reason=()
if [[ $_check_skip_rc -ne 0 ]]; then
	printf '>>> check.sh: ci-gate-portability.py --skip-lines failed (exit %s).\n' "$_check_skip_rc" >&2
	printf '>>> No step will be skipped; a gate with a missing input will go RED, not quiet.\n' >&2
elif [[ -n $_check_skip_src ]]; then
	while IFS=$'\t' read -r _skip_line _skip_reason; do
		[[ -n ${_skip_line:-} ]] && _check_skip_reason[$_skip_line]=$_skip_reason
	done <<<"$_check_skip_src"
	printf '>>> check.sh: %s step(s) will be SKIPPED here for missing inputs (see the summary).\n' \
		"${#_check_skip_reason[@]}" >&2
fi

# --- Which cargo work this diff can actually invalidate ------------------------------------
# A second source of skips, with the same honesty contract and the same machinery. The first
# asks "can this gate run HERE" (a missing game image); this one asks "can this diff have
# broken it". The user directive is blunt: neither CI nor a push should run the whole suite
# when the change does not require it -- a shell-script-only commit was compiling the entire
# workspace for ~14 minutes to prove nothing about itself.
#
# It is derived, never a second list. scripts/er-change-scope.py reads the step list back out
# of this file (through ci-gate-portability's parser, which reads this file's own
# `_check_step_pattern`) and reasons about each step's own `-p` packages against the reverse
# dependency closure of the diff -- the same walk scripts/er-dll-closure.py performs. So a
# cargo step added below is classified the moment it is written, with nothing to remember to
# update. That is the property the pre-push hook's deleted 13-gate list did not have, and one
# violation reached origin because of it (check-fnv1a-owner.py).
#
# What it will never SKIP: anything that is not cargo-shaped. Every repo-wide invariant, every
# address-map and prologue gate, the portability ledger, shellcheck, the policy suites and
# `cargo fmt` run on every diff regardless -- they read the whole tree, so a scoped run cannot
# reason about them, and getting that boundary wrong is how a violation escapes.
#
# A skipped step is still a skipped STEP: it lands in the same skipped bucket, prints the same
# "this step did NOT run; that is not a pass" banner, and its reason begins `NOT SELECTED FOR`
# this diff. It is never counted as passed. And selection fails open -- a git failure, an
# unresolvable base, or a diff that touches anything outside a single crate selects everything.
_check_scope_src=$(command python3 "$repo_root/scripts/er-change-scope.py" --check-sh-skips 2>/dev/null)
_check_scope_rc=$?
if [[ $_check_scope_rc -ne 0 ]]; then
	printf '>>> check.sh: er-change-scope.py --check-sh-skips failed (exit %s).\n' "$_check_scope_rc" >&2
	printf '>>> EVERY cargo step will RUN. Selection fails open; it never narrows on a guess.\n' >&2
elif [[ -n $_check_scope_src ]]; then
	_check_scope_n=0
	while IFS=$'\t' read -r _scope_line _scope_reason; do
		[[ -z ${_scope_line:-} ]] && continue
		# A missing input outranks a missing reason to RUN: if the portability ledger already
		# skipped this line, keep its reason. Both are honest; the first is the more fundamental.
		[[ -n ${_check_skip_reason[$_scope_line]:-} ]] && continue
		_check_skip_reason[$_scope_line]=$_scope_reason
		_check_scope_n=$((_check_scope_n + 1))
	done <<<"$_check_scope_src"
	printf '>>> check.sh: %s cargo step(s) NOT SELECTED for this diff (see the summary; NOT passes).\n' \
		"$_check_scope_n" >&2
fi

# --- which steps belong to a different stage ------------------------------------------------
# The third source of non-execution, and the only one that is a deliberate partition rather than
# an absent input. `--stage lint` runs lint's steps and leaves the other ten stages' steps alone.
# They get their own state in the summary, `OTHER STAGE`, so a single stage's log can never be
# read as a verdict on the suite -- the same contract `SKIPPED` has carried since 2026-08-31, for
# the same reason: a step that did not execute must not look like one that agreed with the tree.
#
# No per-step banner is printed for these, unlike the two skip sources above. 251 banners in a
# 41-step stage would bury the stage's own output, and the information is not per-step anyway:
# what a reader needs is "this was stage lint, and the other 251 steps are other stages' work",
# which the summary header and one summary line say once.
#
# A tooling failure fails open -- the stage filter is dropped and the whole suite runs, which is
# loud. An unknown stage name fails closed, because "run everything" is not a plausible reading of
# a typo and silently doing so would hide the typo in CI forever.
declare -A _check_stage_out=()
if [[ -n $_check_stage ]]; then
	_check_stage_src=$(command python3 "$repo_root/scripts/check-stages.py" --skip-lines "$_check_stage" 2>/dev/null)
	_check_stage_rc=$?
	if [[ $_check_stage_rc -eq 2 ]]; then
		echo "check.sh: REFUSED -- no stage named '$_check_stage'." >&2
		command python3 "$repo_root/scripts/check-stages.py" --counts >&2 || true
		exit 2
	elif [[ $_check_stage_rc -ne 0 ]]; then
		printf '>>> check.sh: check-stages.py --skip-lines %s failed (exit %s).\n' \
			"$_check_stage" "$_check_stage_rc" >&2
		printf '>>> The stage filter is DROPPED: this run is the whole suite, not one stage.\n' >&2
		_check_stage=""
	else
		while read -r _stage_line; do
			[[ -n ${_stage_line:-} ]] && _check_stage_out[$_stage_line]=1
		done <<<"$_check_stage_src"
		printf '>>> check.sh: stage %s -- %s step(s) belong to other stages and will NOT run here.\n' \
			"$_check_stage" "${#_check_stage_out[@]}" >&2
	fi
fi
# Which stage owns cupcake, asked rather than written down. The `command -v cupcake` fail-fast
# guard further down is the only step in this file whose execution a shim cannot intercept -- it is
# a `command -v` inside a compound, not a call through one of the six shadowed names -- so it has
# to test the filter itself, and a literal stage name here would be exactly the kind of second copy
# the stage table exists to abolish. An empty answer (the tool failed) runs the guard, which is
# what this file did before stages existed.
_check_cupcake_stage=$(command python3 "$repo_root/scripts/check-stages.py" --stage-of 'cupcake validate' 2>/dev/null || true)
declare -A _check_ran_at=()
_check_ran=0
_check_reached_end=0

# --- Progress for the live fan-out ---------------------------------------------------------
# A stage child started by `_check_fanout_live` finds the parent's pipe on ER_CHECK_PROGRESS_FD and
# reports each of its own steps there as the step starts, so the parent can keep one line saying
# which step every running stage is on and how far the whole run has got. The pushes of 2026-10-13
# printed six stage verdicts and then nothing for the nine minutes `addresses` took, and the user
# could not tell a slow stage from a hung one.
#
# The variable comes off the environment at once. Steps inherit the environment, and a step that
# runs check.sh itself -- scripts/test-check-sh-accumulates.py drives synthetic suites -- would
# otherwise report its fixture's steps into the parent's line as if they were this stage's.
#
# Only this stage's own step rows count, keyed by the line the DEBUG trap reports: the trap also
# fires for the rows of other stages (the shim refuses those afterwards) and for a `command -v`
# guard inside an `if`, and counting either would run the numerator past the denominator.
_check_progress_fd=${ER_CHECK_PROGRESS_FD:-}
unset ER_CHECK_PROGRESS_FD
declare -A _check_reached_at=()
declare -A _check_row_at=()
for _check_row in ${_check_step_rows[@]+"${_check_step_rows[@]}"}; do
	_check_row_line=${_check_row%%:*}
	[[ -n $_check_row_line && -z ${_check_stage_out[$_check_row_line]:-} ]] && _check_row_at[$_check_row_line]=1
done
unset _check_row _check_row_line
_check_progress_total=${#_check_row_at[@]}

# One line to the parent per step reached: `step <stage> <reached> <total> <command text>`. Written
# to an inherited pipe, so there is no open to block on. If the parent has gone -- the push was
# interrupted, its terminal closed -- the write raises SIGPIPE and this stage ends at its next step
# instead of running on orphaned and holding the gate lock nobody will read.
_check_report_progress() {
	[[ -n ${_check_row_at[$1]:-} && -z ${_check_reached_at[$1]:-} ]] || return 0
	_check_reached_at[$1]=1
	local text=${2//$'\t'/ }
	text=${text//$'\n'/ }
	printf 'step\t%s\t%s\t%s\t%s\n' "${_check_stage:-all}" "${#_check_reached_at[@]}" \
		"$_check_progress_total" "$text" 2>/dev/null 1>&"$_check_progress_fd" || true
}

_check_note_failure() {
	local status="$1" line="$2" cmd="${_check_step_cmd[$2]:-$3}"
	# Three outcomes, not two. 124 is GNU `timeout` reporting its deadline; >=128 is death by
	# signal N-128 (137 SIGKILL, 143 SIGTERM -- how an agent harness reclaims a long-running
	# process). A step that was killed produced no verdict: calling it failed would let a check
	# that never finished look sensitive to the tree, and calling it passed is the defect this
	# whole file exists to refuse. So it is `INCONCLUSIVE`, and it is not a pass.
	#
	# This is not hypothetical here, and this whole suite is far past any 30s per-command cap
	# regardless, so run it in the background, never inside a capped foreground shell.
	#
	# Measured 2026-08-31, since which steps those are had drifted. check-no-timeouts.py was 28-31s
	# and is now ~2s: 97% of it was `rglob`-ing 1,117,583 filesystem entries to find the 1112 files
	# `git ls-files` lists in 0.011s. check-oracle-writers.py was ~22s of genuine work over
	# crates/**/*.rs, not a whole-tree scan, and was left alone; on 2026-08-31 it was transposed
	# to one pass per file instead of one pass per (name, file) -- 2,645 names x ~900 files --
	# and now runs in under a second with a byte-identical offender set, off the cap entirely.
	#
	# The one still over the cap is test-cupcake-policies.py. It was 34.5s, of which ~13s was it
	# shelling out to test-cupcake-delivered-shape.py that lines 421/422 below already run; that
	# duplication is gone. What is left does not compress: 176 `cupcake eval` spawns, ~237
	# CPU-seconds, one event per process (there is no batch mode). Wall clock is that floor divided
	# by whatever cores the rest of this box leaves free -- three runs of the identical code came
	# back 20.4s, 23.4s and 35.0s -- so it is over the cap whenever the machine is busy, and that
	# is not something the script can fix. It now says so on its own stdout before it starts work,
	# so an agent killed at 30s has already been told why rather than inferring a hang.
	if [[ $status -eq 124 || $status -ge 128 ]]; then
		_check_inconclusive_lines+=("$line")
		_check_inconclusive_cmds+=("$cmd")
		printf '\n>>> check.sh INCONCLUSIVE at line %s (exit %s, killed): %s\n>>> no verdict from this step; NOT a pass\n\n' \
			"$line" "$status" "$cmd" >&2
		return 0
	fi
	_check_failed_lines+=("$line")
	_check_failed_cmds+=("$cmd")
	printf '\n>>> check.sh FAILED at line %s: %s\n>>> continuing; the summary at the end is the verdict\n\n' \
		"$line" "$cmd" >&2
}
trap '_check_note_failure "$?" "$LINENO" "$BASH_COMMAND"' ERR

# Record which steps executed, so the summary can name the ones that did not.
# A DEBUG trap is not inherited by shell functions unless `set -T` is on, so this only ever sees
# top-level commands; the subshell test keeps command substitutions out, and the case filter keeps
# it to step-shaped lines. (A `${#FUNCNAME[@]} -eq 1` guard was tried and is WRONG: bash reports
# depth 2 for a function invoked from a DEBUG trap here, so it counted zero steps while reporting
# every one of them as `NOT RUN` -- a summary that lied in the safe direction, but still lied.)
# `$LINENO` here is the line the command starts on, verified against a `\`-continued multi-line
# `cargo test`, which is what lets the summary pair a run with the source line it came from.
_check_count_step() {
	if [[ ${BASH_SUBSHELL} -eq 0 ]]; then
		case "$2" in
		python3\ * | bash\ * | cargo\ * | shellcheck\ * | rustfmt\ * | opa\ * | cupcake\ * | command\ *)
			_check_ran_at[$1]=1
			[[ -n ${_check_progress_fd:-} ]] && _check_report_progress "$1" "$2"
			;;
		esac
	fi
	return 0
}
trap '_check_count_step "$LINENO" "$BASH_COMMAND"' DEBUG

# --- The skip itself -----------------------------------------------------------------------
# Every step in this file begins with `python3`, `bash`, `cargo`, `shellcheck`, `rustfmt`,
# `cupcake` or `opa`, in column 1. Shadowing those names with shell functions is what lets a step
# be skipped without touching any of the 226 step lines, without a second list of gate names,
# and without a per-gate opt-in that a new gate would forget. `command <name>` reaches the real
# program; the functions are not exported, so a gate that itself shells out to python3 is
# unaffected.
#
# `${BASH_LINENO[0]}` inside the shim is the line in this file that called it -- the same key the
# DEBUG trap records and the summary reads back -- which is why the skip can un-record a step the
# DEBUG trap has already counted as run. (DEBUG fires before the command, so without the unset a
# skipped step would appear in `steps run`.)
# Not this stage's step. Cheapest of the three tests and therefore first in every shim: a step
# another stage owns needs no ledger lookup and no `command -v`. The DEBUG trap has already
# recorded the line as run (it fires before the command), so un-record it here, exactly as
# _check_dep_skip does -- otherwise `steps run` would count steps this process never executed.
_check_stage_skip() {
	[[ -z ${_check_stage_out[$1]:-} ]] && return 1
	unset "_check_ran_at[$1]"
	return 0
}

_check_dep_skip() {
	local line=$1
	shift
	local reason=${_check_skip_reason[$line]:-}
	[[ -z $reason ]] && return 1
	unset "_check_ran_at[$line]"
	_check_skipped_lines+=("$line")
	_check_skipped_cmds+=("$*")
	printf '\n>>> check.sh SKIPPED at line %s: %s\n>>> %s\n>>> this step did NOT run; that is not a pass\n\n' \
		"$line" "$reason" "$*" >&2
	return 0
}

# Tool-absent is the same bug, and it was live in this file until 2026-08-31 in the shape
# `command -v opa >/dev/null 2>&1 && opa test ...`. With opa absent the left side is false, no ERR
# trap fires (verified: ERR does not fire on the left of `&&`), the DEBUG trap still records the
# line, and the summary prints `passed` for a policy suite that never ran. Measured on this bash:
# ERR fired 0 times, DEBUG recorded 7 lines. Eleven steps carried that shape. They are now plain
# `opa test ...` invocations, and this is what makes a missing opa visible instead of green.
_check_tool_skip() {
	local tool=$1 line=$2
	# `if` deliberately, not `command -v ... && return 1`: a line starting with `command -v`
	# matches this file's own _check_step_pattern and would be counted as a 225th step that
	# the DEBUG trap can never record (it lives inside a function), i.e. a permanent `NOT RUN`.
	if command -v "$tool" >/dev/null 2>&1; then return 1; fi
	shift 2
	unset "_check_ran_at[$line]"
	_check_skipped_lines+=("$line")
	_check_skipped_cmds+=("$*")
	printf '\n>>> check.sh SKIPPED at line %s: %s is not installed here\n>>> %s\n>>> this step did NOT run; that is not a pass\n\n' \
		"$line" "$tool" "$*" >&2
	return 0
}

# --- A failure on a starved box is retried, and judged by the retry -------------------------------
# The policy stage of pre-push 5a76b8a3 ran 15737 s at nice 10 under SCHED_IDLE while an unrelated
# 10-worker job at nice 1 held every core (load 30-40, `cpu pressure some avg10` 40-98 in the
# steps' own starved_or_hung notes, ~1 s of CPU per 25 s). Four steps went `FAILED`, every one on a
# wall-clock bound: opa's per-test `--timeout 60s` (eval_cancel_error) in two of them, the push
# signal's answer-inside-its-cap timings, and a cupcake signal that timed out, which the commit
# guard reads as "branch unknown" and denies. None of the four is about the tree, and `FAILED` told
# the reader they were.
#
# The evidence is the box's CPU pressure over the step's own run: the `some total` counter of
# /proc/pressure/cpu (microseconds in which a runnable task waited for a CPU), as a share of the
# step's wall time, and the step's own CPU over that time (see _check_attempt_starved). A step that
# exits non-zero, not killed, while that share is at least ER_CHECK_STARVED_PCT (25) and the step
# got under a core is run once more, and the retry decides:
#   - the retry passes: passed, and the summary names the step as passed on retry;
#   - the retry fails with the box below the threshold: `FAILED`, as before;
#   - the retry fails with the box starved again: `INCONCLUSIVE` -- no verdict, not a pass, and still
#     a red exit, so a real failure on a starved box is never turned into a pass.
# A failure on a quiet box is `FAILED` at once and never retried. Where the pressure file cannot be
# read (no PSI, ER_CHECK_PSI_CPU pointing nowhere) there is no evidence, so nothing is retried.
# Only this stage's own step rows at top level are judged; a shim called inside `$(...)` or a
# pipeline runs once, since what it records there would not reach the summary.
_check_retried_lines=()
_check_retried_cmds=()
declare -A _check_inconclusive_why=()
_check_psi_file=${ER_CHECK_PSI_CPU:-/proc/pressure/cpu}
_check_starved_pct=${ER_CHECK_STARVED_PCT:-25}
_check_starved_millicores=${ER_CHECK_STARVED_MILLICORES:-1000}

# `some total=` of the pressure file, in microseconds, into _check_psi_total; empty when unreadable.
_check_psi_read() {
	_check_psi_total=""
	local first word
	{ IFS= read -r first <"$_check_psi_file"; } 2>/dev/null || return 0
	for word in $first; do
		[[ $word == total=* && ${word#total=} =~ ^[0-9]+$ ]] && _check_psi_total=${word#total=}
	done
	return 0
}

# Microseconds since the epoch, from bash's own clock (no fork).
_check_now_us() {
	local now=${EPOCHREALTIME/[.,]/}
	printf '%s' "$((10#$now))"
}

# CPU time of this shell's reaped children (cutime + cstime of /proc/$$/stat), in clock ticks, into
# _check_child_ticks; empty when unreadable. A step's whole tree is reaped by the time it returns,
# so the delta over an attempt is what the step itself got.
_check_clk_tck=$(getconf CLK_TCK 2>/dev/null || echo 100)
[[ $_check_clk_tck =~ ^[1-9][0-9]*$ ]] || _check_clk_tck=100
_check_child_cpu() {
	_check_child_ticks=""
	local stat
	{ IFS= read -r stat <"/proc/$$/stat"; } 2>/dev/null || return 0
	local -a f
	read -r -a f <<<"${stat##*) }"
	[[ ${f[13]:-} =~ ^[0-9]+$ && ${f[14]:-} =~ ^[0-9]+$ ]] && _check_child_ticks=$((f[13] + f[14]))
	return 0
}

# Run one attempt of a step; sets _check_attempt_status, _check_attempt_pct (the pressure share in
# percent over the attempt, or empty when the pressure file could not be read) and
# _check_attempt_millicores (the step's own CPU over its wall time, 1000 = one core, or empty).
_check_attempt() {
	local psi0 cpu0 t0 t1 wall
	_check_psi_read
	psi0=$_check_psi_total
	_check_child_cpu
	cpu0=$_check_child_ticks
	t0=$(_check_now_us)
	command "$@"
	_check_attempt_status=$?
	t1=$(_check_now_us)
	_check_psi_read
	_check_child_cpu
	wall=$((t1 - t0))
	((wall < 1)) && wall=1
	_check_attempt_pct=""
	if [[ -n $psi0 && -n $_check_psi_total ]]; then
		_check_attempt_pct=$(((_check_psi_total - psi0) * 100 / wall))
	fi
	_check_attempt_millicores=""
	if [[ -n $cpu0 && -n $_check_child_ticks ]]; then
		_check_attempt_millicores=$(((_check_child_ticks - cpu0) * 1000000000 / _check_clk_tck / wall))
	fi
	return 0
}

# Starved: the box's pressure was at or over the threshold and the step itself got under
# ER_CHECK_STARVED_MILLICORES (1000, one core) of CPU on average. The second half is what tells a
# step starved by someone else from one that made the pressure itself: test-cupcake-policies.py runs
# a pool of multi-threaded `cupcake eval`s that can push `some` high on its own while it holds
# several cores, and a real failure of such a step must stay `FAILED`, not be retried into
# `INCONCLUSIVE`. Starved under SCHED_IDLE, the steps of 5a76b8a3 got 0.2-9 s of CPU per 25 s.
_check_attempt_starved() {
	[[ -n $_check_attempt_pct ]] && ((_check_attempt_pct >= _check_starved_pct)) || return 1
	[[ -z $_check_attempt_millicores ]] || ((_check_attempt_millicores < _check_starved_millicores))
}

# `_check_exec <line> <program> <args...>`: every shim's last step.
_check_exec() {
	local line=$1
	shift
	if [[ $BASH_SUBSHELL -ne 0 || -z ${_check_row_at[$line]:-} ]]; then
		command "$@"
		return
	fi
	_check_attempt "$@"
	local status=$_check_attempt_status first_pct=$_check_attempt_pct
	if ((status == 0 || status == 124 || status >= 128)) || ! _check_attempt_starved; then
		return "$status"
	fi
	local cmd=${_check_step_cmd[$line]:-$*}
	printf '\n>>> check.sh: line %s exited %s while the box was starved (cpu pressure some %s%% of its wall time, threshold %s%%; the step got %s millicores): %s\n>>> running it once more; the retry is the verdict\n\n' \
		"$line" "$status" "$first_pct" "$_check_starved_pct" "${_check_attempt_millicores:-unknown}" "$cmd" >&2
	_check_attempt "$@"
	status=$_check_attempt_status
	if ((status == 0)); then
		_check_retried_lines+=("$line")
		_check_retried_cmds+=("$cmd")
		printf '\n>>> check.sh: line %s PASSED on retry (cpu pressure some %s%%); its first attempt failed only on a starved box\n\n' \
			"$line" "${_check_attempt_pct:-unknown}" >&2
		return 0
	fi
	if ((status == 124 || status >= 128)) || ! _check_attempt_starved; then
		return "$status"
	fi
	_check_inconclusive_lines+=("$line")
	_check_inconclusive_cmds+=("$cmd")
	_check_inconclusive_why[$line]="exited $status twice, both times on a starved box (cpu pressure some ${first_pct}% then ${_check_attempt_pct}%, threshold ${_check_starved_pct}%)"
	printf '\n>>> check.sh INCONCLUSIVE at line %s: %s\n>>> %s\n>>> no verdict from this step; NOT a pass -- run it again on a quiet box\n\n' \
		"$line" "$cmd" "${_check_inconclusive_why[$line]}" >&2
	return 0
}

# python3 and bash interpret a repo gate, so they are the two that can hit a missing input.
python3() {
	_check_step_cmd[${BASH_LINENO[0]}]="python3 $*"
	_check_stage_skip "${BASH_LINENO[0]}" && return 0
	_check_dep_skip "${BASH_LINENO[0]}" python3 "$@" && return 0
	_check_exec "${BASH_LINENO[0]}" python3 "$@"
}
bash() {
	_check_step_cmd[${BASH_LINENO[0]}]="bash $*"
	_check_stage_skip "${BASH_LINENO[0]}" && return 0
	_check_dep_skip "${BASH_LINENO[0]}" bash "$@" && return 0
	_check_exec "${BASH_LINENO[0]}" bash "$@"
}
# The rest can only hit a missing tool. `cupcake` has a shim for the stage test alone, further
# down: the fail-fast guard owns its missing-binary case, because later steps consume its output
# and would produce verdicts that are not about anything.
# `cargo` is the one tool that can also hit a missing reason to run. `_check_dep_skip` comes
# first because "this diff cannot have broken it" is a cheaper truth than "the tool is absent",
# and both land in the same skipped bucket either way.
cargo() {
	_check_step_cmd[${BASH_LINENO[0]}]="cargo $*"
	_check_stage_skip "${BASH_LINENO[0]}" && return 0
	_check_dep_skip "${BASH_LINENO[0]}" cargo "$@" && return 0
	_check_tool_skip cargo "${BASH_LINENO[0]}" cargo "$@" && return 0
	_check_exec "${BASH_LINENO[0]}" cargo "$@"
}
opa() {
	_check_step_cmd[${BASH_LINENO[0]}]="opa $*"
	_check_stage_skip "${BASH_LINENO[0]}" && return 0
	_check_tool_skip opa "${BASH_LINENO[0]}" opa "$@" && return 0
	_check_exec "${BASH_LINENO[0]}" opa "$@"
}
rustfmt() {
	_check_step_cmd[${BASH_LINENO[0]}]="rustfmt $*"
	_check_stage_skip "${BASH_LINENO[0]}" && return 0
	_check_tool_skip rustfmt "${BASH_LINENO[0]}" rustfmt "$@" && return 0
	_check_exec "${BASH_LINENO[0]}" rustfmt "$@"
}
shellcheck() {
	_check_step_cmd[${BASH_LINENO[0]}]="shellcheck $*"
	_check_stage_skip "${BASH_LINENO[0]}" && return 0
	_check_tool_skip shellcheck "${BASH_LINENO[0]}" shellcheck "$@" && return 0
	_check_exec "${BASH_LINENO[0]}" shellcheck "$@"
}
# The one shim the header above says does not exist, added when the suite grew stages. It still
# does not carry _check_tool_skip: a missing cupcake is owned by the fail-fast guard below, whose
# reason (later steps consume its output) is unchanged. What it does carry is the stage test, so
# `cupcake validate` is another stage's business in the other ten.
cupcake() {
	_check_step_cmd[${BASH_LINENO[0]}]="cupcake $*"
	_check_stage_skip "${BASH_LINENO[0]}" && return 0
	_check_exec "${BASH_LINENO[0]}" cupcake "$@"
}

_check_summary() {
	local rc=$?
	trap - ERR DEBUG EXIT
	local failed=${#_check_failed_lines[@]}
	local inconclusive=${#_check_inconclusive_lines[@]}
	local skipped=${#_check_skipped_lines[@]}
	local total=0 not_run=0 passed=0 other=0 i line text state
	declare -A failed_at=() inconclusive_at=() skipped_at=()
	for ((i = 0; i < failed; i++)); do failed_at[${_check_failed_lines[i]}]=1; done
	for ((i = 0; i < inconclusive; i++)); do inconclusive_at[${_check_inconclusive_lines[i]}]=1; done
	for ((i = 0; i < skipped; i++)); do skipped_at[${_check_skipped_lines[i]}]=1; done
	_check_ran=${#_check_ran_at[@]}

	# The per-gate table. Read the step lines back out of this file and give every one of them a
	# state. A gate that never ran is the one thing a summary must never omit -- omission is what
	# made "check.sh is green" and "check.sh got as far as line 46" indistinguishable.
	local table="" row
	for row in ${_check_step_rows[@]+"${_check_step_rows[@]}"}; do
		line=${row%%:*}
		text=${row#*:}
		[[ -z $line ]] && continue
		total=$((total + 1))
		if [[ -n ${failed_at[$line]:-} ]]; then
			state="FAILED      "
		elif [[ -n ${inconclusive_at[$line]:-} ]]; then
			state="INCONCLUSIVE"
		elif [[ -n ${skipped_at[$line]:-} ]]; then
			state="SKIPPED     "
		elif [[ -n ${_check_stage_out[$line]:-} ]]; then
			# Another stage's step. Resolved from the map rather than from whether a shim fired,
			# so the state is right even for a step whose execution this file guards with an `if`
			# instead of a shim -- the `command -v cupcake` fail-fast guard is the live example.
			state="OTHER STAGE "
			other=$((other + 1))
		elif [[ -n ${_check_ran_at[$line]:-} ]]; then
			state="passed      "
			passed=$((passed + 1))
		else
			state="NOT RUN     "
			not_run=$((not_run + 1))
		fi
		if [[ $state == "OTHER STAGE " ]]; then
			continue
		fi
		table+=$(printf '  %s  line %-5s %.96s' "$state" "$line" "${text# }")
		table+=$'\n'
	done

	echo
	echo "======================================================================"
	if [[ -n ${_check_stage:-} ]]; then
		printf '== check.sh summary -- STAGE %-38s ==\n' "$_check_stage"
	else
		echo "== check.sh summary                                                 =="
	fi
	echo "======================================================================"
	printf 'steps run     : %s of %s\n' "$_check_ran" "$((total - other))"
	printf 'passed        : %s\n' "$passed"
	printf 'FAILED        : %s\n' "$failed"
	printf 'INCONCLUSIVE  : %s\n' "$inconclusive"
	printf 'SKIPPED       : %s   (input absent here, or NOT SELECTED for this diff -- NOT passes)\n' "$skipped"
	printf 'NOT RUN       : %s\n' "$not_run"
	if [[ $other -gt 0 ]]; then
		printf 'OTHER STAGE   : %s   (steps of the other stages; this run says NOTHING about them)\n' \
			"$other"
	fi

	if [[ $failed -gt 0 ]]; then
		echo
		echo "failing steps:"
		for ((i = 0; i < failed; i++)); do
			printf '  line %-5s %s\n' "${_check_failed_lines[i]}" "${_check_failed_cmds[i]}"
		done
	fi
	if [[ $inconclusive -gt 0 ]]; then
		echo
		echo "INCONCLUSIVE steps (killed, or failed only on a starved box -- NOT passes):"
		for ((i = 0; i < inconclusive; i++)); do
			printf '  line %-5s %s\n' "${_check_inconclusive_lines[i]}" "${_check_inconclusive_cmds[i]}"
			if [[ -n ${_check_inconclusive_why[${_check_inconclusive_lines[i]}]:-} ]]; then
				printf '        %s\n' "${_check_inconclusive_why[${_check_inconclusive_lines[i]}]}"
			fi
		done
	fi
	if [[ ${#_check_retried_lines[@]} -gt 0 ]]; then
		echo
		echo "PASSED ON RETRY (failed first on a starved box, then passed; counted as passed):"
		for ((i = 0; i < ${#_check_retried_lines[@]}; i++)); do
			printf '  line %-5s %s\n' "${_check_retried_lines[i]}" "${_check_retried_cmds[i]}"
		done
	fi

	if [[ $skipped -gt 0 ]]; then
		echo
		echo "SKIPPED steps (input absent, or not selected for this diff -- NOT passes, NOT run):"
		for ((i = 0; i < skipped; i++)); do
			printf '  line %-5s %s\n' "${_check_skipped_lines[i]}" "${_check_skipped_cmds[i]}"
			printf '        %s\n' "${_check_skip_reason[${_check_skipped_lines[i]}]:-tool not installed}"
		done
	fi

	echo
	echo "per-step state (passed / FAILED / INCONCLUSIVE / SKIPPED / NOT RUN):"
	printf '%s' "$table"

	# The machine-readable copy, for whoever has to merge stages back together.
	# Two callers need it and they are the same code path on two machines: the local fan-out below
	# (ten children, one summary) and .github/workflows/check.yml (ten jobs, one report job that
	# downloads these files as artifacts). Both hand it to scripts/check-stage-report.py, so the
	# combined verdict is computed once rather than once per venue -- which is the only way the CI
	# report and the local one can be trusted to mean the same thing.
	#
	# Written unconditionally when the directory is set, including when this run went red: a red
	# stage's step states are exactly what the report has to show.
	#
	# The basename test keeps the accumulation fixture out of the results directory.
	# scripts/test-check-sh-accumulates.py lifts this preamble into a `fixture.sh` in a temp
	# directory and drives it over synthetic suites; those runs inherit the environment, so
	# without this they would each write an `all.tsv` beside the real stages' files while the
	# `suite` stage is running. The report ignores a file it has no stage for, so this is tidiness
	# rather than a correctness fix -- but a results directory that contains a file from a
	# synthetic suite is exactly the kind of thing someone later reads as evidence.
	if [[ -n ${ER_CHECK_RESULT_DIR:-} && ${BASH_SOURCE[0]##*/} == check.sh ]]; then
		local result_file="${ER_CHECK_RESULT_DIR}/${_check_stage:-all}.tsv"
		mkdir -p "${ER_CHECK_RESULT_DIR}"
		{
			printf '# stage\t%s\n' "${_check_stage:-all}"
			printf '# seconds\t%s\n' "$((SECONDS))"
			printf '# reached_end\t%s\n' "$_check_reached_end"
			for row in ${_check_step_rows[@]+"${_check_step_rows[@]}"}; do
				line=${row%%:*}
				text=${row#*:}
				[[ -z $line ]] && continue
				if [[ -n ${failed_at[$line]:-} ]]; then
					state=FAILED
				elif [[ -n ${inconclusive_at[$line]:-} ]]; then
					state=INCONCLUSIVE
				elif [[ -n ${skipped_at[$line]:-} ]]; then
					state=SKIPPED
				elif [[ -n ${_check_stage_out[$line]:-} ]]; then
					state=OTHER_STAGE
				elif [[ -n ${_check_ran_at[$line]:-} ]]; then
					state=passed
				else
					state=NOT_RUN
				fi
				printf '%s\t%s\t%s\t%s\n' "$line" "$state" \
					"${_check_skip_reason[$line]:-}" "${text# }"
			done
		} >"$result_file"
	fi

	# Did this suite damage the checkout it was checking? Snapshotted by the preflight below the
	# preamble marker. Counted as a failure before the rc decision, because a suite that disarms
	# the hooks or bares the repo has done more harm than any finding it could have reported.
	#
	# `declare -F` because scripts/test-check-sh-accumulates.py lifts this function out of this
	# file and runs it over synthetic suites that never source the guard -- an unconditional call
	# there fails every one of its cases on a missing function. It cannot silently skip in a real
	# run: the preflight asserts the function exists immediately after sourcing it, and refuses.
	if declare -F gate_config_report >/dev/null; then
		gate_config_report || failed=$((failed + 1))
	fi

	if [[ $_check_reached_end -ne 1 ]]; then
		echo
		echo "!! THE SUITE DID NOT REACH THE END. The $not_run step(s) marked NOT RUN above have"
		echo "!! NO VERDICT -- do not read that as a pass for any of them."
		echo "!! Something exited early: an explicit fail-fast guard (see the header), a missing"
		echo "!! required command, or an interrupt."
		[[ $rc -eq 0 ]] && rc=1
	elif [[ $failed -gt 0 || $inconclusive -gt 0 || $not_run -gt 0 ]]; then
		rc=1
	elif [[ $skipped -gt 0 ]]; then
		# A green with holes in it. Exit 0, because a runner that cannot hold a 100 MB gitignored
		# game image must not be permanently red for not holding it -- but never the words "all
		# steps ran", which would be false, and never without naming what did not run.
		rc=0
		echo
		echo "every step that COULD run here ran and passed."
		echo "$skipped step(s) above were SKIPPED -- their input is absent on this machine, or"
		echo "this diff cannot have invalidated them. Each one names which."
		echo "They have NO verdict. Do not read this run as covering them."
	else
		rc=0
		echo
		if [[ -n ${_check_stage:-} ]]; then
			echo "every step of stage $_check_stage ran; none failed."
			echo "The other $other step(s) are other stages' work and have no verdict here."
		else
			echo "all steps ran; none failed"
		fi
	fi

	# A green here is not the strongest statement available, and a reader who does not know that
	# will over-read it. This file proves each gate runs and agrees with the tree; it does not
	# prove any gate would notice the defect it exists to catch. That question is answered by
	# planting the real defect in the real tree and requiring the real gate to name it:
	echo
	echo "the stronger check this file cannot run: scripts/prove-gate-positive-controls.py"
	echo "  (66 positive controls over 31 gates; --list / --only <gate> / --fast). NOT wired in"
	echo "  here on purpose -- it mutates tracked files while it runs, which is unsafe in a tree"
	echo "  other agents are editing. Run it by hand on a quiet tree."
	exit "$rc"
}
trap _check_summary EXIT
# -------------------------------------------------------------------------------------------

# --- preflight, inherited from scripts/ci-local-check.sh, deleted 2026-09-03 -----------------
#
# Below the accumulation preamble on purpose: scripts/test-check-sh-accumulates.py lifts
# everything above the marker line and drives it over synthetic suites in a temp directory,
# where neither vendor/minhook nor the guard file exists. Preflight that refuses in that
# fixture would fail all sixteen of its cases for reasons unrelated to accumulation.
# That file was the pre-push hook's own 13-gate list while this file held 153, so a gate added
# here became push-invisible the moment it was written and CI was the first place it ever ran.
# One violation reached origin that way (check-fnv1a-owner.py). The hook now runs this file, which
# makes the two sets the same set by construction rather than by anyone maintaining a list. Two
# things it carried had to survive the deletion, and they are both preambles, not gates.

# 1. MINHOOK, because a `git worktree` checkout starts without it. `vendor/` is gitignored, so an
#    agent sandbox under `.claude/worktrees/` or a `.worktrees/` lab has no MinHook while the main
#    checkout it was made from already does -- and this file is now what a push runs, so the first
#    thing such a worktree would otherwise learn is that its push is refused. The shared git dir
#    names that main checkout exactly, so link its vendor tree in rather than re-cloning ~1MB of C.
#    Fail closed and unchanged when the link cannot be made: a missing MinHook breaks the
#    cross-compile gates below, and a skipped cross-compile is not a pass.
if [[ ! -f "$repo_root/vendor/minhook/src/buffer.c" ]]; then
	_check_main_checkout=$(git -C "$repo_root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)
	_check_main_checkout=${_check_main_checkout%/.git}
	if [[ -n "$_check_main_checkout" ]] && [[ "$_check_main_checkout" != "$repo_root" ]] &&
		[[ -f "$_check_main_checkout/vendor/minhook/src/buffer.c" ]]; then
		mkdir -p "$repo_root/vendor"
		ln -sfn "$_check_main_checkout/vendor/minhook" "$repo_root/vendor/minhook"
		echo "[check.sh] git worktree: linked vendor/minhook -> $_check_main_checkout/vendor/minhook" >&2
	fi
fi
if [[ ! -f "$repo_root/vendor/minhook/src/buffer.c" ]]; then
	cat >&2 <<'EOF'
check.sh: REFUSED -- missing vendor/minhook/src/buffer.c

CI checks it out with:
  git clone --depth 1 --branch v1.3.4 https://github.com/TsudaKageyu/minhook.git vendor/minhook

A git worktree normally self-heals here by linking the main checkout's vendor directory; reaching
this message from one means that checkout has no MinHook either, so clone it there first.
EOF
	exit 2
fi

# 2. The gate must not damage the thing it gates. The logic lives in its own file because
#    scripts/test-check-config-guard.sh drives it against fixture repositories and must drive the
#    real text rather than a copy that can drift; the reasoning and the 2026-08-31 measurement are
#    in that file's header. The verdict is applied by _check_summary, below.
# shellcheck disable=SC1091  # sourced at run time; shellcheck -x is not how this suite is linted.
source "$repo_root/scripts/check-gate-config-guard.sh"
# The summary calls this through `declare -F` so the accumulation fixture can lift it; that is a
# tolerance for the fixture, not for a real run, so refuse here if the source did not define it.
if ! declare -F gate_config_report >/dev/null || ! declare -F gate_config_snapshot >/dev/null; then
	echo "check.sh: REFUSED -- scripts/check-gate-config-guard.sh defined no gate_config_* functions." >&2
	exit 2
fi
gate_config_snapshot "$repo_root"

# --- the fan-out: one process per stage ----------------------------------------------------
# Reached only with no `--stage`, i.e. by every caller that has ever written `bash scripts/check.sh`
# -- the pre-push hook, AGENTS.md, every agent brief. They get the whole suite, as they always have.
# What changed is that it arrives as ten child processes and one merged verdict, which buys two
# things a single process could not:
#
#   1. A stage's verdict lands the moment that stage finishes, not when the slowest one does. The
#      lint stage answers in seconds; before this, its answer waited behind a cross-compile.
#   2. Stages overlap. The suite is mostly single-process python gates that leave fifteen of this
#      machine's sixteen cores idle while the one cargo stage is building.
#
# Why four. `ER_CHECK_JOBS` defaults to 4 here and `max-parallel: 4` says the same thing in
# .github/workflows/check.yml, because the user asked for one default in both places. Four rather
# than ten: scripts/lib/cpu-courtesy.sh already caps cargo at half this box (CARGO_BUILD_JOBS=8 of
# 16) so the machine stays usable, and a cargo stage running eight rustc processes alongside three
# python gates is already at that budget -- a fifth concurrent stage would take slices from the
# desktop, which is the exact regression cpu-courtesy exists to prevent. On CI the number is not
# about cores at all (each job gets its own runner) but about the caches: the six stages that
# need cargo-xwin restore a ~1 GB xwin CRT/SDK, the eight that need cargo restore a rust-cache
# (`check-stages.py --tools <stage>` says which), and eleven simultaneous cold jobs would pull
# them eleven times. Raise either with ER_CHECK_JOBS / max-parallel; they are one edit each.
#
# This function never returns. It is defined here, below the preamble marker, on purpose:
# scripts/test-check-sh-accumulates.py lifts everything above that marker and runs it over synthetic
# suites, and a fan-out lifted into that fixture would try to spawn the fixture's own stages.
_check_fanout() {
	local stages=() selected=() stage rc=0 dir cached=0
	mapfile -t stages < <(command python3 "$repo_root/scripts/check-stages.py" --stages)
	if [[ ${#stages[@]} -eq 0 ]]; then
		echo "check.sh: REFUSED -- scripts/check-stages.py listed no stages." >&2
		echo "  Without a stage list there is nothing to fan out to, and running the steps here" >&2
		echo "  instead would silently ignore the partition every other caller relies on." >&2
		exit 2
	fi
	# A deliberate subset: someone iterating on one area, or scripts/hooks/pre-push running the
	# stages the pushed diff can invalidate. The stages left out are reported below, by name, with
	# no verdict -- see the stub loop under the result directory.
	if [[ -n ${ER_CHECK_STAGES:-} ]]; then
		IFS=',' read -r -a selected <<<"$ER_CHECK_STAGES"
		printf '>>> check.sh: ER_CHECK_STAGES restricts this run to: %s\n' "$ER_CHECK_STAGES" >&2
		printf '>>> The other stages are NOT run and NOT passed; the report below says so.\n' >&2
	else
		selected=("${stages[@]}")
	fi

	dir="${ER_CHECK_RESULT_DIR:-${XDG_RUNTIME_DIR:-/tmp}/er-mods-rs-check-stages}"
	mkdir -p "$dir"
	# Only the files this run owns, never the directory. `ER_CHECK_RESULT_DIR` is a caller-supplied
	# path and `rm -rf` on one of those is a loaded gun pointed at whatever the caller happened to
	# name. Clearing the old `.tsv` files is what actually matters: a result left by a previous run
	# under a different stage list would be joined into this run's verdict as if it were fresh.
	rm -f "$dir"/*.tsv "$dir"/*.log
	export ER_CHECK_RESULT_DIR="$dir"
	# The children are this run's own stages, not a second run competing for the box, so they must
	# not each refuse on the lock this process is holding. Same marker, same reason, as the one
	# scripts/test-check-sh-accumulates.py already relies on.
	export ER_CHECK_LOCK_HELD=1

	# A stage this run will not execute still owes the merged report a state for every one of its
	# steps. Without one, check-stage-report.py calls those steps `NO REPORT` and exits 1 -- right
	# when a stage crashed, wrong when a stage was deliberately left out, and it is why narrowing a
	# run with ER_CHECK_STAGES used to produce a red verdict whatever happened. `SKIPPED` is the
	# state that report already spells "input absent, or not selected for this diff": it is
	# green-with-holes, it is never printed as `passed`, and the closing lines count how many steps
	# this run left without a verdict. The reason text is the same vocabulary
	# scripts/er-change-scope.py uses for the steps it skips.
	#
	# On a terminal the stages are followed live (see _check_fanout_live), and the stubs collapse
	# into one line that still names every stage left out and still says it is not a pass.
	local stage_name live=0 unselected=()
	if [[ -t 2 && ${ER_CHECK_LIVE:-1} != 0 && ${TERM:-dumb} != dumb ]]; then
		live=1
	fi
	for stage_name in "${stages[@]}"; do
		if ! grep -qxF -- "$stage_name" < <(printf '%s\n' "${selected[@]}"); then
			command python3 "$repo_root/scripts/check-stages.py" \
				--result-stub "$stage_name" --state SKIPPED \
				--reason "NOT SELECTED FOR THIS DIFF -- no changed path matches this stage's inputs" \
				>"$dir/$stage_name.tsv"
			if [[ $live -eq 1 ]]; then
				unselected+=("$stage_name")
			else
				printf '>>> stage %-14s NOT SELECTED -- it did NOT run, and that is not a pass\n' \
					"$stage_name" >&2
			fi
		fi
	done
	if [[ ${#unselected[@]} -gt 0 ]]; then
		printf '>>> not selected for this diff, so NOT run and NOT passed: %s\n' "${unselected[*]}" >&2
	fi

	# Where a green stage records that it was green for a given set of inputs. Opt-in
	# (ER_CHECK_CACHE=1) rather than default, and the reason is soundness rather than caution: a
	# digest over files cannot see everything a stage depends on. `suite` runs
	# check-no-local-main-commits.sh, whose subject is git history; `addresses` reads a gitignored
	# game image; every cargo stage depends on the installed toolchain. A hit on any of those would
	# skip a gate whose answer really had changed. Where the inputs do determine the outcome -- the
	# cargo stages, which is where the minutes are -- turning it on is a large win, so the lever
	# exists and says what it is doing.
	local cache_dir="${ER_CHECK_CACHE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/er-mods-rs/check-stages}"

	local queue=()
	for stage in "${selected[@]}"; do
		if [[ ${ER_CHECK_CACHE:-0} == 1 ]]; then
			local digest marker
			digest=$(command python3 "$repo_root/scripts/check-stages.py" --inputs "$stage" 2>/dev/null || true)
			marker="$cache_dir/$stage-$digest"
			if [[ -n $digest && -f $marker ]]; then
				command python3 "$repo_root/scripts/check-stages.py" \
					--result-stub "$stage" --state CACHED \
					--reason "inputs unchanged since a green run ($digest)" >"$dir/$stage.tsv"
				printf '>>> stage %-14s CACHED -- inputs unchanged; it did NOT run, and that is not a pass\n' \
					"$stage" >&2
				cached=$((cached + 1))
				continue
			fi
		fi
		queue+=("$stage")
	done
	local started=${#queue[@]}
	if [[ $live -eq 1 ]] && _check_fanout_live "$dir" "$cache_dir" ${queue[@]+"${queue[@]}"}; then
		:
	else
		for stage in ${queue[@]+"${queue[@]}"}; do
			# Throttle to ER_CHECK_JOBS concurrent stages. `wait -n` returns when any one child
			# exits, which is what keeps the window full rather than draining it between batches.
			while [[ $(jobs -rp | wc -l) -ge $_check_jobs ]]; do
				wait -n || true
			done
			_check_run_stage "$stage" "$dir" "$cache_dir" &
		done
		wait
	fi

	if [[ $started -eq 0 && $cached -eq 0 ]]; then
		echo "check.sh: REFUSED -- no stage was selected to run." >&2
		exit 2
	fi

	# The merged verdict. Computed by the same program the CI report job runs, over the same files,
	# so the two venues cannot drift into disagreeing about what green means.
	command python3 "$repo_root/scripts/check-stage-report.py" "$dir" --quiet
	rc=$?
	printf '\nper-stage logs: %s/<stage>.log\n' "$dir"
	printf 'one stage on its own: bash scripts/check.sh --stage <name>\n'
	printf 'the whole per-step table: python3 scripts/check-stage-report.py %s\n' "$dir"

	# The config guard, once, in the parent. Each child runs its own copy too -- in CI a stage job
	# is all there is, so the child's copy is the only one -- but the parent's is the one that sees
	# damage done by a sibling stage after that sibling had already finished.
	gate_config_report || rc=1

	# The `EXIT` trap belongs to a run that executes steps. This process executed none; letting
	# it fire would print a 283-row table of `NOT RUN` over the merged report that just answered
	# same question properly.
	trap - EXIT
	exit "$rc"
}

# One stage, in a child, with its output in a file rather than interleaved with nine others.
# The one-line verdict goes to this process's stderr the instant the stage finishes, which is the
# "know faster" the user asked for: a red lint stage says so while cargo is still linking.
_check_run_stage() {
	local stage=$1 dir=$2 cache_dir=$3 rc=0 secs verdict
	SECONDS=0
	command bash "${BASH_SOURCE[0]}" --stage "$stage" >"$dir/$stage.log" 2>&1 || rc=$?
	secs=$SECONDS
	if [[ $rc -eq 0 ]]; then
		verdict="green"
		if [[ ${ER_CHECK_CACHE:-0} == 1 ]]; then
			# Recorded only after a green run, so a marker can never mean "this failed quickly
			# last time". The digest is recomputed here rather than reused from the loop above
			# because a gate may legitimately rewrite a generated file it also checks.
			local digest
			digest=$(command python3 "$repo_root/scripts/check-stages.py" --inputs "$stage" 2>/dev/null || true)
			if [[ -n $digest ]]; then
				mkdir -p "$cache_dir"
				: >"$cache_dir/$stage-$digest"
			fi
		fi
	else
		verdict="RED (exit $rc)"
	fi
	# Live, the parent owns the terminal line and prints the verdict itself; this child only tells
	# it the stage is over. Interleaving a full line into the parent's redrawn one would tear both.
	if [[ -n ${ER_CHECK_PROGRESS_FD:-} ]]; then
		printf 'done\t%s\t%s\t%s\t%s\n' "$stage" "$verdict" "$secs" "$dir/$stage.log" \
			2>/dev/null 1>&"$ER_CHECK_PROGRESS_FD" || true
	else
		printf '>>> stage %-14s %-14s %4ss   %s\n' "$stage" "$verdict" "$secs" "$dir/$stage.log" >&2
	fi
	return $rc
}

# The fan-out on a terminal: the same stages, launched the same way, plus one line that is redrawn
# each time any stage reaches a step:
#
#     [2/7 stages  180/277 steps  3:41]  policy 41/58 test-cupcake-policies.py  |  addresses 12/61 ...
#
# It is driven by events, never by a clock. Each stage child writes a line to a pipe this process
# holds as each of its steps starts, and a `done` line when it ends; this process blocks reading
# that pipe and redraws on every line. So the line moves exactly when the run does, and a line
# that stops moving is a step that is still running -- the step it names.
#
# Returns 1 only when the pipe cannot be set up, before any stage has started, so the caller can
# fall back to the plain fan-out without launching anything twice. Once stages are running it
# returns 0, and if reading the pipe ever fails it stops drawing and waits for the stages instead.
declare -A _check_live_total=() _check_live_reached=() _check_live_step=()
_check_live_order=()
_check_live_done=0
_check_live_cols=120

# `python3 "$repo_root/scripts/audit-ungated-image-writes.py" --selftest` -> `audit-ungated-image-writes.py --selftest`.
_check_live_short() {
	local text=$1
	text=${text//\"/}
	text=${text//\$repo_root\/scripts\//}
	text=${text//\$repo_root\//}
	text=${text#command }
	text=${text#python3 }
	text=${text#bash }
	printf '%s' "$text"
}

_check_live_draw() {
	local stage line seen=0 grand=0 parts=()
	for stage in "${_check_live_order[@]}"; do
		seen=$((seen + ${_check_live_reached[$stage]:-0}))
		grand=$((grand + ${_check_live_total[$stage]:-0}))
		if [[ -n ${_check_live_step[$stage]+set} ]]; then
			parts+=("$stage ${_check_live_reached[$stage]:-0}/${_check_live_total[$stage]:-?} ${_check_live_step[$stage]}")
		fi
	done
	printf -v line '[%d/%d stages  %d/%d steps  %d:%02d]' "$_check_live_done" "${#_check_live_order[@]}" \
		"$seen" "$grand" $((SECONDS / 60)) $((SECONDS % 60))
	for stage in ${parts[@]+"${parts[@]}"}; do
		line+="  |  $stage"
	done
	printf '\r\033[K%s' "${line:0:_check_live_cols-1}" >&2
}

_check_fanout_live() {
	local dir=$1 cache_dir=$2
	shift 2
	local queue=("$@") fifo fd wfd next=0 active=0 kind stage a b c count name
	fifo="$dir/.live.$$"
	rm -f "$fifo"
	mkfifo "$fifo" 2>/dev/null || return 1
	# Two descriptors on one pipe. This process reads through `fd`, opened read-write so the open
	# does not wait for a writer and the pipe never reports end-of-file while it is held. The stages
	# get `wfd`, write-only, and `fd` is closed in each of them at launch: a stage holding a read end
	# would keep the pipe alive after this process died, so its writes would neither fail nor stop.
	# The name is removed at once; the descriptors are what is shared.
	if ! exec {fd}<>"$fifo"; then
		rm -f "$fifo"
		return 1
	fi
	if ! exec {wfd}>"$fifo"; then
		exec {fd}<&-
		rm -f "$fifo"
		return 1
	fi
	rm -f "$fifo"

	# Denominators before any stage has spoken, from the same table the stages are cut from. A
	# stage's own first event replaces its number with the one it counted for itself.
	while read -r count name; do
		[[ $count =~ ^[0-9]+$ ]] && _check_live_total[$name]=$count
	done < <(command python3 "$repo_root/scripts/check-stages.py" --counts 2>/dev/null || true)
	local size
	size=$(stty size 2>/dev/null </dev/tty || true)
	[[ ${size##* } =~ ^[0-9]+$ ]] && _check_live_cols=${size##* }

	_check_live_order=(${queue[@]+"${queue[@]}"})
	export ER_CHECK_PROGRESS_FD=$wfd
	while [[ $_check_live_done -lt ${#queue[@]} ]]; do
		while [[ $active -lt $_check_jobs && $next -lt ${#queue[@]} ]]; do
			stage=${queue[next]}
			next=$((next + 1))
			active=$((active + 1))
			_check_live_step[$stage]="starting"
			_check_run_stage "$stage" "$dir" "$cache_dir" {fd}<&- &
		done
		_check_live_draw
		if ! IFS=$'\t' read -r -u "$fd" kind stage a b c; then
			printf '\r\033[K>>> check.sh: lost the progress pipe; waiting for the stages without it.\n' >&2
			break
		fi
		case $kind in
		step)
			# A line from anything this process did not start is ignored rather than drawn.
			[[ -n ${_check_live_step[$stage]+set} ]] || continue
			_check_live_reached[$stage]=$a
			[[ $b =~ ^[0-9]+$ ]] && _check_live_total[$stage]=$b
			_check_live_step[$stage]=$(_check_live_short "$c")
			;;
		done)
			[[ -n ${_check_live_step[$stage]+set} ]] || continue
			printf '\r\033[K>>> stage %-14s %-14s %4ss   %s\n' "$stage" "$a" "$b" "$c" >&2
			unset "_check_live_step[$stage]"
			_check_live_reached[$stage]=${_check_live_total[$stage]:-0}
			_check_live_done=$((_check_live_done + 1))
			active=$((active - 1))
			;;
		esac
	done
	printf '\r\033[K' >&2
	unset ER_CHECK_PROGRESS_FD
	# Only after a lost pipe: whatever had not started yet still runs, the plain way.
	while [[ $next -lt ${#queue[@]} ]]; do
		while [[ $(jobs -rp | wc -l) -ge $_check_jobs ]]; do
			wait -n || true
		done
		_check_run_stage "${queue[next]}" "$dir" "$cache_dir" {fd}<&- {wfd}>&- &
		next=$((next + 1))
	done
	wait
	exec {fd}<&- {wfd}>&-
	return 0
}

if [[ -z $_check_stage ]]; then
	_check_fanout
fi


bash "$repo_root/scripts/check-no-local-main-commits.sh"
# The meter on the meters. Almost every gate below is prefaced by its own `--selftest`, and the
# whole value of that convention rests on one tool that was itself never run by anything:
# audit-selftest-vacuity.py re-runs each of those selftests with the gate's matcher lobotomised
# (`--mode regex`) or with every file it reads coming back empty (`--mode reads`) and reports which
# selftests do not notice. Its own selftest is sub-second and side-effect-free, so it belongs here;
# the two sweeps take minutes and stay manual. The direct question -- plant the real defect in the
# real tree and require the gate to name it -- is scripts/prove-gate-positive-controls.py, which is
# deliberately not wired because it mutates tracked files while it runs.
python3 "$repo_root/scripts/audit-selftest-vacuity.py" --selftest
# ...and the suite's own execution semantics, which are load-bearing for every verdict below it.
# This file collected no verdict for ~130 of its own steps twice on 2026-08-31 because `set -e`
# aborted it at line 46 on a gate whose subject was mid-edit by another agent. A gate that never
# executed is indistinguishable from a gate that passed, so "does check.sh actually run all of
# check.sh" is itself a gate. It lifts the preamble out of this file (never a copy) and drives it
# over synthetic suites, and its own non-vacuity control deletes the ERR trap and requires the
# cases to go red.
python3 "$repo_root/scripts/test-check-sh-accumulates.py"
# ...and the live fan-out's progress pipe: it must always end, keep every stage's verdict, and count
# each stage's own steps once. Lifted from this file and driven over fake stages, like the above.
python3 "$repo_root/scripts/test-check-sh-live.py"
# ...and the other half of "did this suite actually check anything": which of its steps could not
# run on the machine it ran on. `.github/workflows/check.yml` ran 9 gates while this file ran 224,
# and nothing said so, because the workflow's step list is hand-written and drifted. The CI set is
# now this file, and the classification of which steps a runner can execute lives in a measured
# ledger. --check refuses a step with no ledger row, so adding a gate forces the question "does
# this run without the game image?" to be answered rather than skipped. --selftest first, because
# a classification gate that cannot catch its own drift is decoration.
python3 "$repo_root/scripts/ci-gate-portability.py" --selftest
python3 "$repo_root/scripts/ci-gate-portability.py" --check
# ...and the partition of those same steps into stages, which is the other half of the same
# bijection. The stage lives in a fifth column of the portability ledger, so the row that says
# "this gate needs the game image" is the row that says which stage runs it -- one key set, held in
# bijection with this file by the gate above. `--check` here adds the questions that gate cannot
# ask: is every step in exactly one stage, is every stage occupied, is every stage name real.
# Without it a gate could land with no stage and simply never run in any job, which is the
# .github/workflows/check.yml drift this repo has already paid for once.
python3 "$repo_root/scripts/check-stages.py" --selftest
python3 "$repo_root/scripts/check-stages.py" --check
# ...and the program that puts the stages back together into one verdict. Its selftest is the
# control for the failure that splitting a suite invents: a stage that produces no result at all.
# Ten green jobs are not a green suite if an eleventh never ran, and only the join can see that.
python3 "$repo_root/scripts/check-stage-report.py" --selftest
python3 "$repo_root/scripts/check-no-timeouts.py"
# The grammar three things SHARE: scripts/hooks/commit-msg, and both jobs of
# .github/workflows/conventional-commits.yml. Only the selftest runs here -- there is no
# repo-wide "check" mode, because the thing being judged is one line that does not exist yet at
# check time (a PR title, or a commit being written). What this catches is the grammar itself
# rotting: drop `feat` from types and the release path silently stops seeing minor bumps.
python3 "$repo_root/scripts/conventional-commit-subject.py" --selftest
python3 "$repo_root/scripts/check-no-committed-build-artifacts.py" --selftest
python3 "$repo_root/scripts/check-no-committed-build-artifacts.py"
python3 "$repo_root/scripts/test-no-timeouts.py"
# The reporters, fixture-repo bootstrap and hook driver every pre-push shell test below sources.
bash "$repo_root/scripts/lib/shell-test-kit.sh" --selftest
bash "$repo_root/scripts/test-git-pre-push-block-main.sh"
# ...and that the hook cannot let any of the ~250 gates below edit the live repository. git
# exports GIT_DIR to hooks in a linked WORKTREE, so a fixture write leaks onto the shared
# checkout; see the header of scripts/test-pre-push-scrubs-git-env.sh.
bash "$repo_root/scripts/test-pre-push-scrubs-git-env.sh"
# ...and that a push which only deletes refs runs no gate at all. Every gate the hook invokes
# judges the content of the commits being sent, and a deletion sends none -- so before this they
# judged the pushing checkout instead, and a branch deletion was blocked by the unrelated branch
# the agent happened to have out. See the header of scripts/test-pre-push-deletion-only.sh.
bash "$repo_root/scripts/test-pre-push-deletion-only.sh"
# ...and that the hook refuses when the tree those gates will read is not the state being pushed.
# This suite reads the working tree and a push sends a commit; on 2026-09-20 a push landed
# mid-edit, `cargo-build` failed on a tree that never existed as a commit, and 400s of `addresses`
# had already been spent. The silent inverse is worse: a gate green on an edit the push omits. See
# the header of scripts/test-pre-push-dirty-tree.sh.
bash "$repo_root/scripts/test-pre-push-dirty-tree.sh"
# ...and that the suite the hook runs reads the commit being pushed, not the checkout `git push` was
# typed in. On 2026-10-05 a push of one branch from a checkout on another went red on a crate the
# pushed branch does not contain. See the header of scripts/test-pre-push-gates-pushed-ref.sh.
bash "$repo_root/scripts/test-pre-push-gates-pushed-ref.sh"
# A tip already green in this checkout is not re-run by the next push; a red, expired or forced one
# is. See the header of scripts/test-pre-push-green-cache.sh.
bash "$repo_root/scripts/test-pre-push-green-cache.sh"
# A running agent-launched game is closed by the hook for an authorized push, any other game is left
# alone, and a push refused for a precondition hands the user's `authorize <sha>` back. On
# 2026-10-27 check.sh refused an authorized push on the agent's own stamping run and the reply was
# spent for nothing. See the header of scripts/test-pre-push-authorized-teardown.sh.
bash "$repo_root/scripts/test-pre-push-authorized-teardown.sh"
# A push from an agent worktree runs this suite, with its stage selection, like a push from any
# other checkout. The hook used to skip it there, and CI's lint stage then went red on a gate this
# suite would have run. See the header of scripts/test-pre-push-agent-worktree.sh.
bash "$repo_root/scripts/test-pre-push-agent-worktree.sh"
# ...and that the push helper refuses a local ref carrying no commit main does not already have,
# before the push and before this suite the push triggers. On 2026-09-14 a `worktree-agent-<id>`
# branch that had never moved was pushed over an open pull request's branch and took two commits
# off it. See the header of scripts/test-er-push-watched-ref-carries-work.sh.
bash "$repo_root/scripts/test-er-push-watched-ref-carries-work.sh"
# The build gates must yield to the person at the keyboard, and three of the four levers that
# make that true are invisible from the process that sets them. See the header of
# scripts/test-cpu-courtesy.sh.
bash "$repo_root/scripts/test-cpu-courtesy.sh"
# ...and a script that starts cupcake or opa applies that courtesy itself, because an agent runs
# the cupcake suites directly: on 2026-10-16 two of them, uncapped, took the load average to 93
# on 16 cores while the user played. See the header of scripts/check-cupcake-courtesy.py.
python3 "$repo_root/scripts/check-cupcake-courtesy.py" --selftest
python3 "$repo_root/scripts/check-cupcake-courtesy.py"
# Telemetry honesty, two verdicts from one walk: no counter may be read to emit an oracle while
# written nowhere, and no counter may be declared while written nowhere. The second is the SUPERSET
# the first is blind to by construction (it fires only on `writes == 0 and reads > 0`): 85 such
# counters on 2026-08-31, against the 4 the first knew about. An unread one is not harmless -- it
# gets `.load()`ed later by someone who assumes a declared counter is a live counter, and the
# permanent 0 then reads as "the feature ran and did nothing". Selftest first, so the gate is never
# trusted on its own say-so; it carries a frozen negative: a counter written only through an
# identifier a macro constructs makes the census refuse rather than call the counter dead.
python3 "$repo_root/scripts/check-oracle-writers.py" --selftest
python3 "$repo_root/scripts/check-oracle-writers.py"
# The counter gate above asks whether an oracle has a writer. This one asks where its reads point.
# `standalone_tick` reaches four game singletons, and on 2026-08-31 all four fields went constant
# for a whole 4,350-record run because the addresses were 1.16.2 slots read on 1.17 -- a wrong
# pointer oracle does not go quiet, it goes constant. The source half requires one agreed value per
# singleton across every declaration in crates/; the image half requires that value to look like a
# pointer global in the 2.7.2.0 image (non-executable, aligned, zero at rest, outside any ASCII run,
# loaded by at least three `mov r64, [rip+disp]`), and skips, saying so, without the image.
# Selftest first: planted RTTI-string, unreferenced, .text and misaligned addresses must each be
# refused for their own reason.
python3 "$repo_root/scripts/check-oracle-singleton-globals.py" --selftest
python3 "$repo_root/scripts/check-oracle-singleton-globals.py"
# Seamless Co-op is third-party and the user updates it on their own schedule, so the swap that
# invalidates our pins arrives with no commit, no PR and nothing red. On 2026-09-02 v2.0.0
# replaced v1.9.9 and moved every ersc RVA this repo holds, the session ABI behind them, and the
# packer's section name (`.themida` -> `ERSC`). This is the reader that can see which build is
# actually installed; the gate here is its selftest, which proves the banner parser on synthetic
# bytes (so it is not vacuous in CI, where no game exists) and additionally validates the real
# image when there is one. Only `--selftest` runs: the bare form is a report, and it exits
# non-zero when no game is installed, which is not a repo defect.
python3 "$repo_root/scripts/ersc_identify.py" --selftest
# The PE header and section-table parser ersc_identify and the ersc_* readers share, on synthetic
# PE32 and PE32+ images built in memory.
python3 "$repo_root/scripts/pe_image.py" --selftest
# The VA-window disassembler that labels RIP-relative operands with import names and strings, on
# hand-assembled instruction bytes. capstone and pefile load only when a real PE is read, so this
# runs under a bare python3.
python3 "$repo_root/scripts/pe-disas.py" --selftest
# Who the game itself calls a hostile phantom, read from two tables in the game image --
# `CharacterTypeProperties` and `MultiplayProperties`. This gate re-reads both and fails if the
# classification stops being the one the recorded sets were derived from. It exists because a
# hand-written predecessor was narrower than the game's answer in a way nothing caught: it
# required chr_type 15/16/18, a live session measured 2, and the feature built on it was
# silently inert. The consumer, er-lockon-filter, was deleted on 2026-09-11 by user directive
# (findings in docs/recon/lockon-filter-findings.md); the measurement is kept because the
# tables are the durable half and re-deriving them costs a session. An absent image is a skip,
# not a pass.
python3 "$repo_root/scripts/er-character-type-tables.py" --selftest
# The workspace uses `../fromsoftware-rs` path dependencies, and CI clones that sibling at one
# pinned revision while a developer's is whatever they have checked out -- often a fork carrying
# types upstream does not have. Everything below compiles against the developer's copy, so it
# cannot see the divergence: two pull requests were green here and failed CI outright on
# `unresolved import eldenring::cs::MsgRepositoryImp`. This is the cheap text check for that.
python3 "$repo_root/scripts/check-fromsoftware-symbols.py" --selftest
python3 "$repo_root/scripts/check-fromsoftware-symbols.py"

# ...AND that every workflow agrees on *both halves* of that pin. The gate above reads
# FROMSOFTWARE_RS_REV out of check.yml alone. Three workflows clone the sibling, and two of
# them carried the comment "Keep in lockstep with check.yml" while copying only the REV --
# not the FROMSOFTWARE_RS_REMOTE naming the remote that rev exists on. The pin lives only on
# the fork, so those two cloned upstream and died at `git checkout` with `fatal: unable to
# read tree`, at step 2 of ~15, with every Rust check below reporting nothing -- not pass,
# not fail. That is what took `release` red on main at b9109a30 while `check` stayed green.
# Positive control against the break itself: run this gate's audit over the three workflow
# files as of b9109a30 and it returns 4 problems naming both files and both rules.
python3 "$repo_root/scripts/check-sibling-pin-lockstep.py" --selftest
python3 "$repo_root/scripts/check-sibling-pin-lockstep.py"
python3 "$repo_root/scripts/check-launch-guardrails.py" --audit
# Does a launch destroy the previous run'S evidence? (wired 2026-08-31.) A game-directory artifact
# is single-SLOT: `er_game_base::log::begin_fresh_run` renames `<name>` to `<name>.prev` and
# truncates on the first write of each process, so two launches and run N-2 is gone -- and several
# sessions launch concurrently here, which makes that the normal case rather than a race. Measured
# 2026-08-31: an 11:09 launch destroyed the 09:07 run's 5.4 MB continue trace before anyone read
# it, and three artifacts keep zero generations because they are `fs::write`, not a rotating log.
# It ENUMERATES rather than pattern-matches -- it reads the knob table out of the Rust sources (the
# `env::var` call plus its resolver's own fallback, following `const` identifiers) and finds
# launchers by their actual launch command. That distinction is the point: pattern-matching is how
# this class hid.
#
# The live run passes while printing 98 known gaps across 13 launchers, held in
# `scripts/er-artifact-redirect-audit.baseline.txt`. Read that count as a to-do list, not an
# approval: the baseline records what is already broken, and only new drift fails. The count is
# printed on passing runs precisely so it cannot rot unseen. 1.2s each.
# Positive control: deleting one knob from `capture-er-frame.sh` (a launcher that currently
# redirects everything, so the gap is genuinely new) goes red naming the launcher, the knob and the
# consequence -- the baseline does not absorb it. Moving the same export line stays green.
#
# TRANSIENTLY red as of 2026-08-31, and deliberately left that way. Six knobs --
# ER_QUICKLOAD_{CPU_PROFILE,DIAG_HARNESS,INPUT_HARNESS_LOG,INPUT_HARNESS_PHASES,RELOAD_TRACE,
# TIMESERIES}_PATH -- appeared in the working tree while this gate was being wired. Measured with
# `git grep <knob> HEAD`: all six are absent at head, so they are another agent's uncommitted
# in-flight work, and that agent has already converted 6 of the 19 launchers. The remaining 13
# have not caught up, which is what the gate is reporting, correctly and for the first time.
#
# The fix is that agent finishing, not `--write-baseline`. Regenerating now would freeze somebody
# else's half-done change as ~78 rows of accepted debt and call it green -- which is the precise
# failure this whole sweep was called to undo. Leave it red until the launchers land; the suite
# accumulates failures rather than aborting, so a truthful red here costs a line in the summary
# and nothing else.
# RE-armed 2026-08-31, both lines, on the condition the note below asked for: the audit script, its
# baseline and the launcher changes are now all committed -- the launchers landed in 236b00ce and
# the script and baseline land with this re-arm. Measured against a detached worktree pinned to the
# committed tree, not against a working tree holding the producers: `--selftest` pass with all its
# reader cases present, and the live run reports 29 launchers / 19 knobs / 1 stated single-slot and
# no new gaps -- against the 185 gaps and 4 lost selftest cases the previous note recorded.
python3 "$repo_root/scripts/er-artifact-redirect-audit.py" --selftest
python3 "$repo_root/scripts/er-artifact-redirect-audit.py"
python3 "$repo_root/scripts/check-runtime-probe-contract.py" --audit
python3 "$repo_root/scripts/test-runtime-probe-contract.py"
python3 "$repo_root/scripts/test-er-readiness-watch.py"
python3 "$repo_root/scripts/test-save-slot-oracle.py"
python3 "$repo_root/scripts/test-detect-proc.py"
python3 "$repo_root/scripts/test-input-harness-static.py"
# The other half of the challenged-convention guard. Its Rego suite pins what the policy does with
# a facts line; this pins where the facts line comes from, which is the half that decides whether
# the guard convicts an ordinary question about the game binary. Both directions are asserted, and
# the yes-or-no answers a first draft read as concessions are in it as negatives.
python3 "$repo_root/scripts/test-challenged-convention-classifier.py"
# The other half of the narrated-action guard, for the same reason. Its negatives are the ones that
# matter: a gerund that is the subject of an ordinary sentence, a report that opens on a participle,
# and the launch banner AGENTS.md mandates. It also re-reads the promissory closer's own verb list
# out of that signal and fails if the two rules ever claim the same gerund.
python3 "$repo_root/scripts/test-narrated-action-classifier.py"
# The other half of the admission-with-defence guard. Its negatives carry the weight: an admission
# that simply stops, one that reports the substitute work, and one that owns the consequence of its
# own mistake all have to pass, because a rule that charges those teaches agents to admit less. It
# also re-reads the friction stall's own admission patterns out of that signal and fails if a
# sentence would ever be charged by both rules.
python3 "$repo_root/scripts/test-admission-with-defence-classifier.py"
# The other half of the fix-claim guard. Its Rego suite pins what the policy does with a facts line;
# this pins where the line comes from, which is the half that decides whether the guard convicts an
# ordinary sentence. The negatives carry the weight: a branch called fix/..., a fixture, the gerund
# the promissory closer owns, a quoted or backticked word, and a gate fixed by a lint all have to
# pass. It also asserts the manifest walk still separates the crates that reach a DLL from the two
# host-only ones -- an empty walk would make every turn innocent and the guard silently inert.
python3 "$repo_root/scripts/test-fix-claim-classifier.py"
# The SessionStart/PreCompact prime hook must stay small enough that the harness INLINES it.
# At 2452 memories it emitted 157.4 KB, which Claude Code persisted to a file and replaced
# with a 2 KB preview -- so the priming content never reached the agent while still costing
# a large slice of every session, PreCompact included. Size is the whole feature, so it is a
# gate: this drives the real generator against a synthetic 6000-memory store.
python3 "$repo_root/scripts/test-beads-prime-size.py"
python3 "$repo_root/scripts/check-retired-button-labels.py"
python3 "$repo_root/scripts/check-autoload-happy-path.py"
python3 "$repo_root/scripts/test-autoload-happy-path.py"
# An unresolvable staged save is terminal for the process. Pin the caller-side state transitions and
# the nonzero recurrence semaphore so the 120,959-call identical-rejection loop cannot return.
python3 "$repo_root/scripts/check-own-load-save-rejection-guard.py" --selftest
python3 "$repo_root/scripts/check-own-load-save-rejection-guard.py"
# A gate that existed and ran nowhere (wired 2026-08-31).
#
# It holds the line that a blind census cannot pass. `check-save-suppression.py` returns a
# single verdict by crossing an in-process census against an offline byte witness, and the branch
# that matters is the one where the census reports zero writes while the bytes on disk moved -- it
# must come back fail, not pass. Its ~20 red/green fixtures cover every verdict branch; only
# `--selftest` runs here, because the scoring path needs a real run's telemetry and witness
# snapshots. Control: forcing `evaluate()` to always return passed=True turns this red and names
# `blind census` and `no offline witness` by branch; a comment-only edit stays green.
python3 "$repo_root/scripts/check-save-suppression.py" --selftest
python3 "$repo_root/scripts/check-yk0j-runtime-proof.py" --selftest
python3 "$repo_root/scripts/check-user-release-package.py"
python3 "$repo_root/scripts/check-native-continue-static.py"
python3 "$repo_root/scripts/check-menu-constructor-static.py"
# RVA 0 is the PE header. The old 1.16.2 -> 1.17 resolver refused it every time, at the call
# site's own rate: one `game_rva(0)` used only to fetch the module base sat on the 4 Hz telemetry
# write and logged 339,764 anonymous refusals in a single session. On 2.7.2.0 `game_rva(0)` quietly
# returns the PE header instead, so this scan is now the only thing that notices a constant that
# degraded to 0. Selftest first.
python3 "$repo_root/scripts/check-no-rva-zero.py" --selftest
python3 "$repo_root/scripts/check-no-rva-zero.py"
# The user: "we can't use VAs, we have to use RVAs because not everyone has a base of
# 0x1_4000_0000". Shipped code reaches a game address as module base + RVA; an absolute VA at
# eldenring.exe's or ersc.dll's preferred base is refused, and so is shipped use of a name a
# build-shared file binds to one. `MENUJOB_IFELSE_VTABLE_VA = 0x142aa7ac8` and
# `MENUJOB_LOADGAME_VTABLE_VA = 0x1_4000_0000 + ...` reached er-quickload with nothing refusing
# them. Build scripts, tests, comments and strings may name VAs. Also run by the pre-commit hook.
# Selftest first.
python3 "$repo_root/scripts/check-no-fixed-base-va.py" --selftest
python3 "$repo_root/scripts/check-no-fixed-base-va.py"
# Selftest first (mirrors check-no-rva-zero above). Both gates read Rust and Rego through
# `code_only`; their --selftest carries the frozen controls plus the non-vacuity proof that
# blinding the matcher turns them red. Without it a blinded matcher reports a clean tree. Both
# gates, and check-reload-trace-policy.py's selftest, share scripts/policy_fact_gate.py, whose own
# selftest runs first. (The two gate selftests were unwired on 2026-08-31 while their --selftest
# flag was still uncommitted; it has been committed since, so they run again.)
python3 "$repo_root/scripts/policy_fact_gate.py" --selftest
python3 "$repo_root/scripts/check-env-gate-comments.py" --selftest
python3 "$repo_root/scripts/check-env-gate-comments.py"
python3 "$repo_root/scripts/test-env-gate-comments.py"
python3 "$repo_root/scripts/check-marker-file-gates.py" --selftest
python3 "$repo_root/scripts/check-marker-file-gates.py"
python3 "$repo_root/scripts/test-marker-file-gates.py"
python3 "$repo_root/scripts/check-reload-trace-policy.py" --selftest
python3 "$repo_root/scripts/check-reload-trace-policy.py" --audit
python3 "$repo_root/scripts/check-windows-proof-render.py"
python3 "$repo_root/scripts/test-windows-proof-render.py"
python3 "$repo_root/scripts/test-windows-proof-render-smoke-verdict.py"
# The justified fail-fast exception documented in the header, now also stage-aware. `policy` owns
# cupcake; a `lint` job has no reason to install a policy engine to satisfy a guard about steps it
# is not going to run. The summary resolves this line's state from the same stage map, so in the
# other stages it reads `OTHER STAGE` rather than `NOT RUN`.
if [[ -z $_check_stage || -z $_check_cupcake_stage || $_check_stage == "$_check_cupcake_stage" ]]; then
	command -v cupcake >/dev/null 2>&1 || {
		echo "missing required command: cupcake" >&2
		exit 127
	}
fi
cupcake validate --log-level error
# The engine argv and event builder the policy tests share, and the transcript-and-run harness every
# test-*-signal.py below uses. A kit bug would fail those suites all at once or, worse, let them pass
# without running a signal, so each kit is pinned first.
python3 "$repo_root/scripts/cupcake_eval_harness.py" --selftest
python3 "$repo_root/scripts/signal_test_kit.py" --selftest
python3 "$repo_root/scripts/test-cupcake-policies.py" --selftest
python3 "$repo_root/scripts/test-cupcake-policies.py"
# Every cupcake guard in this REPO was partly or wholly inert until 2026-08-22, and the suite was
# green the whole time. `cupcake eval` does not run policies in the OPA interpreter -- it compiles
# them to WASM and executes them in its own runtime, where a builtin the runtime has no host
# implementation for (`sprintf`, `regex.find_n`) returns undefined instead of raising. The rule body
# fails, the decision set comes back empty, and cupcake reports a clean allow with exit code 0. The
# old coverage could not see it: the signal tests ran the shell scripts alone, the .rego tests ran
# the interpreter, and the only real-binary test used PreToolUse events -- so all five Stop guards
# (36 days), the launch guard's non-`command` payload scan (63 days) and the tmp-script guard's Bash
# branch were dead in production while passing every check.
#
# First gate: every builtin the policies call must be proven to execute in the live WASM runtime, and
# a builtin with no probe recipe is a hard failure -- so a new policy reaching for an unverified
# builtin breaks the build instead of quietly not firing. Selftest first, so the gate is never
# trusted on its own say-so.
python3 "$repo_root/scripts/check-cupcake-wasm-builtins.py" --selftest
python3 "$repo_root/scripts/check-cupcake-wasm-builtins.py"
# A policy the hand-written dispatcher in .cupcake/system/evaluate.rego does not name is compiled,
# routed, unit-tested and never read by the live hook (measured 2026-10-07 on two policies).
python3 "$repo_root/scripts/check-cupcake-dispatcher.py" --selftest
python3 "$repo_root/scripts/check-cupcake-dispatcher.py"
# Second gate: drive real transcripts through the real hook commands out of .claude/settings.json
# and assert the halt actually comes back -- plus a clean turn that must still be allowed, because a
# guard that halts everything wedges every session just as badly as one that halts nothing. It also
# drives UserPromptSubmit, where wall_of_text now lives: that rule must not halt (a Stop verdict is
# printed to the user, and it fires after the answer is already on screen, so halting buys a third
# reading instead of saving one) and its correction must come back on the invisible
# additionalContext channel.
# Third gate: a permission mode cupcake does not recognise must not silently disable every guard.
# cupcake 0.5.2 exits 1 on `permission_mode: "auto"`, which Claude Code now sends -- so on
# 2026-08-24 every hook in this repo failed and every policy went inert for a whole session, with
# this suite green throughout. scripts/cupcake-hook.sh normalises the mode and pins the log level;
# this proves a denial still denies through it.
python3 "$repo_root/scripts/test-cupcake-hook-shim.py"
# A policy file that does not compile refuses every tool call, so the agent cannot run its own
# fix: the hook must hand it the exact unlock command and hold Stop until the closing message is
# that command alone (user directive 2026-10-19). Runs a throwaway copy of .cupcake, never the live one.
python3 "$repo_root/scripts/test-cupcake-hook-engine-failure.py"
# The global wrapper (~/.claude/hooks/cupcake-hook.sh, tracked by no repository) skips its own
# evaluation when this repo's shim covers the event; a wrong skip turns this repo's guards off.
# Skipped where the wrapper is not installed (ledger dep global-claude-hook).
python3 "$repo_root/scripts/test-global-cupcake-hook-dedupe.py"
# The backwards transcript reader the prompt-time signals use, against the whole-file read, on
# synthetic files only (CR, CRLF, bad UTF-8; without --selftest it also reads the newest real
# transcripts in ~/.claude).
python3 "$repo_root/scripts/test-turn-scan-from-end.py" --selftest
python3 "$repo_root/scripts/test-cupcake-stop-guards.py"
python3 "$repo_root/scripts/test-authority-agreement-signal.py"
python3 "$repo_root/scripts/test-idle-hold-signal.py"
python3 "$repo_root/scripts/test-unexecuted-promise-signal.py"
python3 "$repo_root/scripts/test-described-next-step-signal.py"
python3 "$repo_root/scripts/test-native-ownership-vocab-signal.py"
python3 "$repo_root/scripts/test-diagnosis-signal.py"
python3 "$repo_root/scripts/test-future-commitment-signal.py"
python3 "$repo_root/scripts/test-stall-on-friction-signal.py"
# Its first phase pins the paragraph classifier in process, against the code the signal imports.
python3 "$repo_root/scripts/test-wall-of-text-signal.py"
# The transcript readers and prose helpers every Stop signal imports from cupcake_turn_scan.
python3 "$repo_root/scripts/cupcake_turn_scan.py" --selftest
# The unscoped-universal-state-claim detector (2026-09-06). Pure module, no transcript needed, so it
# is pinned the way test-wall-of-text-signal.py's first phase pins its classifier: against the code
# the signal actually imports. It carries the verbatim incident sentence as a frozen true positive, plus the
# eleven real closing-prose shapes that made an earlier draft halt 5.7% of 438 measured turns.
python3 "$repo_root/scripts/test-unscoped-state-claim-classifier.py"
python3 "$repo_root/scripts/test-deferred-evidence-read-signal.py"
python3 "$repo_root/scripts/test-ask-without-receiver-signal.py"
python3 "$repo_root/scripts/test-unbacked-claim-signal.py"
# The tool-miss classifier on its own cases, before the signal test drives it through transcripts.
python3 "$repo_root/scripts/cupcake_tool_miss_report.py" --selftest
python3 "$repo_root/scripts/test-tool-miss-report-signal.py"
python3 "$repo_root/scripts/test-unexplained-running-tasks-signal.py"
python3 "$repo_root/scripts/test-unclosed-finished-agents-signal.py"
python3 "$repo_root/scripts/cupcake_session_tasks.py" --selftest
python3 "$repo_root/scripts/test-session-tasks-signal.py"
python3 "$repo_root/scripts/cupcake_unmeasured_estimate.py" --selftest
python3 "$repo_root/scripts/test-unmeasured-estimate-signal.py"
python3 "$repo_root/scripts/cupcake_markdown_rule.py" --selftest
python3 "$repo_root/scripts/test-markdown-rule-signal.py"
python3 "$repo_root/scripts/cupcake_correction_first.py" --selftest
# Also scores the shared classifier on the corpus .cupcake/tests/corpus/correction_prompts.jsonl.
python3 "$repo_root/scripts/test-correction-first-signal.py"
python3 "$repo_root/scripts/cupcake_filed_not_started.py" --selftest
python3 "$repo_root/scripts/cupcake_done_with_pending_plan.py" --selftest
python3 "$repo_root/scripts/cupcake_negated_opener.py" --selftest
python3 "$repo_root/scripts/cupcake_ready_ask_link.py" --selftest
# The restated-user-rule classifier, on fixed sentences (its bare run is the same selftest).
python3 "$repo_root/scripts/cupcake_user_own_rule.py" --selftest
# Whether an edited path is one the tracker-reference scan reads, against throwaway git
# repositories and a linked worktree in a temp dir.
python3 "$repo_root/scripts/cupcake_tracker_ref_scope.py" --selftest
python3 "$repo_root/scripts/cupcake_task_stop_waiting_agent.py" --selftest
python3 "$repo_root/scripts/test-task-stop-waiting-agent-signal.py"
python3 "$repo_root/scripts/cupcake_rego_compile_check.py" --selftest
python3 "$repo_root/scripts/test-rego-compile-check-signal.py"
# A forced `git worktree remove` of a worktree holding untracked, modified or target/ output files
# (2026-12-03, `.worktrees/roar-build`): the reader against throwaway worktrees, then the policy.
python3 "$repo_root/scripts/cupcake_worktree_remove_dirty.py" --selftest
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/no_force_remove_dirty_worktree.rego" "$repo_root/.cupcake/tests/no_force_remove_dirty_worktree_test.rego"
python3 "$repo_root/scripts/test-untailed-long-run-signal.py"
python3 "$repo_root/scripts/test-untailed-agent-signal.py"
python3 "$repo_root/scripts/kitty-tail-agent.py" --selftest
# A followed workflow view exits when its run ends, against run dirs it builds in a temp dir.
# About 9 s, most of it three fixed 3 s waits for views that must stay open.
python3 "$repo_root/scripts/test-watch-workflow-end.py"
python3 "$repo_root/scripts/test-inline-user-command-signal.py"
python3 "$repo_root/scripts/test-authorize-run-stamp-signal.py"
# An `authorize <sha>` handed to the user that is no local branch tip: the classifier, the git
# reader against a throwaway repo with a linked worktree, and the signal through its wrapper.
python3 "$repo_root/scripts/cupcake_authorize_sha_tip.py" --selftest
# `authorize <sha>` lines that leave out another unpushed branch the session committed: the
# transcript reader, the judgement, the git reader against throwaway repositories, and the signal.
python3 "$repo_root/scripts/cupcake_authorize_all_pending.py" --selftest
python3 "$repo_root/scripts/test-live-er-run-signal.py"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_ask_without_receiver.rego" "$repo_root/.cupcake/tests/no_ask_without_receiver_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/ready_ask_needs_link.rego" "$repo_root/.cupcake/tests/ready_ask_needs_link_test.rego"
# The worktree ledger (user directive 2026-12-02: "get in a better habit of tracking these and
# deleting them when we are done"): the inventory and its removal rules against a throwaway
# repository, the merge-time Stop guard's classifier and policy, and the SessionStart count.
python3 "$repo_root/scripts/worktree-ledger.py" --selftest
python3 "$repo_root/scripts/cupcake_merged_worktree.py" --selftest
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/merged_pr_worktree.rego" "$repo_root/.cupcake/tests/merged_pr_worktree_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/worktree_ledger_context.rego" "$repo_root/.cupcake/tests/worktree_ledger_context_test.rego"
# The push escape hatch (user directive 2026-10-07): the signal against fixture transcripts and a
# throwaway repository, then the policy, then the guard that keeps transcripts unwritten.
python3 "$repo_root/scripts/test-push-authorization-signal.py"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/git_block_any_push.rego" "$repo_root/.cupcake/tests/git_block_any_push_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/transcript_write_guard.rego" "$repo_root/.cupcake/tests/transcript_write_guard_test.rego"
# The commit and lint gates (user directive 2026-10-17): no commit without the user's
# `authorize commit`, and no lint or formatter except between that reply and its commit.
python3 "$repo_root/scripts/test-commit-authorization-signal.py"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/git_commit_authorization.rego" "$repo_root/.cupcake/tests/git_commit_authorization_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/no_lint_before_commit.rego" "$repo_root/.cupcake/tests/no_lint_before_commit_test.rego"
# A closer that reports finished work as uncommitted ends on `authorize commit` (user correction
# 2026-12-02): the classifier against real closers and a throwaway repository, then the policy.
# The one-question classifier it imports goes first, on its own cases.
python3 "$repo_root/scripts/cupcake_one_question.py" --selftest
python3 "$repo_root/scripts/cupcake_commit_ask.py" --selftest
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/uncommitted_needs_commit_ask.rego" "$repo_root/.cupcake/tests/uncommitted_needs_commit_ask_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_unexplained_running_tasks.rego" "$repo_root/.cupcake/tests/no_unexplained_running_tasks_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_unclosed_finished_agents.rego" "$repo_root/.cupcake/tests/no_unclosed_finished_agents_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/session_tasks_context.rego" "$repo_root/.cupcake/tests/session_tasks_context_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_unmeasured_estimate.rego" "$repo_root/.cupcake/tests/no_unmeasured_estimate_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_markdown_rule.rego" "$repo_root/.cupcake/tests/no_markdown_rule_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/no_stop_waiting_agent.rego" "$repo_root/.cupcake/tests/no_stop_waiting_agent_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/rego_must_compile.rego" "$repo_root/.cupcake/tests/rego_must_compile_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_untailed_long_run.rego" "$repo_root/.cupcake/tests/no_untailed_long_run_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_unwatched_ci_claim.rego" "$repo_root/.cupcake/tests/no_unwatched_ci_claim_test.rego"
python3 "$repo_root/scripts/cupcake_ci_running_claim.py" --selftest
# The runner every last_assistant_* Stop signal hands its work to: a bug in it would silence all of
# them at once, so its selftest drives real wrappers in a throwaway root (a prelude and a timeout
# cap included) through each way it must fail open.
python3 "$repo_root/scripts/cupcake_stop_signal.py" --selftest
# The replay that compares a signal's verdicts before and after a change; its selftest lifts every
# replayed signal's body, heredoc or runner call, and checks the verdict parsers and --diff.
python3 "$repo_root/scripts/cupcake_replay.py" --selftest
# A background push or check suite with no Monitor that wakes the agent on a red stage (user
# 2026-11-25: "not wait until all checks pass before addressing any one of the failing reds").
python3 "$repo_root/scripts/cupcake_red_stage_watch.py" --selftest
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_unwatched_red_stage.rego" "$repo_root/.cupcake/tests/no_unwatched_red_stage_test.rego"
# A pull request the session opened or pushed to with nothing watching its CI (CI went
# red on the merge with main and the user had to say "its failing CI").
python3 "$repo_root/scripts/cupcake_pr_ci_watch.py" --selftest
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_unwatched_pr_ci.rego" "$repo_root/.cupcake/tests/no_unwatched_pr_ci_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_untailed_agent.rego" "$repo_root/.cupcake/tests/no_untailed_agent_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_inline_user_command.rego" "$repo_root/.cupcake/tests/no_inline_user_command_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_authorize_without_run_stamp.rego" "$repo_root/.cupcake/tests/no_authorize_without_run_stamp_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/authorize_sha_not_a_tip.rego" "$repo_root/.cupcake/tests/authorize_sha_not_a_tip_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/authorize_all_pending.rego" "$repo_root/.cupcake/tests/authorize_all_pending_test.rego"
python3 "$repo_root/scripts/test-deferred-offer-signal.py"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/no_authority_agreement.rego" "$repo_root/.cupcake/policies/claude/no_authority_agreement_reminder.rego" "$repo_root/.cupcake/tests/no_authority_agreement_test.rego" "$repo_root/.cupcake/tests/no_authority_agreement_reminder_test.rego" "$repo_root/.cupcake/policies/claude/idle_hold.rego" "$repo_root/.cupcake/policies/claude/idle_hold_reminder.rego" "$repo_root/.cupcake/tests/idle_hold_test.rego" "$repo_root/.cupcake/tests/idle_hold_reminder_test.rego" "$repo_root/.cupcake/policies/claude/native_ownership_vocab_reminder.rego" "$repo_root/.cupcake/tests/native_ownership_vocab_reminder_test.rego" "$repo_root/.cupcake/policies/claude/block_manual_pgrep.rego" "$repo_root/.cupcake/tests/block_manual_pgrep_test.rego" "$repo_root/.cupcake/policies/claude/bash_elden_ring_launch_guard.rego" "$repo_root/.cupcake/tests/bash_elden_ring_launch_guard_test.rego" "$repo_root/.cupcake/policies/claude/block_askuserquestion_reminder.rego" "$repo_root/.cupcake/tests/block_askuserquestion_reminder_test.rego" "$repo_root/.cupcake/policies/claude/no_stall_on_friction.rego" "$repo_root/.cupcake/tests/no_stall_on_friction_test.rego" "$repo_root/.cupcake/policies/claude/no_unexecuted_promise.rego" "$repo_root/.cupcake/tests/no_unexecuted_promise_test.rego" "$repo_root/.cupcake/policies/claude/wall_of_text.rego" "$repo_root/.cupcake/tests/wall_of_text_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_mergeable_without_green_ci.rego" "$repo_root/.cupcake/tests/no_mergeable_without_green_ci_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/git_block_main_push.rego" "$repo_root/.cupcake/tests/git_block_main_push_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/git_block_main_commit.rego" "$repo_root/.cupcake/tests/git_block_main_commit_test.rego"
# A push detached with `setsid`/`nohup`/`&` is severed from the harness: nothing reports its exit,
# so the result is only found by reading a log by hand. On 2026-09-14 one was not read for 29
# minutes after it had already failed. The sanctioned shape runs the push in the foreground of a
# Monitor via scripts/er-push-watched.sh, where the monitor process is the push.
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/git_block_detached_push.rego" "$repo_root/.cupcake/tests/git_block_detached_push_test.rego"
# The throttle every Monitor pipeline must end in -- cupcake refuses an unthrottled one, because a
# live log has no natural rate and one backed-off line once notified for minutes. It lived only on
# an unmerged feature branch until 2026-09-14, so switching the main checkout's branch deleted it
# under a running monitor: python3 exited 2, the SIGPIPE killed the push it was watching, and six
# minutes of gate work went with it. A tool every monitor depends on belongs on main.
python3 "$repo_root/scripts/monitor-throttle.py" --selftest
# The shared executed-text decomposition every git guard now reads. It is the one
# place that decides what counts as executed rather than quoted, so a regression
# here silently re-opens four guards at once.
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/tests/commands_test.rego"
# Four suites, 89 assertions, written and committed and never executed once (wired 2026-08-31).
# Among them is every test of the two rules standing between an agent and a root delete. They had
# no runner at all: not here, not in CI, nowhere. 0.16s for all four -- the cost was never why.
#
# They were briefly reachable only through `scripts/test-cupcake-policies.py`'s internals. That
# works, but a suite reached through another script's guts is one refactor from going quiet again,
# which is precisely how it got here, so they get their own lines.
#
# What the fish/csh/tcsh line is about: `(ba|z|k|da|a|fi|c|tc)?sh` in commands.rego is the shell
# alternation the command decomposition recognises, and `fi|c|tc` were missing until 2026-08-31 --
# so `fish -c '<guarded command>'` decomposed to nothing and walked through every executed-text
# guard, while AGENTS.md actively instructs agents to wrap commands for fish. A documented
# workflow straight through the enforcement. 18 commands flipped allow->deny closing it.
# Positive control (run against copies; .cupcake is not edited): dropping `fi|c|tc` back out of
# that alternation takes protected_paths_test from pass 73/73 to fail 2/73 and commands_test from
# 58/58 to fail 3/58. The bypass is genuinely gated, by these suites, now that they run.
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/builtins/protected_paths.rego" "$repo_root/.cupcake/tests/protected_paths_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/edit_no_tmp_scripts_guard.rego" "$repo_root/.cupcake/tests/edit_no_tmp_scripts_guard_test.rego"
# The write-time half of the comment-caps rule. scripts/check-comment-caps.py is the authority and
# runs above; this guard refuses the edit while the author still has the sentence in hand. Its
# negative cases are the load-bearing ones -- it denies a write, so a false positive costs an edit
# nobody can make -- and the live half runs in test-cupcake-policies.py, because an opa-green
# policy that cupcake's WASM runtime cannot execute returns nothing and reads as a clean turn.
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/edit_no_comment_caps_guard.rego" "$repo_root/.cupcake/tests/edit_no_comment_caps_guard_test.rego"
# The write-time half of the color-spelling ratchet: it refuses an Edit that adds the British
# spelling outside a quoted span, and never judges a Write, whose previous count it cannot see.
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/edit_color_spelling_guard.rego" "$repo_root/.cupcake/tests/edit_color_spelling_guard_test.rego"
# The write-time half of check-no-tracker-refs.py: it refuses a Write or Edit that adds a beads id,
# pull request number or branch name to a whole-line comment, and reads less than the gate.
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/edit_no_tracker_refs_guard.rego" "$repo_root/.cupcake/tests/edit_no_tracker_refs_guard_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/no_unbacked_claim.rego" "$repo_root/.cupcake/tests/no_unbacked_claim_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/no_unscoped_state_claim.rego" "$repo_root/.cupcake/tests/no_unscoped_state_claim_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/no_described_next_step.rego" "$repo_root/.cupcake/tests/no_described_next_step_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/git_require_runtime_evidence.rego" "$repo_root/.cupcake/tests/git_require_runtime_evidence_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/block_compositor_input_injection.rego" "$repo_root/.cupcake/tests/block_compositor_input_injection_test.rego"
# The PR-title guard's verdict is CI's checker, run by the pr_title_check signal: the reader's
# collection and verdicts against the real checker, then the policy against a fixture signal.
python3 "$repo_root/scripts/cupcake_pr_title_check.py" --selftest
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/gh_pr_title_conventional.rego" "$repo_root/.cupcake/tests/gh_pr_title_conventional_test.rego"
# The stale-main guard: the reader against a fixture origin and clones (which calls start work,
# behind/diverged/current, the printed sync command run for real, timeout and no-origin allows),
# then the policy against a fixture signal.
python3 "$repo_root/scripts/cupcake_main_sync.py" --selftest
opa test --timeout 60s "$repo_root/.cupcake/policies/claude/no_work_on_stale_main.rego" "$repo_root/.cupcake/tests/no_work_on_stale_main_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/no_repo_network_banners_prompt_context.rego" "$repo_root/.cupcake/tests/no_repo_network_banners_prompt_context_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/require_scoped_cargo.rego" "$repo_root/.cupcake/tests/require_scoped_cargo_test.rego"
# And the half `opa test` cannot reach. A green policy suite does not mean production-allowed or
# production-denied: these suites feed raw multi-line text the engine never delivers -- it
# collapses newlines to spaces outside balanced quoted spans, and the production shim rewrites
# unquoted `\n` to `; ` before cupcake sees the command. Measured: one test was green in `opa test`
# and allow in production, and another asserted production allows a push it has denied since the
# shim landed. A suite that never runs against the delivered shape is a weaker form of the same
# defect as one that never runs at all. 1.0s selftest + 12.9s live.
# Control note, stated honestly: its `--selftest` proves it rejects a fictional fixture, and that
# passes. A real-drift control would have to mutate `.cupcake/**`, which this agent is not
# permitted to edit; a scratch-copy harness came back red in all three states, so it proved
# nothing and is not counted as a control. The fish/csh/tcsh drift above is proven gated, by the
# four opa suites.
python3 "$repo_root/scripts/test-cupcake-delivered-shape.py" --selftest
python3 "$repo_root/scripts/test-cupcake-delivered-shape.py"
# These two had test files but no runner: written, committed, and never executed
# once. Both carried the same wrapper hole as the guards above, and neither test
# suite could have caught it because neither ever ran.
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/git_require_fresh_origin_main.rego" "$repo_root/.cupcake/tests/git_require_fresh_origin_main_test.rego"
opa test --timeout 60s "$repo_root/.cupcake/system/commands.rego" "$repo_root/.cupcake/policies/claude/builtins/git_block_no_verify.rego" "$repo_root/.cupcake/tests/git_block_no_verify_test.rego"
# ...AND the sweep that makes the ENUMERATION unnecessary (2026-08-31). Every line above names its
# suite, and that is precisely why four of them sat committed for weeks with no runner anywhere and
# 89 assertions that had never executed once -- among them every test of the rules standing between
# an agent and a root delete. A new `.rego` suite is born uncovered and nothing says so, so this
# gate's reach was only ever whatever somebody last remembered to type. `opa test` takes a
# directory and loads it recursively, so this single line covers every suite in .cupcake/ from the
# moment the file exists. It already picks up guard_layer_destructive_guard_test.rego (40 cases),
# which landed today reachable only through scripts/test-cupcake-policies.py's ORPHANED_REGO_SUITES
# table -- a suite reached through another script's internals is one refactor from going quiet
# again, which is exactly how this class started.
#
# The per-suite lines above stay. They attribute a failure to one suite and one row of this file's
# summary table, which a 662-case sweep cannot. Cost is not the trade-off it looks like: measured
# 0.79s wall for all 662 assertions (3.9s CPU, parallel) against 0.16s for the four lines above, in
# a suite whose neighbouring delivered-shape gate spends 19.9s. It also produces the 662/662 figure
# that reports have been quoting from a hand-run command no gate computed.
#
# `--timeout 60s` replaces opa's 5 s per-test deadline. The sweep runs its tests in parallel, so a
# deadline here times the machine, not the policy: a pre-push went red when
# test_program_behind_exec_launchers_is_in_the_launched_slot, 78 ms on its own, hit 5 s with the
# load average at 82 from other work. A rule that really loops still trips 60 s.
opa test --timeout 60s "$repo_root/.cupcake/"
# What a local run of this file cannot see by construction. `compression.zstd` is stdlib only
# from Python 3.14 (PEP 784); the dev box has it, GitHub's ubuntu-latest does not, and
# scripts/regulation-params.py imported it bare -- so the import blew up at CI and nowhere else,
# taking down consumers that never decompress anything (measured: CI run 33793058851).
# This blinds the interpreter with a sys.meta_path finder instead of hoping someone runs an old
# python, so the regression is catchable here. See scripts/test-regulation-params-zstd-skip.py.
python3 "$repo_root/scripts/test-regulation-params-zstd-skip.py"
# The invasion-range tool's table decoders, range maths and signature scan, on a fake PE and
# hand-built param bytes.
python3 "$repo_root/scripts/test-elden-ring-invasion-range.py"
# A throttled pool must not leave later pools on one CPU (2026-10-20: ten workers shared one core
# for hours). Skips on a machine with fewer than 3 usable CPUs.
python3 "$repo_root/scripts/test-throttle-affinity.py"
# The MemAvailable reader and wait the long mechanics runs share, on a meminfo file it writes to a
# temp dir.
python3 "$repo_root/scripts/er_mem.py" --selftest
# The one loader for hyphen-named sibling scripts: caching, the sys.modules key, and refusing a key
# collision, on probe modules it writes to a temp dir.
python3 "$repo_root/scripts/er_sibling.py" --selftest
# The exact-class Elden Ring window lookup, sanity check and Lua focus dispatch, on recorded
# hyprctl JSON and a stand-in hyprctl in a temp dir.
python3 "$repo_root/scripts/er_hypr_window.py" --selftest
python3 "$repo_root/scripts/check-no-lossy-utf8.py"
# Capitals in a comment name something -- a const, an env var, an acronym, a register, an
# upstream symbol -- and are never emphasis. All 38,682 shouted English words this tree carried
# were swept by `--fix` on 2026-09-07; scripts/comment-caps.baseline.json now holds only the 139
# in 37 files that another gate asserts on as contract text (check-windows-proof-render.py wants
# the literal `SEPARATE top-level window` in native_overlay.rs), which backticks cannot rescue
# because the match is a substring. Everything else must be at zero. Re-sweep a file with
# `scripts/check-comment-caps.py --fix <path>`, then read the diff -- a shouted word is sometimes
# load-bearing and wants a rewritten sentence rather than a lowercase letter.
python3 "$repo_root/scripts/check-comment-caps.py" --selftest
python3 "$repo_root/scripts/check-comment-caps.py"
# This repo writes `color`. The British spelling is a ratchet over every tracked text file
# (user request 2026-10-20): scripts/color-spelling.baseline.json holds each file's count, a file
# may not rise above it, a file with no entry may not have one, and a file that falls below it
# must lower the baseline in the same diff (`--write-baseline`). Selftest first, because it is
# the half that proves a growth, a new file and a silent improvement each still go red.
python3 "$repo_root/scripts/check-color-spelling.py" --selftest
python3 "$repo_root/scripts/check-color-spelling.py"
# Comments carry no beads ids, pull request numbers or branch names (user request 2026-11-24):
# the history lives in git and bd. No baseline: every tracked file is held at zero. Selftest
# first, because it holds the path, ordinal and fixture-string cases that must stay quiet.
python3 "$repo_root/scripts/check-no-tracker-refs.py" --selftest
python3 "$repo_root/scripts/check-no-tracker-refs.py"

# Every in-game overlay draws with crates/er-overlay-theme: a crate that uses imgui depends on it
# and writes no color, font size or style push of its own. scripts/overlay-theme.baseline.json
# holds what had not been ported when the gate was written; it may only shrink, and a crate
# missing from it must be at zero, so a new DLL is held to the theme from its first commit.
python3 "$repo_root/scripts/check-overlay-theme.py" --selftest
python3 "$repo_root/scripts/check-overlay-theme.py"
# The game's AI Lua has no `#` length operator, and `luac5.1 -p` accepts it, so a `#` reaches the
# lab's hot reload and fails there silently (510 reload failures on 2026-10-06, turtles back on
# stock AI). Selftest first, so the scanner is never trusted on its own say-so.
python3 "$repo_root/scripts/check-ai-lua-dialect.py" --selftest
python3 "$repo_root/scripts/check-ai-lua-dialect.py"
# The AI lab's host tests (scripts/frida/ai-lua/tests/*.lua) load _lab.lua and the brains as the
# game does and assert on their decisions. Nothing ran them before this step. Selftest first, so a
# failing assert is proven to go red.
python3 "$repo_root/scripts/test-ai-lua-host.py" --selftest
python3 "$repo_root/scripts/test-ai-lua-host.py"
# A NUL-terminator walk over a pointer we did not create is how both testers' games died on
# 2026-08-23: `CStr::from_ptr` -> `strlen` -> AV on a garbage non-null `key` from Steam/Seamless,
# past a guard that only checked for null. Four more sites of the same shape were still live when
# that crash's own fix was reviewed, so the invariant is a gate rather than a habit. Selftest
# first, so the gate is never trusted on its own say-so.
python3 "$repo_root/scripts/check-no-unguarded-cstr-from-ptr.py" --selftest
python3 "$repo_root/scripts/check-no-unguarded-cstr-from-ptr.py"
# Two thread suspenders that do not know about each other is how three boots of the 21-DLL profile
# wedged during hook installation: an ungated er-cpu-sampler calling `SuspendThread` on the game
# thread about once a millisecond, against twenty-one MinHook `Freeze()` calls doing the same
# thing to it. Nothing can catch this at runtime -- er-hook's freeze lock covers only MinHook's
# own entry points, and its 5s timeout is measured inside a thread that a foreign freeze has
# already suspended, so it can never fire. So the enforcement is static: a suspension primitive
# must be behind an opt-in, under the freeze lock, or in scripts/thread-suspension.baseline.json
# with a reason. Selftest first, so the gate is never trusted on its own say-so.
python3 "$repo_root/scripts/check-no-thread-suspension.py" --selftest
python3 "$repo_root/scripts/check-no-thread-suspension.py"
# The pre-push refusal that stops a push of game code nothing has run. Wired here so its own
# selftest is part of the suite: the cupcake policy written for this first passed 17 OPA tests
# and was inert in production, which is why the enforcement is bash the hook calls directly.
bash "$repo_root/scripts/check-runtime-evidence.sh" --selftest
# The scan both that hook and the two cupcake signals read: which directories hold a run's logs,
# and when a `+dirty` build line is still evidence. Its own selftest, because the decision it
# makes is the one a false accept turns into a DLL pushed unrun.
python3 "$repo_root/scripts/er-runtime-evidence.py" --selftest
# Which checkout those signals are answering about. They used to answer about whichever directory
# the signal process started in, so a `cd <other worktree> && git push` was judged on the session's
# tip -- refusing a push that changed no crate, and passing one that changed thirty. Its selftest
# builds a linked working tree and a stranger repository, because the two answers that matter
# (measure there, versus refuse to guess) are the ones a string fixture cannot reach.
python3 "$repo_root/scripts/cupcake_push_target_repo.py" --selftest
# Whether a scratch python script the pending command runs only reads. The python_script_writes
# signal hands this verdict to bash_no_python_file_write, which admits an uncommitted script on
# `READONLY` alone; a false `READONLY` is a python file write let through, so the scan is
# selftested against real temp files for each write shape it claims to catch.
python3 "$repo_root/scripts/cupcake_python_script_writes.py" --selftest
# Whether the run that is up stamped the commit its branch will push. The stamped_run signal hands
# this verdict to teardown_must_relaunch, which admits `er-teardown.py --reason=stamped-<token>` as a
# whole command on `PROVEN` alone; a false `PROVEN` ends a run nothing has finished with, so each
# refusal is selftested against a real repository and run root.
python3 "$repo_root/scripts/cupcake_stamped_run.py" --selftest
# The one parser of `git worktree list --porcelain`: the stamped-run reader, the commit-ask signal
# and the authorize-without-run-stamp signal resolve a branch or sha to its checkout with it, and
# the merged-worktree and dirty-worktree-removal signals and worktree-ledger.py read it too.
python3 "$repo_root/scripts/cupcake_worktree_branches.py" --selftest
# The one walker of git's global options before the subcommand, which the push and commit
# authorization signals, the push-target, python-write, red-stage, PR-CI, correction-first and
# dirty-worktree-removal signals read. Its selftest also keeps the rego copies of its
# value-option table equal to it.
python3 "$repo_root/scripts/cupcake_git_globals.py" --selftest
# Whether the user's last reply is an unspent `authorize <sha>` for a local branch tip. The
# push_teardown signal hands this to teardown_must_relaunch, which admits
# `er-teardown.py --reason=push-<token>` as a whole command on `AUTHORIZED` alone; a false
# `AUTHORIZED` closes the game on a reply that paid for nothing, so each refusal is selftested
# against a real repository.
python3 "$repo_root/scripts/cupcake_push_teardown.py" --selftest
python3 "$repo_root/scripts/er-pre-push-clear.py" --selftest
# Whether the user's last typed message asks for the game to be closed. The user_asked_teardown
# signal hands this verdict to teardown_must_relaunch, which excuses a whole-command teardown on
# `ASKED`; a false `ASKED` kills a game the user may be playing, so the reading and the transcript
# walk are selftested against fixture transcripts.
python3 "$repo_root/scripts/cupcake_user_asked_teardown.py" --selftest
# A detour's expected prologue must be generated from named iced-x86 instructions in a build.rs,
# never hand-typed: `mov rax, rsp` has two legal encodings, the game ships 48 8b c4, an assembler
# left to choose emits 48 89 e0, and a prologue that is one byte off byte-checks its own hook off
# on every launch while looking perfectly built. Selftest first, so the gate is never trusted on
# its own say-so. The shared generator + what verifies it live in build-support/prologue_build.rs;
# rustfmt cannot see that file through `include!`, so it is checked explicitly here.
python3 "$repo_root/scripts/check-prologue-bytes.py" --selftest
python3 "$repo_root/scripts/check-prologue-bytes.py"
rustfmt --edition 2024 --check "$repo_root/build-support/prologue_build.rs"
# LINT parity with ../fromsoftware-rs. Standing user requirement (2026-08-21): this code must
# be at least as strict as the parent project. Cargo cannot inherit that -- `[lints] workspace =
# true` resolves only against this workspace root and lint levels never propagate from a path
# dependency -- so parity is asserted rather than inherited. The gate reads upstream's CI and
# manifests, so it goes red when upstream gets stricter instead of us finding out months later.
# It also fails if a blanket `-Awarnings` returns to .cargo/config.toml, which silently defeats
# `[workspace.lints.rust] warnings = "deny"` (measured, not theorised). Selftest first, so the
# gate is never trusted on its own say-so.
python3 "$repo_root/scripts/check-lint-parity.py" --selftest
python3 "$repo_root/scripts/check-lint-parity.py"
# FNV-1a has one zero-dependency owner below every caller. Prove the scanner catches copied
# implementations before trusting the live ownership check.
python3 "$repo_root/scripts/check-fnv1a-owner.py" --selftest
python3 "$repo_root/scripts/check-fnv1a-owner.py"
# One game address must have exactly one literal declaration. Divergent names for one address are
# divergent claims about what it is; three turned out to be wrong RE facts shipping in the DLL
# (bd rva-67b750-is-save-write-not-continue-load-2026-08-01,
# rva-4852f88-is-saveload2-slsystemimpl-not-fd4-io-worker-2026-08-01). Selftest first, so the gate
# is never trusted on its own say-so.
python3 "$repo_root/scripts/check-rva-alias-drift.py" --selftest
python3 "$repo_root/scripts/check-rva-alias-drift.py"
# The in-memory CS::ProfileSummary record layout is cross-cutting RAM ABI, not feature-owned data.
# Keep its typed definition in er-game-base and reject copied numeric offsets/formulas elsewhere.
python3 "$repo_root/scripts/check-profile-summary-layout.py" --selftest
python3 "$repo_root/scripts/check-profile-summary-layout.py"
# A log describes exactly one process run. er-invasion-warp appended to a fixed filename, so
# twelve launches became one 565KB file and a count over it read as one run's behaviour. Every
# appending opener must route through er-game-base's one-shot truncation. Selftest first, so the
# gate is never trusted on its own say-so.
python3 "$repo_root/scripts/check-fresh-run-logs.py" --selftest
python3 "$repo_root/scripts/check-fresh-run-logs.py"
# The refactor/move DLL byte-identity gate (.github/workflows/refactor-byte-identical.yml) has two
# halves that can each rot silently: the trigger (which PRs it applies to) and the comparator (what
# counts as a difference). Both are tested here -- a gate whose scope and whose normalizer are
# untested is decorative.
bash "$repo_root/scripts/test-pr-refactor-scope.sh"
python3 "$repo_root/scripts/test-dll-byte-identical.py"
python3 "$repo_root/scripts/test-release-workflow.py" --selftest
python3 "$repo_root/scripts/test-release-workflow.py"
python3 "$repo_root/scripts/check-rust-file-sizes.py"
# The er-quickload ratchet. er-quickload is being extracted into crates until it is a thin
# shim that bundles them, so the line total of its ledgered source (src/** minus NOT_LEDGERED) may
# shrink but never grow; the roadmap's ledger row is the high-water mark. It is a ratchet, not
# a freeze: edits are free, only net growth is refused, and `--refresh` accepts growth in one
# command -- the value is that accepting it becomes a reviewable diff to the ledger instead of
# the invisible default. Measured over one four-commit change, 62% of 1,553 added lines already
# landed in extracted crates with no enforcement, pulled there by the host-seam pattern; what that
# pattern does not catch is a new module born inside the shim, which is what this refuses.
# Selftest first, so the gate is never trusted on its own say-so.
python3 "$repo_root/scripts/check-crate-extraction-roadmap.py" --selftest
python3 "$repo_root/scripts/check-crate-extraction-roadmap.py"
# The deleted-carry gate. Until 2026-10-23 this was a ratchet over `transmute(base + SOME_RVA)`
# that skipped the 1.16.2 -> 1.17 translation; every game address is now a native 2.7.2.0 rva and
# nothing translates, so the gate is inverted. It fails on any use, in code or a string literal
# (comments are prose about the history and are skipped), of the deleted carry API under crates/,
# build-support/ and tools/: the carry functions and their tables, `MAPPED_FILE_VERSION*`,
# `Image::EldenRing1170/1171`, the ledger paths, and the suffixless hub exports a companion would
# use to hand the hub an address of the wrong build. There is no baseline; the target is zero.
# The shared symbol resolver, gated first because two gates now ask it their central question.
# It answers "which symbol declares this address" by evaluating values -- literal consts and
# statics, enum discriminants, `use X as Y` aliases, `const A = path::B` indirection,
# module-qualified names, arrays, Range bands, bare hex literals in table fields -- rather than by
# searching for one spelling, which is how both callers were wrong on 2026-08-30. Its controls
# include an address declared only as an enum discriminant, checked against the frozen pre-fix
# matcher so the proof that the widening is load-bearing cannot quietly widen with it.
# The resolver, and twenty-odd gates beside it, walk and read Rust through repo_source_scan: one
# walk that prunes other agents' worktrees and build output, and the two "code only" readers
# (`rust_code_only`, `rust_code_by_line`). Its selftest pins each reader's output on the inputs
# where the gates' rules differ, so a reader that loses a parameter goes red here first.
python3 "$repo_root/scripts/repo_source_scan.py" --selftest
python3 "$repo_root/scripts/rva_symbols.py" --selftest
python3 "$repo_root/scripts/check-stale-rva-calls.py" --selftest
python3 "$repo_root/scripts/check-stale-rva-calls.py"

# ...and the constants that resolver could not see at all. It answers by evaluating values, so a
# declaration whose value is an expression -- `BASE + 0x40`, a `size_of` product, a cast, a
# `match` arm -- fell out of the census silently; and a constant dropped from a census reads
# exactly like a constant that was checked, which is the defect this whole file exists to refuse.
# This gates every declaration in the address and field-offset populations: each one either
# evaluates to a number or is named in the UNRESOLVABLE list with the reason it cannot be. It
# does not judge the value -- that is the neighbouring gates' job -- only that the value is
# visible to them.
# RE-armed 2026-08-31, both lines. The blocker was SELECTOR_CTX_OFFSET_F8: UNRESOLVABLE listed it as
# `not modelled` while the committed sources still evaluated it to 0xf8, so the gate correctly called
# its own exception stale. That constant has settled. Measured against a detached worktree pinned to
# head as well as against this working tree -- Both lines exit 0 on both (1467 gated declarations at
# head, 1340 folded, 24 listed with a reason). Checking only the working tree would have proved
# nothing: red-at-head is precisely what unwired this pair, and it is what still holds four other
# pairs in this file dark.
# Non-vacuity re-proved rather than assumed: `audit-selftest-vacuity.py --script
# scripts/check-expression-constants.py` reports PROVABLE -- neutering all 164 regexes the gate
# compiles takes its selftest from 0 failures to 18, mutant D among them ("blinding the evaluator
# left the gate green -- the positive control passes without any folding happening").
python3 "$repo_root/scripts/check-expression-constants.py" --selftest
python3 "$repo_root/scripts/check-expression-constants.py"

# The two classifiers the expression-constant gate above builds its address population from, each
# with its own controls. `rva_role.py` proves which `*RVA*`-named constants are not game addresses
# (section bounds, `*INTERVAL*` tick counts) from how the workspace uses them, and its selftest
# plants a bound and a real address and requires each to land on its side. `rva_usage.py` reads
# the call sites instead of the names -- a constant handed to the address resolver is an address
# by construction -- and its plain run is its selftest: five matched shapes, a rejected one, and a
# blinded matcher that must lose them. Both ran only through the deleted 1.17 ledger tool's
# selftest until the carry went on 2026-10-23, so each is a step of its own now.
python3 "$repo_root/scripts/rva_role.py" --selftest
python3 "$repo_root/scripts/rva_usage.py"
# The silent-refusal gate (2026-08-28). Every cdylib statically links its own er-hook/er-game-base,
# so the log sink is a per-DLL static and a DLL that never installs one says nothing when the build
# gate refuses an address. Measured cost: er-armament-icons reported four
# MH_ERROR_UNSUPPORTED_FUNCTION failures -- a code that means both "MinHook cannot hook this" and
# "the gate refused the address" -- for addresses including one that is in the verified translation
# table, and a whole game run could not tell the two apart.
python3 "$repo_root/scripts/check-hook-log-sink.py" --selftest
python3 "$repo_root/scripts/check-hook-log-sink.py"
# The detour-target audit. Every row of `DETOUR_ALLOWLIST` (crates/er-game-base/src/
# detour_allowlist.rs) licenses MinHook to write five bytes there, so this proves against the
# 2.7.2.0 image that each row is a real function entry -- by the calls and pointers the image
# itself makes to it, and its `.pdata` -- that the patch's relocated instructions fit with nothing
# jumping into them, and that no two targets overlap. The selftest runs byte fixtures measured on
# 2.7.2.0, a planted branch-scan control, and then the audit of all 535 rows. A backward-decoding
# predecessor called 20 of 27 known-good hooks mid-function, and calibration is what caught it.
python3 "$repo_root/scripts/audit-hook-targets.py" --selftest
# The class that audit keeps being bitten by, made un-reintroducible (2026-08-31). A linear decode
# in the de-Arxan'd images is trustworthy only inside one function: past the `ret` the gaps hold
# the deobfuscator's leftovers, not `cc`/`90` runs, so the decode resynchronises into instructions
# that were never assembled. Five confirmed instances -- a phantom `jno` conjured out of two
# padding bytes that failed a correct ledger row (the run above), 12 false DIVERGES, 31 false
# shape-DIFFs, a trampoline walk counting past its own `ret`, and a field-offset gate whose window
# had been tuned to keep a `sar dword ptr [rax], 0x6f` read out of a neighbouring function. This
# scans every capstone `.disasm`/`.disasm_lite` in scripts/ by AST and requires any span measured
# from the decode start to be justified in scripts/decode-extent-allowlist.tsv. 0.4s, no images
# needed. Positive control: a planted `blob[off : off + 0x400]` in a new file goes red naming it,
# and an extent-bounded lookalike stays green.
python3 "$repo_root/scripts/check-decode-extent-bounds.py" --selftest
python3 "$repo_root/scripts/check-decode-extent-bounds.py"
# The prologue-mask COMPARATOR, wired 2026-08-31 -- it had a green selftest and no runner, which is
# the same decorative green the gates around it exist to refuse. A build-time prologue check that is
# one byte off byte-checks its own hook off on every launch while looking perfectly built
# (check-prologue-bytes.py above), and this is what proves the mask half of that comparison is not
# simply matching everything. Positive-controlled rather than assumed: making `masked_equal` always
# return True, and making `derive_rip_mask` ignore every byte, each turn the selftest red. Its
# negative controls are the 1.16.2 bodies of three 2.7.2.0 pins, which the masked comparison must
# refuse at the pin's own VA.
python3 "$repo_root/scripts/verify-prologue-masks.py" --selftest
# The module the gate above already imports, now run as a gate itself (wired 2026-08-31).
# `verify-prologue-masks.py` has been importing this file for its spec enumeration all along,
# so half of it was already load-bearing and none of it was checked. It answers whether every AOB
# signature this tree scans for still matches, with its pinned hit count, in the 2.7.2.0 image, and
# whether every prologue pin matches at its own literal 2.7.2.0 VA -- a pattern that silently
# matches twice, or not at all, turns a feature off with no refusal to log.
# It was red on three stale `guarded: False` pins claiming that three needle scans lacked a
# zero-needle guard. All three guards do exist and `return None` before any scan runs
# (er-telemetry-core title_binding.rs:119, er-input-harness title_scan.rs:125, er-title-flow
# profile_select_flow.rs:1011) -- and, checked at head, the same commit shipped both the guards and
# the pins contradicting them. Pins corrected; no source defect.
# Deliberately wired without `--require-images`, so a checkout that lacks the gitignored image
# degrades to skipped and exits 0 rather than failing for the wrong reason.
# Positive control: neutralising the zero-needle guard in profile_select_flow.rs goes red naming
# `find_title_owner_by_vtable`; swapping the guard's two `||` operands stays green.
python3 "$repo_root/scripts/verify-aob-patterns.py" --selftest
# Re-armed 2026-10-23 on the single 2.7.2.0 image (1.4s): sync, the pinned pattern counts, the
# needle scans and all prologue pins. It had been unwired since 2026-08-31 because the 1.17 data
# ledger it compared against was red, and that ledger is gone.
python3 "$repo_root/scripts/verify-aob-patterns.py"
# ...AND whether that sweep looked at everything. The sweep above globs build files exactly one
# directory level deep, so a spec declared in `crates/foo/dll/build.rs` is invisible to it and its
# verdict silently covers fewer pins than it appears to -- while still printing `verdict: ok`.
# Sibling worktrees are renaming crates to `*-dll` right now, which is one directory move away from
# exactly that. Proven red against a real plant: with a planted
# `crates/er-planted-probe/dll/build.rs` carrying one spec, this gate exits 1 (`UNSWEPT ... 6
# file(s) declare 43 spec(s); the sweep enumerated 42`) while the sweep above exits 0 on the
# identical tree. A check that reports success over work it never looked at is the defect this
# whole file exists to refuse, so the sweep now has to say how much it swept.
#
# `--section coverage` specifically, measured: 4.1s. The tool's other section measures pattern
# uniqueness in the image and is reporting-only -- it never affects the exit code -- so wiring the
# whole tool would buy that fixed cost for output nothing gates on.
# Wired 2026-09-01. The selftest was left out when the gate above it went in, and
# audit-selftest-vacuity.py sweeps check.sh: a gate with no --selftest line in this file is one
# the vacuity auditor never judges, so the gate that catches an unswept build.rs had nothing
# checking that it still catches anything. Measured with an audit hook: 690 files opened, every
# one a tracked repo source -- no image, no subprocess, no uv.
python3 "$repo_root/scripts/verify-prologue-coverage.py" --selftest
python3 "$repo_root/scripts/verify-prologue-coverage.py" --section coverage
# The mid-function gate. An address with no `.pdata` record of its own is two things wearing one
# name: a leaf function the x64 ABI let omit unwind data (safe to hook), and an address inside
# another function (MinHook writes five bytes into a live body). Measured 2026-08-30, in one merge
# wave: six mid-function addresses reached or nearly reached the old 1.17 verified table, every one
# of them byte-identical over 20-94 instructions -- because a mid-function address compares better
# than a real entry, sitting in a neighbourhood that did not change. The wrong address had the
# better-looking evidence, so a clean comparison is not evidence of a valid hook target and no
# reviewer can be the check. This classifies every `DETOUR_ALLOWLIST` row against the 2.7.2.0
# `.pdata` as entry, leaf or mid-function, and `--fail-on-mid` refuses the third (an empty table
# counts as a finding). Selftest first, so the gate is never trusted on its own say-so: it builds a
# .pdata table in memory and proves both senses are separated, then classifies 2.7.2.0
# precedents. The live half skips, saying so, on a checkout without the de-Arxan'd image.
python3 "$repo_root/scripts/classify-entry-kind.py" --selftest
python3 "$repo_root/scripts/classify-entry-kind.py" --fail-on-mid
# The vtable constants, checked by RTTI. A vtable's [base-8] points at its CompleteObjectLocator,
# whose TypeDescriptor holds the class's mangled name, so the image itself says which class a
# vtable constant names -- independent of how the constant was found. This is the gate the failure
# it guards did not have: `TITLE_OWNER_VTABLE_RVA` was `CS::TitleStep` in 1.16.2 and not a vtable
# at all at the same address in 1.17, and its three scans had been finding no title owner, forever,
# with no refusal line and no fault -- a wrong data address does not crash, the comparison simply
# never matches. `PINNED` holds the 56 vtable constants with their 2.7.2.0 rva and class: each
# definition must still be at its rva, the 2.7.2.0 image's locator at [rva-8] must name the class,
# and every crate constant whose value is a vtable must be pinned. The selftest runs synthetic PE
# controls; without the gitignored image the source half still runs and the image half says it
# was skipped.
python3 "$repo_root/scripts/verify-data-rvas-by-rtti.py" --selftest
python3 "$repo_root/scripts/verify-data-rvas-by-rtti.py" > /dev/null
# The field-offset gate (2026-08-30). The three ways to be wrong about an address are not equally
# loud. A wrong detour target is refused by er-hook and logged; a call or data rva on another
# build is refused and the caller says so; a wrong struct field offset returns the neighbouring
# field, plausible and wrong, with no refusal, no fault and no log line, forever. That third class
# had no check at all until the 2026-08-30 struct-offset audit, which found the oracle for it
# already lying on the disk and unused.
#
# `mov r64,[rip+d]` onto a known singleton global, then `[reg+0xNN]` before that register is
# written again: the base provably holds the singleton, so the displacement is a real field offset
# of whatever class lives there -- no dataflow, no RTTI pairing, no signature matching. Run over
# the 2.7.2.0 image it clears every repo offset constant whose owner is one of those objects and
# whose value is in that set, and names the rest `NOT-WITNESSED`, under a ceiling.
#
# It reports coverage, not a verdict, and its floors are the point: the per-object field counts
# are frozen exactly (they depend only on the frozen image and the matcher), so a change that
# blinds the scan goes red instead of reporting a smaller clean set -- the failure nine audits in
# this repo shipped in one week, where `assert bad == 0` passed over an empty set. Selftest first,
# and `--prove-selftest-catches-regression` blinds the matcher and requires the selftest to go red,
# so a green here cannot be vacuous. SKIPs -- loudly, never with the word OK -- without the
# gitignored de-Arxan'd image.
python3 "$repo_root/scripts/check-singleton-field-offsets.py" --selftest
python3 "$repo_root/scripts/check-singleton-field-offsets.py"

# The per-field half, which the census above deliberately cannot do (2026-08-31: Wired. It had
# been written and left uninvoked, so it caught nothing at all).
#
# A displacement census answers "which offsets does the image read off this object", which cannot
# say which field lives at one. This gate's rows instead name one witness function each, found by
# aligning that function's 1.16.2 and 1.17 bodies (where the instruction sequences agree except
# for memory displacements, instruction k is the same access to the same field), and carried to
# 2.7.2.0. Each run decodes the 2.7.2.0 witness and requires the row's current offset among the
# displacements it reaches through the registers that hold `this`; a row whose witness no longer
# touches its offset is a failure, not a pass. It also pins the repo constants those rows verify,
# and the allocation size and class-identity of every object this repo writes into -- a wrong
# offset misinforms, a wrong object corrupts the heap.
#
# It carries the one failure a drift check structurally cannot reach: an offset that was never
# right in either build. `CS_SYSTEM_STEP_CURRENT_STATE_OFFSET` was 0x40 against a field at 0x48,
# so `oracle_system_step_label` read a pointer's low half and emitted `"?"` with a legal-looking
# i32 on every run since it was written, with nothing to drift.
#
# Selftest first: every witness field, object and write-reach bound is perturbed and each mutant
# must go red, plus a blind matcher, an empty source read and a changed constant literal. It refuses
# to run without the image, because a green selftest with nothing to decode would be vacuous.
# scripts/prove-gate-positive-controls.py additionally plants the real defect in the real tree.
# The plain run still recomputes the constant pins and write-reach bounds without the image, and
# says its image half was skipped.
python3 "$repo_root/scripts/check-object-field-offsets.py" --selftest
python3 "$repo_root/scripts/check-object-field-offsets.py"

# The population the two lines above are measured against. `audit-name-derived-offsets.py` is a
# report, not a gate -- it counts every hand-written offset constant in the tree and says how many
# still have no provenance, and a growing count is normal output, not a failure. Only its
# `--selftest` is wired here, and it guards the one part of the report that can go quietly wrong:
# `scripts/offset-census-kinds.tsv`, the table that demotes a row out of the counted population.
#
# An exclusion nobody re-checks is how a real game-object offset gets reclassified as a Windows
# structure and stops being counted -- the report shrinks and reads as progress. The selftest
# refuses a row naming a constant that no longer exists, refuses an OS-ABI row whose constant no
# longer matches the published layout it cites, and re-asserts the name-shape rule against the
# eight names that dragged non-offsets into the first census. ~3s.
# scripts/prove-gate-positive-controls.py --only offset-census-kinds plants both failures for real.
python3 "$repo_root/scripts/audit-name-derived-offsets.py" --selftest

# ...and the attribution half of the same question. An offset whose owning object nobody has
# named cannot be measured by the gate above -- there is no object to measure it against -- so
# the unattributed set is itself a ratchet, in docs/recon/unattributed-field-offsets.txt: rows
# may disappear, they may not appear. Its floors carry the same anti-blindness property as the
# scan above, and for the same reason: a shrinking unattributed list is exactly what a blinded
# matcher or a lost owners import produces, and it would otherwise read as progress. The
# witnesses are frozen 2.7.2.0 functions re-measured from the image on every run, so a row that
# cannot be measured is a failure, not a pass. Do not run --refresh to make it green.
# UNWIRED 2026-08-31: the ratchet refuses 4 new unattributed offsets in the committed crate sources
# (three GXDC_OUTPUT_VEC_* in write_game_module_oracles.rs plus SWORD_ARTS_PARAM_ICON_ID_OFFSET);
# the working tree has already moved them into files this commit does not carry. Both lines re-arm
# together -- a selftest with no live gate behind it proves nothing about the tree.
# python3 "$repo_root/scripts/attribute-field-offset-owners.py" --selftest
# python3 "$repo_root/scripts/attribute-field-offset-owners.py"

# The detour-licence gate (2026-08-30). Being the right address is not the same claim as being a
# safe place for MinHook to write five bytes, and `er-hook` enforces the difference at runtime: a
# constant detour on an address that is not on `DETOUR_ALLOWLIST` (crates/er-game-base/src/
# detour_allowlist.rs) is refused, correctly and loudly, once per retry, forever. Nothing static
# noticed. A user played for seven minutes with the loading-screen cover pasted over live gameplay
# because `LOADING_SCREEN_GFX_FADEOUT_RVA` was callable but not detour-safe, and the only evidence
# was 8,430 `HOOK REFUSED` lines in a 412 MB log. Two facts were in the tree the whole time --
# "this line detours rva X" and "X is not on the list" -- and no gate put them together.
#
# Every constant address handed to `MhHook::new`, `register_union_hook*`, `register_shared_hook*`
# or `resolve_detour_address` must be on the list, and the list itself must parse, match its
# declared length and be strictly ascending, because `binary_search` cannot find a row out of
# order. With the 2.7.2.0 image present every row must also be executable and either a `.pdata`
# function start or an unwindless leaf of at least five bytes that no declared function contains:
# never a chained-unwind continuation, a mid-function address or a `.data` global. The installer
# list is derived out of er-hook/src/lib.rs rather than copied, so a new entry point is tracked
# instead of silently unchecked. Selftest first: malformed lists, planted missing addresses and
# planted bad image rows must all be refused -- because a matcher that goes blind reports zero
# findings, which is exactly what nine audits in this repo did while real findings stood.
python3 "$repo_root/scripts/check-detour-rva-coverage.py" --selftest
python3 "$repo_root/scripts/check-detour-rva-coverage.py"
# The other half of the same seven minutes. The gate above keeps the unmappable address out. This
# one keeps one refusal from costing four working hooks: `install_now_loading_helper_observer_hooks`
# queued five detours, shared a single `ok` that every failure arm cleared, and returned on it
# before `MH_ApplyQueued` -- so the four healthy detours were created, queued and never enabled.
# One of them was `CS::LoadingScreen::Update`, the sole writer of `LOADING_SCREEN_UPDATE_HITS`,
# which is both the promoting condition for boot phase 8 (building world) and the source of the
# cover's release predicate: the bar froze at `LOADING SAVE 7/11` and the cover had no exit.
# Proven against the offending commit: run this gate on `git show 7a7f25b3:<that file>` and it
# names line 595. Declared-atomic hook sets are printed on every run, never hidden.
# An AOB signature two crates both hook is load-order-fragile, not version-fragile: whichever DLL
# me3 loads first overwrites the prologue the second one is scanning for, and the second silently
# switches itself off. That is what kept the announcement banner left-aligned until 2026-09-10 --
# er-armament-icons and er-invasion-warp had independently arrived at the byte-identical 30-byte
# GFx tag-parse signature, and the loser's refusal line said only "absent or not unique".
python3 "$repo_root/scripts/check-shared-detour-signatures.py" --selftest
python3 "$repo_root/scripts/check-shared-detour-signatures.py"
python3 "$repo_root/scripts/check-hook-batch-abort.py" --selftest
# RE-armed 2026-08-31: the two batch-abort sites this note held the line open for have landed.
# dlstring_lookat_math.rs:595 is gone and system_quit_ownership_repro.rs:433 is now declared
# atomic with its reason (the dtor detour skips the game's real destructor for any object absent),
# which the gate prints on every run rather than hiding. Green against a detached worktree pinned
# to head (39 files call MH_ApplyQueued, 21 queue more than one hook, 1 declared atomic) as well
# as against this working tree; checking only the working tree would have re-armed it a commit
# early. Its non-vacuity did not need synthesising: at 475a9963 this gate named both real sites
# and at a04f84ed it names none, so it has been observed going red on the real defect and green
# on the real fix. `audit-selftest-vacuity.py --only check-hook-batch-abort` agrees -- PROVABLE,
# 74 regexes neutered since its masker moved into repo_source_scan.rust_code_only, selftest red on
# "a reasonless marker exempted anyway".
python3 "$repo_root/scripts/check-hook-batch-abort.py"
# The version gate. On 2026-08-29 every product DLL died within a second of loading, and it took
# eight game launches to find out why: `ERGameVersion::from_lang_version` in the sibling
# fromsoftware-rs checkout accepted only "2.6.2.0" and "2.6.2.1", the game had become 2.7.0.0, and
# `eldenring::rva::get()` therefore panicked inside a LazyLock on whichever thread first touched a
# singleton -- surfacing as eight unattributed rust_panics with the message nowhere a human looks.
# Both halves of that comparison are readable off the disk, so it never needed a game to catch.
# Since the 2.7.2.0 port it also requires the installed FileVersion to equal er-game-base's
# `SUPPORTED_FILE_VERSION`, the one build every address in crates/ was measured on.
python3 "$repo_root/scripts/check-game-version-supported.py" --selftest
python3 "$repo_root/scripts/check-game-version-supported.py"
# The same question for seamless co-OP, which needs its own gate because its answer is not a
# version-named file this repo produces. On 2026-09-02 v2.0.0 replaced v1.9.9 under an unchanged
# file name and moved everything -- `show` left 0x180022d30, the session state field went
# S+0x110 -> S+0x150, the state enum was renumbered by +1 -- and nothing announced it. A DLL built
# against v1.9.9 loads into v2.0.0 without complaint and silently does nothing. This workspace
# supports one Seamless build, recorded as ERSC_SUPPORTED_VERSION in
# build-support/prologue_build.rs; the gate reads that constant and the banner in the installed
# module and asks the only useful question, which is whether they are the same build.
python3 "$repo_root/scripts/check-ersc-version-supported.py" --selftest
python3 "$repo_root/scripts/check-ersc-version-supported.py"
# Every ME3-loadable shell must install the panic reporter.
#
# A Rust panic in a cdylib crosses an `extern "system"` boundary and becomes an abort, and an abort
# does not dispatch to a vectored handler -- so `er_crash_logging` writes no record, no `-latest`,
# no module list, and the process just vanishes. Measured 2026-09-04: `er_invasion_warp` killed the
# game repeatedly on the F9 cross-area warp with every run's crash log holding only its build
# header, while the same DLL's illegal-instruction fault produced full records every time. The
# difference was not severity; one raised an exception and the other aborted, and hours went into
# the fault that had evidence. The hook is per-DLL because every cdylib links its own
# er-game-base, so this cannot be satisfied once for everyone -- which is exactly why it is a gate
# and not a convention: the omission compiles, links, loads and runs, and only shows up as silence
# during an incident. The audit was red for 12 of 27 shells when it was first written.
python3 "$repo_root/scripts/check-panic-reporter-installed.py" --selftest
python3 "$repo_root/scripts/check-panic-reporter-installed.py"
python3 "$repo_root/scripts/check-markdown-code-blocks.py" "$repo_root/README.md"
cargo fmt --all --manifest-path "$repo_root/Cargo.toml" -- --check
# This file. It stopped being a flat list on 2026-08-31 and became control flow -- two traps, an
# associative array, a summary that decides every step's state and this suite's exit code. A defect
# in that preamble misreports every gate below it at once, which is a larger blast radius than any
# single gate has. test-check-sh-accumulates.py proves the semantics; this catches the shell-level
# mistakes that test would not reach (an unquoted expansion, a masked return value).
shellcheck "$repo_root/scripts/check.sh"
shellcheck "$repo_root/scripts/check-no-local-main-commits.sh"
shellcheck "$repo_root/scripts/git-pre-push-block-main.sh"
shellcheck "$repo_root/scripts/test-git-pre-push-block-main.sh"
shellcheck "$repo_root/scripts/test-pre-push-scrubs-git-env.sh"
shellcheck "$repo_root/scripts/test-pre-push-deletion-only.sh"
shellcheck "$repo_root/scripts/er-push-watched.sh"
shellcheck "$repo_root/scripts/test-er-push-watched-ref-carries-work.sh"
shellcheck "$repo_root/scripts/pr-refactor-scope.sh"
shellcheck "$repo_root/scripts/test-pr-refactor-scope.sh"
shellcheck "$repo_root/scripts/probe-dll-build-determinism.sh"
shellcheck "$repo_root/scripts/hooks/pre-push"
shellcheck "$repo_root/scripts/stage-autoload-release.sh"
shellcheck "$repo_root/scripts/run-product-continue-direct-probe.sh"
shellcheck "$repo_root/scripts/run-me3-product-smoke.sh"
shellcheck "$repo_root/scripts/run-windows-proof-render-smoke.sh"
shellcheck "$repo_root/scripts/run-portrait-dll-standalone-smoke.sh"
shellcheck "$repo_root/scripts/check-rust-build.sh"
shellcheck "$repo_root/scripts/check-committed-compiles.sh"
shellcheck "$repo_root/scripts/lib/cpu-courtesy.sh"
shellcheck "$repo_root/scripts/lib/pinned-worktree.sh"
shellcheck "$repo_root/scripts/lib/shell-test-kit.sh"
shellcheck "$repo_root/scripts/test-pre-push-dirty-tree.sh"
shellcheck "$repo_root/scripts/test-pre-push-gates-pushed-ref.sh"
shellcheck "$repo_root/scripts/test-pre-push-green-cache.sh"
shellcheck "$repo_root/scripts/test-pre-push-authorized-teardown.sh"
shellcheck "$repo_root/scripts/test-pre-push-agent-worktree.sh"
shellcheck "$repo_root/scripts/test-cpu-courtesy.sh"
shellcheck "$repo_root/scripts/check-git-hooks-installed.sh"
shellcheck "$repo_root/scripts/check-gate-config-guard.sh"
shellcheck "$repo_root/scripts/test-check-config-guard.sh"
shellcheck "$repo_root/scripts/measure-git-hook-env.sh"
shellcheck "$repo_root/scripts/er-stale-run-sentinel.sh"
shellcheck "$repo_root/scripts/er-tree-bisect-run.sh"
shellcheck "$repo_root/scripts/beads-prime.sh"
shellcheck "$repo_root/scripts/check-step-timings.sh"
shellcheck "$repo_root/scripts/act-check.sh"
shellcheck "$repo_root/scripts/test-er-stale-run-sentinel-e2e.sh"
shellcheck "$repo_root/scripts/git-strip-path-from-history.sh"

# The stale-run sentinel kills a live game when an edit feeds a DLL that run loaded, so both
# directions are load-bearing: a name it cannot match is a run it cannot stop, and a path it
# misclassifies is either contaminated evidence or a run killed mid-measurement. The selftest proves
# the classifier in both directions (a crate feeding a loaded DLL and its transitive dependencies
# tear down; host-side scripts, policy, docs and crates building unloaded DLLs do not), plus the
# `/proc/<pid>/comm` 15-character truncation handling end to end against a real process.
#
# It deliberately never calls `teardown` -- a real game may be live while this gate runs. The other
# half (/proc profile discovery + the kill itself) is proven by
# scripts/test-er-stale-run-sentinel-e2e.sh, which is not run here because it is destructive by
# design; run it by hand, and it refuses if a real run is live.
bash "$repo_root/scripts/er-stale-run-sentinel.sh" --selftest

# The Frida evidence gate, which refuses a Rust edit under crates/ until a session has attached and
# reported back (.cupcake/policies/claude/no_rust_edit_without_frida_proof.rego). Three steps,
# because the gate has three parts that can each fail silently:
#
# The verdict reader decides what `PROVEN` means -- an absent log, a session that received nothing,
# and a record older than `HEAD` all have to keep reading `UNPROVEN`, or the gate hands out
# permission it never measured.
python3 "$repo_root/scripts/er-frida-evidence.py" --selftest
# The watcher's own assertions, including the one that its waits are events rather than sleeps.
python3 "$repo_root/scripts/er-frida-watch.py" --selftest
# The join between them, which neither selftest can see: a real watch's message count reaching the
# log without anyone typing it. Drives run() against a stubbed device and ends the watch four ways
# -- detach, silent detach, terminate, interrupt -- so a recorder moved into a branch that never
# runs fails here instead of quietly leaving every future edit ungated. No game, no Frida, no
# network.
python3 "$repo_root/scripts/test-frida-evidence-wiring.py"
# The attach helpers forty-odd live-game drivers share (er_frida), against a stand-in device and
# session: the bounded process enumeration, script loading and payload queue. No Frida, no game.
python3 "$repo_root/scripts/er_frida.py" --selftest

# Launch REACHABILITY gate (2026-08-04). A launch takes the user's screen and yields one recording;
# spending it on a predicate that cannot fire returns a clean-looking run that proves nothing. The
# selftest runs first and includes the concrete regression -- the `requestCode latches 2` terminator
# that shipped and could never execute -- so the gate is never trusted on its own say-so.
python3 "$repo_root/scripts/er-launch-gate.py" --selftest

# Host-buildable GFx codec + derived-movie proof gates. These are the only place the runtime GFx
# transforms are checked (the Windows-target `cargo xwin test --lib` below cannot reach an integration
# test), and they carry the System->Quit grid-geometry gate: the two added rows are navigable only
# because the derived movie names them `Item_1_0`/`Item_1_1`. Movie-reading tests skip when the local
# extraction corpus is absent, so this is safe on a machine without it.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-gfx

# Scaleform's native hook owner stays host-testable at its dependency-injection seam even
# before R24 moves the first hook family. The er-gfx architecture test above enforces the
# one-way codec dependency; this test proves the narrow callback remains inert-by-default
# and install-once.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-scaleform-hooks --lib

# er-save-loader's host-portable save decoding: BND4 slot bodies + the PlayerGameData
# stats/vitals reads the loading-screen stats panel sources pre-mount. Save-byte tests are
# corpus-gated (skip when local save-files/ fixtures are absent; game-derived bytes are
# never versioned).
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-save-loader

# Host simulation for the own-load terminal-rejection state machine. It drives the preserved
# 120,959-tick churn shape and requires exactly one resolver call plus zero repeated rejections.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-save-redirect --lib

# er-loading-portrait-core's host-portable stats-line layer: proves the unified loading-screen
# stats layout (one five-line panel whether the values came from the save slot or live
# PlayerGameData). The bitmap-geometry test is corpus-gated on the extracted menu font
# (ER_FONT_GFX_PATH overridable) and skips when absent.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-loading-portrait-core

# The save-picker crate split. The row model
# and the quit-row resolver are pure logic, so the host run is their real coverage -- the
# whole point of the extraction is that state machines which today need a game launch
# become `cargo test`-able. The DLL shells' tests prove the host seam installs exactly
# once. `check-rust-build.sh` keeps all four building for the shipping target.
cargo test --manifest-path "$repo_root/Cargo.toml" \
	-p er-save-picker-core -p er-save-picker -p er-quit-menu-core -p er-quit-menu

# The ProfileSummary crate split. Its two host-portable decisions are the ones that were
# untestable while they lived in the shim: whether a record describes a real character (the
# predicate the whole autoload chain turns on) and the throttle standing between a ~26 MB file
# read and a per-frame ~26 MB file read. `check-rust-build.sh` keeps the windows-only half --
# the serialized-save reader and the record writer -- building and running on the shipping target.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-profile-summary-core

# The world-map invasion-spawn warp crates (git show 7ecb564f:docs/plans/world-map-invasion-warp.md). The
# catalog, the block grouping, the BlockId disk/memory byte-order conversion and the on-disk
# `.aip` decoder are all pure logic, so the host run is their real coverage -- that
# testability is the point of the crate split. The corpus test that decodes the 365 real
# `.aip` files skips when the local extraction is absent (game-derived bytes are never
# versioned). `check-rust-build.sh` keeps both crates building for the shipping target.
cargo test --manifest-path "$repo_root/Cargo.toml" \
	-p er-invasion-warp-core -p er-invasion-warp

# er-positional-voice-core holds every decision the voice DLL makes without the game: the Wwise
# bank it builds (pinned to the length and FNV-1a 64 of the bank the proven table loads, and to
# the game's own attenuation curves when the local extraction is present), the voice packet, the
# volume scaling, the voice-slot table and the byte signatures it checks before calling anything.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-positional-voice-core

# er-hotkey-conflicts is almost entirely host-testable, and deliberately so: its product is a
# warning that names modules, and the ways it can be wrong -- attributing a call to the wrong DLL,
# conflating a whole-keyboard read with a specific key, decoding the game's binding table onto the
# wrong scancode, a settle gate that never fires -- are all pure logic that would otherwise cost a
# game launch to find and would surface as a confident accusation against an innocent mod. The
# crate is windows-only to ship and the workspace pins `default-members` to er-effects-rs, so
# nothing else in any gate would ever run these.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-hotkey-conflicts --lib

# er-target-bars keeps every decision about what its lock-on panel shows host-testable: which
# bars a target gets, the immune-status filter, build-up as resistance minus gauge, and the
# stale-handle rejection that keeps it from reading a freed character.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-target-bars --lib

# er-duel-rules keeps every ruleset decision host-testable in its core: which grip a ban needs,
# the hand a weapon buff sits on, the equip-load ratio, the per-round blue flask count and when a
# popup may fire again. The ban table it reads is generated from the installed game, and the
# generator's --check refuses a table that no longer matches it (skipping without a game). The
# shell's own host tests are its settings file: the two keys and the in-place rewrite.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-duel-rules-core -p er-duel-rules
python3 "$repo_root/scripts/er-duel-rules-gen.py" --selftest
python3 "$repo_root/scripts/er-duel-rules-gen.py" --check
# The shareable Frida agent (scripts/frida/er-duel-rules.js) carries a JS port of the same rules;
# its tests are the core's cases, run under node, so the two cannot drift apart unnoticed.
python3 "$repo_root/scripts/er-duel-rules-gen.py" --test-agent

# er-net-effects's host-portable modules. Six of them are ungated with a comment saying
# "so its tests run on the host" -- and until this line existed nothing ran them: the workspace
# pins `default-members` to er-quickload, so a bare `cargo test` never selects this crate and the
# windows-target `cargo xwin test --lib` in check-rust-build.sh selects er-quickload only. 42
# tests sat inert. The load-bearing one now is `selector_gate`: it decides whether this DLL may
# take the player's arrow keys away from the game, which is not a claim to leave to review.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-net-effects --lib

# er-dinput-suppress-core: the DirectInput buffer-shape predicates and the left-button blanking
# every overlay in the process shares. Host-buildable on purpose -- the sizes are the part that is
# expensive to get wrong, and getting them wrong is silent: a mouse read misread as a keyboard one
# reported "every arrow released" and re-armed a held key on every poll. The blanking tests pin the
# two directions that matter, that a click outside a panel still reaches the game and that a
# 256-byte DIK table arriving through a shared vtable is left untouched.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-dinput-suppress-core

# er-cel-shade's host half: the settings file parser and its presets, the root-signature budget
# arithmetic that decides whether the look parameter fits, the pipeline-stream walker, and the
# check that the HLSL cbuffer declares the knobs in the order the menu writes them. A wrong
# answer from any of those is silent in game -- a pass left vanilla, or a slider moving the wrong
# float -- so they run here rather than waiting for someone to notice the picture.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-cel-shade

# The shader editor's proof tools hold their copies of the DLL's layouts to the Rust, and nothing
# else does: the probe checker reads the probe geometry, port kinds, stage bits, telemetry name,
# schema and hook timings out of the sources, and the A/B proof holds the Frida agent's `StatsV1`
# layout and exports to `exports.rs`. Without these an edit to `StatsV1`, `probe.rs` or
# `replace.rs` passes the suite while the agent or the checker reads the wrong offsets in game.
python3 "$repo_root/scripts/check-shader-editor-probe.py" --selftest
python3 "$repo_root/scripts/er-shader-ab-proof.py" --selftest
# The Shaders panel's pixel oracle holds its copies of the design tokens, the part names and the
# panel telemetry's keys to er-overlay-theme, panel_record.rs and exports.rs, and renders the
# mockup's panel in the vendored fonts through capture-er-window.py's own shrink and JPEG: a restyle
# that moves a token, or a capture step that changes, would otherwise leave it judging the game
# against stale colours.
python3 "$repo_root/scripts/check-shader-panel-look.py" --selftest

# er-render-scale's host half: which divisors map the scene onto the screen in whole pixels, what
# the dynamic resolution update is told for each, how the drawn size comes back out of the
# viewport ratio, the settings file and the telemetry document -- and the two crates its menu
# shares with er-cel-shade's, the design system and the input capture. A wrong divisor list or a
# plan that never restores is silent in game, a soft picture nobody can name, so they run here.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-render-scale -p er-overlay-theme -p er-overlay-input

# The render-scale probe checker holds its copies of the telemetry name, the schema and the
# viewport snap to the Rust, and proves each `--expect` mode can still fail.
python3 "$repo_root/scripts/check-render-scale-probe.py" --selftest

# The cel ports the DLL embeds: every committed blob must be a signed shader model 6.0 pixel
# shader, because native D3D12 refuses unsigned DXIL that vkd3d-proton accepts, so a stale or
# unsigned blob passes every Linux run and fails on Windows. With dxc it also proves the blobs are
# what the HLSL compiles to, and with the vkd3d dump that each links like the game's original.
python3 "$repo_root/scripts/build-cel-shaders.py" --selftest
python3 "$repo_root/scripts/build-cel-shaders.py" --check

# The shader editor's compiler: the pipe protocol er-cel-shade and `er-shader-compiler.exe` speak,
# the dxc argument list, the oldest dxcompiler accepted and the handshake that refuses a helper
# from another build. A frame both sides read differently fails in game as a dead or confused
# helper, with nothing on screen to say why.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-shader-compiler

# dxcompiler.dll is Microsoft's and is fetched, never committed: nothing named like it or its
# release zip may be tracked, `.gitignore` must keep a fetched copy out wherever it lands, and a
# fetched copy beside the built DLL must be the pinned release's.
python3 "$repo_root/scripts/fetch-dxcompiler.py" --selftest
python3 "$repo_root/scripts/fetch-dxcompiler.py" --check

# ...and er_cel_shade.dll must load where dxcompiler.dll is absent, so it may never import it:
# the `windows` crate's `DxcCreateInstance` is a link-time import, and one call to it would add
# one silently. The import-table reader's own cases here; the built DLL itself is read below,
# once check-rust-build.sh has linked it.
python3 "$repo_root/scripts/check-dll-imports.py" --selftest

# er-invasion-path's host-portable half: the world->screen projection, the distance ramp, the
# per-player colour assignment and the config parser. Every one of those can be wrong without
# crashing anything -- a projection off by the aspect ratio just looks like "the overlay is
# broken" -- and none of it is reachable from any other gate: the crate is windows-only to ship,
# and the workspace pins `default-members` to er-quickload, so a bare `cargo test` never selects
# it. The near-plane trim regression this caught on the way in is exactly the class of bug that
# otherwise costs a game launch to find.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-invasion-path

# The build importer's host half: planner-JSON parsing, the name -> item-id catalogue lookup, the
# grant/equip plan, and the `er-quickload.toml` `build_url` scan. It was absent from this gate while
# it had 23 tests, so the whole mapping could regress silently -- the game-side crates
# (er-build-import-runtime, er-build-import) are windows-only and prove none of it. There is
# nothing to run here for those two: `check-rust-build.sh` keeps them building for the shipping
# target, and the DLL half is proven in game.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-build-import-core

# ...AND the write half, which had no gate at all. er-build-export is the crate that produces the
# share link, its 93 tests include the acceptance check that runs the planner'S own decoder over a
# payload we built, and `default-members` pins a bare `cargo test` to er-quickload -- so none of
# them had ever run in this suite. What that left unchecked is what the document CONTAINS: the
# encoder tests were green throughout the period when `items.tools` was never assigned, so every
# generated link shipped an empty quickbar and an empty pouch and the only place that showed was
# the planner's website. tests/round_trip.rs is the gate for that class: it decodes a document
# this crate wrote with er-build-import-core's reader and equip planner and asserts each item
# lands back on the `ChrAsmSlot` it started from.
#
# The two decoder gates inside it skip -- loudly, never silently -- without `node` or without the
# unvendored third-party LZ-UTF8 library (`npm --prefix crates/er-build-export/tests/reference
# install lzutf8@0.6.3`), so this is safe on CI and on a fresh checkout.
# UNWIRED 2026-08-31: the four reference_decoder tests need crates/er-build-export/tests/reference/,
# the node reference decoder, which is untracked. Re-arm it in the commit that lands that fixture.
# cargo test --manifest-path "$repo_root/Cargo.toml" -p er-build-export

# Two gates the repo had no equivalent of, both reading the installed regulation.bin. 1.17 added
# CharaInitParam rows 3010/3011 -- two new starting classes -- and nothing in Rust could notice:
# STARTING_CLASSES was a [&str; 10], so build export answered None for an Idus Knight and import
# never set the class. The effects.json check replaces `er-param-inspect validate`, which needs
# a Smithbox checkout and a dotnet bridge to reach a verdict that needs neither. Both are
# dependency-free and sub-second.
#
# They run here and nowhere else on purpose. Their authority is the regulation.bin of the game
# installed on this machine, so a missing regulation is exit 2 rather than a pass -- "could not
# look" must never read as "agreed". The single escape hatch is an explicit
# ER_ALLOW_MISSING_REGULATION=1, which downgrades that to a printed `SKIPPED: ... was NOT checked`
# line on stderr. Do not set it on a developer machine that has the game: it converts the only
# gate that reads real param data into a line of log noise.
#
# Superseded 2026-08-31. This paragraph used to end: "check.yml does not invoke this script -- it
# re-implements a chosen subset of these steps as its own job steps -- and a GitHub runner has no
# game install, so these two are deliberately absent from CI. Adding them there would print
# skipped on every run forever, which is a green that means nothing." The first clause is no
# longer true (check.yml now runs this file, so the subset it re-implemented is gone), and the
# last clause was the right worry with the wrong remedy: keeping a gate out of CI to avoid a
# meaningless green just moves the hole somewhere nobody counts it. Both steps are now ledgered
# `blocked` on `game-install` in docs/ci-gate-portability.tsv, so on a runner they are skipped --
# named, counted, and stated to be non-passes -- rather than absent or quietly green.
python3 "$repo_root/scripts/diff-regulation-params.py" --effects-json
python3 "$repo_root/scripts/check-starting-classes.py"

# The peer-safe effect list er-net-effects embeds, derived from the same installed regulation.
# Nothing compared it with the game before: on 2026-12-01 it still named regulation 1.17.1 while
# 1.17.3 was installed. `--selftest` proves the rules on hand-built rows and needs no game;
# `--check` re-derives the list and exits 2 without a regulation, like the two gates above.
python3 "$repo_root/scripts/generate-pvp-allowed.py" --selftest
python3 "$repo_root/scripts/generate-pvp-allowed.py" --check

# er-telemetry-core's host-portable logic. The workspace pins `default-members` to the DLL crate, so the
# windows-target `cargo xwin test --lib` below selects er-quickload only and never ran these -- a
# telemetry-crate test module could be added and silently never execute in any gate. The load-count
# consistency logic is pure integer arithmetic with no platform semantics, so the host run is the
# real coverage; the cross-compile check in check-rust-build.sh keeps it building for the shipping
# target too.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-telemetry-core --lib

# er-seamless-bugfixes' registries. The crate's own docs already said the `cfg(not(windows))` allow
# exists so `cargo test -p er-seamless-bugfixes` can build -- but no gate ever ran it, so all 23
# tests were inert: `default-members` pins the workspace to er-quickload, and check-rust-build.sh
# only links this shell.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-seamless-bugfixes --lib

# er-crash-logging's vanilla-crash patches (moved out of er-seamless-bugfixes on 2026-10-26: the
# freelist shutdown `INT3` fires with no Seamless loaded). The freelist patch rewrites one byte of
# live game code, and its licence to do so is that the `JZ` two bytes earlier already lands past
# the `INT3`; these tests recompute that landing address the way the CPU does, and require the
# write to be one NOP at the `INT3`'s own offset. The window bytes are ground-truthed separately,
# against eldenring-deobf-1.17.2.bin, by the crate's build.rs.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-crash-logging --lib

# er-r3-view's scroll arithmetic for the weapon board's gear list. The six tests are pure
# integer/float logic with no `cfg(windows)`, so the windows-target `cargo xwin test --lib` in
# check-rust-build.sh is not where they belong: check-test-target-coverage.py counts them as host
# tests and requires a host runner.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-r3-view --lib

# er-npc-summons-core: the config parser, the Mimic formation and buddy-list shaping, the duel
# entity id and the CharaInitParam dressing table. Pure logic with no `cfg(windows)`, so it runs on
# the host.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-npc-summons-core --lib

# er-npc-summons: the brains' facts -- lift detection, the world-geometry tree walk, stuck and
# hit classification. The game reads sit behind `GameMem`, which the tests fake, so they run on
# the host.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-npc-summons --lib

# er-allow-hostile-actions: its address constants and the stateInfo it refuses. No `cfg(windows)`
# in the tests, so they run on the host.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-allow-hostile-actions --lib

# The patch registry invariants (no two patches share a flag, key or address; every
# patch actually changes its byte; `target` follows a window the running build moved) and
# the config parser. Host-testable because none of it needs a game -- the addresses are
# data and the byte arithmetic is pure.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-convenient-deaths --lib

# er-hook's raw code-patch primitives. This crate is linked into 15 of the 23 cdylibs, the shipped
# er_quickload.dll among them, so a defect in a byte-patch primitive here is a defect in all of
# them at once -- and it is the crate least able to report one: it carries a crate-level
# `#![allow(dead_code, ...)]` for MinHook binding parity, so an unused or wrong primitive draws no
# warning, and `default-members` pins a bare `cargo test` to er-quickload so nothing ever selected
# it. The tests cover what a compile check cannot see about `write_code_byte`: that the page is
# relocked to the protection it actually had rather than left `PAGE_EXECUTE_READWRITE`, and that a
# refused `VirtualProtect` returns before the store instead of writing anyway. Each assertion was
# confirmed to go red against a deliberately broken implementation.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-hook --lib

# Writes into the game image that skip the build check (wired 2026-08-31). On 2.7.2.0
# `resolve_game_address(base + rva)` hands back `base + rva`; on any other build it refuses, and a
# write through an address that skipped that refusal corrupts whatever code or data the next patch
# put there, with no fault and no log line. So a write is the one place the check is never
# optional. This names the shapes that reach a write without any `base + SOMETHING`
# text to count -- a store into a vtable/function-pointer slot, a `game_data_addr(..) + offset` that
# destroys the 0-means-refused sentinel (a refusal on row 3 yields the address 24, which `if addr
# != 0` waves through), and the byte-patch primitives that take `(base, rva)` as separate
# arguments. It was report-only until today and printed six findings that were every one of them
# false: two were the primitives' own `fn` declarations self-matching, and four were call sites of
# primitives that gate internally. Both matcher faults are fixed, the true count is zero, and the
# RVA_ARG class now asks the question actually worth failing over -- does `patch_3byte_stub` /
# `apply_xor_ret_stub` still resolve through `resolve_game_address` -- rather than demanding four
# copies of that rule at the call sites. 1.4s.
# Positive control: deleting the resolve out of `patch_3byte_stub` turns its three call sites red
# by name while `apply_xor_ret_stub`'s stays green; swapping it for `resolve_game_address_fmt`
# stays green.
python3 "$repo_root/scripts/audit-ungated-image-writes.py" --selftest
python3 "$repo_root/scripts/audit-ungated-image-writes.py"

# Hand-built game addresses (wired 2026-10-23). The successor of the deleted
# audit-1170-gate-bypass.py and audit-1170-readiness.py: a `base + FOO_RVA` (or a
# `game_rva_for_hook` result) that reaches a call, a read, a write or a `.pdata`-only hook API must
# pass the build check first -- inline, through a resolving hook API, or behind an earlier
# `is_supported_build()` / `resolve_*` refusal in the same function that leaves before the site.
# Today's nine exceptions are in scripts/audit-ungated-game-addresses.baseline.json with the
# reason each is safe; a new site with no row, a stale row, or a row whose sinks changed fails, and
# so does a gate name that no longer reaches `is_supported_build` in er-game-base. The selftest
# plants a positive per sink and a negative per pass shape (pinned by count), plants non-gate
# names and a shadowing `game_rva` to prove the gate names are re-earned, strips
# `resolve_detour_address` out of er-hook to prove the hook APIs' licence is re-earned, and strips
# er-cel-shade's sky refusal to prove real code goes red.
python3 "$repo_root/scripts/audit-ungated-game-addresses.py" --selftest
python3 "$repo_root/scripts/audit-ungated-game-addresses.py"

# er-game-base: the shared re-entrancy latch and the bounded wait helpers. Both are load-bearing
# for whether the game survives, not for what it computes -- `wait::poll_until` is what stops an
# unbounded `yield_now` spin from starving the serializing wineserver, and `reentry::ReentryLatch`
# is what stops a crash handler that faults while describing a fault from eating 4704 bytes of
# stack per level until the thread dies unreportably (measured on ELDEN RING 1.17, 2026-08-28).
# Neither failure mode produces a compile error and neither is selectable by a bare `cargo test`,
# because `default-members` pins that to er-quickload.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-game-base --lib

# er-refill-all: the pad-chord parser, the config reload decision, and the cycle-direction rule are
# all host-buildable on purpose, so the parts that decide whether a press does the right thing are
# testable without the game. The tracker-capacity assertion lives here too -- it is the guard on a
# DLPanic that would crash the game outright.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-refill-all

# The UNEXECUTED-test gate (2026-08-31). Everything above this line is a list of crates
# somebody remembered to name. `default-members = ["crates/er-quickload"]` means a bare
# `cargo test` selects one of 64 crates, so a crate that is not named here, in
# check-rust-build.sh, or in .github/workflows/check.yml contributes nothing to the suite --
# and reports nothing while doing it. Two crates were found in that state by accident on one
# day (er-save-suppress, whose host build was broken outright, and er-build-export, 93 tests
# including the planner-decoder acceptance check); the audit that followed found 20 more.
#
# Crate-granularity bookkeeping would not have been enough. `cargo test -p er-quit-menu-core`
# prints "ok. 43 passed" over a crate with 73 tests, because 30 of them are behind
# `#[cfg(windows)]` and simply do not exist on the host -- not compiled, not listed, not
# failed. So this gate classifies every `#[test]` by the target able to run it (walking `mod`
# declarations, `include!` splices, `#[path]`, file-level `#![cfg(...)]` and the attributes on
# the function itself) and requires a runner on that target. Selftest first, so the gate is
# never trusted on its own say-so; its non-vacuity proof blinds the windows matcher and
# requires the selftest to go red.
# RE-armed 2026-09-01. The pair below was UNWIRED on 2026-08-31 because both were red against
# the committed tree while their fixes sat only in a working tree: er-build-import-runtime's
# windows-only lib, and the `#![cfg_attr(not(windows), allow(dead_code, unused_imports))]` lines
# that let four windows cdylibs compile for the host at all. Every one of those has since landed,
# so the commented-out state had become the opposite of what its own comment described -- an
# unwiring kept for a reason that no longer held, which is how 251 test functions went on being
# reported and never run. Measured at re-arming: selftest green, live gate green, and the 251
# tests the live gate named all pass. Do not comment these out again to get a red tree green;
# a gate that is only wired when it is already passing is not a gate.
python3 "$repo_root/scripts/check-test-target-coverage.py" --selftest
python3 "$repo_root/scripts/check-test-target-coverage.py" --prove-selftest-catches-regression
python3 "$repo_root/scripts/check-test-target-coverage.py"

# The shipped MOVESET table, crates/er-npc-possess/data/moveset.tbl. Two gates in one script:
# the grammar/invariant checks always run, and the full regeneration-and-diff runs only where the
# unpacked chr corpus exists. It skips loudly rather than passing quietly when it does not -- the
# corpus is game-derived and will never be in the repo, so CI can prove the table is well-formed
# and self-consistent but not that it is what the generator produces. Set ER_CHR_CORPUS_ROOT (or
# pass --root) on a machine with an extraction to get the real check.
python3 "$repo_root/scripts/check-moveset-table.py" --selftest
python3 "$repo_root/scripts/check-moveset-table.py"

# ...AND that the table actually gives creatures their attacks. The regeneration diff above proves
# the shipped file is what the generator produces; it says nothing about whether the generator is
# producing the right answer, and for a third of the roster it was not. The generator joined the
# behaviour graph against `<chr>.tae` by chr id on both sides, and 133 creatures do not own their
# TimeAct -- c4351 Godrick Knight's anibnd is a skeleton and nothing else, because the whole 435x
# family plays out of c4350.tae. Every attack those creatures can fire was denied
# `no-damage-window` and then trimmed by the in-span rule, so they shipped as twelve W_Step walk
# clips with `denied=0`, which reads as "this creature has no attacks" everywhere it is reported.
# This gate opens the TimeAct that describes each attackless creature and fails when it finds
# attack-band animations the table is not offering. Corpus-gated and skips loudly, like the above.
python3 "$repo_root/scripts/er-moveset-coverage.py" --selftest
python3 "$repo_root/scripts/er-moveset-coverage.py" --check

# Every remaining host-TESTABLE crate, in two batches. Up to this line the crates above were
# added one at a time, each by somebody who tripped over the fact that theirs had never run --
# `default-members = ["crates/er-quickload"]` means a bare `cargo test` selects one of 64
# crates, so a crate reaches a gate only by being named here. Nothing checked the naming was
# complete, and on 2026-08-31 an audit of all 64 found 20 more crates in exactly that state:
# 279 host-runnable test functions that had never executed once, in any gate, ever. The list
# is not exotic -- the storage-box refill hook, the inventory-sort defaults, the crash-logging
# core, the hotkey parser, the save-suppression core (31 tests), the TPF/FLVER/object codecs.
# All 279 passed the first time they ran, which is the good outcome and not the point: the
# point is that nothing would have said otherwise.
#
# Batched rather than one line per crate because a single cargo invocation resolves and builds
# them in parallel: measured 2.2s + 4.2s warm for the two batches, against ~20 separate
# invocations. scripts/check-test-target-coverage.py is what keeps the list complete from here.
#
# Batch 1 -- the game-adjacent shells and cores. Three of these (er-better-refills,
# er-inventory-sort, er-save-disable) did not compile for the host until the
# same day: a windows cdylib's items read as dead on Linux and `[workspace.lints.rust] warnings
# = "deny"` promotes that to a hard error, so `cargo test -p <crate>` failed outright. Fixed
# with the same crate-level `#![cfg_attr(not(windows), allow(dead_code, unused_imports))]` that
# er-save-suppress, er-seamless-bugfixes and er-armament-icons already carry.
# RE-armed 2026-09-01. Unwired on 2026-08-31 for a real reason -- er-inventory-sort's crate-level
# allow was in a working tree and in no commit, so the batch stopped at 24 deny-by-default
# dead-code errors -- and then left unwired after that lib.rs landed.
#
# `er-loading-bar` was a fourth member of both lists until b1117ce6 deleted the crate. cargo does
# not treat an unmatched `-p` as an empty selection -- it exits 101 with `package ID specification
# `er-loading-bar` did not match any packages` before compiling anything -- so the whole batch
# stopped running the moment the crate went away, and the line read as a test failure rather than
# as a name that no longer resolves.
#
# Measured 2026-09-14 after that removal: 647 tests across the fourteen crates then named below,
# all passing; er-safe-input was one of them and has since been deleted, so the count is history.
# The previous count here was 201 from 2026-09-01 and had been stale since well before the
# deletion -- er-npc-possess joined the line afterwards, and er-save-suppress alone now carries
# 406 of the total. A per-crate breakdown is deliberately not restated: it went out of date within
# days last time, and scripts/check-test-target-coverage.py is what actually keeps this list
# complete.
cargo test --manifest-path "$repo_root/Cargo.toml" \
	-p er-quickload-data -p er-build-watermark-core -p er-enemynpc-effects \
	-p er-crash-logging-core -p er-hotkey-config -p er-loading-bar-core \
	-p er-player-name-filter -p er-save-suppress \
	-p er-better-refills -p er-inventory-sort \
	-p er-loading-portrait -p er-save-disable -p er-npc-possess
# er-npc-possess joined this batch when the crate landed. Its whole point is that everything
# above the possession seam -- the TOML reader, the schema, the not-live `[target]` staging, the
# hotkey edge latches and the possession state machine -- is decidable without the game, so it
# would be exactly the kind of crate that reports nothing if it were not named here. The
# er-refill-all pad-chord tests moved into er-hotkey-config at the same time (the module was
# promoted so both DLLs share one edge detector), so that crate's count grew rather than a new
# line appearing for them.

# er-build-export -- the crate that writes the `?i=` share link, and the only one of the fifteen
# unreachable crates that was in neither batch. 50 lib tests plus 37 in five integration targets,
# so it is deliberately not `--lib`: `tests/round_trip.rs` is where the interleave that would put
# a bolt in an arrow slot gets caught, and `--lib` would compile none of it. Two of the five
# targets reach outside the checkout and skip loudly rather than fail when they cannot --
# `python3` for the repository decoder, `node` plus an npm `lzutf8@0.6.3` for the reference
# decoder -- which is why this is one more cargo line and not a row in the portability ledger.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-build-export

# Batch 2 -- the host-only asset/codec crates and the two that ran only in CI. er-soulsformats
# and er-param-inspect were named in .github/workflows/check.yml and nowhere else, so a
# developer running this script locally got a green suite over 24 tests that had not run on
# their machine; local/CI parity is the whole reason this file exists.
cargo test --manifest-path "$repo_root/Cargo.toml" \
	-p er-flver -p er-objectkit -p er-tpf -p erpx-rs -p er-shaderkit \
	-p er-soulsformats -p er-param-inspect -p er-installer -p er-config-defaults \
	-p mushroom-man-builder
# mushroom-man-builder's unit tests (archive keys, BND3/BND4, DCX, FLVER export, patch and
# rebuild, TPF layout) build their inputs in memory, so they need neither game installed. Its
# corpus tests -- the c2280 parity fingerprints and the rebuild writer's golden numbers -- read
# the two games' files from MMB_ER_CORPUS_ROOT and MMB_DSR_DIR and print a `SKIP` line when
# those are absent, so a runner passes them without asserting anything. No count is written
# here: the last one ("46") had drifted to 40 before anyone read it.
#
# er-installer is here rather than in a batch of its own because it is host-only by
# construction: the conflict rules, the picker state machine, the screen layout and the profile
# writer are all decidable without a game, a Windows target or a terminal. What its tests are
# really holding is the rule that the out-of-box selection can be loaded together -- the catalog
# gate proves that from the tables, and these prove the code that reads them agrees. Its settings
# tests hold a second rule: that editing a settings file rewrites the one key asked for and moves
# no other byte, over all 118 settings the nine mods read.
#
# er-config-defaults is beside it because it is the other half of that: two tests asserting the
# settings texts it prints are framed unambiguously and carry at least one assignment each. A
# block that came back empty would reach the installer as a mod with no settings.
#
# They run without `ER_INSTALLER_EMBED_DIR`, so this build carries no DLL payload and finishes
# in a second. The tests that touch the payload branch on whether one is present and assert the
# other half when it is not, so the suite is correct either way rather than silently covering
# one path. scripts/build-installer-release.py is what proves a release build carries all 31,
# by running `--selfcheck` against the binary it is about to ship.

# The census of every Dark Souls Remastered chrbnd that mushroom-man-builder's character table
# was chosen from. Its real run reads the DSR install and so never runs here; the selftest builds
# two chrbnds in a temp directory (zlib DCX, BND3, a two-mesh FLVER with one mesh on a weapon
# bone, a TPF, and one binder with no FLVER) and checks every column the census fills.
python3 "$repo_root/scripts/dsr-chr-census.py" --selftest
# The two things `scripts/check-er-flver.sh` covered that nothing else did (moved here 2026-08-31,
# and that script deleted). It was gate-shaped, ran nowhere, and could not have gated anywhere: it
# had `set -u` but no `set -e`, piped every command into `tail`, and ended on an unconditional
# `echo "===== DONE ====="`, so it exited 0 whether its `cargo test` passed or failed -- its
# `EXIT_TEST=0` lines were printed text nobody read. The test half is already covered by the
# invocation above; these two compiles were not. `er-flver`'s `wgpu` feature gates a whole
# rendering path the default feature set never builds, and `er-shader-viewer` was referenced by
# nothing in check.sh or check-rust-build.sh at all. 0.9s for the pair once warm.
cargo check --manifest-path "$repo_root/Cargo.toml" -p er-flver --features wgpu
cargo check --manifest-path "$repo_root/Cargo.toml" -p er-shader-viewer

# Host-target compile of the product crate and its whole host dependency graph. Everything else
# in this file compiles the DLL crates for x86_64-pc-windows-msvc, where the windows-only game
# bindings always resolve -- so a `use windows::...` / `use eldenring::...` written without a
# `#[cfg(windows)]` gate is invisible to every gate here while breaking a plain host
# `cargo test`. er-title-flow shipped exactly that: 31 unresolved-import errors on the host
# (measured 2026-08-23), and the cost was misdirection -- an agent or human reaching for a host
# `cargo test` saw a wall of errors that looked like their own change.
#
# `-p er-quickload --lib` is the reproducer itself: the crate's host build is a single stub fn,
# so this compiles nothing but the dependency graph, which is the surface that rots.
# `-p er-title-flow --lib` additionally runs boot_hold's predicates -- the crate's only
# host-portable logic, and untestable at all until the gates landed.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-quickload -p er-title-flow --lib

# ...and the crate's one integration test, which `--lib` above deliberately does not reach. It is
# named explicitly rather than by widening that line, because the narrow compile surface is the
# whole point of `--lib` there.
#
# `no_message_box_is_answered` pins a DELETION: this crate may capture a `CS::MessageBoxDialog`
# and read its fields, and may never press a button on one. A deletion cannot be proven by a run
# -- nothing happens, and nothing happening is what every broken build also looks like -- so the
# proof is a source scan, which needs no game and no windows target. It went in with the deletion
# and reached no gate until scripts/check-test-target-coverage.py reported it as a test target
# nothing executes.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-quickload \
	--test no_message_box_is_answered

# A shell whose host-portable logic sits deliberately outside its `#[cfg(windows)]` tree, so it can
# be decided without the game. It was named nowhere until 2026-09-11, and
# `default-members = ["crates/er-quickload"]` means a bare `cargo test` never selects it.
#
#   er-input-harness  6 lib tests over the title-scan predicates the boot drive waits on.
#
# `er-quit-rows` was the other half of this line and went with the package on 2026-09-20. Its 19
# host-portable tests covered the menu-window install decision, the `05_010_ProfileSelect` chrome
# gate and which title window a switch may ask to close; the first is answered by
# `er-quickload`'s own `menu_window_run_gate.rs` tests, and the last two moved into
# `er-quit-menu-core` with the code. Its `tests/no_message_box_is_answered.rs` exists on the
# product too and runs on the line above.
cargo test --manifest-path "$repo_root/Cargo.toml" -p er-input-harness

# Rust format + Windows-target build of the injectable DLL (cross-compiled from Linux via
# cargo-xwin). A real build (not just `cargo check`) so codegen/link regressions -- including
# any pre-existing rust breakage -- are caught here, producing the linked er_quickload.dll.
# The linking gate above is only as good as its list. `check-rust-build.sh` carries an
# `me3_shells` array of every ME3-loadable cdylib and links each one, but that array was kept
# correct by a comment saying "keep this list in sync" -- so adding a new DLL crate would leave
# the suite green while nothing ever linked it, which is the same hole the array closed, one
# level up. This makes the list's completeness executable.
python3 "$repo_root/scripts/check-me3-shell-coverage.py" --selftest
python3 "$repo_root/scripts/check-me3-shell-coverage.py"

# Knowing every shell exists is not knowing which of them can share a process. Several pairs
# corrupt each other -- two MinHook instances on one prologue, two D3D12 Present compositors,
# a harness that drives input every frame -- and that knowledge used to live only as prose in
# a hand-written ~/Elden/*.me3. scripts/er-dll-closure.py now reads it as data to decide what a
# generated profile may load, so the table must stay complete: a new cdylib that nobody has
# classified is exactly the one a dependency-closure walk auto-includes. The same file also
# carries the two consent answers -- `[opt_in_only]` withholds a shell until the launch names it,
# `[always]` loads one into every launch without being named -- and this gate refuses a package
# that claims both, or that claims to be unconditional without having been found compatible.
python3 "$repo_root/scripts/check-me3-dll-conflicts.py" --selftest
python3 "$repo_root/scripts/check-me3-dll-conflicts.py"

# Asking for the derived 05_010_ProfileSelect movie and saying whether you earn it are two calls,
# and on 2026-09-19 a shell made the first without the second for a day. `er-save-game-row` hand
# rolls its arm instead of going through `arm_standalone`, which is where the latch's only caller
# lives, so its destination browser opened in the game's own character presentation -- no drive
# strip, no path bar -- while both halves built clean and the DLL logged the refusal in words
# nobody was reading. Confirmed against that revision: this gate exits 1 on dcffc4af's tree.
python3 "$repo_root/scripts/check-profile-select-chrome-answered.py" --selftest
python3 "$repo_root/scripts/check-profile-select-chrome-answered.py"

# The same coverage question, asked of the file that gives each shell a name a player can read.
# A cdylib with no catalog entry is shipped and unreachable: the installer builds its rows from
# that file and nothing else. The gate also proves the out-of-box selection is conflict-free,
# which is the one failure a picker has no excuse for -- a first profile that cannot load.
# Both catalog gates, the conflict gate, er-dll-closure, the installer generator and the release
# builder take the shipped list from me3_dll_list; its selftest proves the three views of that
# list agree with the parsed `me3_shells` array.
python3 "$repo_root/scripts/me3-dll-list.py" --selftest
python3 "$repo_root/scripts/check-me3-dll-catalog.py" --selftest
python3 "$repo_root/scripts/check-me3-dll-catalog.py"

# ...and the one class of conflict the table cannot notice arriving: two shells that arm the
# Quit tab and offer the same flow. `row_registry` merges the row table across DLLs, but each
# cdylib links its own copy of the core's statics, so the loser's flow latch is invisible to the
# winner's hook and a row looks armed while doing the wrong thing. This re-derives which shells
# arm and which flows they supply from source, so a new shell, or a new flow on an existing one,
# cannot land without being classified.
python3 "$repo_root/scripts/check-quit-row-flow-overlap.py" --selftest
python3 "$repo_root/scripts/check-quit-row-flow-overlap.py"

# The comparison that says a Mushroom Man package is unchanged. The manifests it compares come
# from `mushroom-man-builder hash-package`, which needs the game's Oodle and so runs under wine,
# never here; what runs here is the comparison itself, over synthetic manifests: a moved entry, a
# repack, an added or missing file, an exception that covers it and one that matches nothing.
python3 "$repo_root/scripts/mushroom-package-manifest.py" --selftest

# ...and that the Rust the installer actually links still says what those two tables say. The
# catalog is compiled in rather than parsed at runtime, so drift here is an installer shipping
# a mod list from whenever it was last generated.
python3 "$repo_root/scripts/gen-installer-catalog.py" --selftest
python3 "$repo_root/scripts/gen-installer-catalog.py" --check

# ...and the settings the installer offers during that install, which are read out of each mod
# DLL's own boilerplate rather than written down a second time. Drift here is worse than a stale
# mod list: the walkthrough would tell a player what their game is configured to while naming a
# default that mod stopped shipping. The selftest covers the parser on fixtures; --check proves
# the linked Rust still matches the nine files as they stand.
python3 "$repo_root/scripts/gen-installer-settings.py" --selftest
python3 "$repo_root/scripts/gen-installer-settings.py" --check

# ...and the R3 weapon boards, one per weapon, generated from the mechanics scripts. A full
# regeneration is hours of build optimizer, so the check compares inputs instead of output: every
# source and data file the generation opened, by sha256, and the body against its own recorded
# hash. The selftest holds the text rules to the hand-written Misericorde board.
#
# Stale boards block only a diff that touches what ships them: crates/er-r3-view/** or the
# generator itself (user, 2026-10-21: "decouple the board so we don't need to constantly rebuild
# it with other crate updates"). Any other diff, a mechanics-script edit included, gets one line
# naming how many inputs changed and the regeneration command, and passes. The rule and its
# selftest live in scripts/check-stages.py (BLOCKING_SCOPES); --strict blocks regardless.
python3 "$repo_root/scripts/gen-r3-weapon-boards.py" --selftest
python3 "$repo_root/scripts/check-r3-weapon-boards.py" --selftest
python3 "$repo_root/scripts/check-r3-weapon-boards.py"

# The planner's own item spellings, which the loadout uploader resolves every name against before
# it uploads (the stored name is the icon URL, and `Misericorde` has no full-size icon). Offline:
# the selftest parses a fixture of the bundle's item literals, it does not fetch the site.
python3 "$repo_root/scripts/planner-item-names.py" --selftest
# The build planner API client the planner-* scripts share: login-code decoding, auth headers, and
# the requests it would send, with urlopen replaced by a recorder so nothing leaves the machine.
python3 "$repo_root/scripts/planner_api.py" --selftest

# The mushroom-man-builder fit probe, which scores a builder export against the gates the
# approved c2280 build sets. The selftest builds its FLVERs, export directory and skeleton in
# memory and reads no game file; scoring a real export needs both games and runs by hand.
python3 "$repo_root/scripts/dsr-er-fit-probe.py" --selftest

# The release packager's refusal list, proven to refuse rather than assumed to. It is what
# stands between a download and someone else's `ersc.dll` or a user's save being in it, and a
# deny list nobody exercises is a deny list that stopped matching years ago.
python3 "$repo_root/scripts/build-installer-release.py" --selftest

# The release page's per-DLL staging and its use-case table: a DLL with no catalog category would
# drop out of the table, and one with no provenance sidecar would publish untied to its source.
python3 "$repo_root/scripts/release-assets.py" --selftest

# ...and the table only helps if it still matches the code. This scans every cdylib for the hook
# targets it claims and fails on any address two of them claim without a [[conflict]] or [[shared]]
# row -- then proves each [[shared]] row's mechanism, so neither side can quietly revert to a
# private MinHook instance. That reversion is the failure this pair of gates exists for: two
# instances on one prologue overwrite each other's trampolines, the loser reports installed and
# never runs, nothing crashes, and the feature merely looks unimplemented. It cost a full day on
# 2026-08-23 before an A/B against a one-DLL profile named it.
python3 "$repo_root/scripts/check-shared-hook-rvas.py" --selftest
python3 "$repo_root/scripts/check-shared-hook-rvas.py"

# Sharing one MinHook instance is only half of sharing a prologue; the other half is that every
# handler on it agrees with the dispatcher about the ABI. The union dispatchers forward integer
# registers only and at a fixed width, so a handler declaring a float gets `xmm1` from nowhere,
# and a handler declaring fewer arguments than its dispatcher cannot forward the ones it never
# received -- which matters because its `orig` slot holds the next handler as often as it holds
# the game trampoline. Both had shipped: `TitleTopDialog::update` and
# `CS::FeSystemAnnounceView::Update` are float targets that reached the union through a helper
# that took `*mut c_void` and transmuted, so the type checker never saw the declaration it would
# have refused. That erasure is why this is a source gate rather than a compile error.
python3 "$repo_root/scripts/check-union-hook-abi.py" --selftest
python3 "$repo_root/scripts/check-union-hook-abi.py"

# The branch-launch pipeline. Each stage refuses rather than guessing, and each carries its own
# selftest for the refusal it exists to make -- a stale DLL, an unrankable conflict, a save with
# no decoded identity, a block printed without the DLL's testimony.
python3 "$repo_root/scripts/er_run_lib.py"
python3 "$repo_root/scripts/er-dll-closure.py" --selftest
# ...and the selection built on that walk: which gate work a diff can invalidate. Its selftest
# is the anti-drift half -- it re-derives, from the build scripts and from this file, that no
# path it waves through is a build input and that no gate here compiles without being declared.
python3 "$repo_root/scripts/er-change-scope.py" --selftest
python3 "$repo_root/scripts/er-dll-provenance.py" --selftest
# (The launch-time half of that pair, `er-dll-freshness.sh --selftest`, would sit here with its
# siblings but CANNOT: it needs a linked DLL to exist. It runs after check-rust-build.sh below.)
python3 "$repo_root/scripts/er-pick-save.py" --selftest
python3 "$repo_root/scripts/er-gen-me3-profile.py" --selftest
python3 "$repo_root/scripts/er-run-reaper.py" --selftest
python3 "$repo_root/scripts/er-run-branch.py" --selftest
# Reads the natives list out of every staged run's me3-launcher.log, so "was that DLL actually in
# the process on the day I tested it" is answerable after the DLL's own log has been rotated away.
# Only the selftest runs here: the bare form reports on this machine's run cache, which CI has none
# of, and an empty report is not a repo defect.
python3 "$repo_root/scripts/er-run-natives-history.py" --selftest

# Scoring a DLL by launching it alone. Its verdict is the husk oracle -- thread count and CPU
# burn, not a pid existing -- and its selftest drives every branch of that classification,
# including the two-thread husk that a naive check calls a pass. It launches nothing.
python3 "$repo_root/scripts/er-release-bisect.py" --selftest

# Product D3 contract: the customized quit menu is an rlib dependency inside the one shipped
# er_quickload.dll. Its standalone DLL remains an explicitly-built harness and must never leak into
# the default build, staged product payload, or required ME3 native list.
python3 "$repo_root/scripts/check-single-dll-product-contract.py" --selftest
python3 "$repo_root/scripts/check-single-dll-product-contract.py"

# A Cargo feature nothing names gates nothing. `default` was trimmed to four features on
# 2026-09-11, the DLL was rebuilt and relaunched, and the observed result was "that seemed to have
# no effect" -- five of the six features named zero lines between them, so turning them off could
# not remove anything. This holds a per-feature count that may only move when the baseline moves
# with it, and lists the features that still gate nothing along with what is in the way.
python3 "$repo_root/scripts/check-feature-gates-bite.py" --selftest
python3 "$repo_root/scripts/check-feature-gates-bite.py"

# ...and a runtime gate whose body is a literal is the same defect one layer down. On 2026-09-12
# `title_05_000_strip_default_enabled` was a `-> bool { false }` under twenty-two lines of doc
# explaining why it was off, keeping a movie strip, its cache, its swap function, eight counters
# and eight oracle fields alive behind a branch that could never be taken. The feature was deleted;
# this stops the population growing while the recorded ones are worked down.
python3 "$repo_root/scripts/check-constant-feature-gates.py" --selftest
python3 "$repo_root/scripts/check-constant-feature-gates.py"

# ...and the configuration those gates describe has to keep compiling, or the counts above become
# a record of attributes nobody builds. This is the trim the rows came off for: the autoload, the
# loading cover, the portraits and the menu trace, with no cloned rows. The save picker used to be
# named here too; it was a feature that gated nothing and was deleted on 2026-09-19, and the
# picker's own code is in this build either way.
cargo xwin check --manifest-path "$repo_root/Cargo.toml" -p er-quickload \
  --target x86_64-pc-windows-msvc --no-default-features \
  --features autoload,loading-cover,portrait,menu-trace

# ...and the other direction, which is the one an installer sells: the System>Quit rows with no
# boot autoload behind them. It did not build until 2026-09-13 -- the safe-input confirm driver
# compiled unconditionally and named six functions that live behind `menu-trace`, so the only
# configurations that had ever been built were the ones carrying the autoload. `menu-trace` is
# named here because it is not separable yet; see the feature's comment in the crate manifest.
cargo xwin check --manifest-path "$repo_root/Cargo.toml" -p er-quickload \
  --target x86_64-pc-windows-msvc --no-default-features \
  --features quit-rows,menu-trace

bash "$repo_root/scripts/check-rust-build.sh"

# The launch-time freshness gate, shared by five launch scripts as `require_fresh_dlls`. Its
# selftest was written and left unwired, which is the same decorative green the gates above exist
# to refuse. Positive-controlled 2026-08-31 rather than taken on trust: disabling the refusal, and
# silently skipping an artifact name the workspace does not build, each turn it red; so does making
# er-dll-provenance's `verify` always agree or its source hash a constant.
#
# It lives here, below the link, and not with the other launch-pipeline selftests ~20 lines above,
# because it needs a real linked DLL: the provenance record it exercises fingerprints the artifact's
# code section, so it parses a PE header and a placeholder file raises instead of standing in.
# Measured 2026-09-01 in a fresh agent worktree with an empty target/ -- it went red with "no built
# DLL at .../er_crash_logging.dll" while the change under test was fine, which is a gate teaching
# people to read past it. Above the link this step is a property of the checkout, not of the code.
bash "$repo_root/scripts/er-dll-freshness.sh" --selftest

# The linked er_cel_shade.dll imports neither dxcompiler.dll nor dxil.dll (see the selftest's
# step above): read off the import and delay-load tables of the DLL check-rust-build.sh just made.
python3 "$repo_root/scripts/check-dll-imports.py"

# Does the committed state compile -- not "does my working tree compile", which is the only
# question every gate above this one, this file included, is able to ask. A pathspec commit is
# the exact mechanism by which a consumer lands without its PRODUCER: the new caller is named on
# the command line, the crate or function it calls is not, and the author's checkout still holds
# the producer, so it compiles for them and for every gate that builds their tree. Measured on
# this branch 2026-08-31 -- 15b32ab0 and 11af0c60 were both that shape, `origin` did not compile
# for hours, a dozen agents built on top of it, and a210af7f had to land an 18-file compile
# closure to make it green again. This type-checks a git worktree pinned to the commit under
# test, so an uncommitted producer is invisible to it, which is the whole point. The selftest is
# two-sided: the two historical failures must go red and head must go green, because a gate
# wedged red is as useless as one wedged green.
# RE-armed and green: the E0533 that broke head while this file was being landed (`er_save_redirect::
# SaveSourceRejection::Unreadable` became a struct variant, its er-quickload and er-save-picker
# consumers landed still matching it as a unit variant) was fixed in 21ec2296. That was the third
# consumer-without-producer commit on this branch in one day, and it is why this line exists.
# scripts/hooks/pre-push runs the same script on every pushed tip; this catches it a commit earlier.
bash "$repo_root/scripts/check-committed-compiles.sh" --selftest
bash "$repo_root/scripts/check-committed-compiles.sh"

# ...and whether any of this runs on a commit at all. This clone's core.hooksPath was the
# absolute pre-rename path left behind by 39a919e0, so for a while no hook ran -- not the
# main-push guard, not this suite -- and nothing said so, because a hook git cannot find
# is indistinguishable from a hook that passed. That is this suite's own defect applied to the
# gates themselves. It asserts the value is set, that it resolves to a real directory holding an
# executable pre-push, and that it is RELATIVE: an absolute path is correct right up until the
# checkout is renamed, and then it is silently wrong.
bash "$repo_root/scripts/check-git-hooks-installed.sh" --selftest
bash "$repo_root/scripts/check-git-hooks-installed.sh"

# ...and whether the pre-commit format check judges the staged files and only those. It ran
# `cargo fmt --all -- --check` over the working tree, so another session's untracked crate blocked
# every unrelated commit (2026-10-02). This drives the real hook in a throwaway repository.
python3 "$repo_root/scripts/test-precommit-fmt-scope.py"

# ...and whether the gate damages the checkout it is gating. It did, twice on 2026-08-31, from a
# push made in a linked worktree: git exports GIT_DIR to a linked worktree's hooks (but not to a
# main checkout's -- scripts/measure-git-hook-env.sh measures both, which is why this looked
# unreachable for a day), `git -C <fixture>` does not override it, and the fixture commands landed
# on the shared config -- core.bare = true, core.hooksPath gone, a push through the hole. The
# offending script now scrubs its environment; scripts/check-gate-config-guard.sh catches the
# class for this whole suite, and this proves it still fires in both directions.
bash "$repo_root/scripts/test-check-config-guard.sh"


# Dead/unused code in the save-disable DLL, on its shipping target. Scoped to that one
# crate on purpose: the repo builds with a global `-Awarnings`, so this is the narrow
# place where warning-freedom is both achievable today and load-bearing -- the crate's
# whole job is to stop saves, and two dead helpers already survived a refactor unseen.
#
# The audit's own cargo call is capped at 25s, which a warm tree meets in about 2s and a cold one
# does not: on a 4-core runner with no cache the cross-compile of these two crates and their path
# dependencies ran past the cap (CI run 37249825276). That is a deadlock rather than a slow
# job, because rust-cache saves only on a green stage, so a stage that is red for want of a cache
# never writes one. So the compile happens here first, uncapped like every other toolchain step,
# and the audit then re-lints only the crate it is auditing. Check mode, because the audit runs
# `cargo xwin rustc --profile check`: a check warm-up and a check-profile audit share units, while
# a build warm-up and that audit share nothing. Being a `cargo xwin` step, this and the audit
# belong to the `cargo-build` stage, the one whose job installs cargo-xwin and caches the Windows
# target.
cargo xwin check --manifest-path "$repo_root/Cargo.toml" -p er-save-disable -p er-save-suppress \
  --target x86_64-pc-windows-msvc
python3 "$repo_root/scripts/check-save-disable-warnings.py"

# Reached only when every step above has run. The exit trap reads this to tell a completed
# suite apart from one that stopped early -- the difference between a real verdict and silence.
_check_reached_end=1
