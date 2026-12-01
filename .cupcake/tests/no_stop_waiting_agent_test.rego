# OPA unit tests for no_stop_waiting_agent. Run with:
#   opa test .cupcake/policies/claude/no_stop_waiting_agent.rego \
#     .cupcake/tests/no_stop_waiting_agent_test.rego
package cupcake.policies.claude.no_stop_waiting_agent_test

import rego.v1

import data.cupcake.policies.claude.no_stop_waiting_agent as guard

waiting_line := concat("", [
	"STOPTARGET|kind=agent|id=abce87a3bda959d98|state=waiting|owner=main|override=0|question=0",
	"|description=Strip losing rules, merge dnok, test",
	"|prompt=My largest concern is that every time I correct you, you fix the issue",
])

incident_question := "So the subagent I see you left open and the shell that are still running are needed?"

# The two TaskStops of 2026-11-28, as the signal prints them for the transcript up to each call.
incident_agent_line := concat("", [
	"STOPTARGET|kind=agent|id=a21ecbf56f657ca3d|state=waiting|owner=main|override=0|question=1",
	"|description=Extend ask-without-receiver to GitHub asks|prompt=", incident_question,
])

incident_shell_line := concat("", [
	"STOPTARGET|kind=shell|id=bguy2od6u|state=shell|owner=a21ecbf56f657ca3d|override=0|question=1",
	"|description=Wait for the stop-guard suite to print its verdict|prompt=", incident_question,
])

running_line := concat("", [
	"STOPTARGET|kind=agent|id=ac34f26adeea54127|state=running|owner=main|override=0|question=0",
	"|description=Fix wall-of-text count of reply line|prompt=keep going",
])

stop_event(sig) := {
	"hook_event_name": "PreToolUse",
	"tool_name": "TaskStop",
	"tool_input": {"task_id": "abce87a3bda959d98"},
	"signals": {"task_stop_waiting_agent": sig},
}

rule_ids(denials) := {d.rule_id | some d in denials}

test_deny_stop_of_waiting_agent if {
	denials := guard.deny with input as stop_event(waiting_line)
	"ER-EFFECTS-NO-STOP-WAITING-AGENT" in rule_ids(denials)
}

test_reason_says_not_finished_work_dies_and_finished_notification if {
	denials := guard.deny with input as stop_event(waiting_line)
	some d in denials
	contains(d.reason, "abce87a3bda959d98")
	contains(d.reason, "Strip losing rules, merge dnok, test")
	contains(d.reason, "is not finished")
	contains(d.reason, "kills that work")
	contains(d.reason, "notify \"finished\"")
	not contains(d.reason, "asks a question")
}

test_deny_stop_of_waiting_agent_the_user_asked_about if {
	denials := guard.deny with input as stop_event(incident_agent_line)
	some d in denials
	d.rule_id == "ER-EFFECTS-NO-STOP-WAITING-AGENT"
	contains(d.reason, "asks a question")
	contains(d.reason, "Answer the question and stop there")
	contains(d.reason, incident_question)
	contains(d.reason, "Nobody asked you to stop both")
	contains(d.reason, "a21ecbf56f657ca3d")
}

test_deny_stop_of_subagent_shell_the_user_asked_about if {
	denials := guard.deny with input as stop_event(incident_shell_line)
	some d in denials
	d.rule_id == "ER-EFFECTS-NO-STOP-WAITING-AGENT"
	contains(d.reason, "Answer the question and stop there")
	contains(d.reason, "Shell bguy2od6u")
	contains(d.reason, "started by subagent a21ecbf56f657ca3d")
	not contains(d.reason, "is not finished")
}

test_deny_stop_of_running_agent if {
	denials := guard.deny with input as stop_event(running_line)
	some d in denials
	contains(d.reason, "is still running")
	not contains(d.reason, "asks a question")
}

test_deny_with_trailing_newline_and_object_signal if {
	denials := guard.deny with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "TaskStop",
		"signals": {"task_stop_waiting_agent": {"output": concat("", [waiting_line, "\n"]), "exit_code": 0}},
	}
	"ER-EFFECTS-NO-STOP-WAITING-AGENT" in rule_ids(denials)
}

test_deny_without_description if {
	denials := guard.deny with input as stop_event("STOPTARGET|kind=agent|id=abce87a3bda959d98|state=waiting|override=0")
	"ER-EFFECTS-NO-STOP-WAITING-AGENT" in rule_ids(denials)
}

test_allow_when_user_overrides if {
	sig := replace(waiting_line, "override=0", "override=1")
	count(guard.deny) == 0 with input as stop_event(sig)
}

test_allow_shell_when_user_overrides if {
	sig := replace(incident_shell_line, "override=0", "override=1")
	count(guard.deny) == 0 with input as stop_event(sig)
}

test_allow_on_empty_signal if {
	count(guard.deny) == 0 with input as stop_event("")
}

test_allow_without_signal if {
	count(guard.deny) == 0 with input as {"hook_event_name": "PreToolUse", "tool_name": "TaskStop"}
}

# A reader cut off by the signal's 4.5 s budget (2026-11-30, under a loaded pre-push run) says so
# instead of printing nothing; the guard still fails open on it.
test_allow_on_unjudged_timeout_line if {
	count(guard.deny) == 0 with input as stop_event("UNJUDGED|reason=timeout|budget=4.5")
}

test_allow_on_untagged_signal if {
	count(guard.deny) == 0 with input as stop_event("UNCLOSEDAGENTS:abce87a3bda959d98")
}

# The format before 2026-11-28 is no longer read: a stale signal fails open rather than deny.
test_allow_on_old_waitingagent_line if {
	count(guard.deny) == 0 with input as stop_event("WAITINGAGENT|id=abce87a3bda959d98|override=0")
}

test_allow_on_other_tool if {
	count(guard.deny) == 0 with input as {
		"hook_event_name": "PreToolUse",
		"tool_name": "Bash",
		"signals": {"task_stop_waiting_agent": waiting_line},
	}
}

test_allow_on_other_event if {
	count(guard.deny) == 0 with input as {
		"hook_event_name": "PostToolUse",
		"tool_name": "TaskStop",
		"signals": {"task_stop_waiting_agent": waiting_line},
	}
}
