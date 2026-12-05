# METADATA
# scope: package
# title: Refuse a TaskStop on a working subagent or a subagent's shell the user did not ask to stop
# authors: ["er-quickload agents"]
# custom:
#   severity: HIGH
#   id: ER-EFFECTS-NO-STOP-WAITING-AGENT
#   description: >-
#     2026-11-11, session 5ec7b779: subagent abce87a3bda959d98 notified that it "is waiting on its
#     own background work"; its background selftest b7rzimvi4 was still running. The main session
#     called TaskStop on the agent to close it, as the Stop guard no_unclosed_finished_agents tells
#     it to do for finished agents, and the selftest died with it: its output ends in "[killed]".
#
#     2026-11-28, same session: the user asked "So the subagent I see you left open and the shell
#     that are still running are needed?" The main session answered "No ... so I'm stopping both"
#     and called TaskStop on shell bguy2od6u, started by subagent a21ecbf56f657ca3d, and on that
#     agent. The user rejected both: "Nobody asked you to stop both. What was asked of you is known".
#     A question about a task is not a request to stop it; the shell had not been judged at all.
#
#     The `task_stop_waiting_agent` signal (`scripts/cupcake_task_stop_waiting_agent.py`) prints a
#     STOPTARGET line for a TaskStop on an agent the main session launched that is still running or
#     waiting (state from `cupcake_turn_scan.subagent_states`, the reader the Stop guard uses), or on
#     a shell whose launch is acknowledged in a subagent's transcript (`cupcake_session_tasks.launches`).
#     A finished agent, and a shell or monitor the main session started itself, are not judged.
#
#     Nor is an orphaned shell: one whose agent's transcript already holds its successful
#     SubagentHandback, with nothing after it. 2026-12-02, session 9853a628: agent a69d22b5c9c48336e
#     handed back its report while its moved-to-background glob b4o0x1znn kept running, and this
#     guard refused the TaskStop the global GLOBAL-SUBAGENT-ORPHANED-SHELLS halt asked for. A shell
#     whose agent is still working, or waiting before its report, is judged as before.
#
#     The override is the user's own last typed message asking for the stop: a stop, kill, close,
#     cancel, abort or terminate verb in command position whose object is the target. A question
#     never counts, and naming the target alone does not either.
#   routing:
#     required_events: ["PreToolUse"]
#     required_tools: ["TaskStop", "taskstop"]
#     required_signals: ["task_stop_waiting_agent"]
package cupcake.policies.claude.no_stop_waiting_agent

import rego.v1

import data.cupcake.system.commands

deny contains decision if {
	input.hook_event_name == "PreToolUse"
	commands.is_tool(input, "TaskStop")
	judged
	not overridden
	decision := {
		"rule_id": "ER-EFFECTS-NO-STOP-WAITING-AGENT",
		"reason": concat("", [question_part, target_part, override_part]),
		"severity": "HIGH",
	}
}

judged if field_or_empty("id") != ""

overridden if field_or_empty("override") == "1"

question_part := concat("", [
	"The user's last message asks a question (\"", field_or_empty("prompt"), "\"); it does not ask you to stop anything. ",
	"Answer the question and stop there: do not TaskStop anything because of it. ",
	"On 2026-11-28 the user asked whether a subagent and its shell were needed, the agent answered and stopped both, and the user said: \"Nobody asked you to stop both. What was asked of you is known\". ",
]) if {
	field_or_empty("question") == "1"
} else := ""

target_part := concat("", [
	"Shell ", field_or_empty("id"), " (\"", field_or_empty("description"), "\") was started by subagent ", field_or_empty("owner"), ", not by you. ",
	"A TaskStop on it kills that agent's work. ",
]) if {
	field_or_empty("kind") == "shell"
} else := concat("", [
	"Agent ", field_or_empty("id"), " (\"", field_or_empty("description"), "\") is not finished: its latest notification says it is waiting on its own background work. ",
	"A TaskStop on it kills that work with it -- on 2026-11-11 a TaskStop on a waiting agent killed its running selftest. ",
	"Leave it running. It will notify \"finished\" when that work ends; consume its result then and close it with TaskStop. ",
]) if {
	field_or_empty("state") == "waiting"
} else := concat("", [
	"Agent ", field_or_empty("id"), " (\"", field_or_empty("description"), "\") is still running. ",
	"A TaskStop on it kills its work. Leave it running; it will notify \"finished\" when it is done, and you close it then. ",
])

override_part := concat("", [
	"Stop it now only if the user asks: their own message telling you to stop, kill, close or cancel it lets this through. ",
	"A question about it, or a message that only names it, does not.",
])

facts := line if {
	line := signal_value
	startswith(line, "STOPTARGET|")
} else := ""

field_or_empty(name) := value if {
	some part in split(facts, "|")
	startswith(part, concat("", [name, "="]))
	value := trim(substring(part, count(name) + 1, -1), " \t\r\n")
} else := ""

signal_value := v if {
	v := input.signals.task_stop_waiting_agent
	is_string(v)
} else := v if {
	v := input.signals.task_stop_waiting_agent.output
	is_string(v)
} else := ""
