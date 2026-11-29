# shellcheck shell=bash
# Make a long build or gate yield to the human at the keyboard. Sourced, never executed.
#
# The agent harness runs its shells at nice -4, inherited by every gate and rustc, which starved
# the desktop at load 34 on 16 cores (measured 2026-09-06). So these scripts yield at startup
# whatever they inherited, rather than relying on a caller's wrapper.
#
# Four levers, none enough alone:
#   * renice to ER_NICE_FLOOR. Only ever upward, which needs no privilege.
#   * CARGO_BUILD_JOBS, SWEEP_JOBS and the affinity mask cap how many cores are contended, a
#     fraction of the machine rather than `nproc - 1`.
#   * idle-class IO.
#   * `chrt -i` (SCHED_IDLE). On this CachyOS box `ananicy-cpp` (`check_freq = 15`) classifies
#     every `bash` as `Doc-View` (`/etc/ananicy.d/bash.rules`) and re-pins it to nice -4 every ~15 s;
#     measured on one pid: nice 10 + SCHED_IDLE at t=0, nice -4 + SCHED_IDLE at t=20s. That type
#     has no `sched` key, so the policy survives.

# 10 rather than 19, so a build still progresses on an idle machine.
: "${ER_NICE_FLOOR:=10}"

# Divisor of the core count a build may take.
: "${ER_JOB_DIVISOR:=2}"

# 0 for a CI runner or a machine nobody is sitting at.
: "${ER_SCHED_IDLE:=1}"

# The core count, or 4 when it cannot be read.
er_cpu_count() {
	local count
	count=$(nproc 2>/dev/null) || count=""
	[[ "$count" =~ ^[0-9]+$ && "$count" -gt 0 ]] || count=4
	printf '%s' "$count"
}

# Never below 1; `ER_BUILD_JOBS` overrides outright.
er_job_cap() {
	if [[ -n "${ER_BUILD_JOBS:-}" ]]; then
		printf '%s' "$ER_BUILD_JOBS"
		return
	fi
	local cores cap
	cores=$(er_cpu_count)
	cap=$((cores / ER_JOB_DIVISOR))
	((cap < 1)) && cap=1
	printf '%s' "$cap"
}

# Yield the CPU, cap the parallelism, and print one line saying so. `$1` names the caller in it.
# Every step is best-effort: a refusal leaves the inherited priority, never fails the build.
cpu_courtesy() {
	local who="${1:-build}" current floor cap

	# Idempotent: `nproc` reports the affinity mask, so a nested call would halve the cap again.
	# Children inherit nice and the mask, so re-entry is a no-op.
	if [[ -n "${ER_CPU_COURTESY_APPLIED:-}" ]]; then
		echo "[$who] cpu courtesy: already applied by $ER_CPU_COURTESY_APPLIED (nice $(nice), jobs ${CARGO_BUILD_JOBS:-?})" >&2
		return 0
	fi

	floor="$ER_NICE_FLOOR"
	# Read before masking, so the banner reports the real core count.
	local cores
	cores=$(er_cpu_count)
	cap=$(er_job_cap)
	export ER_CPU_COURTESY_APPLIED="$who"

	# Exported, not `-j`, so every nested cargo sees it.
	export CARGO_BUILD_JOBS="$cap"

	# Python worker pools: at nice 19 `scripts/check-moveset-table.py` still held 81.4% of 16
	# cores, one worker per core (measured 2026-09-06).
	export SWEEP_JOBS="${SWEEP_JOBS:-$cap}"

	# The affinity mask caps every pool without a knob too (`nproc` and Python's pool sizing
	# follow it).
	if command -v taskset >/dev/null 2>&1; then
		taskset -cp "0-$((cap - 1))" $$ >/dev/null 2>&1 || true
	fi

	current=$( (nice) 2>/dev/null || echo 0)
	[[ "$current" =~ ^-?[0-9]+$ ]] || current=0
	if ((current < floor)); then
		# `$$`: children inherit.
		renice -n "$floor" -p $$ >/dev/null 2>&1 || true
	fi

	command -v ionice >/dev/null 2>&1 && ionice -c 3 -p $$ >/dev/null 2>&1 || true

	# The renice is reversed within seconds here (see the header); the policy is not.
	local sched=""
	if [[ "$ER_SCHED_IDLE" != "0" ]] && command -v chrt >/dev/null 2>&1; then
		chrt -i -p 0 $$ >/dev/null 2>&1 || true
	fi
	command -v chrt >/dev/null 2>&1 && sched=$(chrt -p $$ 2>/dev/null | sed -n 's/.*scheduling policy: //p')

	echo "[$who] cpu courtesy: nice $current -> $(nice), CARGO_BUILD_JOBS=$cap of $cores cores, SWEEP_JOBS=$SWEEP_JOBS, sched=${sched:-unknown}" >&2
	echo "[$who]   override with ER_BUILD_JOBS=<n> ER_NICE_FLOOR=<n> ER_SCHED_IDLE=0; see scripts/lib/cpu-courtesy.sh" >&2
}
