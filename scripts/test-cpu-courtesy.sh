#!/usr/bin/env bash
# Prove scripts/lib/cpu-courtesy.sh binds: each lever is observed where it is consumed (children
# read the job vars, a Python pool reads the affinity mask, `chrt -p` in a child reads the policy).
#
# SCHED_IDLE is expected only when the probe proves `chrt -i` is grantable on this host (a runner
# may lack or refuse it). Every number is derived from the live machine: a GitHub runner has 2-4
# cores.
set -uo pipefail

repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root" || exit 1

fail=0
ok()  { printf '  ok    %s\n' "$1"; }
bad() { printf '  FAIL  %s\n' "$1" >&2; fail=1; }
check() { # check <label> <expected> <actual>
	if [[ "$2" == "$3" ]]; then ok "$1 = $3"; else bad "$1: expected $2, got $3"; fi
}

cores=$(nproc 2>/dev/null || echo 4)
# A cap this run can actually be granted: at least 1, never more than the machine has.
small=2; ((cores < 2)) && small=1

# One scrubbed subshell per scenario: check.sh has already exported the caps before this runs, and
# renice and the mask are one-way and inherited.
probe() { # probe <env assignments...> -- prints "nice jobs sweep pyaffinity sched settable"
	# shellcheck disable=SC2016  # the $-expansions belong to the inner shell, deliberately
	env -u SWEEP_JOBS -u CARGO_BUILD_JOBS -u ER_CPU_COURTESY_APPLIED \
		-u ER_BUILD_JOBS -u ER_JOB_DIVISOR -u ER_NICE_FLOOR -u ER_SCHED_IDLE "$@" bash -c '
		set -euo pipefail
		. scripts/lib/cpu-courtesy.sh
		cpu_courtesy selftest 2>/dev/null
		sched=$(chrt -p $$ 2>/dev/null | sed -n "s/.*scheduling policy: //p")
		# Re-attempt the idempotent call cpu_courtesy made: can this host grant it at all?
		if command -v chrt >/dev/null 2>&1 && chrt -i -p 0 $$ >/dev/null 2>&1; then
			settable=1
		else
			settable=0
		fi
		printf "%s %s %s %s %s %s\n" \
			"$(nice)" "$CARGO_BUILD_JOBS" "$SWEEP_JOBS" \
			"$(python3 -c "import os; print(len(os.sched_getaffinity(0)))")" \
			"${sched:-none}" "$settable"
	'
}

echo "[test-cpu-courtesy] host reports $cores cores"

echo "explicit cap (ER_BUILD_JOBS=$small):"
read -r _ n_jobs n_sweep n_aff _ < <(probe "ER_BUILD_JOBS=$small")
check "CARGO_BUILD_JOBS" "$small" "$n_jobs"
check "SWEEP_JOBS"       "$small" "$n_sweep"
# A pool with no env knob sizes itself from the affinity mask.
check "python affinity"  "$small" "$n_aff"

echo "derived cap (half the machine):"
want=$((cores / 2)); ((want < 1)) && want=1
read -r d_nice d_jobs _ d_aff _ < <(probe ER_JOB_DIVISOR=2)
check "CARGO_BUILD_JOBS" "$want" "$d_jobs"
check "python affinity"  "$want" "$d_aff"

echo "priority floor (best-effort by construction -- see below):"
# A nice value cannot be asserted here: ananicy-cpp re-nices every `bash` to -4 every 15 s. What
# cpu_courtesy guarantees is one-way movement: the floor was reached, or something privileged
# moved it.
floor_ok=0
[[ "$d_nice" -ge 10 ]] && floor_ok=1
# What a fresh child inherits: below the floor, the probe must at least not be below this.
inherited_nice=$(nice)
if ((floor_ok)); then
	ok "nice $d_nice >= floor 10"
elif [[ "$d_nice" -ge "$inherited_nice" ]]; then
	ok "nice $d_nice was reverted below the floor by a privileged daemon, but never lowered by us (inherited $inherited_nice)"
else
	bad "cpu_courtesy LOWERED priority: $inherited_nice -> $d_nice, which it must never do"
fi
read -r h_nice _ _ _ _ _ < <(probe ER_NICE_FLOOR=3)
if [[ "$h_nice" -ge 3 || "$h_nice" -ge "$inherited_nice" ]]; then
	ok "ER_NICE_FLOOR=3 honoured or externally reverted (got $h_nice)"
else
	bad "ER_NICE_FLOOR ignored and priority lowered: $h_nice"
fi

echo "sched-idle lever (survives an ananicy-cpp-style renice reversion; see scripts/lib/cpu-courtesy.sh):"
read -r _ _ _ _ i_sched i_settable < <(probe)
if [[ "$i_settable" == "1" ]]; then
	# The probe proved the host can grant it, so a mismatch is a regression.
	check "sched policy (ER_SCHED_IDLE=1 default)" "SCHED_IDLE" "$i_sched"
else
	ok "chrt is absent or refused here -- sched-idle is a documented best-effort no-op, nothing to assert"
fi
# The opt-out leaves the policy as inherited, not SCHED_OTHER: under check.sh this shell is
# already SCHED_IDLE, and leaving it needs CAP_SYS_NICE.
inherited_sched=$(chrt -p $$ 2>/dev/null | sed -n 's/.*scheduling policy: //p')
read -r _ _ _ _ o_sched _ < <(probe ER_SCHED_IDLE=0)
if [[ -z "$inherited_sched" ]]; then
	ok "chrt cannot report this shell's policy -- nothing to compare the opt-out against"
else
	check "ER_SCHED_IDLE=0 leaves the policy as inherited" "$inherited_sched" "$o_sched"
fi

echo "nesting does not ratchet the cap:"
# A nested cpu_courtesy must not halve the cap again (nproc reports the affinity mask); compared
# against the outer call's own result.
# shellcheck disable=SC2016  # the $-expansions belong to the inner shell, deliberately
nested=$(env -u SWEEP_JOBS -u CARGO_BUILD_JOBS -u ER_CPU_COURTESY_APPLIED bash -c '
	set -euo pipefail
	. scripts/lib/cpu-courtesy.sh
	cpu_courtesy outer 2>/dev/null
	before="$CARGO_BUILD_JOBS $SWEEP_JOBS $(python3 -c "import os; print(len(os.sched_getaffinity(0)))")"
	unset ER_BUILD_JOBS ER_JOB_DIVISOR   # a nested script has no idea what the outer one chose
	cpu_courtesy inner 2>/dev/null
	after="$CARGO_BUILD_JOBS $SWEEP_JOBS $(python3 -c "import os; print(len(os.sched_getaffinity(0)))")"
	printf "%s|%s\n" "$before" "$after"
')
check "jobs/sweep/affinity unchanged by a nested call" "${nested%%|*}" "${nested##*|}"

echo "caller's environment wins:"
read -r _ _ s_sweep _ _ _ < <(probe "ER_BUILD_JOBS=$cores" SWEEP_JOBS=1)
check "SWEEP_JOBS honoured when preset" 1 "$s_sweep"

if [[ $fail -eq 0 ]]; then
	echo "[test-cpu-courtesy] passed"
else
	echo "[test-cpu-courtesy] FAILED" >&2
fi
exit "$fail"
