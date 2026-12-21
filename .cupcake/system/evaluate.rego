package cupcake.system

import rego.v1

# METADATA
# scope: document
# title: System Aggregation Entrypoint for Hybrid Model
# authors: ["Cupcake Engine", "er-quickload agents"]
# custom:
#   description: "Aggregates all decision verbs from policies into a DecisionSet"
#   entrypoint: true
#   routing:
#     required_events: []
#     required_tools: []

# Do not use `walk(data.cupcake.policies, ...)` here. On 2026-09-18 the WASM runtime crashed in
# `collect_verbs` / `opa_value_transitive_closure` while evaluating ordinary long Bash payloads. The
# dynamic walk forces OPA to traverse the whole virtual policy tree, not just decision verbs, so large
# helper values can kill the hook before a real allow/deny decision exists. Keep this dispatcher
# explicit: adding a decision-exporting policy must add one line below, and the hook stays bounded.

evaluate := {
	"halts": [decision | some decision in all_halts],
	"denials": [decision | some decision in all_denials],
	"blocks": [],
	"asks": [],
	"modifications": [],
	"add_context": [decision | some decision in all_add_context],
}

# Halt decisions.
all_halts contains decision if some decision in data.cupcake.policies.builtins.git_pre_check.halt
all_halts contains decision if some decision in data.cupcake.policies.builtins.protected_paths.halt
all_halts contains decision if some decision in data.cupcake.policies.builtins.rulebook_security_guardrails.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.authorize_all_pending.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.authorize_sha_not_a_tip.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.correction_encoded_first.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.guard_layer_destructive_guard.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.idle_hold.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.native_ownership_vocab_reminder.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_admission_with_defence.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_ask_without_receiver.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_authority_agreement.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_authorize_without_run_stamp.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_deferred_evidence_read.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_deferred_offer.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_described_next_step.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_diagnosis_without_fix.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_done_with_pending_plan.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_explanation_instead_of_correction.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_filed_not_started.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_fix_claim_without_runtime_evidence.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_future_tense_commitment.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_inline_user_command.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_markdown_rule.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_mergeable_without_green_ci.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_narrated_action.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_negated_opener.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_proof_without_observation.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_restating_user_own_rule.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_stall_on_friction.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_unbacked_claim.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_unclosed_finished_agents.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_unexecuted_promise.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_unexplained_running_tasks.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_unmeasured_estimate.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_unscoped_state_claim.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_untailed_agent.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_untailed_long_run.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_unwatched_ci_claim.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_unwatched_pr_ci.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.no_unwatched_red_stage.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.one_question_per_message.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.ready_ask_needs_link.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.ready_merge_needs_checks.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.uncommitted_needs_commit_ask.halt
all_halts contains decision if some decision in data.cupcake.policies.claude.merged_pr_worktree.halt

# Deny decisions.
all_denials contains decision if some decision in data.cupcake.policies.bash_elden_ring_launch_guard.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.bash_no_python_file_write.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.block_askuserquestion_reminder.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.block_compositor_input_injection.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.block_manual_pgrep.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.cap_parallel_fanout.deny
all_denials contains decision if some decision in data.cupcake.policies.builtins.git_block_no_verify.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.edit_color_spelling_guard.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.edit_no_comment_caps_guard.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.edit_no_tmp_scripts_guard.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.edit_no_tracker_refs_guard.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.gh_pr_title_conventional.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.git_block_any_push.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.git_block_detached_push.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.git_block_main_commit.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.git_block_main_push.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.git_commit_authorization.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.git_no_push_while_game_live.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.git_require_fresh_origin_main.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.git_require_runtime_evidence.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.me3_launch_needs_windows_binaries_dir.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.monitor_rate_limit.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_force_remove_dirty_worktree.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_gh_pr_merge_loop.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_grep_for_build_errors.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_lint_before_commit.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_product_work_before_tool_fix.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_rust_edit_without_frida_proof.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_source_edit_during_live_run.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_stop_waiting_agent.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_subagent_monitor.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_whole_check_sh.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.no_work_on_stale_main.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.rego_must_compile.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.require_jobs_er_builds_pvp.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.require_scoped_cargo.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.teardown_must_relaunch.deny
all_denials contains decision if some decision in data.cupcake.policies.claude.transcript_write_guard.deny

# Block and ask decisions. No current project policy exports these, but keep the shape stable.

# Modify decisions. No current project policy exports these, but keep the shape stable.

# Prompt-context decisions.
all_add_context contains decision if some decision in data.cupcake.policies.claude.block_askuserquestion_reminder.add_context
all_add_context contains decision if some decision in data.cupcake.policies.claude.correction_encoded_first_reminder.add_context
all_add_context contains decision if some decision in data.cupcake.policies.claude.idle_hold_reminder.add_context
all_add_context contains decision if some decision in data.cupcake.policies.claude.native_ownership_vocab_reminder.add_context
all_add_context contains decision if some decision in data.cupcake.policies.claude.no_authority_agreement_reminder.add_context
all_add_context contains decision if some decision in data.cupcake.policies.claude.no_false_ci_green.add_context
all_add_context contains decision if some decision in data.cupcake.policies.no_repo_network_banners_prompt_context.add_context
all_add_context contains decision if some decision in data.cupcake.policies.claude.session_tasks_context.add_context
all_add_context contains decision if some decision in data.cupcake.policies.claude.wall_of_text.add_context
all_add_context contains decision if some decision in data.cupcake.policies.claude.worktree_ledger_context.add_context
